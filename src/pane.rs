//! One pane at run time: a terminal fed by a local shell, what runs in its foreground, and its
//! status tracker.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use eframe::egui;
use parking_lot::Mutex;
use tc_agent::protocol::HookMsg;
use tc_core::agent::{AgentKind, recognize};
use tc_core::status::{Event, Foreground, ShellMark, Tracker};
use tc_core::{PaneId, ProjectId};
use tc_term::core::{self as tcore, Feeder, GridSize, QueryPalette, SharedTerm};
use tc_term::osc::{OscSignal, PromptMark};
use tc_term::pty::{self, ExitInfo, LocalPty, Session, SessionEvent, SpawnOptions};
use tc_term::widget::{self, TermView};

use crate::i18n::tf;

/// Messages from runtime threads to the UI thread.
pub enum UiMsg {
    /// An event of a pane's session, and the start of its shell it came from
    /// ([`Pane::generation`]).
    Pane(PaneId, u64, SessionEvent),
    Hook(HookMsg),
    /// An agent's browser tool call, answered through the reply (`browser_agent`).
    Call(tc_agent::protocol::CallMsg, tc_agent::server::Reply),
}

/// What a pane needs to start its shell.
pub struct SpawnCtx<'a> {
    pub rt: &'a tokio::runtime::Handle,
    pub tx: &'a Sender<UiMsg>,
    pub ctx: &'a egui::Context,
    /// Variables every pane gets (hook flags, shell integration).
    pub env: &'a [(String, String)],
    /// The hook socket and this pane's token.
    pub hook: Option<(String, String)>,
    pub scrollback: usize,
    pub palette: QueryPalette,
    pub cursor: tc_term::prefs::CursorStyle,
    pub blink: bool,
    /// Commands at least this long get a "finished" notice.
    pub long_command: Duration,
}

/// How long after Enter the foreground is watched for the command to start.
const ENTER_WATCH: Duration = Duration::from_secs(2);

/// A command waiting to be typed into a shell that marks its prompt is typed after this long
/// without output even if no prompt mark came (its startup files undid the integration).
const PROMPT_MARK_WAIT: Duration = Duration::from_secs(45);
/// A command waiting to be typed into a shell that does not mark its prompt is typed once the
/// shell has been quiet this long.
const QUIET_BEFORE_TYPING: Duration = Duration::from_millis(300);
/// How long a pane's size must stay the same before the PTY is resized on non-drag layout
/// changes (toggles, splits, or window resize on platforms without live-resize notifications).
const RESIZE_SETTLE: Duration = Duration::from_millis(70);
/// Snappy settle delay once a drag (pane divider, panel edge, sidebar, or macOS window edge) is
/// released.
const DRAG_RELEASE_SETTLE: Duration = Duration::from_millis(16);
/// Maximum coalescing window right after `SIGWINCH` while a shell/TUI clears and redraws; cleared
/// immediately as soon as the shell emits its prompt mark (OSC 133;B) or a DEC 2026 sync frame
/// completes (`CSI ? 2026 l`), or when the user types.
const RESIZE_REDRAW_HOLD_MS: u64 = 65;
/// The most a program may put on the clipboard at once (OSC 52), in bytes.
const MAX_COPY: usize = 4 * 1024 * 1024;
/// A program's title is cut to this many chars.
const MAX_TITLE: usize = 100;
/// How a pane was on screen in the last frame, which sets how soon its new output is drawn:
/// what is typed into shows at once, other panes share frames, panes out of view only have
/// their messages taken in now and then.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Shown {
    Hidden = 0,
    /// A Grid tile not being typed into: a preview, ~30 frames a second is plenty.
    Preview = 1,
    /// In Focus, not being typed into: at most one frame per display refresh.
    Visible = 2,
    /// Has the keyboard: reads this close share one frame (typing echo stays immediate).
    Typing = 3,
}

impl Shown {
    fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Preview,
            2 => Self::Visible,
            3 => Self::Typing,
            _ => Self::Hidden,
        }
    }

    /// How a pane just drawn is shown: `Typing` while it has the keyboard and a key went in
    /// lately (its echo must show at once), else `otherwise`.
    pub fn of(ui: &egui::Ui, pane: PaneId, view: &tc_term::widget::TermView, otherwise: Self) -> Self {
        let focused = ui.memory(|m| m.has_focus(tc_term::widget::pane_widget_id(pane)));
        if focused && view.since_input(ui.input(|i| i.time)) < 2.0 { Self::Typing } else { otherwise }
    }

    fn period(self) -> Duration {
        Duration::from_millis(match self {
            Self::Typing => 4,
            Self::Visible => 16,
            Self::Preview => 33,
            Self::Hidden => 500,
        })
    }

    /// Shared monotonic clock in nanoseconds for output-tick coalescing and post-SIGWINCH holds.
    fn monotonic_ns() -> u64 {
        static EPOCH: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        EPOCH.get_or_init(Instant::now).elapsed().as_nanos() as u64
    }

    /// When output that arrives now is drawn: the next tick of this kind's period, on a clock
    /// all panes share, so output from many panes lands in the same frames (four busy Grid
    /// tiles make ~30 frames a second, not one frame per line each prints). How long until it,
    /// and which tick it is (its time on that clock).
    pub fn output_tick(self) -> (Duration, u64) {
        let period = self.period().as_nanos() as u64;
        let since = Self::monotonic_ns();
        let tick = (since / period + 1) * period;
        (Duration::from_nanos(tick.saturating_sub(since)), tick)
    }
}

/// Maximum number of per-turn git tree checkpoints retained per pane.
pub const MAX_TURN_CHECKPOINTS: usize = 30;

/// One lightweight per-turn working-tree checkpoint recorded via `tc_git::snapshot` without
/// touching `HEAD`, branches, or the real `.git/index`.
#[derive(Clone, Debug)]
pub struct TurnCheckpoint {
    pub id: u64,
    pub turn: u32,
    pub label: String,
    pub agent: AgentKind,
    pub before_tree: String,
    pub after_tree: String,
    pub head: Option<String>,
    pub at: Instant,
    pub files: usize,
    pub additions: u32,
    pub deletions: u32,
}

/// What a pane's signals said last, so a repeat (an unchanged progress, directory or server)
/// does not ask for a frame of its own: it is drawn with the next output tick.
#[derive(Default)]
struct Said {
    progress: Option<(u8, Option<u8>)>,
    cwd: Option<String>,
    servers: Vec<String>,
}

impl Said {
    /// Whether this output needs a frame now: a notification, a command starting or ending,
    /// the prompt back, or a progress, directory or local server that changed.
    fn news(&mut self, f: &tc_term::core::Fed) -> bool {
        let mut news = false;
        for s in &f.signals {
            match s {
                OscSignal::Notify { .. } => news = true,
                OscSignal::Prompt(PromptMark::CommandExecuted | PromptMark::CommandFinished(_) | PromptMark::PromptStart) => {
                    // The prompt clears the pane's servers: the same address printed again is news.
                    self.servers.clear();
                    news = true;
                }
                OscSignal::Prompt(_) | OscSignal::PromptRedraw(_) => {}
                OscSignal::Cwd(path) => {
                    if self.cwd.as_ref() != Some(path) {
                        self.cwd = Some(path.clone());
                        news = true;
                    }
                }
                OscSignal::Progress { state, value } => {
                    if self.progress != Some((*state, *value)) {
                        self.progress = Some((*state, *value));
                        news = true;
                    }
                }
            }
        }
        for found in &f.servers {
            if !self.servers.contains(&found.url) {
                if self.servers.len() >= 8 {
                    self.servers.remove(0);
                }
                self.servers.push(found.url.clone());
                news = true;
            }
        }
        news
    }
}
/// The same before the shell printed anything: it must know its size before it draws its first
/// prompt (still long enough to take the sizes of a window settling as one).
const EARLY_SETTLE: Duration = Duration::from_millis(40);

/// A local server the program in a pane said it listens on (`http://localhost:5173/`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Server {
    pub url: String,
    pub port: u16,
    /// It answered the last probe (shown only then).
    pub alive: bool,
    /// Probes it did not answer since it last did (or since it was found).
    pub misses: u8,
}

/// Probes a server that never answered may miss before it is forgotten.
pub const SERVER_MISSES: u8 = 3;
/// How often listed servers are probed.
pub const SERVER_PROBE_EVERY: Duration = Duration::from_secs(5);
/// How long after a conversation's first prompt its agent's name for it is read (Claude Code
/// and Codex make one in a few seconds).
pub const TITLE_AFTER_PROMPT: Duration = Duration::from_secs(6);

/// What a probe of `port` found, in a pane's `servers`; whether what is shown changed.
fn probed(servers: &mut Vec<Server>, port: u16, answers: bool) -> bool {
    let Some(i) = servers.iter().position(|s| s.port == port) else { return false };
    let s = &mut servers[i];
    let was = s.alive;
    if answers {
        s.alive = true;
        s.misses = 0;
    } else if was {
        servers.remove(i);
    } else {
        s.misses += 1;
        if s.misses >= SERVER_MISSES {
            servers.remove(i);
        }
    }
    was != answers
}

/// Files a run changed, and the lines it added and removed.
pub type DiffStat = (usize, u32, u32);

fn submitted_input(mut keys: &[u8]) -> bool {
    const START: &[u8] = b"\x1b[200~";
    const END: &[u8] = b"\x1b[201~";
    while let Some(i) = keys.iter().position(|&b| b == b'\r' || b == 0x1b) {
        if keys[i] == b'\r' { return true; }
        if let Some(paste) = keys[i..].strip_prefix(START) {
            let Some(end) = paste.windows(END.len()).position(|w| w == END) else { return false };
            keys = &paste[end + END.len()..];
        } else {
            keys = &keys[i + 1..];
        }
    }
    false
}

/// A switch can wait several seconds for the old CLI to leave. Keep the
/// original account and session attached until the shell accepts the command.
pub struct SwitchLaunch {
    pub agent: AgentKind,
    pub profile: String,
    pub preset: String,
    pub resume: Option<String>,
    pub automatic: bool,
}

pub struct Pane {
    pub id: PaneId,
    pub project: ProjectId,
    /// Whether this pane displays its native PTY terminal or the structured hybrid Chat UI.
    pub mode: tc_core::model::PaneMode,
    pub shared: SharedTerm,
    pub feeder: Arc<Mutex<Feeder>>,
    pub session: Option<Session>,
    /// Counts the shells started here: events of an earlier one are not this terminal's.
    pub generation: u64,
    pub view: TermView,
    pub tracker: Tracker,
    /// Set by the user (rename).
    pub title: Option<String>,
    pub branch: Option<tc_core::model::BranchOrigin>,
    /// What the program in the foreground says it is doing (its OSC 0/2 title, cleaned up),
    /// shown under the label, never as it. Gone once the shell is back at its prompt.
    pub program_title: Option<String>,
    /// The terminal's title as last read, to notice a new one.
    seen_title: Option<String>,
    /// Last known working directory of the shell.
    pub cwd: PathBuf,
    /// The preset that started the agent in this pane (for resume and restore).
    pub preset: Option<String>,
    pub(crate) worker_exe: Option<PathBuf>,
    /// Typed into the shell once it waits at its prompt (`type_pending`).
    pending_command: Option<String>,
    /// Watch explicit launches until the requested CLI appears or the command exits.
    pub launch_watch: Option<(AgentKind, Instant)>,
    pub switch_launch: Option<SwitchLaunch>,
    /// Keep the source terminal intact until the replacement CLI has started.
    previous_shell: Option<Box<Pane>>,
    /// Earliest instant `pending_command` may be typed (e.g. waiting for a headless Chat driver to exit).
    pending_command_at: Option<Instant>,
    /// Monotonic counter incremented on every shell `CommandFinished` mark (OSC 133;D).
    pub cmd_done_seq: u64,
    /// Snapshot of `cmd_done_seq` at the instant `type_pending` wrote the command to the PTY.
    pub typed_cmd_seq: u64,
    /// Exit code reported by the latest shell `CommandFinished` mark (OSC 133;D).
    pub last_cmd_exit: Option<i32>,
    got_output: bool,
    /// The shell loads TernaryCode's integration, so it marks its prompt (OSC 133).
    expects_marks: bool,
    pub exit: Option<ExitInfo>,
    /// The shell's own process group (the PTY's child is `login` on macOS).
    shell_pgid: Option<i32>,
    last_pgid: Option<i32>,
    /// Foreground process group seen but not readable yet (between fork and exec): retries.
    fg_retries: u8,
    /// A foreground check is due at this time.
    pub fg_due: Option<Instant>,
    /// Offered after a restart: the agent that ran here and the command that resumes it.
    pub resume: Option<(AgentKind, String)>,
    /// The agent last seen in this pane (kept when it exits, for saving).
    pub last_agent: Option<AgentKind>,
    /// The session the agent here works in, as its hooks say (Run Agent goes here instead of
    /// starting the same session twice).
    pub agent_session: Option<String>,
    /// The task the user last gave the agent here (its prompt's first line) and the agent's
    /// last words when it finished that turn. In memory only.
    pub task: Option<String>,
    pub last_words: Option<String>,
    /// What the conversation here is called: the name the agent gives it (its own list of
    /// conversations to resume shows it), read from its files ([`tc_agent::sessions::title`]);
    /// until it has one, the first task given here.
    pub session_title: Option<String>,
    /// Native chat keeps a short title from the first prompt across restarts.
    /// A terminal uses its first task only while waiting for the CLI title.
    pub first_task: Option<String>,
    /// The agent's name for the conversation is read again then (it makes one a little after
    /// the first prompt).
    pub title_due: Option<Instant>,
    /// True when the pane started via `-c` / `--continue` / `--resume latest` manually in a
    /// terminal and still needs off-thread lookup of the workspace's latest conversation ID.
    pub resolve_continue_session: bool,
    /// Local servers its program named, at most three, the ones that answer shown.
    pub servers: Vec<Server>,
    /// The next probe of `servers` is due.
    pub servers_probe_at: Option<Instant>,
    /// The hook socket and this pane's token, as given to its shell.
    pub hook_env: Option<(String, String)>,
    /// Windows: the PATH its shell started with (a program installed since is not on it).
    pub spawn_path: Option<std::ffi::OsString>,
    /// Its shell was started by an earlier run of the app (handed over in an update): it lacks
    /// the variables this run's agent flags name (`$TC_CODEX_GUIDE`…), so no agent starts in it.
    pub adopted: bool,
    /// TernaryCode itself ended the shell (pane closed, app quitting): its exit is not a failure.
    closing: bool,
    /// When the current shell started.
    started: Instant,
    /// The user typed into the current shell (Ctrl+D included).
    typed: bool,
    /// Explicitly opened or interacted with from the Mobile Companion so it stays listed
    /// under Active on the phone even while sitting at an idle shell prompt.
    pub remote_opened: bool,
    /// When the user last pressed Enter in it (sent a prompt to its agent, say). Not merely typed:
    /// keys typed while an agent works are no new prompt.
    pub last_prompt: Option<Instant>,
    /// A delegated paste must not merge with local input, including input during its submit delay.
    pub(crate) input_seq: u64,
    pub(crate) input_draft: bool,
    /// When Enter was last pressed: the shell may take a moment to start the command.
    enter_at: Option<Instant>,
    /// How often the PTY was resized (Gate C: switching views must not resize).
    pub resizes: u32,
    /// How it was drawn in the last frame (a [`Shown`]; read by the reader thread).
    pub shown: Arc<std::sync::atomic::AtomicU8>,
    /// When output last arrived.
    pub last_output: Instant,
    /// Scrollback lines kept (lowered when all panes together exceed the budget).
    pub scrollback_limit: usize,
    /// The tree of the working copy when the current agent run started, when it started, and
    /// the agent (FR-E4).
    pub run_snapshot: Option<(String, Instant, AgentKind)>,
    /// What the agent's run changed when it finished (files, lines added, removed), for the
    /// status it was worked out at (`tracker.since`); `None` inside while it is worked out.
    pub done_stats: Option<(Instant, Option<DiffStat>)>,
    /// A new agent run may start (no agent since the last snapshot).
    pub snapshot_armed: bool,
    pub snapshot_pending: bool,
    /// Per-turn lightweight checkpoints recorded across agent turns in this pane.
    pub checkpoints: Vec<TurnCheckpoint>,
    /// Working-tree snapshot captured before the current agent turn started.
    pub turn_before_tree: Option<String>,
    /// True while a pre-turn snapshot task is in flight for this pane.
    pub turn_before_pending: bool,
    /// Invalidates outstanding snapshot results on a new turn or session change.
    pub snapshot_turn: u64,
    /// Monotonic per-pane turn counter for checkpoint numbering.
    pub turn_seq: u32,
    /// A new size for the PTY, sent once the pane stops changing size (FR-T5).
    pub pending_resize: Option<(GridSize, u16, u16, Instant)>,
    /// Monotonic ns deadline right after `SIGWINCH` during which reader output repaints coalesce
    /// into one frame (avoids 1-frame blank flashes when TUIs emit `CSI 2 J` before redrawing).
    resize_hold_until_ns: Arc<std::sync::atomic::AtomicU64>,
    /// The grid the PTY has now (as started, or last resized to).
    pty_grid: Option<GridSize>,
    /// Progress a program reports (OSC 9;4): its state (1 normal, 2 error, 3 indeterminate,
    /// 4 paused) and percentage. Gone when it reports 0 or the shell is back at its prompt.
    pub progress: Option<(u8, Option<u8>)>,
    /// Why the shell could not start (shown over the pane, with Try Again).
    pub start_error: Option<String>,
    /// Multi-account profile id bound to this pane (e.g. `claude1`, `chatgpt2`).
    pub active_profile: Option<String>,
    /// Active inline rate-limit / failover recovery banner for this pane.
    pub rate_limit: Option<crate::profiles::RateLimitBanner>,
    /// Last time this pane's screen tail was scanned for rate-limit output.
    pub last_limit_check: Instant,
    /// Monotonic counter incremented on every `SessionEvent::Output` chunk.
    pub output_seq: u64,
    /// `output_seq` at the last rate-limit scan (resizing/scrolling with zero new output skips scans).
    pub last_limit_scan_seq: u64,
    /// `output_seq` when the current user turn started; only newer output can trigger a rate limit.
    pub turn_started_output_seq: u64,
    /// Number of rate-limit lines already visible on screen when the current turn started.
    pub pre_turn_limit_count: usize,
    /// When `true` (e.g. after resuming a session, switching accounts, dismissing a notice, or
    /// `SessionStart`), suppress rate-limit detection until the user submits a genuinely new turn.
    pub limit_wait_new_turn: bool,
    /// When the current foreground agent entered this pane (guards hookless Enter detection).
    pub agent_started_at: Option<Instant>,
    /// Dedup key of the last rate-limit line handled in this pane (normalized).
    pub last_limit_sig: Option<String>,
    /// Dedup key of the last interactive trust prompt handled in this pane.
    pub last_trust_sig: Option<String>,
    /// User explicitly closed the rate-limit notice in this pane (suppresses forced header failover CTA).
    pub rate_limit_dismissed: bool,
    /// Rate-limit signatures already dismissed or snapshotted from historical replay in this pane.
    pub dismissed_limit_sigs: Vec<String>,
    /// Canonical pattern keys dismissed or snapshotted in this pane (width-wrap independent).
    pub dismissed_limit_patterns: Vec<&'static str>,
    /// Suppresses rate-limit re-scanning immediately after failover until new output replaces old text.
    pub limit_ignore_until: Option<Instant>,
}

impl Pane {
    /// A pane whose terminal starts at `size` (the grid it will be drawn at, so the shell does
    /// not start with one width and get another right away). Without `start` it sleeps: no
    /// shell until it is first shown or typed into (`dormant`).
    pub fn new(id: PaneId, project: ProjectId, cwd: PathBuf, size: GridSize, spawn: &SpawnCtx, start: bool) -> Self {
        let (shared, rx) = tcore::new_terminal(
            tcore::term_config(spawn.scrollback, spawn.cursor, spawn.blink),
            size,
            spawn.palette.clone(),
        );
        let feeder = Arc::new(Mutex::new(Feeder::new(shared.clone(), rx)));
        let mut pane = Self {
            id,
            project,
            mode: tc_core::model::PaneMode::Terminal,
            shared,
            feeder,
            session: None,
            generation: 0,
            view: TermView::new(widget::pane_widget_id(id)),
            tracker: Tracker::new(Instant::now()),
            title: None,
            branch: None,
            program_title: None,
            seen_title: None,
            cwd,
            preset: None,
            worker_exe: None,
            pending_command: None,
            launch_watch: None,
            switch_launch: None,
            previous_shell: None,
            pending_command_at: None,
            cmd_done_seq: 0,
            typed_cmd_seq: 0,
            last_cmd_exit: None,
            got_output: false,
            expects_marks: false,
            exit: None,
            shell_pgid: None,
            last_pgid: None,
            fg_retries: 0,
            fg_due: None,
            resume: None,
            agent_session: None,
            task: None,
            last_words: None,
            session_title: None,
            first_task: None,
            title_due: None,
            resolve_continue_session: false,
            servers: Vec::new(),
            servers_probe_at: None,
            last_agent: None,
            hook_env: None,
            spawn_path: None,
            adopted: false,
            closing: false,
            started: Instant::now(),
            typed: false,
            remote_opened: false,
            last_prompt: None,
            input_seq: 0,
            input_draft: false,
            enter_at: None,
            resizes: 0,
            shown: Arc::new(std::sync::atomic::AtomicU8::new(Shown::Hidden as u8)),
            last_output: Instant::now(),
            scrollback_limit: spawn.scrollback,
            run_snapshot: None,
            done_stats: None,
            snapshot_armed: true,
            snapshot_pending: false,
            checkpoints: Vec::new(),
            turn_before_tree: None,
            turn_before_pending: false,
            snapshot_turn: 0,
            turn_seq: 0,
            pending_resize: None,
            resize_hold_until_ns: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            pty_grid: None,
            progress: None,
            start_error: None,
            active_profile: None,
            rate_limit: None,
            last_limit_check: Instant::now(),
            output_seq: 0,
            last_limit_scan_seq: 0,
            turn_started_output_seq: 0,
            pre_turn_limit_count: 0,
            limit_wait_new_turn: false,
            agent_started_at: None,
            last_limit_sig: None,
            last_trust_sig: None,
            rate_limit_dismissed: false,
            dismissed_limit_sigs: Vec::new(),
            dismissed_limit_patterns: Vec::new(),
            limit_ignore_until: None,
        };
        if start {
            pane.start_shell(spawn);
        }
        pane
    }

    /// The local PTY's cwd is not the working directory of a remote shell.
    pub(crate) fn remote_program(&self) -> bool {
        let Foreground::Program { name, .. } = &self.tracker.fg else { return false };
        let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
        matches!(base.trim_end_matches(".exe"), "ssh" | "mosh" | "mosh-client" | "docker" | "podman" | "kubectl" | "wsl")
    }

    /// The whole screen's text and its width in columns (to read an agent's question from it).
    pub fn screen_and_cols(&self) -> (String, usize) {
        let (text, _, cols) = terminal_text_with_cols(&self.shared, usize::MAX, false);
        (text, cols)
    }

    /// Plain-text snapshot of the last `max_lines` visible lines of this terminal (trimmed), used
    /// for rate-limit detection, failover handoff context, and Mobile Companion live streaming.
    pub fn screen_tail(&self, max_lines: usize) -> String {
        terminal_text(&self.shared, max_lines, false).0
    }

    /// No shell has been started in this pane yet (restored, not shown since).
    /// Pure Chat panes drive a structured agent session directly and are never dormant shells.
    pub fn dormant(&self) -> bool {
        self.mode != tc_core::model::PaneMode::Chat && self.session.is_none() && self.exit.is_none()
    }

    /// Starts (or restarts) the shell in this pane's terminal. Nothing while one runs: a second
    /// shell would orphan the first, both feeding this terminal.
    pub fn start_shell(&mut self, spawn: &SpawnCtx) {
        if self.alive() {
            return;
        }
        // A session that ended but was kept is let go first; whatever it still sends is dropped.
        if let Some(old) = self.session.take() {
            old.pty.hang_up(Duration::from_millis(1500));
        }
        // Failed replacements can restore an older generation. Never reuse
        // the discarded shell's id for the next attempt.
        {
            static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
            let order = std::sync::atomic::Ordering::Relaxed;
            NEXT.fetch_max(self.generation + 1, order);
            self.generation = NEXT.fetch_add(1, order);
        }

        self.switch_launch = None;
        self.launch_watch = None;
        self.start_error = None;
        let size = {
            let term = self.shared.term.lock();
            use tc_term::alacritty_terminal::grid::Dimensions;
            GridSize {
                cols: term.columns(),
                rows: term.screen_lines(),
            }
        };
        // A previous reader may still own the feeder as it drains terminal output.
        // Event generation checks happen after feeding, so isolate its grid as well.
        if Arc::strong_count(&self.feeder) > 1 {
            let (shared, rx) = tcore::new_terminal(
                tcore::term_config(spawn.scrollback, spawn.cursor, spawn.blink), size, spawn.palette.clone(),
            );
            self.feeder = Arc::new(Mutex::new(Feeder::new(shared.clone(), rx)));
            self.shared = shared;
        }
        let mut env: HashMap<String, String> = spawn.env.iter().cloned().collect();
        // Windows: the PATH as it is now (the one in `spawn.env` is from the app's start).
        #[cfg(windows)]
        if let Some(path) = crate::cli::pane_path() {
            env.insert("PATH".into(), path.to_string_lossy().into_owned());
            self.spawn_path = Some(path);
        }
        self.hook_env = spawn.hook.clone();
        self.adopted = false;
        if let Some((sock, token)) = &spawn.hook {
            env.insert(tc_agent::ENV_SOCK.into(), sock.clone());
            env.insert(tc_agent::ENV_PANE.into(), self.id.to_string());
            env.insert(tc_agent::ENV_TOKEN.into(), token.clone());
        }
        // Let spawn fail if this folder disappeared. A queued command belongs here only.
        let cwd = self.cwd.clone();
        self.expects_marks = shell_integrated(&env);
        let ws = *self.shared.window.lock();
        self.pty_grid = Some(size);
        let opts = SpawnOptions {
            program: login_shell(&env),
            cwd,
            env,
            size,
            cell_px: (ws.cell_width, ws.cell_height),
        };
        let was_dormant = self.dormant();
        self.exit = None;
        self.closing = false;
        self.started = Instant::now();
        self.typed = false;
        self.input_draft = false;
        self.got_output = false;
        self.shell_pgid = None;
        self.last_pgid = None;
        self.tracker = Tracker::new(Instant::now());
        self.tracker.long_command = spawn.long_command;
        self.program_title = None;
        self.progress = None;
        self.servers.clear();
        self.servers_probe_at = None;
        self.reset_turn_snapshot();
        if !was_dormant {
            self.last_agent = None;
            self.agent_session = None;
            self.active_profile = None;
            self.task = None;
            self.last_words = None;
            self.resolve_continue_session = false;
            self.forget_conversation_name();
        }
        self.rate_limit = None;
        self.last_limit_sig = None;
        self.last_trust_sig = None;
        self.limit_ignore_until = None;
        self.limit_wait_new_turn = false;
        self.pre_turn_limit_count = 0;
        self.turn_started_output_seq = self.output_seq;
        self.last_limit_scan_seq = self.output_seq;
        self.agent_started_at = None;
        self.dismissed_limit_sigs.clear();
        self.dismissed_limit_patterns.clear();
        match LocalPty::spawn(&opts) {
            Ok(pty) => self.attach(pty, spawn),
            Err(e) => self.fail_to_start(&e.to_string()),
        }
    }

    /// Starts reading `pty` into this pane's terminal: its output is parsed there, its events
    /// come to the app as `UiMsg::Pane`.
    fn attach(&mut self, pty: Arc<LocalPty>, spawn: &SpawnCtx) {
        let tx = spawn.tx.clone();
        let ctx = spawn.ctx.clone();
        let (id, generation) = (self.id, self.generation);
        let shown = self.shown.clone();
        let resize_hold_until_ns = self.resize_hold_until_ns.clone();
        let said = std::sync::Mutex::new(Said::default());
        // The tick (and the frame count) last asked for: reads before that tick would
        // each ask for the same frame again, and wake the window every time. Any frame
        // drawn after a read draws it (its bytes are in the terminal by then).
        let asked = std::sync::Mutex::new((u64::MAX, u64::MAX));
        let on_event: Arc<dyn Fn(SessionEvent) + Send + Sync> = Arc::new(move |e| {
            // What changes the pane's status or calls for the user (a notification, a
            // command starting or ending, the bell, the end of the session) is handled
            // at once. Plain output, a program starting, and a progress, directory or
            // server said again are drawn on the pane's output tick: reads a few ms
            // apart share a frame, and a pane out of view only needs its messages taken
            // in now and then, not the whole window redrawn for every line it prints.
            let is_exit = matches!(e, SessionEvent::Exited(_));
            let redraw_done = match &e {
                SessionEvent::Output(f) => {
                    f.sync_ended
                        || f.signals.iter().any(|s| matches!(s, OscSignal::Prompt(PromptMark::CommandStart)))
                }
                _ => false,
            };
            let (urgent, output) = match &e {
                SessionEvent::Output(f) => {
                    let news = said.lock().unwrap_or_else(|p| p.into_inner()).news(f);
                    (f.bell || news, f.repaint || !f.signals.is_empty() || !f.servers.is_empty())
                }
                SessionEvent::Foreground => (false, true),
                _ => (true, false),
            };
            let _ = tx.send(UiMsg::Pane(id, generation, e));
            if !is_exit {
                let hold_until = resize_hold_until_ns.load(std::sync::atomic::Ordering::Relaxed);
                let now_ns = Shown::monotonic_ns();
                if hold_until > now_ns {
                    if redraw_done {
                        resize_hold_until_ns.store(0, std::sync::atomic::Ordering::Relaxed);
                        ctx.request_repaint();
                        return;
                    }
                    if urgent || output {
                        let pass = ctx.cumulative_pass_nr_for(egui::ViewportId::ROOT);
                        let mut asked = asked.lock().unwrap_or_else(|p| p.into_inner());
                        if asked.1 == pass && asked.0 >= hold_until {
                            return;
                        }
                        *asked = (hold_until, pass);
                        ctx.request_repaint_after(Duration::from_nanos(hold_until - now_ns));
                        return;
                    }
                }
            }
            if urgent {
                ctx.request_repaint();
            } else if output {
                let how = Shown::from_u8(shown.load(std::sync::atomic::Ordering::Relaxed));
                let (mut delay, mut tick) = how.output_tick();
                let pass = ctx.cumulative_pass_nr_for(egui::ViewportId::ROOT);
                let mut asked = asked.lock().unwrap_or_else(|p| p.into_inner());
                let (asked_tick, asked_pass) = *asked;
                if asked_pass == pass && asked_tick >= tick {
                    // That frame (or a later one) is asked for, and none drawn since.
                    return;
                }
                if asked_pass != pass && asked_tick == tick && how != Shown::Typing {
                    // The frame asked for this tick is drawn already: egui starts a
                    // frame its expected length before the time asked, so it came a
                    // few ms early. What came after it waits for the next tick, not a
                    // second frame right after (typing's echo is never held back).
                    let period = how.period();
                    tick += period.as_nanos() as u64;
                    delay += period;
                }
                *asked = (tick, pass);
                ctx.request_repaint_after(delay);
            }
        });
        match pty::start(spawn.rt, pty, self.feeder.clone(), on_event) {
            Ok(s) => self.session = Some(s),
            Err(e) => self.fail_to_start(&e.to_string()),
        }
    }

    /// Stops reading this pane's terminal, for the restart in place (`crate::handoff`): what
    /// its program prints from now on waits in the terminal for the new run.
    #[cfg(unix)]
    pub fn stop_reading(&self) {
        if let Some(session) = &self.session
            && self.exit.is_none()
        {
            session.stop_reading(Duration::from_millis(500));
        }
    }

    /// This pane as the new run takes it over: its terminal drawn into a file in `dir`, its fd
    /// kept open through `exec`, what it knows. `None` without a running program (the pane
    /// then comes back asleep, as after a normal launch).
    #[cfg(unix)]
    pub fn hand_over(&mut self, dir: &Path, now: Instant) -> Option<crate::handoff::Handed> {
        let session = self.session.as_ref()?;
        if self.exit.is_some() || !session.pty.is_alive() {
            return None;
        }
        let (bytes, extras, cols, rows) = {
            let mut feeder = self.feeder.lock();
            let bytes = tc_term::snapshot::snapshot(&mut feeder);
            let extras = tc_term::snapshot::extras(&self.shared);
            use tc_term::alacritty_terminal::grid::Dimensions;
            let term = self.shared.term.lock();
            (bytes, extras, term.columns(), term.screen_lines())
        };
        let screen = dir.join(format!("{}.screen", self.id));
        crate::handoff::write_screen(&screen, &bytes).ok()?;
        let (master, pid) = session.pty.prepare_handoff()?;
        Some(crate::handoff::Handed {
            id: self.id,
            master,
            pid,
            cols,
            rows,
            screen,
            extras,
            tracker: self.tracker.save(now),
            hook_env: self.hook_env.clone(),
            title: self.title.clone(),
            program_title: self.program_title.clone(),
            cwd: self.cwd.clone(),
            preset: self.preset.clone(),
            active_profile: self.active_profile.clone(),
            agent_session: self.agent_session.clone(),
            last_agent: self.last_agent,
            progress: self.progress,
            shell_pgid: self.shell_pgid,
            typed: self.typed,
            run_snapshot: self.run_snapshot.as_ref().map(|(tree, at, agent)| (tree.clone(), crate::handoff::ago(now, *at), *agent)),
            snapshot_armed: self.snapshot_armed,
        })
    }

    /// Takes over a pane the previous run handed over: its program keeps running in this
    /// pane, its terminal shows what it showed. False when the program is not there any more
    /// (the pane then stays asleep).
    #[cfg(unix)]
    pub fn adopt(&mut self, h: crate::handoff::Handed, spawn: &SpawnCtx) -> bool {
        let screen = std::fs::read(&h.screen);
        let _ = std::fs::remove_file(&h.screen);
        let Ok(pty) = LocalPty::adopt(h.master, h.pid) else {
            return false;
        };
        let now = Instant::now();
        // A terminal of the size the screen was drawn at; the layout resizes it after.
        let size = GridSize { cols: h.cols, rows: h.rows };
        let (shared, rx) = tcore::new_terminal(
            tcore::term_config(spawn.scrollback, spawn.cursor, spawn.blink),
            size,
            spawn.palette.clone(),
        );
        let mut feeder = Feeder::new(shared.clone(), rx);
        self.seen_title = h.extras.title.clone();
        let found = match screen {
            Ok(bytes) => tc_term::snapshot::restore(&mut feeder, &bytes, h.extras).servers,
            Err(_) => Vec::new(),
        };
        self.shared = shared;
        self.feeder = Arc::new(Mutex::new(feeder));
        self.generation += 1;
        self.start_error = None;
        self.hook_env = h.hook_env;
        self.adopted = true;
        self.pty_grid = Some(size);
        self.exit = None;
        self.closing = false;
        self.started = now;
        self.typed = h.typed;
        self.got_output = true;
        self.shell_pgid = h.shell_pgid;
        self.last_pgid = None;
        self.tracker = Tracker::restore(h.tracker, now);
        self.tracker.long_command = spawn.long_command;
        self.title = h.title;
        self.program_title = h.program_title;
        self.cwd = h.cwd;
        self.preset = h.preset;
        self.active_profile = h.active_profile;
        self.agent_session = h.agent_session;
        self.last_agent = h.last_agent;
        self.resume = None;
        self.progress = h.progress;
        self.run_snapshot = h.run_snapshot.map(|(tree, ms, agent)| (tree, crate::handoff::back(now, ms), agent));
        self.snapshot_armed = h.snapshot_armed;
        for f in found {
            self.found_server(f, now);
        }
        self.attach(pty, spawn);
        // What runs in the foreground now (it may have changed while the app restarted).
        self.schedule_fg_check(now);
        true
    }

    fn fail_to_start(&mut self, why: &str) {
        let msg = tf("[The shell could not start: {}]", &[why]);
        tcore::write_status(&mut self.feeder.lock(), &msg);
        self.exit = Some(ExitInfo::Unknown);
        self.start_error = Some(why.to_string());
        self.tracker
            .apply(Event::Exited(Some(127)), Instant::now());
    }

    /// The shell has printed something (it is up).
    pub fn ready(&self) -> bool {
        self.got_output
    }

    /// The shell ended normally (Ctrl+D, `exit`): the pane closes, as in other terminals. Kept,
    /// with its message: a shell killed by a signal, and one that died within 2 seconds
    /// without anything typed into it (a broken setup would otherwise start and die forever).
    pub fn ended_by_user(&self, now: Instant) -> bool {
        !self.closing
            && matches!(self.exit, Some(ExitInfo::Code(_) | ExitInfo::Unknown))
            && (self.typed || now.duration_since(self.started) >= Duration::from_secs(2))
    }

    /// A shell nobody has used yet (nothing typed, no program or agent run, nothing waiting to
    /// run): a project just opened. Run Agent starts the agent in it rather than in a second tab
    /// beside it (not in a shell an earlier run started: see `adopted`).
    pub fn is_fresh(&self) -> bool {
        !self.adopted
            && !self.typed
            && !self.remote_opened
            && self.preset.is_none()
            && self.exit.is_none()
            && self.pending_command.is_none()
            && self.last_agent.is_none()
            && self.resume.is_none()
            && self.tracker.agent.is_none()
            && !matches!(self.tracker.fg, Foreground::Program { .. })
    }

    /// Whether this pane represents a live AI agent, running foreground process, attention-worthy
    /// state, or a shell explicitly opened/used from Mobile Companion. Bare idle default shells
    /// return `false` so they never clutter the Active list or waste SSE bandwidth.
    pub fn is_companion_active(&self) -> bool {
        self.tracker.agent.is_some()
            || self.last_agent.is_some()
            || self.preset.is_some()
            || self.pending_command.is_some()
            || self.resume.is_some()
            || self.rate_limit.is_some()
            || self.remote_opened
            || !matches!(self.tracker.status, tc_core::status::Status::Idle)
            || matches!(self.tracker.fg, Foreground::Program { .. })
    }

    /// Whether this pane's live shell has no foreground program or agent running and no partial
    /// command typed at its prompt.
    fn idle_at_prompt(&self) -> bool {
        if !self.alive()
            || self.pending_command.is_some()
            || self.tracker.agent.is_some()
            || matches!(self.tracker.fg, Foreground::Program { .. })
        {
            return false;
        }
        if self.input_draft { return false; }
        if self.tracker.shell_marks || self.shared.prompt.lock().at_prompt {
            tcore::command_line_empty(&self.shared)
        } else {
            matches!(self.tracker.fg, Foreground::Shell) && !tcore::in_alt_screen(&self.shared)
        }
    }

    /// A shell an agent can start in instead of a tab beside it: one nobody has used yet, or one
    /// waiting at its prompt with nothing running and nothing typed (what it showed before stays
    /// above). Excludes `adopted` shells whose env vars belong to an earlier app process.
    pub fn takes_agent(&self) -> bool {
        self.is_fresh() || (!self.adopted && self.idle_at_prompt())
    }

    /// Same as [`takes_agent`], but also accepts an idle shell adopted across an app update (the
    /// caller respawns the idle shell in-place so the agent receives fresh `$TC_*` env vars).
    pub fn takes_agent_with_respawn(&self) -> bool {
        self.takes_agent() || (self.adopted && self.idle_at_prompt())
    }

    /// Tears down an idle shell cleanly so `start_shell` can respawn a fresh shell with current
    /// environment variables in the exact same tab.
    pub fn drop_shell_for_respawn(&mut self) {
        self.closing = true;
        // Advance generation BEFORE hanging up so late `Exited(SIGHUP)` / trailing output events
        // from the torn-down PTY are discarded and can never poison `self.exit` or `dormant()`.
        self.generation += 1;
        if let Some(old) = self.session.take() {
            #[cfg(unix)]
            old.stop_reading(Duration::from_millis(50));
            old.pty.hang_up(Duration::from_millis(1500));
        }
        self.exit = None;
        self.adopted = false;
        self.resume = None;
        self.clear_pending_command();
        self.pending_command_at = None;
    }

    /// Resets the terminal screen & scrollback cleanly so stale TUI frames never flash on handoff.
    pub fn clear_screen(&mut self) {
        tc_term::core::reset_screen(&self.shared);
    }

    /// Keys typed or text pasted by the user.
    pub fn input(&mut self, bytes: Vec<u8>) {
        self.note_input(&bytes);
        self.write(bytes);
    }

    // A focus change or mouse report must reach the TUI, but neither
    // creates a draft nor clears one that the user was already editing.
    pub fn widget_input(&mut self, bytes: Vec<u8>, keyboard: std::ops::Range<usize>, now: Instant) {
        if bytes.is_empty() { return; }
        if !keyboard.is_empty() {
            let keys = &bytes[keyboard];
            // Newlines inside bracketed paste edit the composer. Counting them as
            // submissions invents a turn (and a session to resume) on an empty tab.
            if submitted_input(keys) {
                self.entered(now);
            }
            self.note_input(keys);
        }
        self.write(bytes);
    }

    fn note_input(&mut self, bytes: &[u8]) {
        self.typed = true;
        self.input_seq = self.input_seq.wrapping_add(1);
        self.input_draft = !bytes.ends_with(b"\r") && bytes != b"\x03";
        // User input must echo immediately: never hold back painting behind a resize snapshot.
        self.resize_hold_until_ns.store(0, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn alive(&self) -> bool {
        self.session.is_some() && self.exit.is_none()
    }

    /// True if this pane has a live runtime: either an active PTY shell or a Pure Chat session.
    pub fn is_live(&self) -> bool {
        self.alive() || self.mode == tc_core::model::PaneMode::Chat
    }

    /// A local server named in the output: listed (once per port) and probed at once.
    fn found_server(&mut self, found: tc_term::servers::Found, now: Instant) {
        if self.servers.iter().any(|s| s.port == found.port) || self.servers.len() >= 3 {
            return;
        }
        self.servers.push(Server { url: found.url, port: found.port, alive: false, misses: 0 });
        self.servers_probe_at = Some(now);
    }

    /// What a probe of `port` found. A server that stops answering is dropped; one that never
    /// answered is given a few probes to start.
    pub fn probed(&mut self, port: u16, answers: bool) -> bool {
        let changed = probed(&mut self.servers, port, answers);
        if self.servers.is_empty() {
            self.servers_probe_at = None;
        }
        changed
    }

    /// The servers that answer.
    pub fn live_servers(&self) -> impl Iterator<Item = &Server> {
        self.servers.iter().filter(|s| s.alive)
    }

    /// The agent in the foreground, when it reads an image from the clipboard on Ctrl+V
    /// (Claude Code, Codex, OpenCode, Antigravity CLI, Gemini CLI).
    pub fn reads_clipboard_images(&self) -> bool {
        matches!(
            &self.tracker.fg,
            Foreground::Program {
                agent: Some(AgentKind::Claude | AgentKind::Codex | AgentKind::Gemini | AgentKind::OpenCode | AgentKind::Antigravity | AgentKind::Devin),
                ..
            }
        )
    }

    /// The paste shortcut found no text on the clipboard: an agent gets Ctrl+V (`bytes`) to
    /// take the image from it.
    pub fn paste_without_text(&mut self, bytes: Vec<u8>) {
        if self.reads_clipboard_images() {
            self.input(bytes);
        }
    }

    pub fn write(&self, bytes: Vec<u8>) {
        if let Some(s) = &self.session {
            s.write(bytes);
        }
    }

    /// Types `command` and Enter into the shell, as the user would, once it waits at its prompt
    /// (`type_pending`).
    pub fn type_command(&mut self, command: String) {
        self.type_command_after(command, Duration::ZERO);
    }

    /// Like [`Self::type_command`], waiting at least `delay` before typing so a previous headless
    /// driver sharing the same session files/DB can finish flushing and releasing locks.
    pub fn type_command_after(&mut self, command: String, delay: Duration) {
        if self.previous_shell.is_some() { return; }
        // A command typed in for the user (an agent, a resume, a merge) is the pane in use.
        self.typed = true;
        self.input_draft = false;
        self.switch_launch = None;
        self.launch_watch = None;
        let now = Instant::now();
        self.pending_command = Some(command);
        self.pending_command_at = (!delay.is_zero()).then(|| now + delay);
        self.type_pending(now);
    }

    pub(crate) fn switch_agent_in_foreground(&self, agent: AgentKind) -> bool {
        let Some(pty) = self.session.as_ref().map(|s| &s.pty) else { return false };
        let Some(pid) = pty.foreground_pgid() else { return false };
        pid != pty.pid() as i32 && Some(pid) != self.shell_pgid && Some(pid) == self.last_pgid
            && (matches!(self.tracker.fg, Foreground::Program { agent: Some(a), .. } if a == agent)
                || self.tracker.hooks_active && self.tracker.agent == Some(agent)
                    && matches!(self.tracker.fg, Foreground::Program { agent: None, .. }))
    }

    pub(crate) fn restore_hook(&self, hooks: Option<&tc_agent::server::HookServer>) {
        if let Some(hooks) = hooks {
            if let Some((_, token)) = &self.hook_env {
                hooks.keep_token(self.id, token.clone());
            } else {
                hooks.unregister(self.id);
            }
        }
    }

    /// Start the target separately. A draft, editor or confirmation menu can consume
    /// interrupt keys. Never send Enter or a launch command to that UI.
    #[cfg(all(test, windows))]
    pub(crate) fn switch_replacement(&self, spawn: SpawnCtx<'_>, command: String, target: SwitchLaunch) -> Option<Self> {
        let size = self.pty_grid?;
        #[cfg(windows)]
        let mut env = spawn.env.to_vec();
        #[cfg(windows)]
        let spawn = {
            if tc_agent::shell::windows_shell_args(pty::default_shell(), false).is_empty() { return None; }
            env.push(("TERNARYCODE_RESUME_COMMAND".into(), command));
            SpawnCtx { env: &env, ..spawn }
        };
        let mut next = Self::new(self.id, self.project, self.cwd.clone(), size, &spawn, false);
        next.generation = self.generation;
        next.start_shell(&spawn);
        if !next.alive() { return None; }
        next.title.clone_from(&self.title);
        next.branch = self.branch;
        next.worker_exe.clone_from(&self.worker_exe);
        next.remote_opened = self.remote_opened;
        next.input_seq = self.input_seq;
        next.task.clone_from(&self.task);
        next.last_words.clone_from(&self.last_words);
        next.session_title.clone_from(&self.session_title);
        next.first_task.clone_from(&self.first_task);
        next.turn_seq = self.turn_seq;
        next.rate_limit.clone_from(&self.rate_limit);
        let now = Instant::now();
        #[cfg(windows)]
        {
            next.typed = true;
            next.launch_watch = Some((target.agent, now));
            next.switch_launch = Some(target);
            next.begin_switch(now);
        }
        #[cfg(not(windows))]
        next.queue_switch(command, target, now);
        next.schedule_fg_check(now);
        Some(next)
    }

    #[cfg(test)]
    pub(crate) fn stage_replacement(&mut self, next: Self) {
        let original = std::mem::replace(self, next);
        self.previous_shell = Some(Box::new(original));
    }

    pub(crate) fn finish_replacement(&mut self, success: bool) -> bool {
        let Some(mut old) = self.previous_shell.take() else { return false };
        if success {
            self.checkpoints = std::mem::take(&mut old.checkpoints);
            old.hang_up();
            return false;
        }
        self.hang_up();
        *self = *old;
        if let Some(limit) = self.rate_limit.as_mut() {
            limit.transfer_blocked = true;
            limit.auto_switched_to = None;
        }
        self.schedule_fg_check(Instant::now());
        true
    }

    /// A possible draft requires a fresh PTY, not a veto on switching.
    /// Devin still uses Ctrl+D and needs an empty input buffer.
    pub(crate) fn draft_blocks_switch(&self, agent: AgentKind) -> bool {
        self.input_draft && !matches!(agent, AgentKind::Claude | AgentKind::Codex | AgentKind::Antigravity)
    }

    #[cfg(test)]
    pub(crate) fn handoff_tail(&self) -> String {
        // Unsubmitted text can occupy any number of rows. With a possible draft,
        // only include the last completed answer supplied by the provider hook.
        if self.input_draft { self.last_words.clone().unwrap_or_default() } else { self.screen_tail(50) }
    }

    #[cfg(test)]
    pub fn queue_switch(&mut self, command: String, target: SwitchLaunch, now: Instant) {
        self.typed = true;
        self.input_draft = false;
        self.launch_watch = Some((target.agent, now));
        self.switch_launch = Some(target);
        self.pending_command = Some(command);
        self.type_pending(now);
    }

    pub fn has_pending_command(&self) -> bool {
        self.pending_command.is_some()
    }

    pub fn clear_pending_command(&mut self) {
        if self.previous_shell.is_some() { return; }
        self.switch_launch = None;
        self.launch_watch = None;
        self.pending_command = None;
        self.pending_command_at = None;
    }

    /// Types the command waiting to be typed once the shell is ready for it, and says when to
    /// look again. A shell's startup files can ask something first (oh-my-zsh: "Would you like to
    /// update? [Y/n]", which takes the first key typed, so `claude` ran as `laude`): a shell that
    /// marks its prompt (TernaryCode's integration) gets the command at its prompt, after its
    /// startup files ran and whatever they asked was answered. Another shell gets it once it has
    /// printed something and gone quiet a moment. A shell with the integration that never marks
    /// its prompt (its startup files undo it) gets it after a long quiet.
    pub fn type_pending(&mut self, now: Instant) -> Option<Instant> {
        self.pending_command.as_ref()?;
        if let Some(earliest) = self.pending_command_at
            && now < earliest
        {
            return Some(earliest);
        }
        if !self.got_output || self.session.is_none() {
            return None;
        }
        let at_prompt = self.shared.prompt.lock().at_prompt;
        // The PTY reader can see the next prompt before the UI has consumed
        // the old CLI's CommandFinished. Wait for the shell to take over so
        // that exit cannot be counted against the new command.
        if matches!(self.tracker.fg, Foreground::Program { .. }) {
            let next = now + Duration::from_millis(200);
            self.schedule_fg_check(if at_prompt { now } else { next });
            return Some(next);
        }
        let quiet = if self.tracker.shell_marks || self.expects_marks { PROMPT_MARK_WAIT } else { QUIET_BEFORE_TYPING };
        let due = self.last_output + quiet;
        if !at_prompt && now < due {
            return Some(due);
        }
        // Input may arrive while waiting for the first prompt. Never append to a draft.
        if self.input_draft {
            self.pending_command = None;
            self.pending_command_at = None;
            return None;
        }
        let command = self.pending_command.take()?;
        self.begin_switch(now);
        self.pending_command_at = None;
        self.typed_cmd_seq = self.cmd_done_seq;
        self.write(format!("{command}\r").into_bytes());
        self.schedule_fg_check(now + Duration::from_millis(500));
        None
    }

    fn begin_switch(&mut self, now: Instant) {
        if let Some(target) = &self.switch_launch {
            self.last_agent = Some(target.agent);
            self.active_profile = Some(target.profile.clone());
            self.preset = Some(target.preset.clone());
            self.agent_session.clone_from(&target.resume);
            self.limit_wait_new_turn = target.resume.is_some();
            self.turn_started_output_seq = self.output_seq;
            self.rate_limit_dismissed = false;
            if !target.automatic {
                self.rate_limit = None;
            }
            self.tracker.agent = None;
            self.tracker.hooks_active = false;
            self.agent_started_at = None;
            self.snapshot_historical_limits();
            self.limit_ignore_until = Some(now + Duration::from_secs(6));
            // Waiting for the previous CLI must not use up the new CLI's launch timeout.
            if let Some((_, start)) = &mut self.launch_watch { *start = now; }
        }
    }

    /// No terminal contents or command arguments belong in launch notifications.
    pub fn check_launch(&mut self, now: Instant) -> Option<String> {
        let (agent, started) = self.launch_watch?;
        let waiting = self.has_pending_command();
        let confirmed = !waiting && self.tracker.agent == Some(agent);
        let confirmed = confirmed && (self.previous_shell.is_none() || {
            // Startup hooks can arrive before a launcher exits with an error.
            // Require a live CLI after startup before releasing the source.
            now.saturating_duration_since(self.agent_started_at.unwrap_or(started)) >= Duration::from_secs(1)
                && self.switch_agent_in_foreground(agent)
        });
        let message = if self.start_error.is_some() || self.exit.is_some() {
            Some(tf("Could not start the shell for {}. Check the terminal.", &[agent.label()]))
        } else if !waiting && self.cmd_done_seq != self.typed_cmd_seq {
            self.last_cmd_exit.filter(|code| *code != 0).map(|code| {
                tf("{} exited with code {}. Check the terminal for details.", &[agent.label(), &code.to_string()])
            }).or_else(|| self.switch_launch.as_ref().map(|_| {
                tf("{} exited before the switch could be confirmed. Check the terminal.", &[agent.label()])
            }))
        } else if confirmed {
            None
        } else if now.saturating_duration_since(started) < Duration::from_secs(8) {
            self.schedule_fg_check(now + Duration::from_millis(400));
            return None;
        } else if waiting && self.switch_launch.is_some() {
            Some(tf("Switch cancelled. The shell was not ready to start {}.", &[agent.label()]))
        } else if waiting {
            Some(tf("{} is waiting for the shell prompt. Check the terminal.", &[agent.label()]))
        } else {
            Some(tf("Could not confirm that {} started. Check the terminal.", &[agent.label()]))
        };
        self.launch_watch = None;
        if self.switch_launch.take().is_some() && message.is_some() {
            if waiting {
                // Never launch a cancelled switch at a later unrelated shell prompt.
                self.pending_command = None;
                if let Some(banner) = &mut self.rate_limit {
                    banner.auto_switched_to = None;
                    banner.transfer_blocked = true;
                }
            } else {
                // The source is no longer running. Its notice cannot describe this shell.
                self.rate_limit = None;
            }
        }
        message
    }

    /// The user pressed Enter in this pane.
    pub fn entered(&mut self, now: Instant) {
        self.enter_at = Some(now);
        self.last_prompt = Some(now);
        // For agents running without hooks, pressing Enter inside a settled foreground agent
        // starts a new prompt turn (for hooked agents like AGY/Claude/Codex, `PreInvocation` /
        // `UserPromptSubmit` arms the turn so local slash commands like `/resume` never do).
        let in_agent = self.tracker.agent.is_some()
            || matches!(self.tracker.fg, Foreground::Program { agent: Some(_), .. });
        if in_agent
            && !self.tracker.hooks_active
            && self.agent_started_at.is_none_or(|t| now.duration_since(t) >= Duration::from_secs(2))
        {
            self.arm_new_limit_turn();
        }
        self.tracker.apply(Event::Enter, now);
        self.schedule_fg_check(now + Duration::from_millis(150));
    }

    pub fn schedule_fg_check(&mut self, at: Instant) {
        self.fg_due = Some(self.fg_due.map_or(at, |d| d.min(at)));
    }

    /// Text a program put on the clipboard through the terminal (OSC 52) since the last look.
    /// Nothing empty, nor more than any copy needs: a runaway program could hand over
    /// gigabytes.
    pub fn take_copy(&self) -> Option<String> {
        let text = self.shared.notes.lock().clipboard.take()?;
        (!text.is_empty() && text.len() <= MAX_COPY).then_some(text)
    }

    /// Handles one event from the PTY. Returns whether the status changed.
    pub fn on_session_event(&mut self, event: SessionEvent, now: Instant) -> bool {
        match event {
            SessionEvent::Output(fed) => {
                self.last_output = now;
                self.output_seq = self.output_seq.wrapping_add(1);
                let mut changed = false;
                if !self.got_output && (fed.repaint || !fed.reply.is_empty()) {
                    self.got_output = true;
                }
                // The shell's own titles come with its command mark (`preexec`), in the same read.
                let command_started = fed
                    .signals
                    .iter()
                    .any(|s| matches!(s, OscSignal::Prompt(PromptMark::CommandExecuted)));
                for signal in fed.signals {
                    changed |= self.on_signal(signal, now);
                }
                // The shell came to its prompt: a command waiting for it is typed now.
                self.type_pending(now);
                for found in fed.servers {
                    self.found_server(found, now);
                }
                self.read_title(command_started);
                if fed.bell {
                    changed |= self.tracker.apply(Event::Bell, now);
                }
                changed
            }
            SessionEvent::Foreground => {
                // The reader saw another foreground process: find out what it is.
                self.schedule_fg_check(now);
                false
            }
            SessionEvent::Exited(info) => {
                self.exit = Some(info);
                self.session = None;
                self.program_title = None;
                self.progress = None;
                self.servers.clear();
                self.servers_probe_at = None;
                self.active_profile = None;
                self.rate_limit = None;
                self.last_limit_sig = None;
                self.last_trust_sig = None;
                self.limit_ignore_until = None;
                self.limit_wait_new_turn = false;
                self.pre_turn_limit_count = 0;
                self.agent_started_at = None;
                self.dismissed_limit_sigs.clear();
                self.dismissed_limit_patterns.clear();
                self.task = None;
                self.last_words = None;
                self.forget_conversation_name();
                let code = match info {
                    _ if self.closing => Some(0),
                    ExitInfo::Code(c) => Some(c),
                    ExitInfo::Signal(s) => Some(128 + s),
                    ExitInfo::Unknown => None,
                };
                let text = match info {
                    ExitInfo::Code(c) => tf(
                        "[Shell exited with code {}. Press Enter for a new shell.]",
                        &[&c.to_string()],
                    ),
                    ExitInfo::Signal(s) => tf(
                        "[Shell ended by signal {}. Press Enter for a new shell.]",
                        &[&s.to_string()],
                    ),
                    ExitInfo::Unknown => {
                        crate::i18n::t("[Shell ended. Press Enter for a new shell.]").to_string()
                    }
                };
                tcore::end_session(&mut self.feeder.lock(), &text);
                self.tracker.apply(Event::Exited(code), now)
            }
        }
    }

    fn on_signal(&mut self, signal: OscSignal, now: Instant) -> bool {
        match signal {
            OscSignal::Notify { title, body } => {
                let message = match (title, body.is_empty()) {
                    (Some(t), true) => Some(t),
                    (Some(t), false) => Some(format!("{t}: {body}")),
                    (None, false) => Some(body),
                    (None, true) => None,
                };
                self.tracker.apply(Event::Notify { message }, now)
            }
            OscSignal::Prompt(mark) => {
                // Devin emits OSC 133;D at the end of an assistant turn. It is not a shell
                // exit if the same recognised Devin process still owns this terminal.
                if matches!(mark, PromptMark::CommandFinished(_))
                    && matches!(self.tracker.fg, Foreground::Program { agent: Some(AgentKind::Devin), .. })
                    && self.agent_foreground_group(AgentKind::Devin).is_some()
                {
                    return false;
                }
                // Back at the prompt: what the program said it was doing is over, and the
                // servers it started with it.
                if matches!(mark, PromptMark::PromptStart | PromptMark::CommandFinished(_)) {
                    self.program_title = None;
                    self.progress = None;
                    self.servers.clear();
                    self.servers_probe_at = None;
                }
                let mark = match mark {
                    PromptMark::CommandExecuted => ShellMark::CommandStart,
                    PromptMark::CommandFinished(code) => {
                        self.cmd_done_seq = self.cmd_done_seq.wrapping_add(1);
                        self.last_cmd_exit = code;
                        ShellMark::CommandFinished(code)
                    }
                    _ => return false,
                };
                self.tracker.apply(Event::Shell(mark), now)
            }
            OscSignal::Cwd(path) => {
                let p = PathBuf::from(path);
                if p.is_dir() {
                    self.cwd = p;
                }
                false
            }
            OscSignal::Progress { state, value } => {
                self.progress = (state != 0).then_some((state, value));
                false
            }
            OscSignal::PromptRedraw(_) => false,
        }
    }

    /// Takes in a title the terminal was given since the last look. Only a program's counts:
    /// shell themes title every prompt (`user@host: ~/dir`), which says nothing of a task.
    /// With shell integration the prompt marks tell (parsed in order with the title); without,
    /// the foreground process does.
    fn read_title(&mut self, command_started: bool) {
        let notes = self.shared.notes.lock();
        if notes.title == self.seen_title {
            return;
        }
        self.seen_title = notes.title.clone();
        drop(notes);
        let program = if self.tracker.shell_marks {
            !command_started && !self.shared.prompt.lock().at_prompt
        } else {
            matches!(self.tracker.fg, Foreground::Program { .. })
        };
        self.program_title = self.seen_title.as_deref().filter(|_| program).and_then(clean_title);
    }

    /// Check again before both paste and submit: a hook may outlive its CLI, or a
    /// permission menu may have appeared while the parent was deciding to send.
    pub(crate) fn agent_input_group(&self, agent: AgentKind) -> Result<i32, &'static str> {
        if self.input_draft { return Err("A draft is open in the child terminal."); }
        self.agent_submit_group(agent)
    }

    /// Caller must have verified that no input followed its own paste.
    pub(crate) fn agent_submit_group(&self, agent: AgentKind) -> Result<i32, &'static str> {
        use tc_term::alacritty_terminal::term::TermMode;
        if !self.shared.term.lock().mode().contains(TermMode::BRACKETED_PASTE) {
            return Err("The child is not accepting bracketed paste.");
        }
        let pgid = self.agent_foreground_group(agent).ok_or("The child CLI is not confirmed in the foreground.")?;
        let (screen, cols) = self.screen_and_cols();
        if crate::agent_prompt::parse(Some(agent), &screen, cols).is_some() {
            return Err("The child has an interactive prompt. Inspect it with agent_focus.");
        }
        if crate::agent_prompt::activity(Some(agent), &screen).working {
            return Err("The child is still working.");
        }
        Ok(pgid)
    }

    pub(crate) fn agent_foreground_group(&self, agent: AgentKind) -> Option<i32> {
        let session = self.session.as_ref()?;
        let pgid = session.pty.foreground_pgid()?;
        if Some(pgid) != self.last_pgid || Some(pgid) == self.shell_pgid || pgid == session.pty.pid() as i32
            || self.shared.prompt.lock().at_prompt || self.cmd_done_seq != self.typed_cmd_seq
            || !match self.tracker.fg {
                Foreground::Program { agent: Some(a), .. } => a == agent,
                Foreground::Program { agent: None, .. } => self.tracker.hooks_active && self.tracker.agent == Some(agent),
                _ => false,
            }
        {
            return None;
        }
        Some(pgid)
    }

    /// Looks at the PTY's foreground process group when a check is due.
    pub fn check_foreground(&mut self, now: Instant) -> bool {
        if self.fg_due.is_none_or(|d| d > now) {
            return false;
        }
        self.fg_due = None;
        let Some(session) = &self.session else {
            return false;
        };
        let pty_pid = session.pty.pid() as i32;
        let Some(pgid) = session.pty.foreground_pgid() else {
            return false;
        };
        // A launcher (env, a shell wrapper or node) can exec the CLI without
        // changing process group. Re-read it during the short launch watch.
        let launching = self.launch_watch.is_some() && self.pending_command.is_none();
        if Some(pgid) == self.last_pgid && !launching {
            // A command was just entered: keep looking for a little while (shell hooks such
            // as `preexec` can delay its start, and a quiet command prints nothing).
            if self.enter_at.is_some_and(|t| now.duration_since(t) < ENTER_WATCH) {
                self.schedule_fg_check(now + Duration::from_millis(300));
            }
            return false;
        }
        self.enter_at = None;
        self.last_pgid = Some(pgid);
        // macOS starts the shell through `login`, as its child (on Linux the shell is the pty's
        // own process, and a child of it is a program the shell started). Windows reports the
        // shell's newest child as the foreground, and that is a program.
        let is_shell = pgid == pty_pid
            || Some(pgid) == self.shell_pgid
            || (cfg!(target_os = "macos")
                && self.shell_pgid.is_none()
                && tc_agent::proc::ppid(pgid) == Some(pty_pid));
        if std::env::var_os("TERNARYCODE_DEBUG_FG").is_some() {
            eprintln!(
                "fg pane {}: pgid {pgid} pty {pty_pid} shell {:?} ppid {:?} -> shell {is_shell}",
                self.id,
                self.shell_pgid,
                tc_agent::proc::ppid(pgid)
            );
        }
        let mut resume_argv = false;
        let mut parsed_resume: Option<ResumeArgv> = None;
        let fg = if is_shell {
            self.fg_retries = 0;
            if pgid != pty_pid {
                self.shell_pgid = Some(pgid);
            }
            if let Some(dir) = tc_agent::proc::cwd(pgid) {
                self.cwd = dir;
            }
            Foreground::Shell
        } else {
            match tc_agent::proc::info(pgid) {
                Some(info) => {
                    self.fg_retries = 0;
                    let agent = recognize(&info.argv, info.exe.as_deref()).or_else(|| {
                        let program = self.worker_exe.as_ref()?;
                        // A shebang launcher runs as "node /absolute/path/to/agent".
                        info.argv.iter().take(2).chain(info.exe.iter()).any(|s| std::path::Path::new(s) == program)
                            .then_some(AgentKind::Custom)
                    });
                    if agent.is_some() {
                        parsed_resume = resume_session_from_argv(&info.argv);
                        if parsed_resume.is_some() || is_resume_argv(&info.argv) {
                            resume_argv = true;
                        }
                    }
                    Foreground::Program {
                        name: info.name(),
                        agent,
                    }
                }
                // Caught between fork and exec (its arguments can't be read yet), or gone: look
                // again in a moment rather than keep a nameless program (or miss an agent).
                None if self.fg_retries < 5 => {
                    self.fg_retries += 1;
                    self.last_pgid = None;
                    self.schedule_fg_check(now + Duration::from_millis(200));
                    return false;
                }
                None => Foreground::Program {
                    name: "?".into(),
                    agent: None,
                },
            }
        };
        if std::env::var_os("TERNARYCODE_DEBUG_FG").is_some() {
            eprintln!("fg pane {}: {fg:?}", self.id);
        }
        if let Foreground::Program {
            agent: Some(a), ..
        } = &fg
        {
            let entered_agent = self.tracker.agent != Some(*a);
            if !matches!(self.tracker.fg, Foreground::Program { .. }) && self.pending_command.is_none() {
                // A CLI typed directly into the shell starts after all previous commands.
                self.typed_cmd_seq = self.cmd_done_seq;
            }
            self.last_agent = Some(*a);
            self.resume = None;
            if entered_agent {
                self.agent_started_at = Some(now);
                if resume_argv {
                    self.mark_session_resuming();
                }
                match parsed_resume {
                    Some(ResumeArgv::Session(id)) => {
                        if self.agent_session.as_deref() != Some(id.as_str()) {
                            self.forget_conversation_name();
                            self.agent_session = Some(id);
                        }
                        self.resolve_continue_session = false;
                        self.title_due = Some(now);
                    }
                    Some(ResumeArgv::Continue) if self.agent_session.is_none() => {
                        self.resolve_continue_session = true;
                        self.title_due = Some(now);
                    }
                    _ => {}
                }
            }
        }
        if fg == Foreground::Shell {
            self.program_title = None;
            self.progress = None;
            self.servers.clear();
            self.servers_probe_at = None;
        }
        if fg == Foreground::Shell
            && self.tracker.agent.is_some()
            && self.pending_command.is_none()
            && self.limit_ignore_until.is_none_or(|u| now >= u)
        {
            // The agent was quit (and no failover relaunch is in flight): clear agent & profile state.
            self.last_agent = None;
            self.preset = None;
            self.agent_session = None;
            self.active_profile = None;
            self.rate_limit = None;
            self.last_limit_sig = None;
            self.last_trust_sig = None;
            self.rate_limit_dismissed = false;
            self.limit_wait_new_turn = false;
            self.pre_turn_limit_count = 0;
            self.agent_started_at = None;
            self.dismissed_limit_sigs.clear();
            self.dismissed_limit_patterns.clear();
            self.task = None;
            self.last_words = None;
            self.resolve_continue_session = false;
            self.forget_conversation_name();
        }
        self.tracker.apply(Event::Foreground(fg), now)
    }

    pub(crate) fn reset_turn_snapshot(&mut self) {
        self.snapshot_turn = self.snapshot_turn.wrapping_add(1);
        self.turn_before_pending = false;
        self.turn_before_tree = None;
    }

    /// Applies a hook message for this pane.
    pub fn on_hook(&mut self, msg: &HookMsg, now: Instant) -> bool {
        let Some(agent) = AgentKind::from_slug(&msg.agent) else {
            return false;
        };
        if let Some(cwd) = msg.cwd.as_deref().map(PathBuf::from).filter(|p| p.is_dir()) {
            self.cwd = cwd;
        }
        self.last_agent = Some(agent);
        if self.agent_started_at.is_none() {
            self.agent_started_at = Some(now);
        }
        self.resume = None;
        if matches!(msg.event.as_str(), "SessionEnd" | "session.end")
            || tc_agent::protocol::classify(agent, &msg.event, msg.kind.as_deref()) == Some(tc_core::status::HookSignal::SessionEnd)
        {
            self.task = None;
            self.last_words = None;
            self.reset_turn_snapshot();
            self.agent_session = None;
            self.resolve_continue_session = false;
            self.forget_conversation_name();
        } else if let Some(session) = &msg.session
            && self.agent_session.as_ref() != Some(session)
        {
            // Another conversation (`/clear`, `/resume`): named anew.
            if self.agent_session.is_some() {
                self.task = None;
                self.last_words = None;
                self.reset_turn_snapshot();
                self.forget_conversation_name();
            }
            self.agent_session = Some(session.clone());
            self.resolve_continue_session = false;
            self.title_due = Some(now);
        } else if msg.session.is_some() {
            self.resolve_continue_session = false;
        }
        // A new task: the last words were about the one before.
        if let Some(prompt) = &msg.prompt {
            self.task = Some(prompt.clone());
            self.first_task.get_or_insert_with(|| prompt.clone());
            self.last_words = None;
            // The agent names a conversation a few seconds after its first prompt.
            if self.session_title.is_none() {
                self.title_due = Some(now + TITLE_AFTER_PROMPT);
            }
        }
        // Read again as a turn ends (it may have been renamed: Claude Code's `/rename`).
        if self.title_due.is_none()
            && matches!(
                tc_agent::protocol::classify(agent, &msg.event, msg.kind.as_deref()),
                Some(tc_core::status::HookSignal::TurnDone | tc_core::status::HookSignal::TurnFailed | tc_core::status::HookSignal::SessionStart)
            )
        {
            self.title_due = Some(now);
        }
        let Some(signal) = tc_agent::protocol::classify(agent, &msg.event, msg.kind.as_deref())
        else {
            return false;
        };
        if signal == tc_core::status::HookSignal::TurnDone
            && let Some(words) = &msg.message
        {
            self.last_words = Some(words.clone());
        }
        match signal {
            tc_core::status::HookSignal::SessionStart => {
                // Starting or resuming a session (`/resume`, `--conversation`, `--resume`) replays
                // historical conversation text before any prompt is sent: suppress stale rate-limit
                // lines until a real prompt/working turn starts.
                self.mark_session_resuming();
            }
            tc_core::status::HookSignal::Working => {
                if self.rate_limit.as_ref().is_some_and(|b| b.auto_switched_to.is_none())
                    && let Some(banner) = self.rate_limit.take()
                {
                    self.remember_dismissed_limit(banner.reason);
                }
                let starts_prompt = matches!(
                    msg.event.as_str(),
                    "PreInvocation" | "UserPromptSubmit" | "BeforeAgent"
                );
                if starts_prompt || self.limit_wait_new_turn {
                    self.arm_new_limit_turn();
                } else {
                    // Mid-turn tool progress (e.g. `PreToolUse`/`PostToolUse`) proves the account
                    // is executing cleanly; keep any pre-existing historical lines suppressed.
                    self.snapshot_historical_limits();
                }
            }
            tc_core::status::HookSignal::TurnDone => {
                let stop_has_limit_err = msg
                    .message
                    .as_deref()
                    .and_then(crate::profiles::detect_rate_limit)
                    .is_some();
                if !stop_has_limit_err {
                    let tail = self.screen_tail(24);
                    let fresh_hit = crate::profiles::detect_rate_limit(&tail).is_some_and(|hit| {
                        let count = crate::profiles::count_rate_limit_lines(&tail);
                        !self.is_limit_suppressed(&hit, count)
                    });
                    if !fresh_hit {
                        if self.rate_limit.as_ref().is_some_and(|b| b.auto_switched_to.is_none())
                            && let Some(banner) = self.rate_limit.take()
                        {
                            self.remember_dismissed_limit(banner.reason);
                        }
                        self.snapshot_historical_limits();
                        self.limit_wait_new_turn = true;
                    }
                }
            }
            _ => {}
        }
        self.tracker.apply(
            Event::Hook {
                agent,
                signal,
                message: msg.message.clone(),
            },
            now,
        )
    }

    /// Remembers a rate-limit error line that the user dismissed (or worked past) so stale
    /// scrollback lines — even with ticking countdown numbers or changed wrap width — do not
    /// re-trigger the same notice.
    pub fn remember_dismissed_limit(&mut self, sig: String) {
        let norm = normalize_limit_sig(&sig);
        if norm.is_empty() || self.dismissed_limit_sigs.iter().any(|s| s == &norm) {
            return;
        }
        if self.dismissed_limit_sigs.len() >= 16 {
            self.dismissed_limit_sigs.remove(0);
        }
        self.dismissed_limit_sigs.push(norm);
    }

    pub fn remember_dismissed_limit_hit(&mut self, pattern: &'static str, sig: String) {
        self.remember_dismissed_limit(sig);
        if !self.dismissed_limit_patterns.contains(&pattern) {
            if self.dismissed_limit_patterns.len() >= 16 {
                self.dismissed_limit_patterns.remove(0);
            }
            self.dismissed_limit_patterns.push(pattern);
        }
    }

    pub fn has_dismissed_limit(&self, sig: &str) -> bool {
        let norm = normalize_limit_sig(sig);
        if norm.is_empty() {
            return false;
        }
        self.dismissed_limit_sigs.iter().any(|stored| {
            stored == &norm
                || (stored.len() >= 12 && norm.len() >= 12 && (stored.starts_with(&norm) || norm.starts_with(stored.as_str())))
        })
    }

    /// Snapshots every rate-limit line currently visible in the terminal tail as pre-existing /
    /// historical so replayed transcripts or scrollback lines cannot re-trigger a banner.
    pub fn snapshot_historical_limits(&mut self) {
        let tail = self.screen_tail(24);
        self.snapshot_historical_limits_from(&tail);
    }

    pub fn snapshot_historical_limits_from(&mut self, tail: &str) {
        for (pattern, reason) in crate::profiles::collect_rate_limit_lines(tail) {
            self.remember_dismissed_limit_hit(pattern, reason);
        }
        self.pre_turn_limit_count = crate::profiles::count_rate_limit_lines(tail);
        self.last_limit_scan_seq = self.output_seq;
    }

    /// Marks this pane as starting or resuming a session whose initial output may replay old
    /// rate-limit errors from a previous account or turn. Suppresses detection until a new turn.
    pub fn mark_session_resuming(&mut self) {
        if let Some(banner) = self.rate_limit.take() {
            self.remember_dismissed_limit(banner.reason);
        }
        self.last_limit_sig = None;
        self.limit_wait_new_turn = true;
        self.snapshot_historical_limits();
    }

    /// Arms rate-limit detection for a genuinely new agent turn, snapshotting any historical
    /// rate-limit lines already on screen so only newly emitted errors can trigger a notice.
    pub fn arm_new_limit_turn(&mut self) {
        self.rate_limit_dismissed = false;
        if self.rate_limit.as_ref().is_some_and(|b| b.auto_switched_to.is_some()) {
            self.rate_limit = None;
        }
        let tail = self.screen_tail(24);
        let existing = crate::profiles::collect_rate_limit_lines(&tail);
        if existing.is_empty() {
            self.dismissed_limit_sigs.clear();
            self.dismissed_limit_patterns.clear();
            self.pre_turn_limit_count = 0;
        } else {
            for (pattern, reason) in existing {
                self.remember_dismissed_limit_hit(pattern, reason);
            }
            self.pre_turn_limit_count = crate::profiles::count_rate_limit_lines(&tail);
        }
        self.limit_wait_new_turn = false;
        self.last_limit_sig = None;
        self.turn_started_output_seq = self.output_seq;
        self.last_limit_scan_seq = self.output_seq;
    }

    /// Returns whether `hit` (with `current_count` matching lines in the bottom scan window)
    /// should be ignored because it comes from replay, dismissed text, or unchanged pre-turn output.
    pub fn is_limit_suppressed(&self, hit: &crate::profiles::RateLimitHit, current_count: usize) -> bool {
        if self.limit_wait_new_turn || self.output_seq <= self.turn_started_output_seq {
            return true;
        }
        if current_count > self.pre_turn_limit_count && self.pre_turn_limit_count > 0 {
            return false;
        }
        if self.pre_turn_limit_count > 0
            && current_count <= self.pre_turn_limit_count
            && (self.has_dismissed_limit(&hit.reason) || self.dismissed_limit_patterns.contains(&hit.pattern))
        {
            return true;
        }
        self.has_dismissed_limit(&hit.reason)
    }

    /// What a pane is called in its tab, its header and the sidebar: the name the user gave
    /// it, else the task its agent works on (its prompt's first line), else [`Pane::label`].
    pub fn name(&self) -> String {
        if let Some(t) = &self.title {
            return t.clone();
        }
        let agent_here = self.tracker.agent.is_some() || matches!(self.tracker.fg, Foreground::Program { agent: Some(_), .. });
        match self.conversation_name() {
            Some(name) if agent_here => name.to_string(),
            _ => self.label(),
        }
    }

    /// Native chats keep their original subject even if the driver renames the thread.
    pub fn conversation_name(&self) -> Option<&str> {
        let title = if self.mode == tc_core::model::PaneMode::Chat {
            self.first_task.as_ref().or(self.session_title.as_ref())
        } else {
            self.session_title.as_ref().or(self.first_task.as_ref())
        };
        title.map(|s| s.trim()).filter(|s| !s.is_empty())
    }

    /// Another conversation (or none) is in this pane now.
    pub fn forget_conversation_name(&mut self) {
        self.session_title = None;
        self.first_task = None;
        self.title_due = None;
    }

    pub fn label(&self) -> String {
        if let Some(t) = &self.title {
            return t.clone();
        }
        match &self.tracker.fg {
            Foreground::Program { agent: Some(a), .. } => a.label().to_string(),
            Foreground::Program { name, .. } => name.clone(),
            _ => match self.tracker.agent {
                Some(a) => a.label().to_string(),
                None => shell_name().to_string(),
            },
        }
    }

    /// Where the shell is, when that is not the project folder itself: `./src` inside the
    /// project, `~/elsewhere` outside it.
    pub fn place(&self, project_root: &Path) -> Option<String> {
        place(&self.cwd, project_root)
    }

    /// The program that quitting would interrupt (not the shell at its prompt).
    pub fn busy_with(&self) -> Option<String> {
        if !self.alive() {
            return None;
        }
        match &self.tracker.fg {
            Foreground::Program { agent: Some(a), .. } => Some(a.label().to_string()),
            Foreground::Program { name, .. } => Some(name.clone()),
            _ => None,
        }
    }

    /// Ends the shell (closing the pane or quitting).
    pub fn hang_up(&mut self) {
        if let Some(mut old) = self.previous_shell.take() { old.hang_up(); }
        self.closing = true;
        if let Some(s) = self.session.take() {
            s.pty.hang_up(Duration::from_millis(1500));
        }
    }

    /// The pane's program, taken to be ended with the others as the app quits
    /// (`pty::hang_up_all`).
    pub fn take_for_quit(&mut self) -> Option<Arc<tc_term::pty::LocalPty>> {
        if let Some(mut old) = self.previous_shell.take() { old.hang_up(); }
        self.closing = true;
        self.session.take().map(|s| s.pty)
    }

    /// Whether this pane is currently inside its brief post-`SIGWINCH` redraw hold window.
    pub fn is_holding_resize_redraw(&self) -> bool {
        let hold_until = self.resize_hold_until_ns.load(std::sync::atomic::Ordering::Relaxed);
        hold_until > Shown::monotonic_ns()
    }

    /// How the terminal widget should paint and handle resize for this pane on the current frame.
    pub fn resize_paint(&self) -> tc_term::widget::ResizePaint {
        use tc_term::widget::ResizePaint;
        if !self.defer_resize_during_layout() {
            ResizePaint::Immediate
        } else if self.is_holding_resize_redraw() {
            ResizePaint::HoldSnapshot
        } else if self.pending_resize.is_some() {
            ResizePaint::DeferPending
        } else {
            ResizePaint::Defer
        }
    }

    /// Whether this pane should defer grid mutation during layout/drag frames until resize settles.
    /// Live panes with output defer grid reflow so dragging splitters/sidebar/panel/window never
    /// wipes prompts, double-wraps TUI borders, or clips alt-screen buffers mid-drag; fresh or
    /// dormant panes resize immediately so `start_shell` spawns at the exact layout size.
    pub fn defer_resize_during_layout(&self) -> bool {
        self.got_output && self.alive()
    }

    /// Records a new size; both grid reflow (for live panes) and PTY `SIGWINCH` run once the
    /// size has settled, so dragging a divider, panel, sidebar, or window edge never makes
    /// full-screen programs clear and flash on every frame (FR-T5).
    pub fn resize_pty(&mut self, size: GridSize, px_w: u32, px_h: u32) {
        let cell_w = (px_w / size.cols.max(1) as u32) as u16;
        let cell_h = (px_h / size.rows.max(1) as u32) as u16;
        if let Some((prev, pw, ph, _)) = self.pending_resize
            && prev == size
            && pw == cell_w
            && ph == cell_h
        {
            return;
        }
        // A shell still starting draws its first prompt for the size it read: tell it now, not
        // after the settle delay, or zsh's end-of-line mark wraps and a lone "%" stays above
        // the prompt.
        let now = Instant::now();
        let at = if self.got_output {
            now
        } else {
            now.checked_sub(RESIZE_SETTLE - EARLY_SETTLE).unwrap_or(now)
        };
        self.pending_resize = Some((size, cell_w, cell_h, at));
    }

    /// Deadline for a pending resize, used by `frame_logic` to schedule wakeups without mutating
    /// the grid right before `frame_ui` paints.
    pub fn pending_resize_due(&self, dragging: bool) -> Option<Instant> {
        let (_, _, _, at) = self.pending_resize?;
        if dragging && self.got_output {
            return None;
        }
        Some(at + RESIZE_SETTLE)
    }

    fn arm_resize_redraw_hold(&self) {
        let hold_until = Shown::monotonic_ns().saturating_add(RESIZE_REDRAW_HOLD_MS * 1_000_000);
        self.resize_hold_until_ns.store(hold_until, std::sync::atomic::Ordering::Relaxed);
    }

    /// Commits a settled size to the terminal grid and PTY. Returns when to look again, if a
    /// size is still pending or a post-SIGWINCH redraw frame is due.
    pub fn apply_resize(&mut self, now: Instant, dragging: bool, just_released: bool) -> Option<Instant> {
        let (size, w, h, at) = self.pending_resize?;
        // While the user is actively dragging a divider, sidebar, or panel edge, hold off both
        // destructive grid reflow and SIGWINCH until mouse release.
        if dragging && self.got_output {
            self.pending_resize = Some((size, w, h, now));
            return None;
        }
        let at = if just_released && self.got_output {
            let fast = now.checked_sub(RESIZE_SETTLE - DRAG_RELEASE_SETTLE).unwrap_or(now);
            self.pending_resize = Some((size, w, h, fast));
            fast
        } else {
            at
        };
        let due = at + RESIZE_SETTLE;
        if now < due {
            return Some(due);
        }
        self.pending_resize = None;
        let same = self.pty_grid == Some(size);
        let resized_grid = tcore::resize(&self.shared, size, f32::from(w.max(1)), f32::from(h.max(1)));
        // A prompt cleared for the resize is redrawn by the shell after SIGWINCH, or put back
        // when the size ended where it was (no SIGWINCH comes then).
        tcore::settle_prompt(&self.shared, same);
        // Same columns and rows: nothing to tell the program (a new pane started at its final
        // size, or the user dragged back to the starting size). Only the pixel size would change,
        // and macOS would still send SIGWINCH, which makes shells redraw their prompt for nothing.
        if same {
            return resized_grid.then_some(now);
        }
        self.pty_grid = Some(size);
        // A pane asleep has no PTY yet: its shell starts at the grid's size.
        if let Some(s) = &self.session {
            self.resizes += 1;
            self.arm_resize_redraw_hold();
            s.pty.resize(size, w, h);
            return Some(now + Duration::from_millis(RESIZE_REDRAW_HOLD_MS + 4));
        }
        resized_grid.then_some(now)
    }
}

/// The user's shell, by name (`zsh`): what a pane at its prompt is called.
pub fn shell_name() -> &'static str {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NAME.get_or_init(|| {
        // Windows: `pwsh`, `powershell` or `cmd`, without `.exe`.
        #[cfg(windows)]
        let shell = Some(tc_term::pty::default_shell().trim_end_matches(".exe").to_string());
        #[cfg(not(windows))]
        let shell = std::env::var("SHELL").ok();
        shell
            .and_then(|s| Path::new(&s).file_name().map(|n| n.to_string_lossy().into_owned()))
            .unwrap_or_else(|| "shell".into())
    })
}

/// A program's title as shown: control characters out, white space one space, at most
/// `MAX_TITLE` chars. None when nothing is left, or for a remote shell's prompt title (over
/// SSH the program is `ssh`): `user@host: ~/dir`, `[user@host dir]$`.
pub(crate) fn clean_title(raw: &str) -> Option<String> {
    // Bidi controls would turn the rest of the line around.
    let bidi = |c: char| matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    let mut text = String::new();
    for c in raw.chars() {
        if c.is_whitespace() {
            if !text.is_empty() && !text.ends_with(' ') {
                text.push(' ');
            }
        } else if !c.is_control() && !bidi(c) {
            text.push(c);
        }
    }
    let text = text.trim_end();
    let first = text.trim_start_matches('[').split([':', ' ', ']']).next().unwrap_or("");
    let login = first.split_once('@').is_some_and(|(user, host)| {
        let name = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_alphanumeric() || "._-".contains(c));
        name(user) && name(host)
    });
    if text.is_empty() || login {
        return None;
    }
    Some(match text.char_indices().nth(MAX_TITLE) {
        Some((cut, _)) => format!("{}…", text[..cut].trim_end()),
        None => text.to_string(),
    })
}

fn place(cwd: &Path, root: &Path) -> Option<String> {
    if cwd == root {
        return None;
    }
    match cwd.strip_prefix(root) {
        Ok(rel) => Some(format!("./{}", rel.display())),
        Err(_) => Some(crate::paths::contract_tilde(cwd)),
    }
}

/// macOS: the user's shell through `login` (so it is a login session, as in Terminal), quiet:
/// no "Last login" or "You have mail" in every new pane. Same flags as the terminal library's
/// default, plus `-q`. Elsewhere, and when the user is unknown, the library's default.
#[cfg(target_os = "macos")]
fn login_shell(_env: &HashMap<String, String>) -> Option<(String, Vec<String>)> {
    let user = std::env::var("USER").ok().filter(|u| !u.is_empty())?;
    let shell = std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/zsh".into());
    // A script for zsh: a path with spaces or quotes must stay one word.
    let quote = crate::platform::shell_quote;
    let exec = format!("exec -a {} {}", quote(&format!("-{}", shell_name())), quote(&shell));
    Some((
        "/usr/bin/login".into(),
        vec!["-qflp".into(), user, "/bin/zsh".into(), "-fc".into(), exec],
    ))
}

#[cfg(not(any(target_os = "macos", windows)))]
fn login_shell(_env: &HashMap<String, String>) -> Option<(String, Vec<String>)> {
    None
}

/// Windows: the default shell (PowerShell), with the shell integration when the pane's
/// environment asks for it.
#[cfg(windows)]
fn login_shell(env: &HashMap<String, String>) -> Option<(String, Vec<String>)> {
    let shell = tc_term::pty::default_shell().to_string();
    let args = tc_agent::shell::powershell_args(&shell, env.contains_key(tc_agent::shell::ENV_PWSH),
        env.contains_key("TERNARYCODE_RESUME_COMMAND"));
    Some((shell, args))
}

/// Whether a shell started with `env` loads TernaryCode's integration (`tc_agent::shell::env`),
/// so it marks its prompt.
fn shell_integrated(env: &HashMap<String, String>) -> bool {
    let zsh = crate::paths::shell_dir().join("zsh");
    env.get("ZDOTDIR").is_some_and(|z| std::path::Path::new(z) == zsh)
        || env.get("PROMPT_COMMAND").is_some_and(|p| p.contains("ternarycode.bash"))
        || env.contains_key("TERNARYCODE_FISH_XDG_DIR")
        || env.contains_key(tc_agent::shell::ENV_PWSH)
}

/// What a manual agent CLI command line is resuming, if anything.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ResumeArgv {
    /// Explicit conversation/session ID (e.g. `agy --conversation <id>`, `claude --resume <id>`).
    Session(String),
    /// Implicit most-recent conversation for the workspace (`-c`, `--continue`, `--resume latest`).
    Continue,
}

/// Extracts an explicit session ID or `--continue` marker from an agent's process argv so manual
/// terminal launches (`agy --conversation <id>`, `agy -c`, `claude --resume <id>`, `codex resume <id>`,
/// `gemini --resume <id>`) sync immediately with TernaryCode's session state and tab titles.
pub(crate) fn resume_session_from_argv(argv: &[String]) -> Option<ResumeArgv> {
    let parse_val = |v: &str| -> Option<ResumeArgv> {
        let v = v.trim();
        if v.eq_ignore_ascii_case("latest") {
            return Some(ResumeArgv::Continue);
        }
        // Skip Gemini's short numeric session indices (e.g. `--resume 1`) and flag tokens.
        if !v.is_empty()
            && !v.chars().all(|c| c.is_ascii_digit())
            && tc_agent::sessions::valid_session_id(v)
        {
            return Some(ResumeArgv::Session(v.to_string()));
        }
        None
    };
    let mut saw_continue = false;
    let codex = recognize(argv, None) == Some(AgentKind::Codex);
    let args = argv.get(1..)?;
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "--" {
            break;
        }
        if codex && matches!(arg, "-c" | "--config") {
            // A Codex MCP or model override is not Claude's "continue".
            i += 2;
            continue;
        }
        if let Some(val) = arg
            .strip_prefix("--conversation=")
            .or_else(|| arg.strip_prefix("--resume="))
            .or_else(|| arg.strip_prefix("-r="))
        {
            if let Some(parsed) = parse_val(val) {
                return Some(parsed);
            }
        } else if matches!(arg, "--conversation" | "--resume" | "-r" | "resume") {
            if let Some(next) = args.get(i + 1)
                && let Some(parsed) = parse_val(next)
            {
                return Some(parsed);
            }
            if arg == "resume" && args.get(i + 1).is_some_and(|a| a == "--last") {
                saw_continue = true;
            }
        } else if matches!(arg, "--continue" | "-c") {
            saw_continue = true;
        }
        i += 1;
    }
    saw_continue.then_some(ResumeArgv::Continue)
}

/// Returns `true` when an agent CLI invocation is resuming a previous conversation (e.g.
/// `agy --conversation <id>`, `claude --resume <id>`, `claude -c`, `codex resume <id>`).
pub(crate) fn is_resume_argv(argv: &[String]) -> bool {
    let codex = recognize(argv, None) == Some(AgentKind::Codex);
    argv.iter().skip(1).take_while(|s| *s != "--").any(|arg| {
        matches!(
            arg.as_str(),
            "--conversation" | "--resume" | "-r" | "--continue" | "resume"
        ) || (!codex && arg == "-c") || arg.starts_with("--conversation=")
            || arg.starts_with("--resume=")
            || arg.starts_with("-r=")
    })
}

/// Collapses digit runs (countdown timers like `4h 59m` -> `#h #m`, wall clocks `14:30` -> `#:#`)
/// and whitespace so a live countdown tick or terminal wrap width change on a dismissed
/// rate-limit error never re-triggers the same banner.
pub(crate) fn normalize_limit_sig(sig: &str) -> String {
    let mut out = String::with_capacity(sig.len());
    let mut in_digits = false;
    let mut in_space = false;
    for ch in sig.trim().chars() {
        if ch.is_ascii_digit() {
            in_space = false;
            if !in_digits {
                out.push('#');
                in_digits = true;
            }
        } else if ch.is_whitespace() {
            in_digits = false;
            if !in_space {
                out.push(' ');
                in_space = true;
            }
        } else {
            in_digits = false;
            in_space = false;
            out.push(ch.to_ascii_lowercase());
        }
    }
    out
}

/// The terminal's text as rows (trailing spaces and the blank rows at the bottom left out): the
/// last `max_lines` of the screen, or with `scrollback` of the scrollback and the screen, and
/// whether rows above them were left out. A full-screen program's screen has no scrollback.
pub fn terminal_text(shared: &SharedTerm, max_lines: usize, scrollback: bool) -> (String, bool) {
    let (text, truncated, _) = terminal_text_with_cols(shared, max_lines, scrollback);
    (text, truncated)
}

/// Like [`terminal_text`], also returning the grid column count under the same lock.
pub fn terminal_text_with_cols(shared: &SharedTerm, max_lines: usize, scrollback: bool) -> (String, bool, usize) {
    use tc_term::alacritty_terminal::grid::Dimensions;
    use tc_term::alacritty_terminal::index::{Column, Line};
    use tc_term::alacritty_terminal::term::cell::Flags;
    let term = shared.term.lock();
    let cols = term.columns();
    let top = if scrollback { -(term.grid().history_size() as i32) } else { 0 };
    let row_end = |l: i32| -> usize {
        let row = &term.grid()[Line(l)];
        let mut end = cols;
        while end > 0 {
            let cell = &row[Column(end - 1)];
            if !cell.flags.contains(Flags::WIDE_CHAR_SPACER) && !cell.c.is_whitespace() && cell.c != '\0' {
                break;
            }
            end -= 1;
        }
        end
    };
    // From the bottom up, skipping blank rows without allocating.
    let mut l = term.screen_lines() as i32 - 1;
    while l >= top && row_end(l) == 0 {
        l -= 1;
    }
    let last = l;
    let count = if last >= top { ((last - top + 1) as usize).min(max_lines) } else { 0 };
    let first = last - count as i32 + 1;
    let truncated = count > 0 && first > top;
    let mut out = String::with_capacity(count * cols.min(80));
    for row_idx in first..=last {
        if row_idx > first {
            out.push('\n');
        }
        let end = row_end(row_idx);
        let row = &term.grid()[Line(row_idx)];
        for c in 0..end {
            let cell = &row[Column(c)];
            if !cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                out.push(cell.c);
                if let Some(extra) = cell.zerowidth() { out.extend(extra); }
            }
        }
    }
    (out, truncated, cols)
}

#[cfg(test)]
mod place_tests {
    use super::*;

    #[test]
    fn a_server_shows_while_it_answers() {
        let mut servers = vec![Server { url: "http://localhost:5173/".into(), port: 5173, alive: false, misses: 0 }];
        let mut probe = |port, answers| {
            probed(&mut servers, port, answers);
            servers.iter().map(|s| (s.port, s.alive)).collect::<Vec<_>>()
        };
        // Not answering yet (still starting): kept a few probes, then forgotten.
        assert_eq!(probe(5173, false), vec![(5173, false)]);
        assert_eq!(probe(5173, true), vec![(5173, true)]);
        // It stops: gone.
        assert_eq!(probe(5173, false), vec![]);
        let mut never = vec![Server { url: "http://localhost:1/".into(), port: 1, alive: false, misses: 0 }];
        for _ in 0..SERVER_MISSES {
            probed(&mut never, 1, false);
        }
        assert!(never.is_empty());
    }

    #[test]
    fn panes_say_where_they_are_relative_to_the_project() {
        let root = Path::new("/w/app");
        assert_eq!(place(root, root), None);
        assert_eq!(place(Path::new("/w/app/src/ui"), root).as_deref(), Some("./src/ui"));
        assert_eq!(place(Path::new("/tmp"), root).as_deref(), Some("/tmp"));
        assert!(!shell_name().is_empty());
    }

    #[test]
    fn program_titles_are_cleaned_and_prompt_titles_dropped() {
        assert_eq!(clean_title("  Fix the\tlogin\n bug \x07").as_deref(), Some("Fix the login bug"));
        assert_eq!(clean_title("a\u{202e}b").as_deref(), Some("ab"));
        assert_eq!(clean_title(" \x1b "), None);
        let long = clean_title(&"é".repeat(150)).unwrap();
        assert_eq!(long.chars().count(), MAX_TITLE + 1);
        assert!(long.ends_with('…'));
        for prompt in ["ilham@mac: ~/dev", "root@db-1:/var/log", "[me@host src]$", "me@host"] {
            assert_eq!(clean_title(prompt), None, "{prompt}");
        }
        assert_eq!(clean_title("✳ Review the PR").as_deref(), Some("✳ Review the PR"));
        assert_eq!(clean_title("vim notes.md").as_deref(), Some("vim notes.md"));
        assert_eq!(clean_title("Mail to bob@example.com").as_deref(), Some("Mail to bob@example.com"));
    }

    #[test]
    fn rate_limit_sig_normalizes_countdown_ticks() {
        assert_eq!(
            normalize_limit_sig("You have exhausted your capacity. Resets in 4h 59m."),
            normalize_limit_sig("You have exhausted your capacity. Resets in 4h 58m.")
        );
        assert_ne!(
            normalize_limit_sig("429 Too Many Requests"),
            normalize_limit_sig("You have exhausted your capacity")
        );
    }

    #[test]
    fn resume_argv_detects_agent_session_resumes() {
        let codex = ["codex".into(), "-c".into(), "mcp_servers.ternarycode={}".into(), "start fresh".into()];
        assert!(!is_resume_argv(&codex));
        assert_eq!(resume_session_from_argv(&codex), None);
        assert_eq!(resume_session_from_argv(&["devin".into(), "--".into(), "resume".into(), "work".into()]), None);
        assert!(is_resume_argv(&["agy".into(), "--conversation".into(), "abc-123".into()]));
        assert!(is_resume_argv(&["agy".into(), "--conversation=abc-123".into()]));
        assert!(is_resume_argv(&["claude".into(), "--resume".into(), "sess-1".into()]));
        assert!(is_resume_argv(&["claude".into(), "-c".into()]));
        assert!(is_resume_argv(&["codex".into(), "resume".into(), "thr-1".into()]));
        assert!(!is_resume_argv(&["agy".into(), "-i".into(), "fix bug".into()]));
        assert!(!is_resume_argv(&["claude".into()]));

        assert_eq!(
            resume_session_from_argv(&["agy".into(), "--conversation".into(), "59ff578f-0480-458b-8a88-a6544967854a".into()]),
            Some(ResumeArgv::Session("59ff578f-0480-458b-8a88-a6544967854a".into()))
        );
        assert_eq!(
            resume_session_from_argv(&["agy".into(), "--conversation=abc-123".into()]),
            Some(ResumeArgv::Session("abc-123".into()))
        );
        assert_eq!(
            resume_session_from_argv(&["agy".into(), "-c".into()]),
            Some(ResumeArgv::Continue)
        );
        assert_eq!(
            resume_session_from_argv(&["claude".into(), "-r".into(), "sess-1".into()]),
            Some(ResumeArgv::Session("sess-1".into()))
        );
        assert_eq!(
            resume_session_from_argv(&["codex".into(), "resume".into(), "thr-1".into()]),
            Some(ResumeArgv::Session("thr-1".into()))
        );
        assert_eq!(
            resume_session_from_argv(&["codex".into(), "resume".into(), "--last".into()]),
            Some(ResumeArgv::Continue)
        );
        assert_eq!(
            resume_session_from_argv(&["gemini".into(), "--resume".into(), "latest".into()]),
            Some(ResumeArgv::Continue)
        );
        // Gemini numeric index is not a session UUID.
        assert_eq!(resume_session_from_argv(&["gemini".into(), "-r".into(), "2".into()]), None);
        assert_eq!(resume_session_from_argv(&["agy".into()]), None);
    }

    fn test_pane(cols: usize, rows: usize) -> Pane {
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let (tx, _rx) = std::sync::mpsc::channel();
        let ctx = egui::Context::default();
        let spawn = SpawnCtx {
            rt: rt.handle(),
            tx: &tx,
            ctx: &ctx,
            env: &[],
            hook: None,
            scrollback: 200,
            palette: tc_term::core::QueryPalette::from(&tc_term::scheme::SCHEMES[0]),
            cursor: tc_term::prefs::CursorStyle::Block,
            blink: false,
            long_command: Duration::from_secs(10),
        };
        Pane::new(1, 1, PathBuf::from("/tmp"), GridSize { cols, rows }, &spawn, false)
    }

    fn hook(event: &str, message: Option<&str>) -> HookMsg {
        HookMsg {
            pane: 1,
            token: String::new(),
            agent: "antigravity".into(),
            event: event.into(),
            kind: None,
            message: message.map(str::to_string),
            session: Some("conv-1".into()),
            cwd: None,
            prompt: None,
        }
    }

    #[test]
    fn codex_credit_banner_only_switches_on_a_new_error() {
        let mut pane = test_pane(28, 18);
        let now = Instant::now();
        let banner = "■ Your workspace is out of credits.\r\n";
        let codex = |event| HookMsg { agent: "codex".into(), ..hook(event, None) };
        let suppressed = |p: &Pane| {
            let tail = p.screen_tail(24);
            let hit = crate::profiles::detect_rate_limit(&tail).unwrap();
            p.is_limit_suppressed(&hit, crate::profiles::count_rate_limit_lines(&tail))
        };
        pane.on_hook(&codex("SessionStart"), now);
        pane.feeder.lock().feed(banner.as_bytes());
        pane.output_seq += 1;
        assert!(suppressed(&pane));
        pane.on_hook(&codex("UserPromptSubmit"), now);
        pane.feeder.lock().feed(b"Working...\r\n");
        pane.output_seq += 1;
        assert!(suppressed(&pane));
        pane.feeder.lock().feed(banner.as_bytes());
        pane.output_seq += 1;
        pane.on_hook(&codex("Stop"), now);
        assert!(!suppressed(&pane));
    }

    #[test]
    fn resumed_session_suppresses_replayed_rate_limit_and_detects_new_ones() {
        let mut pane = test_pane(80, 20);
        let now = Instant::now();
        // Resuming an AGY session after relogin replays the previous account's limit text.
        pane.mark_session_resuming();
        pane.on_hook(&hook("SessionStart", None), now);
        pane.feeder.lock().feed(b"Individual quota reached. Resets in 3h23m50s.\r\n> ");
        pane.output_seq += 1;

        let tail = pane.screen_tail(24);
        let hit = crate::profiles::detect_rate_limit(&tail).unwrap();
        let count = crate::profiles::count_rate_limit_lines(&tail);
        assert!(pane.is_limit_suppressed(&hit, count), "replayed history must not trigger limit notice");

        // User submits a new prompt on the fresh non-limited account: old error stays suppressed
        // even when resized narrower (changing wrap boundary) or during active streaming.
        pane.on_hook(&hook("PreInvocation", None), now);
        pane.feeder.lock().feed(b"Working on your request...\r\n");
        pane.output_seq += 1;
        let narrow_hit = crate::profiles::detect_rate_limit("Individual quota reached. Resets").unwrap();
        assert!(pane.is_limit_suppressed(&narrow_hit, 1), "wrapped historical error must stay suppressed");

        // If the new account ALSO genuinely hits a limit on this turn (a second error appears),
        // detection immediately triggers!
        pane.feeder.lock().feed(b"Individual quota reached. Resets in 4h59m00s.\r\n");
        pane.output_seq += 1;
        let tail2 = pane.screen_tail(24);
        let hit2 = crate::profiles::detect_rate_limit(&tail2).unwrap();
        let count2 = crate::profiles::count_rate_limit_lines(&tail2);
        assert_eq!(count2, 2);
        assert!(!pane.is_limit_suppressed(&hit2, count2), "genuinely new limit in current turn must trigger");

        // A Stop hook arriving right after a fresh rate limit must not erase/suppress it.
        pane.on_hook(&hook("Stop", None), now);
        assert!(!pane.limit_wait_new_turn);
    }

    #[test]
    fn a_conversation_keeps_its_name_while_prompts_follow() {
        let mut pane = test_pane(80, 20);
        pane.tracker.agent = Some(AgentKind::Antigravity);
        let now = Instant::now();
        let prompt = |text: &str| HookMsg { prompt: Some(text.into()), ..hook("PreInvocation", None) };
        pane.on_hook(&hook("SessionStart", None), now);
        assert_eq!(pane.agent_session.as_deref(), Some("conv-1"));
        // Its agent's name for it is read at once (none yet) and again after the first prompt.
        assert_eq!(pane.title_due, Some(now));
        pane.title_due = None;
        assert_eq!(pane.name(), "Antigravity CLI");
        pane.on_hook(&prompt("fix the login form"), now);
        assert_eq!(pane.title_due, Some(now + TITLE_AFTER_PROMPT));
        pane.on_hook(&prompt("now the signup form"), now);
        // The first task names it, not the latest (which a commit message is made from).
        assert_eq!((pane.name().as_str(), pane.task.as_deref()), ("fix the login form", Some("now the signup form")));
        // Then the agent's own name for it.
        pane.session_title = Some("Auth forms".into());
        pane.on_hook(&prompt("and the reset form"), now);
        assert_eq!(pane.name(), "Auth forms");
        // A name the user gave the pane wins.
        pane.title = Some("mine".into());
        assert_eq!(pane.name(), "mine");
        pane.title = None;
        // Another conversation in the pane (`/clear`): named anew.
        pane.on_hook(&HookMsg { session: Some("conv-2".into()), ..hook("SessionStart", None) }, now);
        assert_eq!((pane.name().as_str(), pane.session_title.as_ref()), ("Antigravity CLI", None));
        assert!(pane.task.is_none() && pane.last_words.is_none());
        let conv2 = |event: &str, text: Option<&str>| HookMsg { session: Some("conv-2".into()), prompt: text.map(str::to_string), ..hook(event, None) };
        pane.on_hook(&conv2("PreInvocation", Some("write the docs")), now);
        pane.on_hook(&conv2("PreInvocation", Some("and the changelog")), now);
        assert_eq!(pane.name(), "write the docs");
        // Read again as a turn ends (a rename), the name kept meanwhile.
        pane.title_due = None;
        pane.on_hook(&conv2("Stop", None), now);
        assert_eq!((pane.name().as_str(), pane.title_due), ("write the docs", Some(now)));
        pane.on_hook(&HookMsg { session: None, ..hook("SessionEnd", None) }, now);
        assert!(pane.task.is_none() && pane.agent_session.is_none());
        pane.on_hook(&prompt("another task"), now);
        pane.on_hook(&hook("end", None), now);
        assert!(pane.task.is_none() && pane.agent_session.is_none());
        assert_eq!(pane.name(), "Antigravity CLI");
    }

    #[test]
    fn deferred_resize_holds_during_drag_and_commits_once_after_release() {
        use tc_term::alacritty_terminal::grid::Dimensions;
        let mut pane = test_pane(100, 30);
        pane.got_output = true;
        pane.pty_grid = Some(GridSize { cols: 100, rows: 30 });

        // Dragging narrower to 80 cols while pointer is down must NOT resize Term mid-drag.
        pane.resize_pty(GridSize { cols: 80, rows: 30 }, 800, 480);
        let t0 = Instant::now();
        assert!(pane.apply_resize(t0 + Duration::from_secs(1), true, false).is_none());
        assert_eq!(pane.shared.term.lock().columns(), 100);
        assert_eq!(pane.pty_grid, Some(GridSize { cols: 100, rows: 30 }));

        // Dragging back to 100 cols and releasing performs zero resize.
        pane.resize_pty(GridSize { cols: 100, rows: 30 }, 1000, 480);
        let t1 = Instant::now();
        let _ = pane.apply_resize(t1, false, true);
        let _ = pane.apply_resize(t1 + Duration::from_millis(50), false, false);
        assert_eq!(pane.shared.term.lock().columns(), 100);
        assert_eq!(pane.pending_resize, None);

        // Dragging to 75 cols and releasing commits once after DRAG_RELEASE_SETTLE.
        pane.resize_pty(GridSize { cols: 75, rows: 28 }, 750, 448);
        let t2 = Instant::now();
        let due = pane.apply_resize(t2, false, true).expect("release should schedule snappy settle");
        assert!(due <= t2 + DRAG_RELEASE_SETTLE + Duration::from_millis(2));
        assert_eq!(pane.shared.term.lock().columns(), 100);
        let _ = pane.apply_resize(due + Duration::from_millis(1), false, false);
        assert_eq!(pane.shared.term.lock().columns(), 75);
        assert_eq!(pane.shared.term.lock().screen_lines(), 28);
        assert_eq!(pane.pty_grid, Some(GridSize { cols: 75, rows: 28 }));
    }

    #[test]
    fn an_unsent_paste_neither_starts_a_turn_nor_prevents_switching() {
        let mut pane = test_pane(80, 24);
        let paste = tc_term::input::encode_paste("first\nsecond", true);
        pane.widget_input(paste.clone(), 0..paste.len(), Instant::now());
        assert!(pane.input_draft);
        assert!(pane.last_prompt.is_none());
        for agent in [AgentKind::Codex, AgentKind::Claude, AgentKind::Antigravity] {
            assert!(!pane.draft_blocks_switch(agent));
        }
        assert!(pane.draft_blocks_switch(AgentKind::Devin));
        assert!(pane.handoff_tail().is_empty());
        pane.last_words = Some("saved answer".into());
        assert_eq!(pane.handoff_tail(), "saved answer");
        assert!(submitted_input(&[paste.as_slice(), b"\r"].concat()));
        assert!(submitted_input(&[b"\r", paste.as_slice()].concat()));
        assert!(!submitted_input(&[paste.as_slice(), paste.as_slice()].concat()));
    }

    #[test]
    fn failed_launch_restores_the_source_draft_and_account() {
        let mut pane = test_pane(80, 24);
        pane.active_profile = Some("original".into());
        pane.agent_session = Some("sid".into());
        pane.input(b"private".to_vec());
        pane.stage_replacement(test_pane(80, 24));
        assert!(!pane.input_draft);
        assert!(pane.finish_replacement(false));
        assert!(pane.input_draft);
        assert_eq!(pane.active_profile.as_deref(), Some("original"));
        assert_eq!(pane.agent_session.as_deref(), Some("sid"));
        assert!(pane.previous_shell.is_none());
    }

    #[test]
    fn focus_and_mouse_reports_do_not_change_the_worker_draft() {
        let mut pane = test_pane(80, 24);
        let now = Instant::now();
        pane.widget_input(b"\x1b[O".to_vec(), 0..0, now);
        assert!(!pane.input_draft);
        pane.widget_input(b"\x1b[Ix".to_vec(), 3..4, now);
        pane.widget_input(b"\x1b[<35;11;2M".to_vec(), 0..0, now);
        assert!(pane.input_draft);
        assert_eq!(pane.input_seq, 1);
        pane.widget_input(b"\r\x1b[<35;12;2M".to_vec(), 0..1, now);
        assert!(!pane.input_draft);
        assert_eq!(pane.last_prompt, Some(now));
    }

    // Re-execute just this test as a stand-in codex.exe. The marker is
    // written by the actual child, independently of the UI's profile label.
    #[cfg(windows)]
    #[test]
    fn codex_switch_probe() {
        if std::env::current_exe().unwrap().file_name().unwrap() != "codex.exe" { return; }
        assert_eq!(std::env::var("TC_PROBE_ARGS").unwrap(), "resume session42");
        assert_eq!(std::env::var("TC_AGENT_PROFILE").unwrap(), "second");
        for key in ["TERNARYCODE_RESUME_COMMAND", "OPENAI_API_KEY", "CODEX_API_KEY"] {
            assert!(std::env::var_os(key).is_none());
        }
        let root = PathBuf::from(std::env::var_os("CODEX_HOME").unwrap());
        assert_eq!(root.file_name().unwrap(), "second");
        let mut roots = tc_agent::sessions::Roots::under(&root);
        roots.codex = root.clone();
        let found = tc_agent::sessions::list(AgentKind::Codex, &std::env::current_dir().unwrap(), &roots, 10);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, "session42");
        assert_eq!(found[0].title, "Shared project");
        std::fs::write(root.join("started"), b"ok").unwrap();
        std::thread::sleep(Duration::from_secs(15));
    }

    #[cfg(windows)]
    #[test]
    fn conpty_switch_rolls_back_then_resumes_on_target_account() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("Owner's data");
        std::fs::copy(std::env::current_exe().unwrap(), dir.path().join("codex.exe")).unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = egui::Context::default();
        let env = [
            (tc_agent::shell::ENV_PWSH.to_owned(), "1".to_owned()),
            ("CODEX_HOME".into(), "previous".into()),
            ("OPENAI_API_KEY".into(), "fixture".into()),
            ("CODEX_API_KEY".into(), "fixture".into()),
        ];
        let spawn = || SpawnCtx {
            rt: rt.handle(), tx: &tx, ctx: &ctx, env: &env, hook: None, scrollback: 200,
            palette: QueryPalette::from(&tc_term::scheme::SCHEMES[0]),
            cursor: tc_term::prefs::CursorStyle::Block, blink: false, long_command: Duration::from_secs(10),
        };
        let mut pane = Pane::new(1, 1, dir.path().into(), GridSize { cols: 100, rows: 24 }, &spawn(), true);
        pane.active_profile = Some("first".into());
        pane.agent_session = Some("session42".into());
        let original = pane.session.as_ref().unwrap().pty.clone();
        let launch = |automatic| SwitchLaunch {
            agent: AgentKind::Codex, profile: "second".into(), preset: "codex".into(),
            resume: Some("session42".into()), automatic,
        };
        let failed = pane.switch_replacement(spawn(), "exit 1".into(), launch(false)).unwrap();
        let discarded = failed.generation;
        pane.stage_replacement(failed);
        let wait = |pane: &mut Pane| {
            let now = Instant::now();
            if let Ok(UiMsg::Pane(_, generation, event)) = rx.recv_timeout(Duration::from_millis(50))
                && generation == pane.generation
            {
                pane.on_session_event(event, now);
            }
            pane.check_foreground(now);
            pane.check_launch(now)
        };
        while wait(&mut pane).is_none() { assert!(pane.switch_launch.is_some()); }
        assert!(pane.finish_replacement(false));
        assert!(original.is_alive());
        assert_eq!(pane.active_profile.as_deref(), Some("first"));
        let profile = tc_core::model::AgentProfile {
            id: "second".into(), agent: AgentKind::Codex, ..Default::default()
        };
        let vars = crate::profiles::profile_env(&profile, dir.path(), &data);
        let source = data.join("profiles/first");
        let day = source.join("sessions/2026/12/16");
        std::fs::create_dir_all(&day).unwrap();
        let meta = serde_json::json!({"type":"session_meta","payload":{"id":"session42","cwd":dir.path()}});
        std::fs::write(day.join("rollout-2026-12-16T08-02-01-session42.jsonl"), format!("{meta}\n")).unwrap();
        std::fs::write(source.join("session_index.jsonl"), r#"{"id":"session42","thread_name":"Shared project"}"#).unwrap();
        assert!(tc_agent::sessions::copy_codex_project_session(dir.path(), &source,
            Path::new(&vars["CODEX_HOME"]), "session42"));
        let unset = crate::profiles::profile_unset_env(&profile);
        let resume = tc_agent::sessions::resume_command(AgentKind::Codex, "codex", "session42").unwrap();
        let command = tc_agent::integrate::with_env_and_unset(&resume, &vars, &unset);
        let stub = r"function codex { $env:TC_PROBE_ARGS = $args -join ' '; & .\codex.exe --exact pane::place_tests::codex_switch_probe }";
        let next = pane.switch_replacement(spawn(), format!("{stub}; {command}"), launch(true)).unwrap();
        assert_ne!(next.generation, discarded);
        pane.stage_replacement(next);
        while pane.switch_launch.is_some() {
            assert_eq!(wait(&mut pane), None);
        }
        assert!(pane.switch_agent_in_foreground(AgentKind::Codex));
        let marker = data.join("profiles/second/started");
        let deadline = Instant::now() + Duration::from_secs(5);
        while !marker.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(marker.exists());
        assert!(original.is_alive());
        assert!(!pane.finish_replacement(true));
        assert_eq!(pane.active_profile.as_deref(), Some("second"));
        assert_eq!(pane.agent_session.as_deref(), Some("session42"));
        pane.hang_up();
    }

    #[test]
    fn a_switch_timeout_cancels_the_command_without_relabelling_the_old_session() {
        let mut pane = test_pane(80, 24);
        let now = Instant::now();
        pane.active_profile = Some("original".into());
        pane.last_agent = Some(AgentKind::Codex);
        pane.tracker.agent = Some(AgentKind::Codex);
        pane.agent_session = Some("sid".into());
        pane.queue_switch("codex resume sid".into(), SwitchLaunch {
            agent: AgentKind::Codex, profile: "next".into(), preset: "codex".into(),
            resume: Some("sid".into()), automatic: true,
        }, now);
        assert!(pane.check_launch(now).is_none());
        assert!(pane.has_pending_command());
        assert!(pane.check_launch(now + Duration::from_secs(9)).is_some());
        assert!(pane.switch_launch.is_none() && !pane.has_pending_command());
        assert_eq!(pane.active_profile.as_deref(), Some("original"));
        assert_eq!(pane.agent_session.as_deref(), Some("sid"));
        assert!(pane.check_launch(now + Duration::from_secs(10)).is_none());
    }

    #[test]
    fn explicit_launch_reports_early_exit_once_and_ignores_previous_exit() {
        let mut pane = test_pane(80, 24);
        let now = Instant::now();
        pane.launch_watch = Some((AgentKind::Codex, now));
        pane.last_cmd_exit = Some(127);
        assert!(pane.check_launch(now).is_none());
        pane.cmd_done_seq += 1;
        assert!(pane.check_launch(now).unwrap().contains("127"));
        assert!(pane.check_launch(now).is_none());
    }

    #[test]
    fn drop_shell_for_respawn_advances_generation_so_late_sighup_cannot_poison_pane() {
        let mut pane = test_pane(80, 24);
        let gen_before = pane.generation;
        pane.exit = Some(ExitInfo::Signal(1));
        pane.pending_command = Some("agy --conversation abc".into());
        pane.drop_shell_for_respawn();
        assert_eq!(pane.generation, gen_before + 1);
        assert!(pane.dormant());
        assert!(pane.exit.is_none());
        assert!(!pane.has_pending_command());
    }
}
