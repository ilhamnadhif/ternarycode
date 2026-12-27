//! The application: projects and panes, the messages from PTYs and hooks, statuses and the
//! attention queue, notifications, saving, and every action.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use eframe::egui::{self, Ui};
use tc_agent::integrate::{self, Hooks, InstallPlan, InstallRecord};
use tc_agent::server::HookServer;
use tc_core::agent::{AgentKind, Preset};
use tc_core::attention::{self, Entry, Jumps};
use tc_core::model::{Integration, PaneSave, Settings, View, Workspace, WORKSPACE_VERSION};
use tc_core::status::Status;
use tc_core::{PaneId, ProjectId};
use tc_term::layout::{Layout, SplitDir};
use tc_term::scheme;

use crate::actions::Action;
use crate::i18n::{t, tf};
use crate::pane::{Pane, SpawnCtx, UiMsg};
use crate::project::{GitInfo, Project, Tab};
use crate::{paths, platform, ui};

static PROCESS_START: OnceLock<Instant> = OnceLock::new();

/// An agent this long in the foreground without a hook is not connected (a launch's first hook
/// arrives well before).
pub const UNCONNECTED_AFTER: Duration = Duration::from_secs(5);

pub fn mark_process_start() {
    let _ = PROCESS_START.set(Instant::now());
}

pub fn since_start() -> Option<Duration> {
    PROCESS_START.get().map(Instant::elapsed)
}

/// Extra messages to the UI thread besides the panes' own.
pub enum AppMsg {
    Git(ProjectId, Option<GitInfo>, crate::project::Kind),
    GitInitialized(ProjectId, PathBuf, Result<(), String>),
    /// A file's lines that differ from a base (for the marks beside its line numbers), and
    /// what they were worked out for.
    LineMarks(PathBuf, String, Vec<tc_git::LineMark>),
    /// What an agent's run changed by the time it finished (files, added, removed).
    DoneStats(PaneId, Instant, Option<(usize, u32, u32)>),
    /// Whether a pane's local server answered on its port.
    ServerProbe(PaneId, u16, bool),
    /// The files of a project, for quick open.
    ProjectFiles(ProjectId, Vec<PathBuf>),
    /// Files changed under a project folder.
    Files(ProjectId, Vec<PathBuf>),
    Review(crate::ui::review::ReviewMsg),
    /// The working tree at the start of an agent run.
    Snapshot(PaneId, AgentKind, Result<tc_git::Snapshot, String>),
    /// A message of a language server, and which start of it sent it (a restarted server's
    /// old process still reports its exit).
    Lsp(crate::lsp::ServerKey, u64, tc_lsp::client::Incoming),
    /// The user's PATH (read from their login shell), for finding language servers.
    LspPath(std::ffi::OsString),
    /// An agent's earlier sessions in a project folder (Run Agent).
    Sessions(Box<SessionKey>, Vec<tc_agent::sessions::Session>),
    /// What Run Agent needs to know about a repository to make a worktree of it.
    WorktreeFacts(PathBuf, crate::worktree::Facts),
    /// A worktree was made for an agent run (or why not).
    WorktreeMade(Box<crate::worktree::Made>),
    /// A worktree's folder (and maybe its branch) was removed, or why not.
    WorktreeRemoved(ProjectId, String, Result<(), String>, Option<String>),
    /// The files not committed in a worktree (each file, for Merge and Remove).
    WorktreeDirty(ProjectId, Result<Vec<String>, String>),
    /// Result of committing uncommitted worktree files before merging into its base branch.
    WorktreeCommittedForMerge(ProjectId, Result<String, String>),
    CheckMergeSession(ProjectId, ProjectId, std::sync::mpsc::Sender<bool>),
    TestedMerge(ProjectId, bool, Result<String,String>),
    MergeChecked(ProjectId, Result<(String, String), String>),
    /// The update was put in place for a restart in place (the new program), or why not.
    UpdateInstalled(Result<PathBuf, crate::update::Outcome>),
    /// The commit box: a branch's facts, a run's steps, a message written by an agent.
    Ship(crate::ship::ShipMsg),
    /// Commit History: paginated git log, commit changed files & diffs, remote fetch, open PRs/MRs.
    History(crate::history::HistoryMsg),
    /// Async CLI / auth readiness check for a multi-account agent profile.
    ProfileTest(String, u64, Result<String, String>),
    /// Background manual Antigravity OS keyring vault operation finished.
    AgyVault(crate::agy_vault::AgyVaultOutcome),
    /// Non-blocking log probe detected a completed Antigravity interactive OAuth sign-in.
    AgyLoginEmailDetected {
        profile_id: String,
    },
    /// Multi-window (5h + weekly + 24h) token usage & server quota telemetry parsed from a profile batch.
    ProfileUsages(u64, Vec<(String, tc_agent::sessions::ProfileUsageReport)>),
    CodexLimits(Box<crate::codex_usage::Reading>),
    /// Dedicated non-blocking live Antigravity quota refresh (`agy usage --json`) for the active account.
    AgyQuotaUpdated {
        scan_gen: u64,
        cache_gen: u64,
        profile_id: String,
        email: Option<String>,
        snapshot: Result<tc_agent::sessions::AgyQuotaSnapshot, String>,
    },
    /// Aggregated historical sessions for a project across all configured profiles.
    ProjectSessions(ProjectId, Vec<crate::profiles::ProjectSessionItem>),
    /// What the agent calls the conversation in a pane (that pane, the conversation's id).
    SessionTitle(PaneId, String, Option<String>),
    /// Resolved conversation id and title for a manual `-c` / `--continue` launch in a pane.
    ResolvedSession {
        pane: PaneId,
        generation: u64,
        agent: AgentKind,
        group: i32,
        cwd: PathBuf,
        profile_id: Option<String>,
        session: String,
        title: String,
    },
    /// Remote command received from a paired smartphone via the Mobile Companion server.
    Companion(crate::companion::CompanionCmd),
    /// Files/folders copied from the OS clipboard (or dropped) into a folder of the file tree.
    FilesPasted {
        project: ProjectId,
        dest_dir: PathBuf,
        created: Vec<PathBuf>,
        errors: Vec<String>,
    },
    /// Background automation lifecycle, live output chunks, worktree info, and completion.
    Automation(crate::automations::AutomationMsg),
    /// macOS admin-prompt CLI install finished on a background thread.
    CliInstalled(Result<PathBuf, String>),
    /// Cropped element-picker screenshot finished saving off the UI thread.
    PickerShot(PaneId, u64, Result<PathBuf, String>),
    /// Delayed carriage return submitted after a bracketed paste to an agent TUI.
    DelayedSubmit(PaneId, u64, u64, AgentKind, i32),
    /// Working-tree snapshot captured at the start of an agent turn.
    TurnBefore(PaneId, u64, Result<tc_git::Snapshot, String>),
    /// Per-turn checkpoint recorded at the end of an agent turn.
    TurnCheckpoint {
        pane: PaneId,
        turn: u64,
        agent: AgentKind,
        label: String,
        before_tree: String,
        after_tree: String,
        head: Option<String>,
        files: usize,
        additions: u32,
        deletions: u32,
    },
    /// Decoded & pre-blurred custom wallpaper image ready for GPU texture upload.
    BackdropLoaded {
        key: crate::backdrop::BackdropKey,
        result: Result<(Vec<u8>, [usize; 2]), String>,
    },
    /// Working-tree checkpoint restore finished off the UI thread.
    CheckpointRestored {
        project: ProjectId,
        root: PathBuf,
        label: String,
        result: Result<tc_git::Snapshot, String>,
    },
    /// Streaming event or hydrated history from a hybrid Agent Chat driver (`tc-chat`).
    Chat(crate::chat::ChatMsg),
}

/// Where files currently dragged over the window will land if dropped.
#[derive(Clone, Debug, PartialEq)]
pub enum DropTarget {
    /// Typed as shell-escaped paths into this terminal pane.
    Terminal(PaneId),
    Chat(PaneId, egui::Rect),
    /// Copied into this folder inside the Code Editor file tree (with highlight rect).
    FilesDir(PathBuf, egui::Rect),
    /// Added as project(s) in the workspace.
    Project,
}

/// A line of a confirmation's list: a program that would be stopped, or a file whose changes
/// would be lost.
pub struct Busy {
    pub text: String,
    /// An editor file with changes not saved.
    pub file: bool,
}

type SessionKey = (AgentKind, PathBuf, tc_agent::sessions::Roots);

#[derive(Default)]
pub struct RunOptions {
    pub account: Option<String>,
    pub session: usize,
    pub filter: String,
    pub models: crate::model_catalog::Picker,
}

pub enum Dialog {
    InitGit(ProjectId, PathBuf),
    Impact { project: ProjectId, path: PathBuf, revision: u64, at: usize },
    WorkerMessage { parent: PaneId, child: PaneId, generation: u64, question: Option<String>, text: String, error: String },
    /// The folder typed, a name, the preset to run once it is added (0 = none), and what was
    /// found at the folder (the path checked, and a line about it).
    AddProject { path: String, then: usize, found: Option<(String, Option<String>)> },
    /// The agent picker: the preset chosen, the session row chosen (0 a new session, then the
    /// earlier ones, or its last), where it runs (0 new tab, 1 split right, 2 split down), and
    /// the new worktree it may run in.
    RunAgent { selected: usize, place: usize, wt: crate::worktree::Form, options: Box<RunOptions> },
    /// Merging a worktree's branch into its base (optionally committing uncommitted files first,
    /// then typing `git merge` in a terminal of its project).
    MergeWorktree {
        id: ProjectId,
        check: crate::worktree::TestOptions,
        commit_first: Option<bool>,
        message: String,
        message_init: bool,
        committing: bool,
        error: Option<String>,
    },
    /// Removing a worktree; whether its branch goes too (`None`: not chosen yet).
    RemoveWorktree(ProjectId, Option<bool>),
    /// What a new worktree of a project gets: files copied, a name being added, a command, and
    /// whether the files are still the defaults to read (the repository's ignored files).
    WorktreeSetup { id: ProjectId, copy: Vec<String>, adding: Option<String>, run: String, fresh: bool },
    /// Closing a file with unsaved edits: its project and path (not its place in the editor,
    /// which a switch of project while the dialog shows would change), its name.
    ConfirmCloseFile(ProjectId, PathBuf, String),
    /// Run Agent found no `program` for this preset on the PATH a new shell gets: how to install
    /// it. With how it was started, for Run Anyway; `npm`: its installer (npm) is missing too.
    AgentMissing {
        preset: String,
        launch: crate::actions::Launch,
        place: Option<usize>,
        profile: Option<String>,
        program: String,
        npm: bool,
    },
    /// Taking an agent's installed hooks out of its settings.
    ConfirmUninstall(AgentKind),
    ConfirmQuit(Vec<Busy>),
    /// Restarting to install an update would stop these programs.
    ConfirmUpdate(Vec<Busy>),
    ConfirmRemove(ProjectId, Vec<Busy>),
    /// Moving a file or folder (or several selected items) to the Trash.
    ConfirmTrash(PathBuf),
    ConfirmTrashMany(Vec<PathBuf>),
    /// Forgetting a browser profile's logins, cookies, cache and history (none: Default's).
    ConfirmSwitchWebProfile { owner: Option<ProjectId>, choice: Option<String>, pages: Vec<(String, String)> },
    ConfirmClearBrowsing(Option<String>),
    /// Deleting a browser profile (by its id).
    ConfirmDeleteWebProfile(String),
    /// A new browser profile (`editing` none), or one renamed (`Some(store)`; `Some(None)`:
    /// Default): its name, its colour; a new one may be for a project (`use_it`: ticked).
    WebProfile { editing: Option<Option<String>>, name: String, color: u8, project: Option<ProjectId>, use_it: bool },
    /// Closing a tab (index in the active project) would stop these programs.
    ConfirmCloseTab(Vec<PaneId>, Vec<Busy>),
    /// ⌘W on a pane where a program runs.
    ConfirmClosePane(PaneId, String),
    RenamePane(PaneId, String),
    Settings(ui::settings::SettingsPage),
    Install(Box<InstallPlan>, String),
    Message(String, String),
}

/// The hook program agents run: the one next to the app, except in an AppImage, which is
/// mounted only while it runs. Hooks written into an agent's settings must outlive that, so it
/// is copied into the data folder (again whenever it changes).
fn hook_program() -> Hooks {
    let beside = Hooks::beside_current_exe();
    #[cfg(target_os = "linux")]
    if std::env::var_os("APPIMAGE").is_some() {
        let copy = paths::data_dir().join("bin").join("ternarycode-hook");
        let current = std::fs::read(&beside.bin).ok();
        let fresh = current.is_some() && std::fs::read(&copy).ok() == current;
        let copied = fresh
            || current.is_some_and(|bytes| {
                use std::os::unix::fs::PermissionsExt;
                let tmp = copy.with_extension(format!("new-{}", std::process::id()));
                copy.parent().is_some_and(|d| std::fs::create_dir_all(d).is_ok())
                    && std::fs::write(&tmp, bytes).is_ok()
                    && std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).is_ok()
                    && std::fs::rename(&tmp, &copy).is_ok()
            });
        if copied {
            return Hooks { bin: copy };
        }
    }
    beside
}

/// What a toast says and how: its kind's icon, its title, maybe a line under it and one action.
#[derive(Clone)]
pub struct Toast {
    pub text: String,
    /// The quieter line under the title (the part after a line break of what was said).
    pub body: Option<String>,
    pub kind: ToastKind,
    pub action: Option<(String, Action)>,
    pub at: Instant,
}

/// Toasts shown at once (older ones go first).
pub const TOASTS_AT_ONCE: usize = 3;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Ok,
    Warn,
    Err,
    /// A worktree was made.
    Worktree,
}

pub struct Palette {
    /// Files of the active project (quick open).
    pub files: Vec<PathBuf>,
    /// Search across panes: the query searched and its results.
    pub searched: String,
    pub results: Vec<(PaneId, crate::actions::PaneMatch, String)>,
    pub mode: PaletteMode,
    pub query: String,
    pub selected: usize,
    pub opened: bool,
    pub enter_shift: Option<bool>,
    /// Locations mode: its title and places (references, symbols, problems…).
    pub title: String,
    pub locations: Vec<crate::lsp::LocItem>,
    /// Opened while the editor had the keyboard: it gets it back on closing.
    pub from_editor: bool,
    /// The project's files are still being listed (off the UI thread).
    pub loading: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaletteMode {
    All,
    Projects,
    /// Agent sessions of every project: the live ones, then the ones to resume.
    Sessions,
    Files,
    Search,
    Locations,
    /// Reusable prompt library (built-in, saved in Settings, and repo `.ternarycode.toml` `[[prompts]]`).
    Prompts,
    /// Only the commands.
    Commands,
}

/// Active inline "Ask Agent" composer draft anchored to an editor file selection.
#[derive(Clone, Debug)]
pub struct EditorAskDraft {
    pub project: ProjectId,
    pub path: PathBuf,
    pub rel_path: String,
    pub start_line: usize,
    pub end_line: usize,
    pub syntax: String,
    pub snippet: String,
    pub question: String,
    pub focus: bool,
}

/// The tab a Grid tile shows, by a pane of it (tab indices change when tabs move or close).
#[derive(Clone, Copy, Debug)]
pub struct GridPick {
    pub pane: PaneId,
    /// Picked by the user from the tile's strip: held until something new waits in another tab.
    pub manual: bool,
    /// The latest ask of the project's panes when it was picked (newer ones release it).
    pub asks: u64,
}

/// The find bar of one pane (⌘F).
pub struct PaneSearch {
    pub pane: PaneId,
    pub query: String,
    pub current: Option<tc_term::alacritty_terminal::term::search::Match>,
    pub opened: bool,
    pub missing: bool,
    /// Where the current match is among all of them (1 = the newest) and how many there are.
    pub count: Option<(usize, usize)>,
}

/// Git status runs at once for at most this many projects (more wait their turn).
const GIT_AT_ONCE: usize = 4;

/// Cached full-resolution lightbox preview texture `(path, Option<(texture, [orig_w, orig_h])>)`.
pub(crate) type ChatImageTexture = (egui::TextureHandle, [usize; 2]);
pub(crate) type ChatImagePreviewTex = (PathBuf, Option<ChatImageTexture>);

pub struct App {
    /// The UI's context (to wake it from other threads).
    pub ctx: egui::Context,
    pub tx: Sender<UiMsg>,
    rx: Receiver<UiMsg>,
    pub app_tx: Sender<AppMsg>,
    app_rx: Receiver<AppMsg>,
    pub hooks: Option<HookServer>,
    pub hook_bin: Hooks,
    /// Variables every pane gets (hook flags).
    pub base_env: Vec<(String, String)>,
    /// Whether Codex may get per-launch hooks (the user has none of their own).
    pub codex_hooks: bool,
    /// The user's Codex config has a `notify` of its own (kept for runs TernaryCode starts).
    pub codex_own_notify: bool,
    /// The per-launch settings file was written (its variables are in `base_env`).
    pub(crate) per_launch: bool,
    pub settings: Settings,
    pub projects: Vec<Project>,
    /// Whether the user explicitly reordered projects with Move Up/Down (cleared on add/rename).
    custom_project_order: bool,
    pub active: Option<ProjectId>,
    pub panes: HashMap<PaneId, Pane>,
    pub(crate) team: crate::orchestration::Team,
    next_id: u64,
    pub view: View,
    pub jumps: Jumps,
    pub dialog: Option<Dialog>,
    pub palette: Option<Palette>,
    pub attention_open: bool,
    /// The Inbox view: the pane of the row chosen, its place in the list (the row that takes
    /// its place when it leaves), and the filter.
    pub inbox_sel: Option<PaneId>,
    pub inbox_ix: usize,
    pub inbox_filter: ui::inbox_ui::InboxFilter,
    /// Move keyboard focus to this pane's terminal when it is drawn next.
    pub focus_request: Option<PaneId>,
    pub actions: Vec<Action>,
    save_due: Option<Instant>,
    pub(crate) saver: std::sync::Arc<paths::Saver>,
    /// The workspace as last written (to skip writing it unchanged).
    saved_workspace: Vec<u8>,
    settings_dirty: bool,
    /// True during frames where any panel/split/sidebar divider is actively being dragged.
    pub divider_dragging: bool,
    pub window_focused: bool,
    /// The ask (see `Tracker::ask`) each pane was last notified for, or seen at.
    pub(crate) notified: HashMap<PaneId, u64>,
    badge: usize,
    #[cfg(target_os = "macos")]
    menu: Option<(ui::menu::AppMenu, Receiver<muda::MenuEvent>)>,
    instance_rx: Option<Receiver<Vec<String>>>,
    pub allow_close: bool,
    /// The toasts shown, oldest first (at most `TOASTS_AT_ONCE`).
    pub toasts: Vec<Toast>,
    /// Each project's commit box (Review's Changes): its branch, message and run.
    pub ship: HashMap<ProjectId, crate::ship::Ship>,
    /// When each project's pull request checks were read last (read again while they run).
    pub ship_checks_at: crate::ship::ChecksAt,
    /// The commit box's message takes the keyboard in the next frame (⇧⌘C).
    pub ship_focus: bool,
    /// The row of the attention list the keyboard is on.
    pub attention_sel: usize,
    /// The first row the expanded inbox shows (it scrolls to keep the keyboard's row in view),
    /// and where it was drawn this frame (a click outside it closes it).
    pub inbox_scroll: usize,
    /// The welcome screen's repositories and agents found (first run).
    pub onboarding: crate::onboarding::Onboarding,
    pub inbox_rect: Option<egui::Rect>,
    /// What the sidebar's project search holds, and the row of its results the keyboard is on.
    pub project_filter: String,
    pub project_filter_sel: usize,
    /// The keyboard moved the sidebar search's choice: scroll it into view.
    pub project_filter_reveal: bool,
    /// The rows the sidebar's list showed last frame that ↑ ↓ and Enter choose from, in the
    /// order they show (Active first, folded groups left out).
    pub project_filter_rows: Vec<ProjectId>,
    /// Files to close once saved ("Save" when closing a file with unsaved edits; format on save
    /// saves when the server's answer comes), and when that was asked.
    pub close_after_save: Vec<(ProjectId, PathBuf, Instant)>,
    /// Each agent's earlier sessions in a project folder, for Run Agent (`None` while listed).
    pub session_lists: HashMap<SessionKey, Option<Vec<tc_agent::sessions::Session>>>,
    /// Branches and ignored files of a repository, for a new worktree (`None` while read).
    pub worktree_facts: HashMap<PathBuf, Option<crate::worktree::Facts>>,
    /// A dialog to go back to when the one open closes (Run Agent under its worktree setup).
    pub dialog_back: Option<Dialog>,
    /// Run Agent asked for a project's worktree setup (opened over it).
    pub pending_setup: Option<ProjectId>,
    /// Worktrees currently being tested for integration.
    pub testing_merges: HashSet<ProjectId>,
    /// The files not committed in each worktree, as last listed (Merge and Remove name them).
    pub worktree_dirty: HashMap<ProjectId, Vec<String>>,
    /// What the Settings search holds.
    pub settings_search: String,
    /// The Problems panel under the editor, and whether it lists the whole project's.
    pub problems_open: bool,
    pub problems_project: bool,
    /// Where the Run Agent dialog last put an agent (0 new tab, 1 split right, 2 split down).
    pub last_agent_place: usize,
    pub updater: crate::ui::update_ui::Updater,
    pub first_frame: bool,
    /// Terminal tab being dragged (index in the active project).
    pub tab_drag: Option<usize>,
    /// The tab in view before a dragged tab made another one show (to drop beside it): shown
    /// again if the drag ends anywhere but on a pane.
    pub tab_drag_home: Option<usize>,
    /// The tab a dragged tab is held over in the strip, and since when: shown after a moment.
    pub tab_spring: Option<(usize, Instant)>,
    /// Per project, the tab in view and the one in view before it (each by its first pane):
    /// where a dragged open tab goes beside.
    pub tab_history: HashMap<ProjectId, (PaneId, Option<PaneId>)>,
    /// The sidebar's Active group: until when each project stays in it (something ran or
    /// waited there a moment ago).
    pub sidebar_active_until: HashMap<ProjectId, Instant>,
    /// The group as it was when the pointer came over the list: no row moves under it.
    pub sidebar_hold: Option<HashSet<ProjectId>>,
    /// The projects (worktrees aside) in the order the sidebar shows them, for ⌘1–⌘9.
    pub sidebar_order: Vec<ProjectId>,
    /// The sidebar's groups folded away ("active", "idle").
    pub sidebar_folded: HashSet<String>,
    /// Browser panes (their ids are pane ids: they sit in tabs and splits like terminals).
    pub browsers: HashMap<PaneId, crate::browser::Browser>,
    /// Where each browser pane's page was drawn this frame (its web view goes there).
    pub browser_pages: HashMap<PaneId, egui::Rect>,
    /// The browser pane whose page has the keyboard.
    pub browser_focus: Option<PaneId>,
    /// A browser pane whose page is to take the keyboard (it was focused).
    pub browser_focus_request: Option<PaneId>,
    /// When the last Browser page or last Code Editor file was just closed via keyboard: briefly
    /// guards against an accidental extra `⌘W` tap closing the user's running terminal/agent pane.
    pub last_panel_close_at: Option<Instant>,
    /// The window had the keyboard in the last frame (Windows, Linux: a page inside it takes it
    /// back when the window comes to the front again).
    pub window_in_front: bool,
    /// A page's dialog just came up and should take the keyboard (its OK button or field).
    pub dialog_focus: Option<PaneId>,
    /// A page's element picker composer just opened and should take the keyboard.
    pub picker_focus: Option<PaneId>,
    /// Monotonic counter correlating async cropped element-picker screenshots.
    pub picker_seq: u64,
    /// A browser pane whose address field is to take the keyboard (a new, empty one).
    pub browser_edit: Option<PaneId>,
    /// Agents' browser tool calls being carried out (`browser_agent`).
    pub browser_jobs: Vec<crate::browser_agent::Job>,
    /// What the pages answered (by call number), taken in by the jobs.
    pub browser_done: crate::browser_agent::Done,
    pub browser_seq: u64,
    /// The page each agent (by its pane) acts on now: its own, or a page of the user's it uses.
    pub agent_pages: HashMap<PaneId, PaneId>,
    /// Deleting the data of browser profiles that were deleted (`web_profiles`).
    pub web_sweep: crate::web_profiles::Sweep,
    /// When the Browser panel was last shown for an agent's browser call (by its pane): once per
    /// prompt (`show_for_prompt`).
    pub agent_panel_shown: HashMap<PaneId, Instant>,
    /// The agent session (by its pane) that last used the browser there: a new session in the
    /// same terminal hears that its page was left by an earlier one.
    pub agent_page_sessions: HashMap<PaneId, String>,
    /// Pages closed lately, the newest last (Reopen Closed Page).
    pub closed_pages: Vec<crate::browser::ClosedPage>,
    /// Whether memory runs low, and when that was last asked of the system.
    pub mem_low: Option<(Instant, bool)>,
    /// Pane being dragged by its header.
    pub pane_drag: Option<PaneId>,
    /// The editor (its text or find field) had the keyboard in the last frame: ⌘F searches the
    /// file instead of the terminal.
    pub editor_keyboard: bool,
    /// Set while drawing when the editor has the keyboard.
    pub editor_seen: bool,
    /// The panes area of the Focus view and the terminal cell size, as last drawn.
    pub last_body: Option<egui::Rect>,
    /// The Focus view's area below the header, editor included (the same for every project).
    pub last_full_body: Option<egui::Rect>,
    /// The pointer is over a terminal tab (or one is being dragged) this frame.
    pub tabs_hot: bool,
    window_movable: Option<bool>,
    /// The next preset started skips the check that its agent's program is installed (Run
    /// Anyway).
    skip_agent_check: bool,
    pub cell: Option<egui::Vec2>,
    /// How terminals are drawn, worked out once a frame (every Grid tile asks): the frame, the
    /// theme, the style.
    pub term_style_memo: std::cell::Cell<Option<((u64, bool), tc_term::widget::TermStyle<'static>)>>,
    shells_ready_logged: bool,
    /// Frames in a row whose logic, or drawing, panicked (each retry waits longer).
    logic_panics: u32,
    ui_panics: u32,
    /// The pane taking the keyboard in the Grid.
    pub grid_focus: Option<PaneId>,
    /// The tab each Grid tile shows (projects with several tabs), until the Grid is left.
    pub grid_pick: HashMap<ProjectId, GridPick>,
    /// Columns of the Grid (0 = automatic).
    pub grid_columns: u32,
    /// Which projects the Grid shows.
    pub grid_filter: tc_core::model::GridFilter,
    /// Language servers for the editor (IDE features).
    pub lsp: crate::lsp::Lsp,
    /// A buffer change waits to go to its server: look again then.
    pub lsp_repaint_after: Option<Duration>,
    /// When the editor was last on screen (its colouring memory goes after a while without).
    pub editor_seen_at: Instant,
    /// That memory was let go since the editor was last on screen (once per time away).
    editor_released: bool,
    /// Whether winit was last told that Option is Alt (macOS; see `sync_option_as_alt`).
    #[cfg(target_os = "macos")]
    option_as_alt: Option<bool>,
    /// The scheme whose colours the terminals answer OSC 4/10/11 queries with.
    term_scheme: &'static str,
    /// Custom wallpaper texture state (`BackdropMode::Image`).
    pub(crate) backdrop: crate::backdrop::BackdropState,
    /// Last native window backdrop state pushed to the OS window (`mode`, `glass`, `dark`, `chrome_rgb`).
    backdrop_window_key: Option<(tc_core::model::BackdropMode, tc_core::model::GlassStyle, bool, [u8; 3])>,
    /// The scrollback setting the panes were last given.
    scrollback_applied: usize,
    pub editors: HashMap<ProjectId, crate::editor::Editor>,
    pub(crate) inspect: ui::inspect::Inspector,
    pub(crate) gallery: ui::media::Gallery,
    pub(crate) reader: ui::reader::Reader,
    /// The file tree of each project shown so far.
    pub explorers: HashMap<ProjectId, crate::explorer::Explorer>,
    /// Every file of a project (`git ls-files`, else a walk), for the Files filter; listed off
    /// the UI thread, again when older than a minute.
    pub project_files: HashMap<ProjectId, Vec<PathBuf>>,
    /// Counts the file lists received (what Quick Open and the Files filter showed is kept
    /// until a new list comes).
    pub files_rev: u64,
    project_files_at: HashMap<ProjectId, Instant>,
    pub pane_search: Option<PaneSearch>,
    pub review: Option<crate::ui::review::Review>,
    /// Commit History & GitHub/GitLab integration view inside the Code Editor stage.
    pub history: Option<crate::history::History>,
    /// Inline "Ask Agent" composer draft for selected code in the editor.
    pub editor_ask: Option<EditorAskDraft>,
    /// Project-level `[[prompts]]` templates cached from the active project's `.ternarycode.toml`.
    pub repo_prompts: Vec<tc_core::model::PromptTemplate>,
    /// The Review's choices and requests between its parts (top bar, list, diff).
    pub review_split: bool,
    pub review_filter: String,
    pub review_hunk: usize,
    pub review_scroll: bool,
    pub review_close: bool,
    pub review_switch: Option<crate::ui::review::Base>,
    /// Resizable & collapsible panel/sub-pane layout state (never hardcoded fixed sizes).
    pub review_files_width: f32,
    pub review_files_ratio: f32,
    pub review_files_collapsed: bool,
    pub diff_split_ratio: f32,
    pub ship_box_collapsed: bool,
    pub browser_console_ratio: f32,
    pub browser_console_max: bool,
    pub automations_list_w: f32,
    pub inbox_list_w: f32,
    /// Inline review comments per project, sent to the active agent on demand.
    pub diff_comments: HashMap<ProjectId, Vec<crate::ui::review::DiffComment>>,
    /// Active inline comment composer draft `(project, draft)` in Changes.
    pub diff_draft: Option<(ProjectId, crate::ui::review::DiffDraft)>,
    pub diff_comment_seq: u64,
    checkpoint_seq: u64,
    /// Pending confirmation before restoring a checkpoint: `(project, root, target_tree, label)`.
    pub pending_restore: Option<(ProjectId, PathBuf, String, String)>,
    /// Safety snapshot from the last checkpoint restore for 1-click undo: `(project, root, safety_tree, label)`.
    pub last_restore_undo: Option<(ProjectId, PathBuf, String, String)>,
    /// Where each pane was drawn last frame (for overlays).
    pub pane_rects: HashMap<PaneId, egui::Rect>,
    /// Where each terminal was drawn last frame, in the Focus view and in the Grid: files
    /// dropped on one have their paths typed there.
    pub term_rects: Vec<(PaneId, egui::Rect)>,
    /// Where the Code Editor's Files column was drawn last frame (if visible).
    pub files_rect: Option<egui::Rect>,
    /// Visible rows in the Files tree `(target_dir, row_rect)` for drag-and-drop copy into folders.
    pub files_drop_rows: Vec<(PathBuf, egui::Rect)>,
    /// Files are dragged over the window: where they would land if dropped.
    pub drag_over: Option<DropTarget>,
    /// How each pane is drawn this frame (see [`crate::pane::Shown`]).
    pub shown_now: HashMap<PaneId, crate::pane::Shown>,
    watchers: crate::watch::Watchers,
    git_due: HashMap<ProjectId, Instant>,
    git_running: HashSet<ProjectId>,
    git_again: HashSet<ProjectId>,
    /// Projects whose git status waits for one of those running to end (launch: every project
    /// at once would start dozens of git processes beside the shells).
    git_waiting: std::collections::VecDeque<ProjectId>,
    /// Project folders to watch once the first frame is drawn.
    watch_later: Vec<(ProjectId, PathBuf)>,
    conflict_warned: HashMap<ProjectId, Instant>,
    budget_checked: Instant,
    /// Clicked notifications (pane ids), when native notifications are available.
    clicked_rx: Option<Receiver<PaneId>>,
    /// An update is being put in place; the app then restarts in place as the new version.
    updating: bool,
    /// The new version's program, to restart as once this frame's messages are handled.
    pub(crate) restart_to: Option<PathBuf>,
    /// Live runtime health, tokens, and reset timers per multi-account profile ID.
    pub profiles_rt: HashMap<String, crate::profiles::ProfileRuntime>,
    /// Non-secret cached per-account SDK model/effort/mode catalogs for instant zero-delay switches.
    pub profile_sdk_cache: HashMap<String, crate::ade::ProfileSdkCatalog>,
    /// Historical disk sessions per project across default + isolated profile roots.
    pub project_sessions: HashMap<ProjectId, Vec<crate::profiles::ProjectSessionItem>>,
    pub sessions_scan_at: HashMap<ProjectId, Instant>,
    pub sessions_running: HashSet<ProjectId>,
    pub usage_scan_at: Option<Instant>,
    pub usage_focus: Option<PaneId>,
    pub usage_scan_running: bool,
    pub usage_scan_gen: u64,
    pub(crate) codex_poll_at: Option<Instant>,
    pub(crate) codex_polling: std::collections::HashSet<String>,
    pub usage_scan_pending: bool,
    pub agy_quota_scan_gen: u64,
    pub agy_quota_refreshing: bool,
    pub agy_quota_retry_at: Option<Instant>,
    pub agy_quota_fail_streak: u8,
    pub agy_repair_attempted_for: Option<String>,
    pub agy_live_acl_migration_attempted: bool,
    pub pending_agy_pane_handoff: Option<(PaneId, u64, Option<String>, String)>,
    pub pending_agy_rename: Option<tc_core::model::AgentProfile>,
    pub agy_switched_at: Option<std::time::SystemTime>,
    pub agy_login_pending: Option<crate::ade::AgyLoginPending>,
    pub agy_login_probe_at: Option<Instant>,
    pub agy_unauthenticated: HashSet<String>,
    /// Cached deduplicated token totals `(24h_in, 24h_out, win_5h, win_weekly)` updated off-frame.
    pub cached_usage_totals: (u64, u64, u64, u64),
    pub provider_windows: HashMap<AgentKind, (u64, u64)>,
    /// Structured chronological event log (hooks, tools, rate limits, failovers) for the Logs drawer.
    pub agent_logs: std::collections::VecDeque<crate::profiles::AgentLogEntry>,
    /// Active tab in the secondary workspace drawer (`Terminals` | `Logs` | `Problems`).
    pub drawer_tab: tc_core::model::DrawerTab,
    /// Whether the secondary drawer temporarily fills the workspace stage.
    pub drawer_maximized: bool,
    /// Focus / Zen Mode: peripheral panels hidden so the Code Editor fills the window.
    pub zen_mode: bool,
    /// Expandable top-bar Usage & Status telemetry popover.
    pub monitor_popover: bool,
    pub monitor_pill_rect: Option<egui::Rect>,
    /// Syncs `settings.sidebar_width` into egui's left PanelState for one frame after Settings edits it.
    pub sidebar_width_sync: bool,
    /// Tracks whether any mouse button was held on the prior frame so releasing an in-app splitter,
    /// panel, or sidebar drag commits deferred terminal resizes immediately without mid-drag flicker.
    pub was_pointer_down: bool,
    /// Running embedded Mobile Companion HTTP/SSE server (when Phone Pairing is enabled).
    pub companion: Option<crate::companion::CompanionHandle>,
    pub companion_last_push: Instant,
    /// Answers to agents' questions given on the phone, being typed in (`prompt_answer`).
    pub answer_jobs: HashMap<PaneId, crate::prompt_answer::AnswerJob>,
    /// Active add/edit form draft in the Profiles & Accounts view.
    pub profile_draft: Option<crate::ade::ProfileDraft>,
    /// True while a manual Antigravity OS keyring vault operation is running off the UI thread.
    pub agy_vault_busy: bool,
    /// Last workspace view (`Focus` or `Grid`) before opening Profiles / Monitor / Pairing.
    pub prev_view: View,
    /// Search/filter query in the Agent Logs drawer tab.
    pub logs_filter: String,
    /// Scheduled background automations and live run state.
    pub automations: Vec<crate::automations::Automation>,
    pub automations_dirty: bool,
    pub automations_checked_at: Option<Instant>,
    pub active_automation_runs: HashMap<String, crate::automations::ActiveAutomationRun>,
    pub automation_sel: Option<String>,
    pub automation_run_ix: usize,
    pub automation_filter: crate::automations::AutomationFilter,
    pub automation_tab: crate::automations::AutomationDetailTab,
    pub automation_draft: Option<crate::automations::AutomationDraft>,
    pub automation_modal_err: Option<String>,
    pub automation_modal_seq: u64,
    /// In-memory cache for [`App::installed`] so UI draw loops never hit disk every frame.
    installed_cache: std::cell::RefCell<HashMap<AgentKind, Option<InstallRecord>>>,
    pub(crate) installed_rev: std::cell::Cell<u64>,
    /// True while macOS `osascript` admin prompt for CLI install is running off the UI thread.
    pub(crate) cli_installing: bool,
    /// Structured hybrid Agent Chat sessions keyed by `PaneId` (allocated on demand).
    pub chats: HashMap<PaneId, crate::chat::ChatSession>,
    /// Lazily decoded small image thumbnails for Chat attachments (bounded cache).
    pub(crate) chat_thumbs: HashMap<PathBuf, Option<egui::TextureHandle>>,
    /// Active in-Chat image attachment lightbox preview path (closed on `Esc` or backdrop click).
    pub(crate) chat_image_preview: Option<PathBuf>,
    pub(crate) chat_image_preview_tex: Option<ChatImagePreviewTex>,
    /// Active Mid-Turn Switch Confirmation when switching `Terminal -> Chat` while a terminal agent is busy.
    pub term_switch_confirm: Option<(PaneId, tc_chat::TurnState)>,
    /// Panes waiting for their terminal agent turn to finish before auto-switching to Chat mode.
    pub term_switch_queued: HashSet<PaneId>,
    #[cfg(debug_assertions)]
    pub devtest: crate::devtest::Script,
    /// Kept last so `companion`, `hooks`, and all other fields drop before the runtime; shut down
    /// with a bounded timeout in [`App::shutdown_runtime`] so stuck `spawn_blocking` tasks can
    /// never hang process exit.
    rt_shut_down: bool,
    pub rt: std::mem::ManuallyDrop<tokio::runtime::Runtime>,
}

impl App {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        open: Vec<PathBuf>,
        inbox: Option<crate::instance::Inbox>,
    ) -> Self {
        let ctx = &cc.egui_ctx;
        #[cfg(windows)]
        platform::init_window_frame(cc);
        let mut settings: Settings = tc_core::persist::load_json(&paths::settings_file());
        if settings.migrate() {
            let _ = tc_core::persist::save_json(&paths::settings_file(), &settings);
        }
        tc_term::set_translator(crate::i18n::t);
        apply_fonts(ctx, &settings);
        ui::style::sync_settings(ctx, &settings);
        // egui's own Ctrl+= / Ctrl+- / Ctrl+0 would zoom the whole window on Windows and Linux,
        // where those keys belong to the terminal; text size has its own shortcuts.
        ctx.options_mut(|o| o.zoom_with_keyboard = false);

        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("ternarycode-io")
            .enable_all()
            .build()
            .expect("tokio runtime");
        let (tx, rx) = channel();
        let (app_tx, app_rx) = channel();

        // The previous run's terminals and hook socket, when this run is its restart in place
        // (an update): taken over below.
        #[cfg(unix)]
        let mut handoff = crate::handoff::take();
        #[cfg(not(unix))]
        let handoff: Option<()> = None;

        // The hook socket.
        let hook_bin = hook_program();
        let on_hook: std::sync::Arc<dyn Fn(tc_agent::protocol::HookMsg) + Send + Sync> = {
            let tx = tx.clone();
            let ctx = ctx.clone();
            std::sync::Arc::new(move |m| {
                // What changes an agent's status or calls for the user (a question, a turn
                // done, a session started or ended) is drawn at once; "still working" (each
                // tool an agent runs, many a second) shares the next frame.
                let working = AgentKind::from_slug(&m.agent)
                    .and_then(|a| tc_agent::protocol::classify(a, &m.event, m.kind.as_deref()))
                    == Some(tc_core::status::HookSignal::Working);
                let _ = tx.send(UiMsg::Hook(m));
                if working {
                    ctx.request_repaint_after(Duration::from_millis(33));
                } else {
                    ctx.request_repaint();
                }
            })
        };
        let sock = tc_agent::server::socket_path(paths::data_dir());
        #[cfg(unix)]
        let hooks = match handoff.as_mut().and_then(|h| h.hooks.take()) {
            Some(handed) => {
                let tokens = handed.tokens.clone();
                HookServer::adopt(rt.handle(), sock.clone(), handed, on_hook.clone()).ok().or_else(|| {
                    // A new socket, which still takes the hooks of the agents running on.
                    let server = HookServer::start(rt.handle(), sock, on_hook).ok()?;
                    for (pane, token) in tokens {
                        server.keep_token(pane, token);
                    }
                    Some(server)
                })
            }
            None => HookServer::start(rt.handle(), sock, on_hook).ok(),
        };
        #[cfg(not(unix))]
        let hooks = HookServer::start(rt.handle(), sock, on_hook).ok();
        // Agents' browser tool calls (`ternarycode-hook mcp`), answered by the browser panes.
        if let Some(server) = &hooks {
            let tx = tx.clone();
            let ctx = ctx.clone();
            server.answer_calls(std::sync::Arc::new(move |call, reply| {
                let _ = tx.send(UiMsg::Call(call, reply));
                ctx.request_repaint();
            }));
        }
        // Codex's own configuration: its hooks (then none are added per launch) and its own
        // instructions (kept before what TernaryCode tells it).
        let codex_config = std::fs::read_to_string(paths::home_dir().join(".codex/config.toml")).ok();
        let pane_env = hook_bin.pane_env(&paths::integrations_dir(), settings.browser_agents, codex_config.as_deref());
        let per_launch = pane_env.is_ok();
        let mut base_env = pane_env.unwrap_or_default();
        base_env.push(("TERNARYCODE_HOOK".into(), hook_bin.bin.to_string_lossy().into_owned()));
        base_env.push(("TERNARYCODE_TOOLS".into(), "ternarycode tools | ternarycode call <tool> '<json>' | ternarycode hook mcp custom".into()));
        base_env.extend(tc_agent::manual::modes(&settings));
        // Shell integration (OSC 133): scripts in the data folder, activated through the
        // environment only; the user's dotfiles load as usual.
        if settings.shell_integration {
            let dir = paths::shell_dir();
            if tc_agent::shell::install(&dir).is_ok() {
                #[cfg(windows)]
                let shell = tc_term::pty::default_shell().to_string();
                #[cfg(not(windows))]
                let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
                base_env.extend(tc_agent::shell::env(&dir, &shell, |k| std::env::var(k).ok()));
            }
        }
        // `ternarycode` in every pane (the app's own folder on PATH); and in other terminals
        // once it is linked onto the user's PATH (off the UI thread: it asks the login shell).
        if let Some(path) = crate::cli::pane_path() {
            base_env.retain(|(k, _)| k != "PATH");
            base_env.push(("PATH".into(), path.to_string_lossy().into_owned()));
        }
        if !cfg!(test) {
            let _ = std::thread::Builder::new().name("ternarycode-cli".into()).spawn(crate::cli::ensure_installed);
        }
        // Programs that open a browser (`vite --open`, Python, gh) open the page in the project's
        // browser: `$BROWSER` (unless the user set one) and `open https://…` (shell integration).
        #[cfg(unix)]
        if let Some(dir) = hooks.as_ref().and_then(|h| h.path().parent())
            && let Ok(script) = integrate::write_browse_script(dir, &hook_bin)
            && std::env::var_os("BROWSER").is_none()
        {
            base_env.push(("BROWSER".into(), script.to_string_lossy().into_owned()));
        }
        let codex_hooks = !codex_config.as_deref().is_some_and(integrate::codex_has_own_hooks);
        let codex_own_notify = codex_config.as_deref().is_some_and(integrate::codex_has_own_notify);

        // Keep Antigravity CLI's global TernaryCode plugin in sync automatically when `agy` is
        // present on this machine and the user has not opted out, so Antigravity CLI uses
        // TernaryCode's built-in browser out of the box (skipped in tests / isolated data dirs).
        if !cfg!(test)
            && std::env::var_os("TERNARYCODE_DATA_DIR").is_none()
            && settings.browser_agents
            && settings.integrations.get(AgentKind::Antigravity.slug()) != Some(&Integration::Off)
            && hook_bin.bin.exists()
            && let Some(hooks_path) = Self::agent_config_path(AgentKind::Antigravity)
        {
            let home = paths::home_dir();
            let has_agy = home.join(".gemini/antigravity-cli").exists() || home.join(".gemini/config").exists();
            if has_agy && let Ok(record) = integrate::sync_antigravity_plugin(&hook_bin, &hooks_path) {
                let _ = tc_core::persist::save_json(&Self::install_record_path(AgentKind::Antigravity), &record);
                if !settings.integrations.contains_key(AgentKind::Antigravity.slug()) {
                    settings.integrations.insert(AgentKind::Antigravity.slug().into(), Integration::Installed);
                }
            }
        }

        // Devin uses a dedicated server registry rather than a per-run MCP flag. Leave
        // config.json (personal settings and lifecycle hooks) to the explicit Install dialog.
        if !cfg!(test) && std::env::var_os("TERNARYCODE_DATA_DIR").is_none()
            && settings.integration(AgentKind::Devin) != Integration::Off
            && hook_bin.bin.is_file()
            && let Some(config) = Self::agent_config_path(AgentKind::Devin)
            && (config.parent().is_some_and(Path::is_dir) || tc_agent::sessions::devin_executable(&paths::home_dir()).is_some())
            && let Err(err) = Self::sync_devin_mcp(&hook_bin, &config)
        {
            eprintln!("Devin MCP: {err}");
        }

        #[cfg(target_os = "macos")]
        let menu = Some((ui::menu::AppMenu::install(), ui::menu::event_channel(ctx)));

        let mut app = Self {
            ctx: ctx.clone(),
            tx,
            rx,
            app_tx,
            app_rx,
            hooks,
            hook_bin,
            base_env,
            codex_hooks,
            codex_own_notify,
            per_launch,
            scrollback_applied: settings.scrollback,
            settings,
            projects: Vec::new(),
            custom_project_order: false,
            active: None,
            panes: HashMap::new(),
            team: Default::default(),
            next_id: 1,
            view: View::Focus,
            jumps: Jumps::default(),
            dialog: None,
            palette: None,
            attention_open: false,
            inbox_sel: None,
            inbox_ix: 0,
            inbox_filter: Default::default(),
            focus_request: None,
            actions: Vec::new(),
            save_due: None,
            saver: Default::default(),
            saved_workspace: Vec::new(),
            settings_dirty: false,
            divider_dragging: false,
            window_focused: true,
            notified: HashMap::new(),
            badge: 0,
            #[cfg(target_os = "macos")]
            menu,
            instance_rx: inbox.map(|i| i.attach(ctx)),
            allow_close: false,
            toasts: Vec::new(),
            ship: HashMap::new(),
            ship_checks_at: HashMap::new(),
            ship_focus: false,
            attention_sel: 0,
            inbox_scroll: 0,
            onboarding: Default::default(),
            inbox_rect: None,
            project_filter: String::new(),
            project_filter_sel: 0,
            project_filter_reveal: false,
            project_filter_rows: Vec::new(),
            close_after_save: Vec::new(),
            session_lists: HashMap::new(),
            worktree_facts: HashMap::new(),
            dialog_back: None,
            pending_setup: None,
            testing_merges: HashSet::new(),
            worktree_dirty: HashMap::new(),
            settings_search: String::new(),
            problems_open: false,
            problems_project: false,
            last_agent_place: 0,
            updater: Default::default(),
            first_frame: true,
            tab_drag: None,
            tab_drag_home: None,
            tab_spring: None,
            tab_history: HashMap::new(),
            sidebar_active_until: HashMap::new(),
            sidebar_hold: None,
            sidebar_order: Vec::new(),
            sidebar_folded: HashSet::new(),
            browsers: HashMap::new(),
            browser_pages: HashMap::new(),
            browser_focus: None,
            browser_focus_request: None,
            last_panel_close_at: None,
            window_in_front: true,
            dialog_focus: None,
            picker_focus: None,
            picker_seq: 0,
            browser_edit: None,
            browser_jobs: Vec::new(),
            browser_done: Default::default(),
            browser_seq: 0,
            agent_pages: HashMap::new(),
            web_sweep: Default::default(),
            agent_panel_shown: HashMap::new(),
            agent_page_sessions: HashMap::new(),
            closed_pages: Vec::new(),
            mem_low: None,
            pane_drag: None,
            editor_keyboard: false,
            editor_seen: false,
            last_body: None,
            last_full_body: None,
            tabs_hot: false,
            window_movable: None,
            skip_agent_check: false,
            cell: None,
            term_style_memo: std::cell::Cell::new(None),
            shells_ready_logged: false,
            logic_panics: 0,
            ui_panics: 0,
            grid_focus: None,
            grid_pick: HashMap::new(),
            grid_columns: 0,
            grid_filter: tc_core::model::GridFilter::All,
            lsp: crate::lsp::Lsp::default(),
            lsp_repaint_after: None,
            editor_seen_at: Instant::now(),
            editor_released: false,
            #[cfg(target_os = "macos")]
            option_as_alt: None,
            term_scheme: "",
            backdrop: crate::backdrop::BackdropState::default(),
            backdrop_window_key: None,
            editors: HashMap::new(),
            inspect: Default::default(),
            gallery: Default::default(),
            reader: Default::default(),
            project_files: HashMap::new(),
            files_rev: 0,
            project_files_at: HashMap::new(),
            explorers: HashMap::new(),
            pane_search: None,
            review: None,
            history: None,
            editor_ask: None,
            repo_prompts: Vec::new(),
            review_split: false,
            review_filter: String::new(),
            review_hunk: 0,
            review_scroll: false,
            review_close: false,
            review_switch: None,
            review_files_width: 380.0,
            review_files_ratio: 0.0,
            review_files_collapsed: false,
            diff_split_ratio: 0.5,
            ship_box_collapsed: false,
            browser_console_ratio: 0.32,
            browser_console_max: false,
            automations_list_w: 348.0,
            inbox_list_w: 420.0,
            diff_comments: HashMap::new(),
            diff_draft: None,
            diff_comment_seq: 0,
            checkpoint_seq: 0,
            pending_restore: None,
            last_restore_undo: None,
            pane_rects: HashMap::new(),
            term_rects: Vec::new(),
            files_rect: None,
            files_drop_rows: Vec::new(),
            drag_over: None,
            shown_now: HashMap::new(),
            watchers: crate::watch::Watchers::default(),
            git_due: HashMap::new(),
            git_running: HashSet::new(),
            git_again: HashSet::new(),
            git_waiting: std::collections::VecDeque::new(),
            watch_later: Vec::new(),
            conflict_warned: HashMap::new(),
            budget_checked: Instant::now(),
            clicked_rx: None,
            updating: false,
            restart_to: None,
            profiles_rt: HashMap::new(),
            profile_sdk_cache: HashMap::new(),
            project_sessions: HashMap::new(),
            sessions_scan_at: HashMap::new(),
            sessions_running: HashSet::new(),
            usage_scan_at: None,
            usage_focus: None,
            usage_scan_running: false,
            usage_scan_gen: 1,
            codex_poll_at: None,
            codex_polling: Default::default(),
            usage_scan_pending: false,
            agy_quota_scan_gen: 1,
            agy_quota_refreshing: false,
            agy_quota_retry_at: None,
            agy_quota_fail_streak: 0,
            agy_repair_attempted_for: None,
            agy_live_acl_migration_attempted: false,
            pending_agy_pane_handoff: None,
            pending_agy_rename: None,
            agy_switched_at: None,
            agy_login_pending: None,
            agy_login_probe_at: None,
            agy_unauthenticated: HashSet::new(),
            cached_usage_totals: (0, 0, 0, 0),
            provider_windows: HashMap::new(),
            agent_logs: std::collections::VecDeque::with_capacity(64),
            drawer_tab: tc_core::model::DrawerTab::Terminals,
            drawer_maximized: false,
            zen_mode: false,
            monitor_popover: false,
            monitor_pill_rect: None,
            sidebar_width_sync: false,
            was_pointer_down: false,
            companion: None,
            companion_last_push: Instant::now(),
            answer_jobs: HashMap::new(),
            profile_draft: None,
            agy_vault_busy: false,
            prev_view: View::Focus,
            logs_filter: String::new(),
            automations: Self::load_automations(),
            automations_dirty: false,
            automations_checked_at: None,
            active_automation_runs: HashMap::new(),
            automation_sel: None,
            automation_run_ix: 0,
            automation_filter: crate::automations::AutomationFilter::All,
            automation_tab: crate::automations::AutomationDetailTab::Runs,
            automation_draft: None,
            automation_modal_err: None,
            automation_modal_seq: 0,
            installed_cache: std::cell::RefCell::new(HashMap::new()),
            installed_rev: std::cell::Cell::new(0),
            cli_installing: false,
            chats: HashMap::new(),
            chat_thumbs: HashMap::new(),
            chat_image_preview: None,
            chat_image_preview_tex: None,
            term_switch_confirm: None,
            term_switch_queued: HashSet::new(),
            #[cfg(debug_assertions)]
            devtest: crate::devtest::Script::from_env(),
            rt_shut_down: false,
            rt: std::mem::ManuallyDrop::new(rt),
        };
        #[cfg(target_os = "macos")]
        {
            let (tx, rx) = channel();
            if crate::notify_native::init(tx, ctx) {
                app.clicked_rx = Some(rx);
            }
        }
        // A shell handed over by exec still owns a real PTY. Its last hook may
        // identify an agent, but it must not get a second, native chat driver.
        #[cfg(unix)]
        let live_terminals = handoff.as_ref().into_iter().flat_map(|h| h.panes.iter().map(|p| p.id)).collect();
        #[cfg(not(unix))]
        let live_terminals = HashSet::new();
        app.restore(ctx, &live_terminals);
        app.sync_companion_server();
        #[cfg(unix)]
        if let Some(handoff) = handoff {
            app.adopt_panes(ctx, handoff.panes);
        }
        #[cfg(not(unix))]
        let _ = handoff;
        app.load_profile_sdk_cache();
        app.lsp_find_path();
        let read_only = [paths::settings_file(), paths::workspace_file(), paths::automations_file()]
            .into_iter().filter(|path| tc_core::persist::is_protected(path))
            .map(|p| paths::contract_tilde(&p)).collect::<Vec<_>>();
        if !read_only.is_empty() {
            app.dialog = Some(Dialog::Message(t("Saving disabled for this session").into(),
                tf("Could not lock, read or back up these files. Check the data folder and restart before making changes.\n{}", &[&read_only.join("\n")])));
        }
        for path in open {
            app.actions.push(Action::OpenTarget(path.to_string_lossy().into_owned()));
        }
        app
    }

    // ----- spawning ---------------------------------------------------------------------------

    /// What a shell starts with; `pane` registers it with the hook server (none for a pane that
    /// is created asleep: it registers when it wakes).
    pub(crate) fn spawn_ctx<'a>(&'a self, ctx: &'a egui::Context, pane: Option<PaneId>) -> SpawnCtx<'a> {
        let dark = ctx.global_style().visuals.dark_mode;
        let scheme = self.scheme(dark);
        SpawnCtx {
            rt: self.rt.handle(),
            tx: &self.tx,
            ctx,
            env: &self.base_env,
            hook: pane.and_then(|pane| {
                self.hooks.as_ref().map(|h| {
                    (
                        h.path().to_string_lossy().into_owned(),
                        h.register(pane),
                    )
                })
            }),
            scrollback: self.settings.scrollback,
            palette: scheme.into(),
            cursor: cursor_style(self.settings.cursor_shape),
            blink: self.settings.cursor_blink,
            long_command: Duration::from_secs(self.settings.long_command_secs.max(1)),
        }
    }

    pub fn scheme(&self, dark: bool) -> &'static scheme::Scheme {
        let name = if dark {
            &self.settings.scheme_dark
        } else {
            &self.settings.scheme_light
        };
        scheme::find(name, dark)
    }

    pub(crate) fn new_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// The grid pane `pane` gets when `layout` is drawn in the Focus view.
    pub(crate) fn grid_in(&self, layout: &Layout, pane: PaneId) -> tc_term::core::GridSize {
        let body = self.last_body.unwrap_or_else(|| {
            // Before the first frame: the saved window size less the sidebar, bars and header.
            let [_, _, w, h] = self.settings.window.unwrap_or([0.0, 0.0, 1280.0, 800.0]);
            let left = if self.settings.sidebar_hidden { 0.0 } else { self.settings.sidebar_width };
            egui::Rect::from_min_max(
                egui::pos2(left, ui::focus::HEADER_H),
                egui::pos2(w.max(left + 200.0), (h - ui::style::EDGE).max(ui::focus::HEADER_H + 100.0)),
            )
        });
        let (rects, _) = layout.arrange(body);
        let single = rects.len() == 1;
        let rect = rects.iter().find(|(id, _)| *id == pane).map_or(body, |(_, r)| *r);
        let size = self.settings.font_size;
        let cell = self.cell.unwrap_or(egui::vec2(size * 0.6, size * 1.25));
        tc_term::widget::grid_for(ui::focus::term_rect(rect, single), cell)
    }

    /// Gives panes of a project the grid they have in the Focus view (that of its tab in view,
    /// or of all its tabs): after panes were closed, split or moved elsewhere (Ctrl+D in a Grid
    /// tile), and for the panes a Grid tile shows (restored with a size guessed from the saved
    /// window, or last seen in a smaller window). The sizes are worked out as the Focus view
    /// does, so opening the project resizes nothing more. In the Focus view the terminal widget
    /// does this itself.
    pub fn fit_to_focus(&mut self, ctx: &egui::Context, project: ProjectId, tab_in_view: bool) {
        if self.view == View::Focus && self.active == Some(project) {
            return;
        }
        // Not shown in the Focus view since the app started: nothing to measure against.
        let Some(full) = self.last_full_body else { return };
        let (stage, panel) = self.panel_split(project, full);
        let Some(stage) = stage else { return };
        let line_y = stage.top() + ui::focus::TAB_STRIP_H;
        let body = egui::Rect::from_min_max(egui::pos2(stage.left() + 1.0, line_y + 1.0), egui::pos2(stage.right() - 1.0, stage.bottom() - 1.0));
        let cell = tc_term::widget::cell_size(ctx, self.settings.font_size);
        let kept_side = self.panel_of(project).is_some_and(|x| x.side_by_side);
        let Some(p) = self.project(project) else { return };
        let mut sizes = Vec::new();
        let tabs: Vec<&crate::project::Tab> = if tab_in_view { p.tab().into_iter().collect() } else { p.tabs.iter().collect() };
        for tab in tabs {
            // Mirror `focus_view` (`src/ui/focus.rs:506-514`): `stage` already subtracted any
            // right panel, so lay out in `body` without subtracting Browser width a second time.
            let (mut rects, _) = tab.layout.arrange(body);
            let too_narrow = rects.len() > 1
                && panel.is_some()
                && !kept_side
                && rects.iter().any(|(_, r)| tc_term::widget::grid_for(ui::focus::term_rect(*r, false), cell).cols < ui::browser_panel::MIN_COLS);
            if too_narrow {
                (rects, _) = tab.layout.stacked().arrange(body);
            }
            let single = rects.len() == 1;
            for (id, r) in rects {
                sizes.push((id, tc_term::widget::grid_for(ui::focus::term_rect(r, single), cell)));
            }
        }
        self.resize_panes(ctx, sizes);
    }

    /// Gives panes these grid sizes (terminal and PTY); a pane already that size is left alone.
    pub fn resize_panes(&mut self, ctx: &egui::Context, sizes: Vec<(PaneId, tc_term::core::GridSize)>) {
        let cell = tc_term::widget::cell_size(ctx, self.settings.font_size);
        for (id, size) in sizes {
            self.resize_terminal(ctx, id, size, cell);
        }
    }

    pub(crate) fn resize_terminal(&mut self, ctx: &egui::Context, id: PaneId, size: tc_term::core::GridSize, cell: egui::Vec2) {
        let Some(pane) = self.panes.get_mut(&id).filter(|p| p.mode == tc_core::model::PaneMode::Terminal) else { return };
        let now = {
            use tc_term::alacritty_terminal::grid::Dimensions;
            let term = pane.shared.term.lock();
            tc_term::core::GridSize { cols: term.columns(), rows: term.screen_lines() }
        };
        if now != size {
            let ppp = ctx.pixels_per_point();
            let cell_px = ((cell.x * ppp).round(), (cell.y * ppp).round());
            tc_term::core::resize(&pane.shared, size, cell_px.0, cell_px.1);
            pane.resize_pty(size, size.cols as u32 * cell_px.0 as u32, size.rows as u32 * cell_px.1 as u32);
        }
    }

    /// Back from the Grid: every project's panes take their Focus size again, so switching
    /// projects in the Focus view never resizes a terminal.
    fn fit_all_to_focus(&mut self, ctx: &egui::Context) {
        let ids: Vec<ProjectId> = self.projects.iter().map(|p| p.id).collect();
        for id in ids {
            self.fit_to_focus(ctx, id, false);
        }
    }

    /// Every way into the Focus view: from the Grid, the panes get their Focus size back (Gate
    /// C) and the Grid's keyboard tile is forgotten. Set `active` first (its panes are sized as
    /// they are drawn).
    /// Projects are listed by name (sidebar, Grid, ⌘1–⌘9): one order, the same every time,
    /// whatever was added or renamed last.
    /// Worktrees follow their project, by name.
    /// Orders projects in the workspace: alphabetically by name unless the user explicitly
    /// reordered them via Move Up/Down, always keeping each project's worktrees beneath it.
    pub fn sort_projects(&mut self) {
        let order = {
            let items: Vec<_> = self.projects.iter().map(|p| (p.id, p.parent, p.name.as_str(), p.path.as_path())).collect();
            if self.custom_project_order {
                crate::project::list_order(&items)
            } else {
                crate::project::list_order_by_name(&items)
            }
        };
        let mut old: Vec<Option<Project>> = std::mem::take(&mut self.projects).into_iter().map(Some).collect();
        self.projects = order.into_iter().filter_map(|i| old[i].take()).collect();
    }

    /// Sorts all root projects and worktrees alphabetically (natural case-insensitive order),
    /// resetting any manual Move Up/Down override.
    pub fn sort_projects_by_name(&mut self) {
        self.custom_project_order = false;
        self.sort_projects();
    }

    /// A project's place among the projects (worktrees aside), for ⌘1–⌘9: as the sidebar shows
    /// them (Active first), or in the list's order while the sidebar is hidden.
    pub fn top_index(&self, id: ProjectId) -> Option<usize> {
        self.top_order().iter().position(|p| *p == id)
    }

    /// Whether a root project is currently listed under the sidebar's Active group.
    pub fn is_sidebar_active(&self, id: ProjectId) -> bool {
        match &self.sidebar_hold {
            Some(held) => held.contains(&id),
            None => self.sidebar_active_until.contains_key(&id),
        }
    }

    /// The projects (worktrees aside) in the sidebar's order (Active first, then Idle), the one
    /// ⌘1–9 count in. Falls back to `self.projects` order before the sidebar has drawn.
    pub fn top_order(&self) -> Vec<ProjectId> {
        let roots: Vec<ProjectId> = self
            .projects
            .iter()
            .filter(|p| !p.is_worktree() || p.parent.and_then(|x| self.project(x)).is_none())
            .map(|p| p.id)
            .collect();
        if !self.sidebar_order.is_empty() && self.sidebar_order.len() == roots.len() && self.sidebar_order.iter().all(|id| roots.contains(id)) {
            return self.sidebar_order.clone();
        }
        roots
    }

    /// Moves a project one place up or down within its sidebar group (Active or Idle).
    pub fn move_project(&mut self, id: ProjectId, up: bool) {
        let in_active = self.is_sidebar_active(id);
        let group: Vec<ProjectId> = self
            .top_order()
            .into_iter()
            .filter(|pid| self.is_sidebar_active(*pid) == in_active)
            .collect();
        let Some(at) = group.iter().position(|x| *x == id) else { return };
        let other = if up { at.checked_sub(1) } else { (at + 1 < group.len()).then_some(at + 1) };
        let Some(other) = other.map(|k| group[k]) else { return };
        let (Some(a), Some(b)) = (self.projects.iter().position(|x| x.id == id), self.projects.iter().position(|x| x.id == other)) else { return };
        self.custom_project_order = true;
        self.projects.swap(a, b);
        self.sort_projects();
        if let (Some(sa), Some(sb)) = (self.sidebar_order.iter().position(|x| *x == id), self.sidebar_order.iter().position(|x| *x == other)) {
            self.sidebar_order.swap(sa, sb);
        }
        self.mark_dirty();
    }

    pub(crate) fn show_focus(&mut self) {
        if std::mem::replace(&mut self.view, View::Focus) == View::Grid {
            let ctx = self.ctx.clone();
            self.fit_all_to_focus(&ctx);
        }
        self.grid_focus = None;
        // The tiles choose again next time (a tab picked by hand is held only in the Grid).
        self.grid_pick.clear();
    }

    pub(crate) fn new_pane(&mut self, ctx: &egui::Context, project: ProjectId, cwd: PathBuf, size: tc_term::core::GridSize) -> PaneId {
        let id = self.new_id();
        let pane = Pane::new(id, project, cwd, size, &self.spawn_ctx(ctx, Some(id)), true);
        self.panes.insert(id, pane);
        id
    }

    /// Starts the shell of a pane restored asleep (shown, or about to be typed into).
    pub fn wake(&mut self, ctx: &egui::Context, id: PaneId) {
        if self.panes.get(&id).is_some_and(|p| p.mode != tc_core::model::PaneMode::Chat && p.dormant()) {
            self.restart_shell(ctx, id);
        }
    }

    // ----- workspace --------------------------------------------------------------------------

    fn restore(&mut self, ctx: &egui::Context, live_terminals: &HashSet<PaneId>) {
        let ws: Workspace = tc_core::persist::load_json(&paths::workspace_file());
        self.team.usage = ws.worker_usage.clone();
        self.next_id = ws.next_id.max(1);
        self.view = ws.view;
        self.grid_columns = ws.grid_columns;
        self.grid_filter = ws.filter();
        self.sidebar_folded = ws.sidebar_folded.iter().cloned().collect();
        for p in &ws.projects {
            self.next_id = self.next_id.max(p.id + 1);
            for pane in &p.panes {
                self.next_id = self.next_id.max(pane.id + 1);
            }
        }
        let valid_profiles = self.effective_profiles();
        let mut owners: HashMap<_, std::collections::HashSet<_>> = HashMap::new();
        for p in &ws.projects {
            owners.entry(p.parent.unwrap_or(p.id)).or_default().extend(p.panes.iter()
                .filter(|a| a.worker.is_none() && a.branch.is_none() && a.browser.is_none()).map(|a| a.id));
        }
        let none = std::collections::HashSet::new();
        for saved in ws.projects {
            let mut project = Project::from_save(&saved);
            project.active_profile = project
                .active_profile
                .filter(|id| valid_profiles.iter().any(|p| p.id == *id));
            // A worktree deleted outside TernaryCode says so in the sidebar.
            project.missing = !saved.path.is_dir();
            let pane_info: HashMap<PaneId, PaneSave> =
                saved.panes.iter().map(|p| (p.id, p.clone())).collect();
            // Pages older versions kept in tabs go to the Browser panel.
            let restored = crate::project::take_out_pages(&saved.tabs, saved.active_tab, |id| pane_info.get(&id).is_some_and(|i| i.browser.is_some()));
            for (layout, tab) in restored.tabs {
                for id in layout.panes() {
                    let info = pane_info.get(&id).cloned().unwrap_or_default();
                    let cwd = info.cwd.clone().unwrap_or_else(|| saved.path.clone());
                    let size = self.grid_in(&layout, id);
                    // Asleep: a shell starts when the pane is first shown (or typed into).
                    let mut pane = Pane::new(id, saved.id, cwd, size, &self.spawn_ctx(ctx, None), false);
                    pane.title = info.title.clone();
                    pane.branch = info.branch.filter(|_| info.worker.is_none());
                    pane.preset = info.preset.clone();
                    pane.active_profile = info.profile.clone().filter(|id| {
                        info.agent.is_none_or(crate::profiles::supports_profile)
                            && valid_profiles
                                .iter()
                                .any(|p| p.id == *id && info.agent.is_none_or(|a| p.agent == a))
                    });
                    // Upgrade old AI tabs in place. Preserve the exact session and worker
                    // relationship, never resume the provider's unrelated "last" session.
                    let saved = info.chat.as_ref().filter(|_| info.mode == tc_core::model::PaneMode::Chat);
                    if !live_terminals.contains(&id)
                        && let Some(agent) = saved.and_then(|s| s.agent).or(info.agent)
                            .or_else(|| info.worker.as_ref().map(|w| w.provider))
                        && (info.mode == tc_core::model::PaneMode::Chat || !info.keep_terminal && tc_chat::supported(agent))
                    {
                        pane.mode = tc_core::model::PaneMode::Chat;
                        pane.first_task.clone_from(&info.prompt_title);
                        pane.resume = None;
                        pane.last_agent = Some(agent);
                        pane.tracker.agent = Some(agent);
                        pane.agent_session = saved.and_then(|s| s.session_id.clone()).or_else(|| info.session_id.clone());
                        let mut chat = crate::chat::ChatSession::new(agent, saved, pane.agent_session.clone());
                        if saved.is_none() {
                            chat.mode = self.default_chat_mode_for(agent);
                            if let Some(w) = &info.worker {
                                let (model, effort) = crate::model_catalog::chat_selection(agent, w.model.as_deref(), w.effort.as_deref());
                                chat.model = model.map(str::to_owned);
                                chat.effort = effort.map(str::to_owned);
                            }
                        }
                        chat.needs_rehydrate = chat.session_id.is_some();
                        // A removed or disabled account must never silently fall through to a different login.
                        if !tc_chat::supported(agent) {
                            chat.last_error = Some(t("This saved provider has no native chat driver.").into());
                        } else if info.profile.as_ref().is_some_and(|id| !valid_profiles.iter()
                            .any(|p| &p.id == id && p.agent == agent && p.enabled)) {
                            pane.active_profile.clone_from(&info.profile);
                            chat.last_error = Some(t("This account is unavailable. Select another account.").into());
                        }
                        self.chats.insert(id, chat);
                    } else if !live_terminals.contains(&id) && info.mode.is_terminal() {
                        pane.agent_session = info.session_id.filter(|s| tc_agent::sessions::valid_session_id(s));
                        pane.last_agent = info.agent;
                        if let Some(agent) = info.agent.filter(|a| tc_chat::supported(*a))
                            && let Some(session) = pane.agent_session.clone()
                            && info.worker.is_none()
                        {
                            pane.resume = Some((agent, session));
                        }
                    }
                    self.panes.insert(id, pane);
                }
                let focused = if layout.contains(tab.focused) {
                    tab.focused
                } else {
                    layout.panes()[0]
                };
                project.tabs.push(Tab {
                    layout,
                    focused,
                    title: tab.title.clone(),
                    zoomed: None,
                });
            }
            if project.tabs.is_empty() {
                let id = self.new_id();
                let size = self.grid_in(&Layout::Pane(id), id);
                let pane = Pane::new(id, project.id, project.path.clone(), size, &self.spawn_ctx(ctx, None), false);
                self.panes.insert(id, pane);
                project.tabs.push(Tab {
                    layout: Layout::Pane(id),
                    focused: id,
                    title: None,
                    zoomed: None,
                });
            }
            project.active_tab = restored.active.min(project.tabs.len() - 1);
            self.team.restore(&project, &pane_info, project.parent.and_then(|id| owners.get(&id)).unwrap_or(&none), self.settings.delegation.recover);
            // Keep the old workspace format on disk, but don't mount a child as a tab.
            // Preserve unusual legacy splits and shell-owned workers as-is.
            let mut focus = project.tabs[project.active_tab].focused;
            project.tabs.retain(|tab| {
                let Layout::Pane(id) = tab.layout else { return true };
                let Some(parent) = self.team.link(id).map(|w| w.parent) else { return true };
                if !pane_info.contains_key(&parent) || !self.chats.contains_key(&parent) || !self.chats.contains_key(&id) { return true; }
                self.team.hide_worker(id, self.chats[&parent].agents.completed_report(id));
                if focus == id { focus = parent; }
                false
            });
            project.active_tab = project.tab_of(focus).unwrap_or(0);
            self.restore_branch_links(&project);
            // The panel's pages, asleep until shown: those saved in it (in its order), then those
            // taken out of tabs.
            let mut pages: Vec<PaneId> = saved.panes.iter().filter(|p| p.browser.is_some() && !restored.pages.contains(&p.id)).map(|p| p.id).collect();
            pages.extend(restored.pages.iter().copied());
            // An agent's page whose terminal is not there any more is not brought back.
            pages.retain(|id| pane_info.get(id).and_then(|i| i.browser_owner).is_none_or(|o| self.panes.contains_key(&o)));
            for id in &pages {
                let info = pane_info.get(id).cloned().unwrap_or_default();
                let mut b = crate::browser::Browser::new(*id, saved.id, info.browser.as_deref().unwrap_or_default());
                b.owner = info.browser_owner;
                self.browsers.insert(*id, b);
            }
            if !project.panel.front.is_some_and(|f| pages.contains(&f)) {
                project.panel.front = restored.pages.last().or(pages.first()).copied();
            }
            project.panel.open |= restored.page_in_view;
            project.panel.pages = pages;
            project.panel.open &= !project.panel.pages.is_empty();
            if project.panel.open {
                if saved.editor_width > 0.0 {
                    let ed = crate::editor::Editor {
                        width: saved.editor_width.clamp(0.40, 0.85),
                        ..Default::default()
                    };
                    self.editors.insert(project.id, ed);
                }
            } else {
                self.ensure_editor_for_project(project.id, saved.editor_width);
            }
            // Watched once the window is up (starting a watcher waits for it to run).
            self.watch_later.push((project.id, project.path.clone()));
            self.projects.push(project);
        }
        // Alphabetical by name unless the user explicitly reordered with Move Up/Down.
        self.custom_project_order = ws.custom_order;
        self.sort_projects();
        self.active = ws
            .active
            .filter(|a| self.projects.iter().any(|p| p.id == *a))
            .or_else(|| self.projects.first().map(|p| p.id));
        self.focus_request = self.current_pane();
        // Git for every project, the open one first (a few at a time: see `refresh_git`).
        let ids: Vec<ProjectId> = self.active.into_iter().chain(self.projects.iter().map(|p| p.id).filter(|id| Some(*id) != self.active)).collect();
        for id in ids {
            self.refresh_git(id);
        }
    }

    pub fn workspace(&self) -> Workspace {
        let secrets = self.known_profile_secrets();
        Workspace {
            worker_usage: self.team.usage.clone(),
            version: WORKSPACE_VERSION,
            projects: self
                .projects
                .iter()
                .map(|p| {
                    // Its terminals, then its Browser panel's pages (in the panel's order).
                    let hidden: Vec<_> = p.panes().into_iter().flat_map(|parent| self.team.children(parent))
                        .filter(|&id| self.team.inline(id)).collect();
                    let mut panes: Vec<PaneSave> = p
                        .panes()
                        .into_iter().chain(hidden.iter().copied())
                        .filter_map(|id| self.panes.get(&id))
                        .map(|pane| PaneSave {
                            id: pane.id,
                            worker: self.team.link(pane.id).cloned(),
                            worker_job: self.team.checkpoint(pane.id, &secrets),
                            branch: pane.branch,
                            session_id: pane.agent_session.clone().filter(|s| tc_agent::sessions::valid_session_id(s)),
                            cwd: Some(pane.cwd.clone()),
                            title: pane.title.clone(),
                            prompt_title: pane.first_task.clone().filter(|_| pane.mode == tc_core::model::PaneMode::Chat),
                            agent: pane.last_agent,
                            preset: pane.preset.clone(),
                            profile: pane.active_profile.clone(),
                            mode: pane.mode,
                            keep_terminal: pane.mode.is_terminal() && pane.last_agent.is_some()
                                && (pane.preset.is_some() || self.team.link(pane.id).is_some()
                                    || pane.last_agent.is_some_and(|a| !tc_chat::supported(a))),
                            chat: self.save_chat_with_timeline(pane.id, &secrets),
                            ..Default::default()
                        })
                        .collect();
                    panes.extend(p.panel.pages.iter().filter_map(|id| self.browsers.get(id)).map(|b| PaneSave {
                        id: b.id,
                        browser: Some(b.url.clone()),
                        browser_owner: b.owner,
                        ..Default::default()
                    }));
                    let mut saved = p.save(panes);
                    saved.tabs.extend(hidden.into_iter().map(|id| tc_core::model::TabSave {
                        layout: tc_core::model::SavedLayout::Pane(id), focused: id, title: None,
                    }));
                    saved.editor_width = self.editors.get(&p.id).map_or(0.0, |e| e.width);
                    saved
                })
                .collect(),
            active: self.active,
            view: if crate::ade::is_management_view(self.view) || matches!(self.view, View::Inbox | View::Automations) { View::Focus } else { self.view },
            grid_columns: self.grid_columns,
            grid_active_only: self.grid_filter == tc_core::model::GridFilter::Active,
            grid_filter: Some(self.grid_filter),
            next_id: self.next_id,
            sidebar_folded: {
                let mut v: Vec<String> = self.sidebar_folded.iter().cloned().collect();
                v.sort();
                v
            },
            custom_order: self.custom_project_order,
        }
    }

    /// Persist a recoverable job's dispatch before giving the driver any work.
    pub(crate) fn persist_dispatch(&mut self) -> bool {
        self.save_now();
        self.saver.flush();
        self.saver.written(&paths::workspace_file())
    }

    pub fn mark_dirty(&mut self) {
        // Trailing-edge debounce so continuous drags/edits don't serialize JSON mid-gesture.
        self.save_due = Some(Instant::now() + Duration::from_millis(800));
    }

    /// Saves the workspace (and settings, when changed) off the UI thread; an unchanged
    /// workspace is not written again.
    pub fn save_now(&mut self) {
        self.save_due = None;
        // Made again at every save and compared with what was written last: much of what the
        // workspace holds changes without anyone asking for a save (a shell's folder, the page
        // in front, a page's address) and is kept with the next save, at the latest at quit.
        if let Ok(data) = serde_json::to_vec_pretty(&self.workspace())
            && data != self.saved_workspace
        {
            self.saver.queue(&self.rt, paths::workspace_file(), data.clone());
            self.saved_workspace = data;
        }
        if self.settings_dirty {
            self.settings_dirty = false;
            let long = Duration::from_secs(self.settings.long_command_secs.max(1));
            for p in self.panes.values_mut() {
                p.tracker.long_command = long;
            }
            // A new scrollback length is every pane's (the budget trims those out of view
            // again when it must).
            if self.settings.scrollback != self.scrollback_applied {
                let (lines, blink) = (self.settings.scrollback, self.settings.cursor_blink);
                self.scrollback_applied = lines;
                for p in self.panes.values_mut() {
                    p.scrollback_limit = lines;
                    tc_term::core::limit_scrollback(&p.shared, lines, cursor_style(self.settings.cursor_shape), blink);
                }
            }
            if let Ok(data) = serde_json::to_vec_pretty(&self.settings) {
                self.saver.queue(&self.rt, paths::settings_file(), data);
            }
        }
        self.save_automations_if_dirty();
    }

    /// Keeps the window's place and size for the next start (not while it is full screen,
    /// zoomed or minimized: the size to come back to is the ordinary one).
    fn remember_window(&mut self, ctx: &egui::Context) {
        let (outer, inner, special) = ctx.input(|i| {
            let v = i.viewport();
            let special = v.fullscreen.unwrap_or(false) || v.maximized.unwrap_or(false) || v.minimized.unwrap_or(false);
            (v.outer_rect, v.inner_rect, special)
        });
        let (Some(outer), Some(inner)) = (outer, inner) else { return };
        if special || inner.width() < 200.0 || inner.height() < 150.0 {
            return;
        }
        let now = [outer.min.x.round(), outer.min.y.round(), inner.width().round(), inner.height().round()];
        if self.settings.window != Some(now) {
            self.settings.window = Some(now);
            self.settings_changed();
        }
    }

    /// Saves now and waits for the writes (quitting).
    fn save_and_wait(&mut self) {
        self.save_now();
        self.saver.flush();
    }

    pub fn settings_changed(&mut self) {
        self.settings_dirty = true;
        self.save_due = Some(Instant::now() + Duration::from_millis(800));
    }

    pub fn initialize_git(&mut self, ctx: &egui::Context, id: ProjectId, folder: PathBuf) {
        if !self.project(id).is_some_and(|p| p.path == folder && !p.missing && p.git.is_none() && p.worktree.is_none()) {
            return;
        }
        self.dispatch(ctx, Action::SelectProject(id));
        let (tx, ctx) = (self.app_tx.clone(), self.ctx.clone());
        self.rt.spawn_blocking(move || {
            let result = tc_git::init_project(&folder, &paths::home_dir());
            let _ = tx.send(AppMsg::GitInitialized(id, folder, result));
            ctx.request_repaint();
        });
    }

    /// Refreshes a project's git summary off the UI thread. One `git status` per project runs
    /// at a time: asking while one runs repeats it once when it is done (big repositories can
    /// take longer than the changes that ask for it).
    pub fn refresh_git(&mut self, id: ProjectId) {
        if self.git_running.contains(&id) {
            self.git_again.insert(id);
            return;
        }
        if self.git_running.len() >= GIT_AT_ONCE {
            if !self.git_waiting.contains(&id) {
                self.git_waiting.push_back(id);
            }
            return;
        }
        let Some((path, worktree)) = self.project(id).map(|p| (p.path.clone(), p.worktree.clone())) else {
            return;
        };
        self.git_running.insert(id);
        let tx = self.app_tx.clone();
        let ctx = self.ctx.clone();
        self.rt.spawn_blocking(move || {
            let kind = crate::project::Kind::detect(&path);
            let mut info = crate::project::git_info(&path);
            if let (Some(info), Some(wt)) = (info.as_mut(), &worktree) {
                crate::worktree::branch_state(&path, wt, info);
            }
            let _ = tx.send(AppMsg::Git(id, info, kind));
            ctx.request_repaint();
        });
        // A merge in a project moves its worktrees' bases: they are looked at again too.
        let kids: Vec<ProjectId> = self.projects.iter().filter(|p| p.parent == Some(id)).map(|p| p.id).collect();
        for kid in kids {
            self.refresh_git(kid);
        }
    }

    // ----- lookups ----------------------------------------------------------------------------

    pub fn project(&self, id: ProjectId) -> Option<&Project> {
        self.projects.iter().find(|p| p.id == id)
    }

    pub(crate) fn project_mut(&mut self, id: ProjectId) -> Option<&mut Project> {
        self.projects.iter_mut().find(|p| p.id == id)
    }

    pub fn active_project(&self) -> Option<&Project> {
        self.active.and_then(|id| self.project(id))
    }

    pub fn current_pane(&self) -> Option<PaneId> {
        self.active_project().and_then(Project::current_pane)
    }

    /// The pane commands act on: in the Grid, the tile being typed into; else the focused pane
    /// of the open project.
    pub fn target_pane(&self) -> Option<PaneId> {
        match self.view {
            View::Grid => self.grid_focus,
            View::Focus => self.current_pane(),
            View::Inbox | View::Automations | View::Profiles | View::Monitor | View::Pairing => None,
        }
    }

    /// The pane "this pane" commands act on (split, find, where ⌘J starts from): the target
    /// pane, else (in the Grid with no tile typed into) the open project's focused pane.
    pub(crate) fn command_pane(&self) -> Option<PaneId> {
        self.target_pane().or_else(|| self.current_pane())
    }

    /// The pane commands act on, when it is a shell nobody has used yet (Run Agent uses it).
    pub fn fresh_command_pane(&self) -> Option<PaneId> {
        self.command_pane().filter(|id| self.panes.get(id).is_some_and(Pane::is_fresh))
    }

    /// The pane commands act on, when an agent can start in it (Run Agent's "This Tab").
    pub fn idle_command_pane(&self) -> Option<PaneId> {
        self.command_pane().filter(|id| self.team.link(*id).is_none() && self.panes.get(id).is_some_and(Pane::takes_agent))
    }

    /// Same as [`idle_command_pane`], also including an idle shell adopted across an app update
    /// (respawned cleanly in-place when explicitly chosen in the Run Agent dialog).
    pub fn run_dialog_idle_pane(&self) -> Option<PaneId> {
        self.command_pane().filter(|id| self.team.link(*id).is_none() && self.panes.get(id).is_some_and(Pane::takes_agent_with_respawn))
    }

    /// The project "this project" commands act on (new tab, agents): the command pane's (a
    /// Grid tile's project is not made the open one).
    pub(crate) fn command_project(&self) -> Option<ProjectId> {
        self.command_pane().and_then(|id| self.panes.get(&id)).map(|p| p.project).or(self.active)
    }

    fn is_terminal_widget(&self, id: egui::Id) -> bool {
        self.panes.keys().any(|p| tc_term::widget::pane_widget_id(*p) == id)
    }

    fn is_files_tree_widget(&self, id: egui::Id) -> bool {
        self.projects.iter().any(|p| ui::explorer_ui::files_tree_focus_id(p.id) == id)
    }

    /// A terminal pane currently owns egui keyboard focus.
    fn terminal_focused(&self, ctx: &egui::Context) -> bool {
        ctx.memory(|m| m.focused()).is_some_and(|id| self.is_terminal_widget(id))
    }

    fn is_chat_widget(&self, id: egui::Id) -> bool {
        self.chats.keys().any(|p| {
            id == egui::Id::new(("chat-composer", *p)) || id == egui::Id::new(("chat-search-input", *p))
        })
    }

    /// A Chat composer or search field currently owns egui keyboard focus.
    fn chat_focused(&self, ctx: &egui::Context) -> bool {
        ctx.memory(|m| m.focused()).is_some_and(|id| self.is_chat_widget(id))
    }

    /// A widget other than a terminal pane or the Files tree has the keyboard (a text field, the
    /// editor, a document/sheet viewer, a diff view).
    fn text_field_focused(&self, ctx: &egui::Context) -> bool {
        ctx.memory(|m| m.focused())
            .is_some_and(|id| !self.is_terminal_widget(id) && !self.is_files_tree_widget(id))
    }

    /// The editor's text has the keyboard.
    fn editor_has_keyboard(&self, ctx: &egui::Context) -> bool {
        let Some(pid) = self.active else { return false };
        let on_file = self.project(pid).is_some_and(|p| matches!(p.stage_view, crate::project::StageView::File(_)))
            || (self.panel_expanded(pid) && self.panel_tab(pid) == Some(ui::panel::PanelTab::Files));
        if !on_file {
            return false;
        }
        let Some(path) = self.editors.get(&pid).and_then(|e| e.file()).map(|f| f.path.clone()) else {
            return false;
        };
        ctx.memory(|m| m.focused()) == Some(egui::Id::new(("editor-text", path)))
    }

    /// The browser page that currently owns keyboard focus — either its web view (`browser_focus`)
    /// or its address / find bar in the active project's Browser panel.
    fn browser_focused_page(&self, ctx: &egui::Context) -> Option<PaneId> {
        if let Some(id) = self.browser_focus.filter(|id| self.browsers.contains_key(id)) {
            return Some(id);
        }
        let focused = ctx.memory(|m| m.focused())?;
        let shown = self.active.and_then(|p| self.panel_page(p))?;
        if focused == egui::Id::new(("browser-address", shown))
            || focused == egui::Id::new(("browser-find", shown))
            || focused == egui::Id::new(("browser-pick-note", shown))
        {
            return Some(shown);
        }
        None
    }

    /// Native chats accept context without a foreground process. Only a verified
    /// interactive agent may receive a generated prompt in a terminal.
    pub(crate) fn accepts_agent_context(&self, id: PaneId) -> bool {
        if self.team.read_only(id) { return false; }
        let Some(pane) = self.panes.get(&id) else { return false };
        if pane.mode == tc_core::model::PaneMode::Chat {
            return self.chats.get(&id).is_some_and(|c| tc_chat::supported(c.agent));
        }
        self.terminal_prompt_target(id).is_some()
    }

    fn terminal_prompt_target(&self, id: PaneId) -> Option<(AgentKind, i32)> {
        let pane = self.panes.get(&id)?;
        let kind = pane.tracker.agent.or_else(|| self.team.link(id).map(|l| l.provider)).or(pane.last_agent)?;
        Some((kind, pane.agent_input_group(kind).ok()?))
    }

    /// Route context from other panels independently of the user's draft.
    /// Explicit insertion without submit may still paste text into a shell.
    pub(crate) fn send_prompt_to_pane(&mut self, ctx: &egui::Context, target: PaneId, text: &str, submit: bool) -> bool {
        if text.trim().is_empty() || !self.panes.contains_key(&target) || self.team.read_only(target) {
            return false;
        }
        // Pure Chat UI panes receive prompts directly in the composer or dispatch/queue them live.
        if self.pane_mode(target) == tc_core::model::PaneMode::Chat {
            self.ensure_chat_session(target);
            if submit {
                if !self.submit_chat_context(target, text) { return false; }
            } else if let Some(chat) = self.chats.get_mut(&target) {
                if !chat.composer_text.is_empty() && !chat.composer_text.ends_with('\n') {
                    chat.composer_text.push('\n');
                }
                chat.composer_text.push_str(text);
                chat.focus_composer = true;
                chat.cursor_to_end = true;
            }
            self.release_page_keyboard();
            self.focus_pane(target);
            self.ensure_terminals_visible();
            self.focus_request = Some(target);
            ctx.request_repaint();
            return true;
        }
        let recipient = if submit {
            let Some(recipient) = self.terminal_prompt_target(target) else { return false };
            Some(recipient)
        } else {
            self.wake(ctx, target);
            None
        };
        let Some(p) = self.panes.get_mut(&target).filter(|p| p.alive()) else { return false };
        let bytes = tc_term::widget::paste_bytes(&p.shared, text);
        p.input(bytes);
        if let Some((agent, group)) = recipient {
            let generation = p.generation;
            let input_seq = p.input_seq;
            let tx = self.app_tx.clone();
            let ctx_c = ctx.clone();
            self.rt.spawn(async move {
                tokio::time::sleep(Duration::from_millis(220)).await;
                let _ = tx.send(AppMsg::DelayedSubmit(target, generation, input_seq, agent, group));
                ctx_c.request_repaint();
            });
        }
        self.release_page_keyboard();
        self.show_focus();
        self.ensure_terminals_visible();
        self.focus_request = Some(target);
        true
    }

    /// Closes file `index` in `project`'s Code Editor. When `refocus_editor` is true (keyboard
    /// close), hands keyboard focus to the surviving active file so repeated `⌘W` keeps closing
    /// editor tabs; when the last file closes, returns Center Stage to Terminal with a brief guard.
    fn close_editor_file(&mut self, ctx: &egui::Context, project: ProjectId, index: usize, refocus_editor: bool) {
        let (closed_path, next) = {
            let Some(e) = self.editors.get_mut(&project) else { return };
            if index >= e.files.len() {
                return;
            }
            let closed_path = e.files[index].path.clone();
            e.close(index);
            let next = e.file().map(|f| (f.path.clone(), f.doc.is_some()));
            (closed_path, next)
        };
        let mut returned_to_terminal = false;
        if let Some(p) = self.project_mut(project)
            && p.stage_view == crate::project::StageView::File(closed_path)
        {
            if let Some((ref next_path, _)) = next {
                p.stage_view = crate::project::StageView::File(next_path.clone());
            } else {
                p.stage_view = crate::project::StageView::Terminal;
                returned_to_terminal = true;
            }
        }
        if !refocus_editor {
            if returned_to_terminal {
                self.editor_keyboard = false;
                self.focus_request = self.current_pane();
            }
            return;
        }
        if let Some((path, is_doc)) = next {
            let fid = if is_doc {
                egui::Id::new(("doc-view", project))
            } else {
                egui::Id::new(("editor-text", path))
            };
            ctx.memory_mut(|m| m.request_focus(fid));
            self.editor_keyboard = true;
            self.editor_seen = true;
        } else {
            self.editor_keyboard = false;
            self.focus_request = self.current_pane();
            self.last_panel_close_at = Some(Instant::now());
        }
    }

    /// True when any modal overlay or popover covers the workspace stage and should own Escape/keys.
    pub fn overlay_open(&self) -> bool {
        self.dialog.is_some()
            || self.chat_image_preview.is_some()
            || self.automation_draft.is_some()
            || self.palette.is_some()
            || self.attention_open
            || self.monitor_popover
            || self.updater.dialog_open
    }

    /// Exits Zen Mode, un-expands a full-width right panel, and ensures terminals are visible.
    pub fn ensure_terminals_visible(&mut self) {
        self.exit_zen_mode();
        if let Some(pid) = self.active
            && let Some(p) = self.project_mut(pid)
        {
            p.panel.max = false;
            if !p.stage_split {
                p.stage_view = crate::project::StageView::Terminal;
                p.prune_inactive_stage_tools();
            }
        }
        self.settings.drawer_open = true;
        self.drawer_tab = tc_core::model::DrawerTab::Terminals;
    }

    /// The pane the user is looking at: the focused pane of the visible project, while the
    /// window is active, no overlay covers it, and the terminal panel is actually on screen.
    fn looking_at(&self) -> Option<PaneId> {
        if !self.window_focused || self.overlay_open() || self.review_full() || self.browser_focus.is_some() {
            return None;
        }
        match self.view {
            View::Focus => {
                let pid = self.active?;
                if !self.zen_mode && self.panel_expanded(pid) {
                    return None;
                }
                if self.project(pid).is_some_and(|p| p.stage_view != crate::project::StageView::Terminal && !p.stage_split) {
                    return None;
                }
                self.current_pane()
            }
            View::Grid => self.grid_focus,
            View::Inbox | View::Automations | View::Profiles | View::Monitor | View::Pairing => None,
        }
    }

    /// The agent's earlier sessions in `path`: listed in the background the first time they are
    /// asked for (until the Run Agent dialog opens again). `None` while they are being listed.
    pub fn sessions(&mut self, agent: AgentKind, path: &Path, roots: tc_agent::sessions::Roots) -> Option<&[tc_agent::sessions::Session]> {
        let key = (agent, path.to_path_buf(), roots);
        if !self.session_lists.contains_key(&key) {
            self.session_lists.insert(key.clone(), None);
            let (tx, ctx, lookup) = (self.app_tx.clone(), self.ctx.clone(), key.clone());
            self.rt.spawn_blocking(move || {
                let list = tc_agent::sessions::list(agent, &lookup.1, &lookup.2, 100);
                let _ = tx.send(AppMsg::Sessions(Box::new(lookup), list));
                ctx.request_repaint();
            });
        }
        self.session_lists.get(&key).and_then(|x| x.as_deref())
    }

    /// Asks the local servers panes named whether they answer (a connection to their port on
    /// this machine, IPv4 or IPv6: Vite on Node listens on `::1` only), off the UI thread, every
    /// few seconds while any is listed.
    fn probe_servers(&mut self, ctx: &egui::Context, now: Instant) {
        for pane in self.panes.values_mut() {
            let Some(due) = pane.servers_probe_at else { continue };
            if due > now {
                continue;
            }
            pane.servers_probe_at = Some(now + crate::pane::SERVER_PROBE_EVERY);
            let (id, ports): (PaneId, Vec<u16>) = (pane.id, pane.servers.iter().map(|s| s.port).collect());
            let (tx, ctx) = (self.app_tx.clone(), ctx.clone());
            self.rt.spawn_blocking(move || {
                for port in ports {
                    let answers = [std::net::IpAddr::from([127, 0, 0, 1]), std::net::IpAddr::from(std::net::Ipv6Addr::LOCALHOST)]
                        .into_iter()
                        .any(|ip| std::net::TcpStream::connect_timeout(&(ip, port).into(), Duration::from_millis(150)).is_ok());
                    let _ = tx.send(AppMsg::ServerProbe(id, port, answers));
                }
                ctx.request_repaint();
            });
        }
        if let Some(due) = self.panes.values().filter_map(|p| p.servers_probe_at).min() {
            ctx.request_repaint_after(due.saturating_duration_since(now));
        }
    }

    /// Reads, off the UI thread, what the agents call the conversations in panes that are due
    /// (`Pane::title_due`): the name their own list of conversations to resume shows.
    fn read_session_titles(&mut self, ctx: &egui::Context, now: Instant) {
        let due: Vec<PaneId> = self.panes.values().filter(|p| p.title_due.is_some_and(|d| d <= now)).map(|p| p.id).collect();
        for id in due {
            // The agent, or the one it was started as (a resumed session is named before its
            // agent shows: Codex tells nothing until its first turn ends).
            let agent = self.pane_agent(id);
            let Some(p) = self.panes.get_mut(&id) else { continue };
            p.title_due = None;
            let Some(agent) = agent else { continue };
            let session = p.agent_session.clone();
            let resolve_continue = session.is_none() && p.resolve_continue_session;
            if session.is_none() && !resolve_continue {
                continue;
            }
            p.resolve_continue_session = false;
            let (cwd, profile_id) = (p.cwd.clone(), p.active_profile.clone());
            let generation = p.generation;
            let group = if resolve_continue { p.agent_foreground_group(agent) } else { None };
            let profile = profile_id.as_deref().and_then(|id| self.profile_by_id(id));
            let roots = crate::profiles::session_roots(profile.as_ref(), &paths::home_dir(), paths::data_dir());
            let (tx, ctx) = (self.app_tx.clone(), ctx.clone());
            self.rt.spawn_blocking(move || {
                if let Some(session) = session {
                    let title = tc_agent::sessions::title(agent, &cwd, &roots, &session);
                    let _ = tx.send(AppMsg::SessionTitle(id, session, title));
                } else if let Some(group) = group
                    && let Some(found) = tc_agent::sessions::latest_for_workspace(agent, &cwd, &roots)
                {
                    let _ = tx.send(AppMsg::ResolvedSession {
                        pane: id, generation, agent, group, cwd, profile_id, session: found.id, title: found.title,
                    });
                }
                ctx.request_repaint();
            });
        }
        if let Some(due) = self.panes.values().filter_map(|p| p.title_due).min() {
            ctx.request_repaint_after(due.saturating_duration_since(now));
        }
    }

    /// The local servers of a project's panes that answer, in pane order: the pane and its
    /// server.
    pub fn project_servers(&self, project: ProjectId) -> Vec<(PaneId, crate::pane::Server)> {
        let mut v: Vec<(PaneId, crate::pane::Server)> = self
            .panes
            .values()
            .filter(|p| p.project == project)
            .flat_map(|p| p.live_servers().map(|s| (p.id, s.clone())))
            .collect();
        v.sort_by_key(|(id, s)| (*id, s.port));
        v
    }

    /// The agent running in `pane` without TernaryCode's hooks, where none are on their way:
    /// typed by hand while nothing is installed for it. Its status can only read "Active", so
    /// it never says when it needs the user. Counted after a few seconds in the foreground (a
    /// hook may still be coming), and not for agents whose hooks are turned off.
    pub fn unconnected(&self, pane: &Pane) -> Option<AgentKind> {
        let t = &pane.tracker;
        let tc_core::status::Foreground::Program { agent: Some(agent), .. } = &t.fg else {
            return None;
        };
        let agent = *agent;
        if t.hooks_active || t.fg_for(Instant::now()) < UNCONNECTED_AFTER {
            return None;
        }
        if matches!(agent, AgentKind::Custom) {
            return None;
        }
        // Installed hooks, or flags a preset added for this run: they are expected (an agent
        // started before Install needs a restart; Install's message says so).
        let expected = match self.settings.integration(agent) {
            Integration::Off | Integration::Installed => true,
            Integration::PerLaunch => pane.preset.is_some() && matches!(agent, AgentKind::Claude | AgentKind::Codex),
        };
        (!expected).then_some(agent)
    }

    /// Every pane with an agent that is not connected, in pane order.
    pub fn unconnected_agents(&self) -> Vec<(PaneId, AgentKind)> {
        let mut v: Vec<(PaneId, AgentKind)> = self.panes.values().filter_map(|p| self.unconnected(p).map(|a| (p.id, a))).collect();
        v.sort_by_key(|x| x.0);
        v
    }

    /// What "not connected" means, naming the panes.
    pub fn unconnected_tip(&self, agents: &[(PaneId, AgentKind)]) -> String {
        let names: Vec<String> = agents
            .iter()
            .filter_map(|(id, a)| {
                let pane = self.panes.get(id)?;
                let project = self.project_label(pane.project);
                Some(format!("{project} · {}", a.label()))
            })
            .collect();
        tf(
            "Not connected: {}.\nTernaryCode can't tell when they need you: they were started without its hooks. Connect installs the hooks (you see the change first); then restart those agents.",
            &[&names.join(", ")],
        )
    }

    pub fn attention_queue(&self) -> Vec<Entry> {
        let mut q: Vec<Entry> = self
            .panes
            .values()
            .filter(|p| !self.team.inline(p.id) && p.tracker.wants_attention())
            .map(|p| Entry {
                pane: p.id,
                status: p.tracker.status,
                since: p.tracker.since,
            })
            .collect();
        attention::order(&mut q);
        q
    }

    /// The most urgent status among a project's panes: in the attention queue's order (the
    /// sidebar and ⌘J agree), then a pane at work.
    pub fn project_status(&self, project: &Project) -> Option<(Status, bool)> {
        let rank = |s: Status| match (s.priority(), s) {
            (Some(p), _) => Some((0, p)),
            (None, Status::Running) => Some((1, 0)),
            (None, Status::Unknown) => Some((1, 1)),
            _ => None,
        };
        project
            .panes()
            .iter()
            .filter_map(|id| self.panes.get(id))
            .map(|p| (p.tracker.status, p.tracker.wants_attention()))
            .filter(|(s, _)| rank(*s).is_some())
            .min_by_key(|(s, attention)| (!attention, rank(*s)))
    }

    // ----- focus ------------------------------------------------------------------------------

    fn reveal_sidebar_project(&mut self, id: ProjectId) {
        let parent = self.project(id).and_then(|p| p.parent);
        if let Some(pr) = self.project_mut(id) { pr.folded = false; }
        if let Some(pr) = parent.and_then(|id| self.project_mut(id)) { pr.folded = false; }
    }

    pub fn focus_pane(&mut self, pane: PaneId) {
        let pane = if self.team.inline(pane) && let Some(link) = self.team.link(pane) {
            if let Some(chat) = self.chats.get_mut(&link.parent) {
                chat.agents.selected = Some(format!("worker-{pane}"));
            }
            link.parent
        } else { pane };
        if let Some(fid) = self.ctx.memory(|m| m.focused())
            && self.is_files_tree_widget(fid)
        {
            self.ctx.memory_mut(|m| m.surrender_focus(fid));
        }
        self.ctx.plugin::<egui::text_selection::LabelSelectionState>().lock().clear_selection();
        // A page: its project's Browser panel shows it, and it takes the keyboard.
        if let Some(project) = self.browsers.get(&pane).map(|b| b.project) {
            self.active = Some(project);
            self.show_page(project, pane);
            self.show_focus();
            self.focus_request = Some(pane);
            self.mark_dirty();
            return;
        }
        let Some(project) = self.panes.get(&pane).map(|p| p.project) else {
            return;
        };
        self.last_panel_close_at = None;
        self.reveal_sidebar_project(project);
        // A direct jump from the manager should reveal the whole source path.
        let mut cursor = pane;
        while let Some(source) = self.session_parent(cursor) {
            self.sidebar_folded.remove(&format!("session:{source}"));
            cursor = source;
        }
        if let Some(p) = self.project_mut(project)
            && let Some(tab) = p.tab_of(pane)
        {
            p.active_tab = tab;
            p.tabs[tab].focused = pane;
            if p.tabs[tab].zoomed.is_some_and(|visible| visible != pane) {
                p.tabs[tab].zoomed = None;
            }
        }
        self.active = Some(project);
        self.show_focus();
        self.ensure_terminals_visible();
        self.focus_request = Some(pane);
        // A terminal takes the keyboard from a page that had it.
        if self.panes.contains_key(&pane) {
            self.release_page_keyboard();
        }
        self.mark_dirty();
    }

    // ----- messages ---------------------------------------------------------------------------

    fn process_messages(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        let mut git_refresh = Vec::new();
        let mut ended = Vec::new();
        // The agent a pane would offer to resume changed: saved soon, so a crash keeps it.
        let mut resume_changed = false;
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                UiMsg::Pane(id, generation, event) => {
                    // An earlier shell of the pane is not its terminal's any more.
                    let mut finish_agy_login: Option<String> = None;
                    if let Some(pane) = self.panes.get_mut(&id).filter(|p| p.generation == generation) {
                        let was_program = !matches!(pane.tracker.fg, tc_core::status::Foreground::Shell);
                        let exited = matches!(event, tc_term::pty::SessionEvent::Exited(_));
                        let output = matches!(event, tc_term::pty::SessionEvent::Output(_));
                        pane.on_session_event(event, now);
                        // A program copied through the terminal (vim, tmux, an agent over SSH):
                        // onto the clipboard, unless that was turned off (then dropped).
                        if output
                            && let Some(text) = pane.take_copy()
                            && self.settings.program_copy
                        {
                            ctx.copy_text(text);
                        }
                        if was_program && pane.exit.is_some() {
                            git_refresh.push(pane.project);
                        }
                        if exited && pane.switch_launch.is_none() && pane.ended_by_user(now) {
                            ended.push(id);
                        }
                        if let Some(pending) = self.agy_login_pending.as_mut()
                            && pending.pane_id == Some((id, generation))
                        {
                            if !matches!(
                                pane.tracker.fg,
                                tc_core::status::Foreground::Shell | tc_core::status::Foreground::Gone
                            ) {
                                pending.saw_program = true;
                            }
                            let returned_to_shell = (was_program || pending.saw_program)
                                && matches!(
                                    pane.tracker.fg,
                                    tc_core::status::Foreground::Shell | tc_core::status::Foreground::Gone
                                );
                            if !pending.finalizing
                                && !pending.exit_finalize_started
                                && (returned_to_shell || exited)
                            {
                                pending.finalizing = true;
                                pending.exit_finalize_started = true;
                                finish_agy_login = Some(pending.profile_id.clone());
                            }
                        }
                    }
                    if let Some(profile_id) = finish_agy_login {
                        self.finalize_agy_profile_login(ctx, &profile_id, true);
                    }
                }
                UiMsg::Call(call, reply) if call.call.starts_with("agent_") => self.team_call(ctx, call, reply),
                UiMsg::Call(call, reply) => self.browser_call(call, reply),
                UiMsg::Hook(mut msg) => {
                    // The server accepted the hook before a close or account switch. Its
                    // queued message must not update the replacement terminal.
                    if !msg.token.is_empty() && !self.panes.get(&msg.pane)
                        .is_some_and(|p| p.hook_env.as_ref().is_some_and(|(_, token)| *token == msg.token))
                    {
                        continue;
                    }
                    let mut log_info: Option<(ProjectId, Option<String>, crate::profiles::LogLevel, String)> = None;
                    let mut clear_prof_for_pane: Option<PaneId> = None;
                    let hook_agent = AgentKind::from_slug(&msg.agent);
                    let hook_signal = hook_agent
                        .and_then(|a| tc_agent::protocol::classify(a, &msg.event, msg.kind.as_deref()));
                    let failed = hook_signal == Some(tc_core::status::HookSignal::TurnFailed);
                    let opencode = hook_agent == Some(AgentKind::OpenCode);
                    if opencode && failed {
                        // Older hook binaries can still send a raw event type as `kind`.
                        if !matches!(msg.kind.as_deref(), Some("authentication" | "forbidden" | "billing" | "rate_limit"
                            | "not_found" | "service" | "cancelled" | "context"))
                        {
                            msg.kind = Some("provider".into());
                        }
                        msg.message = Some(tc_agent::protocol::opencode_failure(msg.kind.as_deref()).into());
                    }
                    let turn_done = failed || hook_signal == Some(tc_core::status::HookSignal::TurnDone)
                        || matches!(msg.event.as_str(), "Stop" | "AfterAgent" | "session.idle")
                        || msg.kind.as_deref() == Some("agent-turn-complete");
                    if opencode && turn_done && !failed && self.panes.get(&msg.pane)
                        .is_some_and(|p| matches!(p.tracker.status, Status::Failed(_)) && p.agent_session == msg.session)
                    {
                        continue;
                    }
                    // Antigravity repeats PreInvocation after each tool result,
                    // including agent_report. That is still the same user turn.
                    let turn_start = hook_signal == Some(tc_core::status::HookSignal::Working)
                        && (matches!(msg.event.as_str(), "UserPromptSubmit" | "BeforeAgent")
                            || (msg.event == "PreInvocation" || opencode && msg.kind.as_deref() == Some("busy"))
                                && self.panes.get(&msg.pane).is_some_and(|p| p.tracker.status != Status::Running));
                    let session_end = matches!(msg.event.as_str(), "SessionEnd" | "session.end")
                        || hook_signal == Some(tc_core::status::HookSignal::SessionEnd);
                    if self.panes.get(&msg.pane).is_some_and(|p| {
                        (p.switch_launch.is_some() && p.has_pending_command())
                            || (p.limit_ignore_until.is_some_and(|u| now < u) && p.last_agent.is_some()
                                && p.last_agent != hook_agent)
                    }) {
                        // A late hook from the old CLI must never rebind a switching pane.
                        continue;
                    }
                    let session_start = matches!(msg.event.as_str(), "SessionStart" | "start");
                    let tool_progress = matches!(msg.event.as_str(), "PreToolUse" | "PostToolUse" | "PostInvocation");
                    let stop_limit = msg.message.as_deref().filter(|_| turn_done && !(opencode && failed)).and_then(crate::profiles::detect_rate_limit);
                    let mut live_done_session: Option<String> = None;
                    let mut want_turn_before: Option<(PaneId, ProjectId)> = None;
                    let mut want_turn_checkpoint: Option<(PaneId, ProjectId, AgentKind, String, Option<String>)> = None;
                    let mut is_chat_pane = false;
                    if let Some(pane) = self.panes.get_mut(&msg.pane) {
                        is_chat_pane = pane.mode == tc_core::model::PaneMode::Chat;
                        // In Pure Chat mode, structured `tc-chat` events own `tracker.status`,
                        // `agent_session`, and turn checkpoints. Hooks still run their in-process
                        // `PreToolUse` browser guard and `SessionStart` guide, and we still record
                        // agent logs and clear stale profile cooldowns here without clobbering state.
                        if is_chat_pane {
                            if tool_progress || session_start || (turn_done && stop_limit.is_none() && pane.rate_limit.is_none()) {
                                clear_prof_for_pane = Some(msg.pane);
                            }
                            if msg.event == "PreToolUse"
                                && let Some(detail) = msg.message.as_deref().or(msg.kind.as_deref())
                            {
                                log_info = Some((
                                    pane.project,
                                    pane.active_profile.clone(),
                                    crate::profiles::LogLevel::Tool,
                                    format!("{} · {detail}", pane.label()),
                                ));
                            }
                        } else {
                            pane.on_hook(&msg, now);
                            if turn_done || session_end {
                                live_done_session = pane.agent_session.clone();
                            }
                            if turn_start || (hook_signal == Some(tc_core::status::HookSignal::Working)
                                && pane.turn_before_tree.is_none() && !pane.turn_before_pending)
                            {
                                want_turn_before = Some((msg.pane, pane.project));
                            }
                            // A session can start even when billing will reject the first turn.
                            // Check that exception on the resolved profile before clearing it.
                            if tool_progress || session_start || (turn_done && !failed && stop_limit.is_none() && pane.rate_limit.is_none()) {
                                clear_prof_for_pane = Some(msg.pane);
                            }
                            if turn_done {
                                git_refresh.push(pane.project);
                                let cp_agent = hook_agent.or(pane.tracker.agent).or(pane.last_agent).unwrap_or(AgentKind::Custom);
                                let cp_label: String = pane
                                    .task
                                    .as_deref()
                                    .or(msg.prompt.as_deref())
                                    .unwrap_or("")
                                    .lines()
                                    .next()
                                    .unwrap_or("")
                                    .trim()
                                    .chars()
                                    .take(60)
                                    .collect();
                                let before = pane.turn_before_tree.take();
                                pane.turn_before_pending = false;
                                want_turn_checkpoint = Some((msg.pane, pane.project, cp_agent, cp_label, before));
                                log_info = Some((
                                    pane.project,
                                    pane.active_profile.clone(),
                                    crate::profiles::LogLevel::Info,
                                    format!("{} finished turn", pane.label()),
                                ));
                            } else if msg.event == "PermissionRequest" || msg.event == "Notification" {
                                let detail = pane.tracker.message.clone().unwrap_or_else(|| msg.event.clone());
                                log_info = Some((
                                    pane.project,
                                    pane.active_profile.clone(),
                                    crate::profiles::LogLevel::Warn,
                                    format!("{} asks: {detail}", pane.label()),
                                ));
                            } else if msg.event == "PreToolUse"
                                && let Some(detail) = msg.message.as_deref().or(msg.kind.as_deref())
                            {
                                log_info = Some((
                                    pane.project,
                                    pane.active_profile.clone(),
                                    crate::profiles::LogLevel::Tool,
                                    format!("{} · {detail}", pane.label()),
                                ));
                            }
                        }
                    }
                    if let Some((pane_id, proj_id)) = want_turn_before {
                        self.spawn_turn_before_snapshot(pane_id, proj_id);
                    }
                    if let Some((pane_id, proj_id, cp_agent, cp_label, before)) = want_turn_checkpoint {
                        self.spawn_turn_checkpoint(pane_id, proj_id, cp_agent, cp_label, before);
                    }
                    // Successful work can clear a stale cooldown on the active account.
                    if let Some(pid) = clear_prof_for_pane {
                        let profiles = self.effective_profiles();
                        let prof_id = self.panes.get(&pid).and_then(|p| {
                            p.tracker
                                .agent
                                .or(p.last_agent)
                                .and_then(|a| self.resolved_pane_profile_id(p, a, &profiles))
                        });
                        if let Some(prof_id) = prof_id
                            && self.profiles_rt.get(&prof_id).is_some_and(|rt| {
                                !(session_start && rt.workspace_out_of_credits()) && matches!(
                                    rt.state,
                                    crate::profiles::ProfileState::RateLimited
                                        | crate::profiles::ProfileState::Cooldown
                                )
                            })
                        {
                            self.clear_profile_rate_limit(&prof_id, now);
                        }
                    }
                    if session_start || session_end {
                        self.request_usage_refresh(now);
                    }
                    if (session_start || turn_done || session_end)
                        && let Some(proj) = self.panes.get(&msg.pane).map(|p| p.project)
                    {
                        self.invalidate_project_session_cache(proj);
                        self.request_project_sessions_refresh(proj, Duration::from_secs(2));
                    }
                    if turn_start {
                        self.team.started(msg.pane);
                    }
                    if !is_chat_pane && (turn_done || session_end) {
                        if let Some(hit) = stop_limit {
                            // A Stop hook may be the only visible limit signal in a background PTY.
                            if self.panes.get(&msg.pane).is_some_and(|p| p.rate_limit.is_none()
                                && (p.limit_ignore_until.is_none_or(|t| now >= t)
                                    || (!p.limit_wait_new_turn && p.last_agent == hook_agent && p.tracker.hooks_active))) {
                                self.handle_rate_limit(ctx, msg.pane, hit);
                            }
                        } else if turn_done {
                            let error = if opencode { msg.kind.as_deref() } else { None };
                            self.team.turn_ended(msg.pane, failed.then_some(error.unwrap_or("provider")));
                        }
                        self.on_live_automation_turn_done(msg.pane, msg.message.clone(), live_done_session);
                    }
                    if let Some((proj, prof, lvl, text)) = log_info {
                        self.push_agent_log(lvl, Some(proj), Some(msg.pane), prof, text);
                        if turn_done {
                            self.request_usage_refresh(now);
                        }
                        self.push_companion_now();
                    }
                }
            }
        }
        // File events, merged per project (an agent writing a file sends several).
        let mut files_changed: HashMap<ProjectId, Vec<PathBuf>> = HashMap::new();
        let mut companion_dirty = false;
        while let Ok(msg) = self.app_rx.try_recv() {
            match msg {
                AppMsg::DoneStats(pane, since, stats) => {
                    if let Some(x) = self.panes.get_mut(&pane)
                        && x.done_stats.as_ref().is_some_and(|(at, _)| *at == since)
                    {
                        x.done_stats = Some((since, Some(stats.unwrap_or((0, 0, 0)))));
                    }
                }
                AppMsg::LineMarks(path, key, marks) => {
                    for e in self.editors.values_mut() {
                        for f in e.files.iter_mut().filter(|f| f.path == path && f.marks_key.as_deref() == Some(key.as_str())) {
                            f.marks = marks.clone();
                        }
                    }
                }
                // (Listed for a project removed since: dropped.)
                AppMsg::ProjectFiles(id, _) if self.project(id).is_none() => {}
                AppMsg::ProjectFiles(id, files) => {
                    self.files_rev += 1;
                    self.project_files.insert(id, files.clone());
                    if self.active == Some(id)
                        && let Some(pal) = self.palette.as_mut().filter(|p| p.mode == PaletteMode::Files && p.loading)
                    {
                        pal.files = files;
                        pal.loading = false;
                    }
                }
                AppMsg::GitInitialized(id, folder, result) => {
                    if self.project(id).is_some_and(|p| p.path == folder) {
                        self.refresh_git(id);
                        match result {
                            Ok(()) => {
                                self.worktree_facts.remove(&folder);
                                if self.active == Some(id) {
                                    self.open_review(None);
                                    self.ship_load(id);
                                } else {
                                    self.toast(t("Git initialized. Review the files in Changes before making your first commit.").into());
                                }
                            }
                            Err(e) => self.toast_err(tf("Could not initialize Git. {}", &[&e])),
                        }
                    }
                }
                AppMsg::Git(id, info, kind) => {
                    if let Some(p) = self.project_mut(id) {
                        p.git = info.map(std::sync::Arc::new);
                        p.git_rev = p.git_rev.wrapping_add(1);
                        p.kind = kind;
                    }
                    self.offer_merged_removal(id);
                    self.ship_git_changed(id);
                    self.history_git_changed(id);
                    self.git_running.remove(&id);
                    if self.git_again.remove(&id) {
                        self.refresh_git(id);
                    }
                    while self.git_running.len() < GIT_AT_ONCE
                        && let Some(next) = self.git_waiting.pop_front()
                    {
                        self.refresh_git(next);
                    }
                }
                AppMsg::WorktreeFacts(dir, facts) => {
                    self.worktree_facts.insert(dir, Some(facts));
                }
                AppMsg::WorktreeMade(made) => self.on_worktree_made(ctx, *made),
                AppMsg::WorktreeDirty(id, files) => {
                    match files {
                        Ok(files) => { self.worktree_dirty.insert(id, files); }
                        Err(e) => {
                            self.worktree_dirty.remove(&id);
                            self.toast_err(tf("Could not read Git status: {}", &[&e]));
                        }
                    }
                }
                AppMsg::CheckMergeSession(id,target,reply) => {
                    let ready = self.testing_merges.contains(&id) && self.merge_destination(id).is_some_and(|p| p.id == target)
                        && !self.worktree_has_drafts(id) && !self.worktree_has_drafts(target);
                    let _ = reply.send(ready);
                }
                AppMsg::TestedMerge(id,cleanup,result) => self.tested_merge_finished(id,cleanup,result),
                AppMsg::MergeChecked(id, result) => match result {
                    Ok((base, head)) => self.merge_checked(ctx, id, &base, &head),
                    Err(e) => self.toast_err(tf("Merge stopped · {}", &[&e])),
                },
                AppMsg::WorktreeCommittedForMerge(id, result) => {
                    self.on_worktree_committed_for_merge(ctx, id, result);
                }
                AppMsg::UpdateInstalled(result) => {
                    self.updating = false;
                    match result {
                        Ok(exe) => self.restart_to = Some(exe),
                        Err(crate::update::Outcome::Failed(e)) => {
                            self.dialog = Some(Dialog::Message(
                                t("Software Update").to_string(),
                                tf("The update could not be installed: {}", &[&e]),
                            ));
                        }
                        // The administrator password was not given: nothing changed.
                        Err(_) => {}
                    }
                }
                AppMsg::WorktreeRemoved(id, name, result, branch_error) => {
                    if let Err(e) = result {
                        self.toast_err(tf("The worktree {} was not removed: {}", &[&name, &e]));
                    } else {
                        if self.worktree_has_drafts(id) {
                            if let Some(p) = self.project_mut(id) { p.missing = true; }
                            self.toast_err(t("Worktree removed. Save your open drafts before closing the project.").into());
                        } else if self.project(id).is_some() {
                            self.remove_project(id);
                        }
                        if let Some(e) = branch_error {
                            self.toast_err(tf("Worktree removed. Branch kept: {}", &[&e]));
                        }
                    }
                }
                AppMsg::Files(id, paths) => files_changed.entry(id).or_default().extend(paths),
                AppMsg::Lsp(key, generation, msg) => self.lsp_message(key, generation, msg),
                AppMsg::LspPath(path) => self.lsp_path_found(ctx, path),
                AppMsg::Ship(msg) => self.on_ship_msg(msg),
                AppMsg::History(msg) => self.on_history_msg(msg),
                AppMsg::Sessions(key, list) => {
                    if let Some(slot @ None) = self.session_lists.get_mut(&*key) { *slot = Some(list); }
                }
                AppMsg::ServerProbe(pane, port, answers) => {
                    if let Some(p) = self.panes.get_mut(&pane) {
                        p.probed(port, answers);
                    }
                }
                AppMsg::SessionTitle(pane, session, title) => {
                    if let Some(p) = self.panes.get_mut(&pane).filter(|p| p.agent_session.as_deref() == Some(session.as_str()))
                        && title.is_some()
                        && p.session_title != title
                    {
                        p.session_title = title;
                        companion_dirty = true;
                    }
                }
                AppMsg::ResolvedSession { pane, generation, agent, group, cwd, profile_id, session, title } => {
                    if let Some(p) = self.panes.get_mut(&pane)
                        && p.alive() && p.generation == generation && p.cwd == cwd && p.active_profile == profile_id
                        && p.agent_session.is_none() && p.agent_foreground_group(agent) == Some(group)
                    {
                        p.agent_session = Some(session);
                        p.session_title.get_or_insert(title);
                        companion_dirty = true;
                    }
                }
                AppMsg::Review(msg) => self.on_review_msg(msg),
                AppMsg::Snapshot(pane, agent, result) => {
                    if let Some(p) = self.panes.get_mut(&pane) {
                        p.snapshot_pending = false;
                        if let Ok(s) = result {
                            p.run_snapshot = Some((s.tree, now, agent));
                        }
                    }
                }
                AppMsg::ProfileTest(id, request, mut res) => {
                    if !matches!(self.profiles_rt.get(&id).and_then(|r| r.connection.as_ref()),
                        Some(crate::profiles::ConnectionTest::Testing(active)) if *active == request)
                    {
                        continue;
                    }
                    if let Some(prof) = self.profile_by_id(&id) {
                        if prof.agent == AgentKind::Antigravity
                            && res.is_ok()
                            && (self.agy_unauthenticated.contains(&id)
                                || (!self.is_agy_profile_active(&id) && !self.is_agy_profile_saved(&id)))
                        {
                            res = Err("`agy` found, but this account is not signed in — click Sign in".into());
                        }
                        let rt = self.profiles_rt.entry(id).or_default();
                        rt.connection = Some(match res {
                            Ok(msg) => crate::profiles::ConnectionTest::Ok(msg),
                            Err(err) => {
                                rt.last_error = Some(err.clone());
                                crate::profiles::ConnectionTest::Err(err)
                            }
                        });
                    }
                }
                AppMsg::AgyVault(outcome) => {
                    self.handle_agy_vault_outcome(ctx, outcome);
                    companion_dirty = true;
                }
                AppMsg::AgyLoginEmailDetected { profile_id } => {
                    if let Some(pending) = self.agy_login_pending.as_mut()
                        && pending.profile_id == profile_id
                        && !pending.finalizing
                    {
                        pending.finalizing = true;
                        self.finalize_agy_profile_login(ctx, &profile_id, false);
                    }
                }
                AppMsg::CodexLimits(result) => self.receive_codex_usage(*result, now),
                AppMsg::ProfileUsages(scan_gen, reports) => {
                    self.usage_scan_running = false;
                    if scan_gen != self.usage_scan_gen {
                        self.usage_scan_at = None;
                        ctx.request_repaint();
                        continue;
                    }
                    let active_agy = self.active_agy_profile_id();
                    let valid = self.effective_profiles();
                    let mut auto_clear_limits: Vec<String> = Vec::new();
                    let mut cached_meta_changed = false;
                    for (id, mut report) in reports {
                        if let Some(prof_agent) = valid.iter().find(|p| p.id == id).map(|p| p.agent) {
                            // Never let an in-flight pre-switch scan overwrite the newly active
                            // Antigravity account's quota or email.
                            if prof_agent == AgentKind::Antigravity
                                && (self.agy_vault_busy || active_agy.as_deref() != Some(id.as_str()))
                            {
                                continue;
                            }
                            let unauth_pending = self
                                .agy_login_pending
                                .as_ref()
                                .is_some_and(|p| p.profile_id == id)
                                || self.agy_unauthenticated.contains(&id);
                            let rt = self.profiles_rt.entry(id.clone()).or_default();
                            if prof_agent == AgentKind::Codex {
                                if rt.usage_updated.is_none() || rt.usage.signed_in == Some(false) && report.signed_in != Some(false) {
                                    self.codex_poll_at = None;
                                }
                                if report.quota_fetched_at_unix > rt.usage.quota_fetched_at_unix {
                                    rt.quota_check_failed = false;
                                }
                                if rt.usage.account_email == report.account_email && report.signed_in != Some(false) {
                                    // Keyring logins have no local auth file. Trust a recent
                                    // successful quota request until it expires or fails.
                                    if report.signed_in.is_none() && rt.usage.signed_in == Some(true)
                                        && rt.usage.quota_fetched_at_unix.is_some() && rt.fresh_quota(crate::profiles::now_unix_secs())
                                    {
                                        report.signed_in = Some(true);
                                    }
                                    crate::codex_usage::merge(&mut report, &rt.usage);
                                } else {
                                    rt.quota_check_failed = false;
                                    if report.signed_in == Some(true) { self.codex_poll_at = None; }
                                }
                            }
                            if prof_agent == AgentKind::Antigravity {
                                if unauth_pending {
                                    // Do not let leftover `~/.gemini/antigravity-cli/settings.json`
                                    // or pre-login files falsely flip a clearing/logging-in profile to Ready!
                                    report = tc_agent::sessions::ProfileUsageReport { signed_in: Some(false), ..Default::default() };
                                } else {
                                    // A successful live quota check is stronger evidence than local
                                    // onboarding files, which may not exist for a vault login.
                                    if rt.usage.signed_in == Some(true) && !rt.usage.quota_groups.is_empty() {
                                        report.signed_in = Some(true);
                                    }
                                    if report.account_email.is_none() {
                                        report.account_email = rt.usage.account_email.clone();
                                    }
                                    if report.plan_type.is_none() {
                                        report.plan_type = rt.usage.plan_type.clone();
                                    }
                                    let existing_newer = rt
                                        .usage
                                        .quota_fetched_at_unix
                                        .zip(report.quota_fetched_at_unix)
                                        .is_some_and(|(cur_ts, rep_ts)| cur_ts > rep_ts);
                                    if (report.quota_groups.is_empty() || existing_newer)
                                        && !rt.usage.quota_groups.is_empty()
                                    {
                                        report.quota_groups = rt.usage.quota_groups.clone();
                                        report.window_5h.used_percent = rt.usage.window_5h.used_percent;
                                        report.window_5h.resets_at_unix = rt.usage.window_5h.resets_at_unix;
                                        report.window_weekly.used_percent = rt.usage.window_weekly.used_percent;
                                        report.window_weekly.resets_at_unix = rt.usage.window_weekly.resets_at_unix;
                                        report.quota_fetched_at_unix = rt.usage.quota_fetched_at_unix;
                                    }
                                }
                            }
                            let meta = self.apply_profile_usage_report(&id, report, now);
                            if meta.meta_changed {
                                cached_meta_changed = true;
                            }
                            if meta.clear_limit {
                                auto_clear_limits.push(id.clone());
                            }
                        }
                    }
                    if cached_meta_changed {
                        self.settings_changed();
                    }
                    for id in auto_clear_limits {
                        self.clear_profile_rate_limit(&id, now);
                    }
                    self.check_interrupted_codex(ctx, &valid, now);
                    self.recompute_usage_totals();
                    self.refresh_non_agy_usage_cards();
                    ctx.request_repaint();
                    companion_dirty = true;
                }
                AppMsg::AgyQuotaUpdated {
                    scan_gen,
                    cache_gen,
                    profile_id,
                    email,
                    snapshot,
                } => {
                    if scan_gen == self.agy_quota_scan_gen {
                        self.agy_quota_refreshing = false;
                    }
                    let cur_cache_gen = crate::ade::agy_quota_cache_gen();
                    let active_agy = self.active_agy_profile_id();
                    if scan_gen == self.agy_quota_scan_gen
                        && cache_gen == cur_cache_gen
                        && !self.agy_vault_busy
                        && active_agy.as_deref() == Some(profile_id.as_str())
                    {
                        match snapshot {
                            Ok(snap) => {
                                self.agy_quota_fail_streak = 0;
                                self.agy_quota_retry_at = None;
                                crate::ade::mark_agy_polled(now);
                                let mut report = self
                                    .profiles_rt
                                    .get(&profile_id)
                                    .map(|rt| rt.usage.clone())
                                    .unwrap_or_default();
                                report.signed_in = Some(true);
                                if let Some(em) = email {
                                    report.account_email = Some(em);
                                }
                                tc_agent::sessions::apply_agy_quota(&mut report, &snap);
                                self.profiles_rt.entry(profile_id.clone()).or_default().quota_check_failed = false;
                                let meta = self.apply_profile_usage_report(&profile_id, report, now);
                                if meta.meta_changed {
                                    self.settings_changed();
                                }
                                if meta.clear_limit {
                                    self.clear_profile_rate_limit(&profile_id, now);
                                }
                                self.recompute_usage_totals();
                                self.reconcile_agy_catalog_with_quota(&profile_id);
                                // Refresh any open Antigravity Chat pane that is still on placeholder `[Default]`,
                                // syncing, or holding stale disallowed models from an older poisoned cache.
                                let stale_or_unseeded_agy_panes: Vec<PaneId> = self
                                    .chats
                                    .iter()
                                    .filter(|(_, c)| {
                                        if c.agent != AgentKind::Antigravity {
                                            return false;
                                        }
                                        let only_default = !c.models.iter().any(|m| !m.id.eq_ignore_ascii_case("default"));
                                        let has_disallowed = crate::ade::catalog_has_disallowed_models(&c.models, &snap.groups);
                                        only_default || c.sdk_syncing || has_disallowed
                                    })
                                    .map(|(&pid, _)| pid)
                                    .collect();
                                for pid in stale_or_unseeded_agy_panes {
                                    self.sync_chat_pane_sdk_for_profile(pid, AgentKind::Antigravity, &profile_id);
                                }
                                companion_dirty = true;
                            }
                            Err(err) => {
                                self.profiles_rt.entry(profile_id.clone()).or_default().quota_check_failed = true;
                                self.agy_quota_fail_streak = self.agy_quota_fail_streak.saturating_add(1);
                                let backoff_secs = match self.agy_quota_fail_streak {
                                    1 => 60,
                                    2 => 180,
                                    _ => 300,
                                };
                                self.agy_quota_retry_at = Some(now + Duration::from_secs(backoff_secs));
                                let lower = err.to_ascii_lowercase();
                                if lower.contains("please sign in")
                                    || lower.contains("authentication required")
                                    || lower.contains("not logged into antigravity")
                                    || lower.contains("invalid character")
                                {
                                    self.agy_repair_active_from_vault();
                                }
                            }
                        }
                    }
                }
                AppMsg::ProjectSessions(pid, list) => {
                    self.sessions_running.remove(&pid);
                    // Renaming/removing an account invalidates any scan using its old ID.
                    if self.sessions_scan_at.contains_key(&pid) && self.project(pid).is_some() {
                        self.project_sessions.insert(pid, list);
                        companion_dirty = true;
                    }
                }
                AppMsg::Companion(cmd) => self.handle_companion_cmd(ctx, cmd),
                AppMsg::FilesPasted { project, dest_dir, created, errors } => {
                    if !created.is_empty() {
                        if let Some(ex) = self.explorer_mut(project) {
                            let mut changed = vec![dest_dir.clone()];
                            changed.extend(created.iter().cloned());
                            ex.invalidate(&changed);
                            ex.reveal(&created[0]);
                            if created.len() > 1 {
                                ex.selected_many.clear();
                                for p in &created {
                                    ex.selected_many.insert(p.clone());
                                }
                            }
                        }
                        self.project_files_at.remove(&project);
                        self.want_project_files(project);
                        self.refresh_git(project);
                        let dir_name = dest_dir
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| paths::contract_tilde(&dest_dir));
                        if created.len() == 1 {
                            let item_name = created[0]
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_default();
                            self.toast_ok(tf("Pasted {} into {}", &[&item_name, &dir_name]));
                        } else {
                            self.toast_ok(tf("Pasted {} items into {}", &[&created.len().to_string(), &dir_name]));
                        }
                    }
                    if let Some(first) = errors.first() {
                        self.toast_err(first.clone());
                    }
                }
                AppMsg::Automation(msg) => self.on_automation_msg(msg),
                AppMsg::CliInstalled(res) => {
                    self.cli_installing = false;
                    match res {
                        Ok(path) => self.toast_ok(crate::i18n::tf("Installed: {}", &[&path.display().to_string()])),
                        Err(e) => self.toast_err(e),
                    }
                }
                AppMsg::PickerShot(pane, seq, res) => {
                    if let Some(crate::browser::PickerState::Picked {
                        seq: cur_seq,
                        screenshot,
                        screenshot_pending,
                        ..
                    }) = self.browsers.get_mut(&pane).and_then(|b| b.picker.as_mut())
                        && *cur_seq == seq
                    {
                        *screenshot_pending = false;
                        if let Ok(path) = res {
                            *screenshot = Some(path);
                        }
                    }
                }
                AppMsg::DelayedSubmit(pane, generation, input_seq, agent, group) => {
                    if self.team.read_only(pane) { continue; }
                    if let Some(p) = self.panes.get_mut(&pane).filter(|p| p.alive() && p.generation == generation)
                        && p.input_seq == input_seq && p.agent_submit_group(agent).ok() == Some(group)
                    {
                        p.input(b"\r".to_vec());
                        p.entered(now);
                    } else {
                        self.toast(t("The terminal changed. The prompt was not submitted.").into());
                    }
                }
                AppMsg::TurnBefore(pane, turn, result) => {
                    if let Some(p) = self.panes.get_mut(&pane).filter(|p| p.snapshot_turn == turn && p.turn_before_pending) {
                        p.turn_before_pending = false;
                        if let Ok(s) = result {
                            p.turn_before_tree = Some(s.tree);
                        }
                    }
                }
                AppMsg::TurnCheckpoint { pane, turn, agent, label, before_tree, after_tree, head, files, additions, deletions } => {
                    let mut refresh_review_proj: Option<ProjectId> = None;
                    if let Some(p) = self.panes.get_mut(&pane).filter(|p| p.snapshot_turn == turn) {
                        if p.run_snapshot.is_none() {
                            p.run_snapshot = Some((before_tree.clone(), now, agent));
                        }
                        if before_tree != after_tree && files > 0 {
                            self.checkpoint_seq = self.checkpoint_seq.wrapping_add(1).max(1);
                            p.turn_seq = p.turn_seq.saturating_add(1);
                            p.checkpoints.push(crate::pane::TurnCheckpoint {
                                id: self.checkpoint_seq,
                                turn: p.turn_seq,
                                label,
                                agent,
                                before_tree,
                                after_tree,
                                head,
                                at: now,
                                files,
                                additions,
                                deletions,
                            });
                            if p.checkpoints.len() > crate::pane::MAX_TURN_CHECKPOINTS {
                                let drop_n = p.checkpoints.len() - crate::pane::MAX_TURN_CHECKPOINTS;
                                p.checkpoints.drain(0..drop_n);
                            }
                            if self.review.as_ref().is_some_and(|r| r.project == p.project && r.base == crate::ui::review::Base::Run && r.checkpoint.is_none()) {
                                refresh_review_proj = Some(p.project);
                            }
                        }
                    }
                    if refresh_review_proj.is_some() && self.active == refresh_review_proj {
                        self.open_review(Some(crate::ui::review::Base::Run));
                    }
                }
                AppMsg::BackdropLoaded { key, result } => {
                    self.backdrop.finish(ctx, key, result);
                    // If the user kept adjusting the blur slider while a decode/blur was in flight,
                    // kick off one final job for the latest requested settings now.
                    self.sync_backdrop(ctx);
                }
                AppMsg::CheckpointRestored { project, root, label, result } => {
                    match result {
                        Ok(safety) => {
                            self.last_restore_undo = Some((project, root, safety.tree, label.clone()));
                            if let Some(ed) = self.editors.get_mut(&project) {
                                for f in &mut ed.files {
                                    if !f.dirty && f.path.exists() {
                                        crate::editor::reload(f);
                                    }
                                }
                            }
                            git_refresh.push(project);
                            if self.review.as_ref().is_some_and(|r| r.project == project) && self.active == Some(project) {
                                let base = self.review.as_ref().map(|r| r.base);
                                self.open_review(base);
                            }
                            self.toast_ok(tf("Restored working tree to {}", &[&label]));
                        }
                        Err(e) => self.toast_err(e),
                    }
                }
                AppMsg::Chat(chat_msg) => {
                    self.handle_chat_msg(ctx, chat_msg);
                }
            }
        }
        if companion_dirty {
            self.push_companion_now();
        }
        for (id, mut paths) in files_changed {
            paths.sort();
            paths.dedup();
            self.lsp_files_changed(&paths);
            self.on_files_changed(id, paths, now);
        }
        // Ctrl+D or `exit` in a shell closes its pane.
        for id in ended {
            self.close_pane(ctx, id);
        }
        // Foreground checks that are due; wake up for the next one.
        let mut next_due: Option<Instant> = None;
        let mut launch_warnings = Vec::new();
        let mut switched = Vec::new();
        let mut sessions_refresh: Vec<ProjectId> = Vec::new();
        let mut finish_agy_login: Option<String> = None;
        for pane in self.panes.values_mut() {
            let was_program = !matches!(pane.tracker.fg, tc_core::status::Foreground::Shell);
            let agent = pane.last_agent;
            let checked = pane.check_foreground(now);
            resume_changed |= pane.last_agent != agent;
            if checked
                && was_program
                && matches!(pane.tracker.fg, tc_core::status::Foreground::Shell)
            {
                git_refresh.push(pane.project);
                sessions_refresh.push(pane.project);
                self.save_due.get_or_insert(now + Duration::from_millis(800));
            }
            if let Some(pending) = self.agy_login_pending.as_mut()
                && pending.pane_id == Some((pane.id, pane.generation))
            {
                if !matches!(
                    pane.tracker.fg,
                    tc_core::status::Foreground::Shell | tc_core::status::Foreground::Gone
                ) {
                    pending.saw_program = true;
                    if pane.fg_due.is_none() {
                        pane.schedule_fg_check(now + Duration::from_millis(400));
                    }
                } else if !pending.finalizing
                    && !pending.exit_finalize_started
                    && (was_program || pending.saw_program)
                {
                    pending.finalizing = true;
                    pending.exit_finalize_started = true;
                    finish_agy_login = Some(pending.profile_id.clone());
                } else if !pending.finalizing
                    && !pending.exit_finalize_started
                    && !pane.has_pending_command()
                    && pane.fg_due.is_none()
                {
                    pane.schedule_fg_check(now + Duration::from_millis(300));
                }
            }
            let switching = pane.switch_launch.is_some();
            let warning = pane.check_launch(now);
            if switching && pane.switch_launch.is_none() && pane.finish_replacement(warning.is_none()) {
                pane.restore_hook(self.hooks.as_ref());
            }
            if let Some(message) = warning {
                launch_warnings.push((pane.id, message));
            } else if switching && pane.switch_launch.is_none()
                && let (Some(profile), Some(agent)) = (pane.active_profile.clone(), pane.tracker.agent)
            {
                switched.push((pane.id, pane.project, profile, agent));
            }
            if let Some(d) = pane.fg_due {
                next_due = Some(next_due.map_or(d, |n| n.min(d)));
            }
            // A command waiting for the shell's prompt (an agent from Run Agent).
            if let Some(d) = pane.type_pending(now) {
                next_due = Some(next_due.map_or(d, |n| n.min(d)));
            }
            // A Running that only Enter set, and the agent never confirmed.
            pane.tracker.expire(now);
            if let Some(d) = pane.tracker.deadline() {
                next_due = Some(next_due.map_or(d, |n| n.min(d)));
            }
        }
        for (id, project, profile, agent) in switched {
            if self.team.link(id).is_some() {
                self.team.switching(id, &profile, agent);
            } else if let Some(proj) = self.project_mut(project) {
                proj.active_profile = Some(profile.clone());
            }
            resume_changed = true;
            self.push_agent_log(crate::profiles::LogLevel::Failover, Some(project), Some(id), Some(profile.clone()),
                tf("{} started on {}.", &[agent.label(), &profile]));
        }
        for (id, message) in launch_warnings {
            if let Some(pane) = self.panes.get(&id) {
                self.push_agent_log(crate::profiles::LogLevel::Err, Some(pane.project), Some(id), pane.active_profile.clone(), message.clone());
            }
            self.toast_with(ToastKind::Warn, message, Some((t("Show terminal").into(), Action::FocusPane(id))));
        }
        if let Some(profile_id) = finish_agy_login {
            self.finalize_agy_profile_login(ctx, &profile_id, true);
        }
        for pid in sessions_refresh {
            self.invalidate_project_session_cache(pid);
            self.request_project_sessions_refresh(pid, Duration::from_secs(2));
        }
        if let Some(d) = next_due {
            ctx.request_repaint_after(d.saturating_duration_since(now));
        }
        if resume_changed {
            self.mark_dirty();
        }
        // Soon rather than now: a script running many short commands asks once.
        for id in git_refresh {
            self.git_due.entry(id).or_insert(now + Duration::from_millis(300));
        }
    }

    /// Files changed in a project: open files follow (FR-E3), the git summary is refreshed soon,
    /// and two agents editing the same tree get a warning (FR-A6).
    fn on_files_changed(&mut self, project: ProjectId, paths: Vec<PathBuf>, now: Instant) {
        if let Some(explorer) = self.explorers.get_mut(&project) {
            explorer.invalidate(&paths);
        }
        if let Some(editor) = self.editors.get_mut(&project) {
            for f in editor.files.iter_mut() {
                if paths.contains(&f.path) {
                    crate::editor::on_disk_change(f);
                }
            }
        }
        self.git_due.entry(project).or_insert(now + Duration::from_millis(800));
        let working: Vec<String> = self
            .project(project)
            .map(|p| p.panes())
            .unwrap_or_default()
            .iter()
            .filter_map(|id| self.panes.get(id))
            .filter(|p| p.tracker.agent.is_some() && p.tracker.status == Status::Running)
            .map(|p| p.label())
            .collect();
        if working.len() >= 2
            && self
                .conflict_warned
                .get(&project)
                .is_none_or(|t| now.duration_since(*t) > Duration::from_secs(120))
        {
            self.conflict_warned.insert(project, now);
            let name = self.project_label(project);
            // In a git project, the way out for next time: a worktree per agent.
            let text = if self.project(project).is_some_and(|p| p.git.is_some()) {
                tf(
                    "{} agents are changing files in {} at once ({}). Next time: Run Agent → New worktree.",
                    &[&working.len().to_string(), &name, &working.join(", ")],
                )
            } else {
                tf(
                    "{} agents are changing files in {} at the same time ({}). They may overwrite each other's work.",
                    &[&working.len().to_string(), &name, &working.join(", ")],
                )
            };
            self.toast_with(ToastKind::Warn, text, Some((t("Show").to_string(), Action::SelectProject(project))));
        }
    }

    /// A file was saved from the editor: its language server hears, and it closes when that
    /// was asked (`close_after_save`, a little while ago: a save that failed is not waited for).
    pub(crate) fn file_saved(&mut self, path: &Path) {
        self.lsp_saved(path);
        let recent = |at: &Instant| at.elapsed() < Duration::from_secs(10);
        let close: Vec<ProjectId> = self.close_after_save.iter().filter(|(_, p, at)| p == path && recent(at)).map(|(id, ..)| *id).collect();
        self.close_after_save.retain(|(_, p, at)| p != path && recent(at));
        for id in close {
            if let Some(i) = self.editors.get(&id).and_then(|e| e.files.iter().position(|f| f.path == path && !f.dirty())) {
                let ctx = self.ctx.clone();
                self.close_editor_file(&ctx, id, i, self.active == Some(id));
            }
        }
    }

    pub(crate) fn editor_mut(&mut self) -> Option<&mut crate::editor::Editor> {
        let id = self.active?;
        Some(self.editors.entry(id).or_insert_with(|| crate::editor::Editor {
            width: 0.54,
            ..Default::default()
        }))
    }

    /// The file tree of a project, made when first needed.
    pub fn explorer_mut(&mut self, project: ProjectId) -> Option<&mut crate::explorer::Explorer> {
        let root = self.project(project)?.path.clone();
        Some(
            self.explorers
                .entry(project)
                .or_insert_with(|| crate::explorer::Explorer::new(root)),
        )
    }

    /// The editor's colouring (syntect's compiled regexes, per-line colours) is let go a minute
    /// after the editor was last on screen; showing it again colours the file anew.
    fn release_editor_memory(&mut self, ctx: &egui::Context) {
        const AFTER: Duration = Duration::from_secs(60);
        let shown = self.view == View::Focus
            && self.active.is_some_and(|id| {
                self.editors.get(&id).is_some_and(|e| !e.files.is_empty())
                    && (self.project(id).is_some_and(|p| matches!(p.stage_view, crate::project::StageView::File(_)))
                        || (self.panel_expanded(id) && self.panel_tab(id) == Some(ui::panel::PanelTab::Files)))
            });
        if shown {
            self.editor_seen_at = Instant::now();
            self.editor_released = false;
            return;
        }
        // Once per time away: a document stays open (`doc` is kept) after its memory went.
        if self.editor_released {
            return;
        }
        let docs = self.editors.values().flat_map(|e| e.files.iter()).any(|f| f.doc.is_some());
        if !crate::editor::highlighting_loaded() && !docs {
            return;
        }
        let idle = self.editor_seen_at.elapsed();
        if idle < AFTER {
            ctx.request_repaint_after(AFTER - idle);
            return;
        }
        self.free_editor_memory();
        self.editor_released = true;
    }

    pub fn free_editor_memory(&mut self) {
        crate::editor::release_highlighting();
        for f in self.editors.values_mut().flat_map(|e| e.files.iter_mut()) {
            f.highlight = Default::default();
            f.index = None;
            f.virtual_lines = None;
            if let Some(d) = f.doc.as_mut() {
                d.release();
            }
        }
        platform::return_free_memory();
    }

    /// Opens a file with the caret at `line`, `col` (0-based, char column).
    pub fn goto_location(&mut self, path: PathBuf, line: usize, col: usize) {
        self.open_file(path.clone(), Some(line + 1));
        if let Some(e) = self.editor_mut()
            && let Some(f) = e.files.iter_mut().find(|f| f.path == path)
        {
            let ix = tc_lsp::pos::LineIndex::new(&f.text);
            let at = ix.line_start(line) + col.min(ix.line_text(&f.text, line).chars().count());
            f.select = Some((at, at));
            e.refocus = true;
        }
    }

    fn open_file(&mut self, path: PathBuf, line: Option<usize>) {
        self.open_file_inner(path, line, false, false);
    }

    /// Opens `path` strictly in the currently active project tab strip (never jumping to another
    /// project even when the file lives outside the workspace, such as a pasted Chat image).
    pub(crate) fn open_file_in_active(&mut self, path: PathBuf, line: Option<usize>) {
        self.open_file_inner(path, line, false, true);
    }

    fn open_file_inner(&mut self, path: PathBuf, line: Option<usize>, preview: bool, prefer_active: bool) {
        // Pasted chat attachments / files inside TernaryCode's own data dir or system temp always
        // open in the CURRENT active project (never jumping to a parent/unrelated workspace).
        let is_internal_or_temp = prefer_active
            || path.starts_with(paths::data_dir())
            || path.starts_with(std::env::temp_dir());
        let Some(project) = (if is_internal_or_temp {
            self.active.or_else(|| self.projects.first().map(|p| p.id))
        } else {
            self.active
                .filter(|id| self.project(*id).is_some_and(|p| path.starts_with(&p.path)))
                .or_else(|| self.projects.iter().find(|p| path.starts_with(&p.path)).map(|p| p.id))
                .or(self.active)
        }) else {
            return;
        };
        self.active = Some(project);
        // Open the file as a tab in the unified Center Stage without disturbing the active right panel.
        self.exit_zen_mode();
        self.drawer_maximized = false;
        if let Some(panel) = self.panel_mut(project) {
            panel.max = false;
        }
        self.release_page_keyboard();
        self.show_focus();
        self.ensure_editor_for_project(project, 0.0);
        if let Some(explorer) = self.explorer_mut(project) {
            explorer.reveal(&path);
        }
        let existing = self
            .editor_mut()
            .and_then(|e| e.files.iter().position(|f| f.path == path));
        let mut opened = false;
        match existing {
            Some(i) => {
                if let Some(e) = self.editor_mut() {
                    e.select_file(i);
                    if !preview {
                        e.files[i].preview = false;
                    }
                    if line.is_some() {
                        e.files[i].goto_line = line;
                    }
                    opened = true;
                }
            }
            None if tc_doc::Kind::of(&path).is_some() => {
                let f = crate::editor::OpenFile::document(path.clone(), &self.ctx);
                if let Some(e) = self.editor_mut() {
                    e.insert_opened(f, preview);
                    opened = true;
                }
            }
            None => match crate::editor::load(&path) {
                Ok(mut f) => {
                    f.goto_line = line;
                    if let Some(e) = self.editor_mut() {
                        e.insert_opened(f, preview);
                        opened = true;
                    }
                }
                Err(crate::editor::OpenError::Binary) => {
                    let f = crate::editor::OpenFile::unsupported_binary(path.clone(), &self.ctx);
                    if let Some(e) = self.editor_mut() {
                        e.insert_opened(f, preview);
                        opened = true;
                    }
                }
                Err(crate::editor::OpenError::Io(e)) => self.toast(e),
            },
        }
        if opened && let Some(p) = self.project_mut(project) {
            p.stage_view = crate::project::StageView::File(path);
            p.prune_inactive_stage_tools();
        }
    }

    /// Who is looked at, notifications for what needs the user, the Dock badge.
    fn update_attention(&mut self) {
        let now = Instant::now();
        let looking = self.looking_at();
        for pane in self.panes.values_mut() {
            pane.tracker.set_focused(Some(pane.id) == looking, now);
        }
        // Notifications (FR-N4): when the window is not active, or the pane is in another project.
        let n = self.settings.notifications.clone();
        let active = self.active;
        let mut posts = Vec::new();
        for pane in self.panes.values() {
            // Asked while the user looks at the pane: no notification for it later either.
            if pane.tracker.is_focused() {
                self.notified.insert(pane.id, pane.tracker.ask);
                continue;
            }
            if self.team.inline(pane.id) && !self.chats.get(&pane.id).is_some_and(|c| c.pending_approval.is_some()) { continue; }
            if !pane.tracker.wants_attention() {
                continue;
            }
            // Once per ask (a second question in a status that stays NeedsInput is one too).
            if self.notified.get(&pane.id) == Some(&pane.tracker.ask) {
                continue;
            }
            self.notified.insert(pane.id, pane.tracker.ask);
            let wanted = match pane.tracker.status {
                Status::NeedsInput => n.needs_input,
                Status::Failed(_) => n.failed,
                Status::Done => n.done,
                Status::CommandDone => n.command_done,
                _ => false,
            };
            if wanted && (!self.window_focused || Some(pane.project) != active) {
                posts.push(pane.id);
            }
        }
        for id in posts {
            let Some(pane) = self.panes.get(&id) else { continue };
            let project = self.project_label(pane.project);
            // The title says which project and what happened; the body who and what it says.
            let title = match pane.tracker.status {
                Status::NeedsInput => tf("{} needs you", &[&project]),
                Status::Failed(_) => tf("{}: a process failed", &[&project]),
                Status::Done => tf("{}: the agent finished", &[&project]),
                _ => tf("{}: a command finished", &[&project]),
            };
            let body = format!("{} · {}", pane.label(), ui::sidebar::attention_what(pane));
            // Scripted UI checks log notifications instead of showing them.
            if cfg!(debug_assertions) && std::env::var_os("TERNARYCODE_DEV_SCRIPT").is_some() {
                eprintln!("DEVTEST LOG: notify {title}: {body}");
            } else if self.clicked_rx.is_some() {
                #[cfg(target_os = "macos")]
                crate::notify_native::post(&title, "", &body, id);
            } else {
                platform::notify(&title, "", &body);
            }
        }
        self.notified.retain(|id, _| self.panes.contains_key(id));
        let badge = if self.settings.notifications.dock_badge {
            self.panes
                .values()
                .filter(|p| !self.team.inline(p.id) && p.tracker.wants_attention() && p.tracker.status == Status::NeedsInput)
                .count()
        } else {
            0
        };
        if badge != self.badge {
            self.badge = badge;
            platform::set_badge(badge);
        }
    }

    // ----- actions ----------------------------------------------------------------------------

    pub fn presets(&self) -> Vec<Preset> {
        self.settings.presets()
    }

    // Run Agent uses the same ordering for opening, shortcuts and dispatch.
    // Keep all other presets available for the palette and existing sessions.
    pub fn run_agent_presets(&self) -> Vec<Preset> {
        self.presets().into_iter().filter(|p| matches!(p.id.as_str(), "claude" | "codex" | "antigravity")).collect()
    }

    fn add_project(&mut self, ctx: &egui::Context, path: PathBuf) {
        let path = paths::canonical(&path);
        if let Some(existing) = self.projects.iter().find(|p| p.path == path).map(|p| p.id) {
            self.active = Some(existing);
            self.focus_request = self.current_pane();
            return;
        }
        if !path.is_dir() {
            self.toast(tf("{} is not a folder.", &[&path.display().to_string()]));
            return;
        }
        let id = self.new_id();
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        let size = self.grid_in(&Layout::Pane(0), 0);
        let pane = self.new_pane(ctx, id, path.clone(), size);
        let mut project = Project::from_save(&tc_core::model::ProjectSave {
            id,
            name,
            path,
            color: (self.projects.len() % crate::project::COLORS.len()) as u8,
            ..Default::default()
        });
        project.tabs = vec![Tab {
            layout: Layout::Pane(pane),
            focused: pane,
            title: None,
            zoomed: None,
        }];
        self.watchers
            .watch(project.id, project.path.clone(), self.app_tx.clone(), ctx.clone());
        let project_path = project.path.clone();
        self.projects.push(project);
        self.sort_projects_by_name();
        self.ensure_editor_for_project(id, 0.0);
        self.refresh_git(id);
        self.refresh_project_sessions(id, project_path);
        self.active = Some(id);
        self.show_focus();
        self.focus_request = Some(pane);
        self.mark_dirty();
    }

    /// `ternarycode <target>` from a terminal (or Finder): a folder becomes a project (or opens
    /// the one it is), a file opens in the editor with its folder as the project (as when
    /// dropped); a name opens the project called that (its name, else its folder's name, else
    /// the one name it starts or contains), else adds the folder of that name found beside the
    /// projects there already.
    fn open_target(&mut self, ctx: &egui::Context, target: &str) {
        let path = Path::new(target);
        if path.is_file()
            && path.is_absolute()
            && let Some(dir) = path.parent()
        {
            self.add_project(ctx, dir.to_path_buf());
            self.dispatch(ctx, Action::OpenFile(paths::canonical(path), None));
            return;
        }
        if path.is_absolute() {
            self.add_project(ctx, path.to_path_buf());
            return;
        }
        let want = target.to_lowercase();
        let folder = |p: &Project| p.path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
        let tests: [&dyn Fn(&Project) -> bool; 4] = [
            &|p| p.name.to_lowercase() == want,
            &|p| folder(p) == want,
            &|p| p.name.to_lowercase().starts_with(&want) || folder(p).starts_with(&want),
            &|p| p.name.to_lowercase().contains(&want) || folder(p).contains(&want),
        ];
        for (i, test) in tests.iter().enumerate() {
            let found: Vec<ProjectId> = self.projects.iter().filter(|p| test(p)).map(|p| p.id).collect();
            // Exact names: the first; partial ones only when they point at one project.
            if (i < 2 && !found.is_empty()) || found.len() == 1 {
                self.dispatch(ctx, Action::SelectProject(found[0]));
                return;
            }
        }
        let parents: std::collections::BTreeSet<PathBuf> =
            self.projects.iter().filter_map(|p| p.path.parent().map(Path::to_path_buf)).collect();
        let beside: Vec<PathBuf> = parents.iter().map(|d| d.join(target)).filter(|d| d.is_dir()).collect();
        if let [dir] = beside.as_slice() {
            self.add_project(ctx, dir.clone());
        } else {
            self.toast(tf("No project or folder named {}.", &[target]));
        }
    }

    /// Watches a project's folder for changes (file tree, git summary, editor).
    pub(crate) fn watch_project(&mut self, ctx: &egui::Context, project: &Project) {
        self.watchers.watch(project.id, project.path.clone(), self.app_tx.clone(), ctx.clone());
    }

    /// Takes a project out of the workspace (its folder stays), with the worktrees listed under
    /// it (their folders stay too).
    pub(crate) fn remove_project(&mut self, id: ProjectId) {
        for kid in self.worktrees_of(id) {
            self.remove_project(kid);
        }
        let Some(idx) = self.projects.iter().position(|p| p.id == id) else {
            return;
        };
        let project = self.projects.remove(idx);
        self.watchers.unwatch(id);
        self.editors.remove(&id);
        self.explorers.remove(&id);
        self.git_due.remove(&id);
        self.git_again.remove(&id);
        self.git_waiting.retain(|x| *x != id);
        self.conflict_warned.remove(&id);
        self.project_files.remove(&id);
        self.project_files_at.remove(&id);
        self.project_sessions.remove(&id);
        self.sessions_scan_at.remove(&id);
        self.sessions_running.remove(&id);
        self.ship.remove(&id);
        self.ship_checks_at.remove(&id);
        self.worktree_dirty.remove(&id);
        self.tab_history.remove(&id);
        self.sidebar_active_until.remove(&id);
        self.grid_pick.remove(&id);
        self.lsp.navigation.forget(id);
        self.session_lists.retain(|(_, p, _), _| *p != project.path);
        self.worktree_facts.remove(&project.path);
        self.watch_later.retain(|(pid, _)| *pid != id);
        if self.review.as_ref().is_some_and(|r| r.project == id) {
            self.review = None;
        }
        if self.history.as_ref().is_some_and(|h| h.project == id) {
            self.history = None;
        }
        self.agent_logs.retain(|e| e.project != Some(id));
        for pane in project.panes().into_iter().chain(project.panel.pages.iter().copied()) {
            self.drop_pane(pane);
        }
        if self.projects.is_empty() {
            self.exit_zen_mode();
        }
        if self.active == Some(id) {
            self.active = self
                .projects
                .get(idx.min(self.projects.len().saturating_sub(1)))
                .map(|p| p.id);
            self.focus_request = self.current_pane();
        }
        self.mark_dirty();
    }

    pub(crate) fn drop_pane(&mut self, id: PaneId) {
        self.drop_inline_children(id);
        self.detach_branch_links(id);
        self.team.remove(id);
        if let Some(mut chat) = self.chats.remove(&id) {
            chat.stop_driver();
        }
        let finish_agy_login = self
            .agy_login_pending
            .as_mut()
            .filter(|p| {
                p.pane_id.is_some_and(|(pid, _)| pid == id)
                    && !p.finalizing
                    && !p.exit_finalize_started
            })
            .map(|p| {
                p.finalizing = true;
                p.exit_finalize_started = true;
                p.profile_id.clone()
            });
        if let Some(prof_id) = finish_agy_login {
            let ctx = self.ctx.clone();
            self.finalize_agy_profile_login(&ctx, &prof_id, true);
        }
        if self.term_switch_confirm.is_some_and(|(pid, _)| pid == id) {
            self.term_switch_confirm = None;
        }
        self.term_switch_queued.remove(&id);
        if let Some(mut pane) = self.panes.remove(&id) {
            pane.hang_up();
            // An agent's pages in the Browser panel: closed with it, unless in view or playing.
            self.agent_pane_closed(id);
            self.agent_panel_shown.remove(&id);
        }
        // A browser's page goes with its pane (its pop-ups and web view leave the window).
        if self.browsers.contains_key(&id) {
            crate::browser_popup::close_of(id);
            self.browsers.remove(&id);
        }
        if self.browser_focus == Some(id) {
            self.browser_focus = None;
        }
        if let Some(h) = &self.hooks {
            h.unregister(id);
        }
        self.jumps.forget(id);
        self.notified.remove(&id);
        self.answer_jobs.remove(&id);
        if self.grid_focus == Some(id) {
            self.grid_focus = None;
        }
        if self.pane_search.as_ref().is_some_and(|s| s.pane == id) {
            self.pane_search = None;
        }
        for rt in self.profiles_rt.values_mut() {
            rt.active_panes.retain(|(pid, _)| *pid != id);
        }
        let _ = std::fs::remove_file(paths::data_dir().join("handoffs").join(format!("pane-{id}.md")));
    }

    fn split(&mut self, ctx: &egui::Context, dir: SplitDir) -> Option<PaneId> {
        // In the Grid, the tile typed into (its project need not be the open one).
        let current = self.command_pane()?;
        let (project, cwd) = match self.panes.get(&current) {
            Some(p) => (p.project, p.cwd.clone()),
            // Beside a browser pane: a shell in the project's folder.
            None => {
                let project = self.browsers.get(&current)?.project;
                (project, self.project(project)?.path.clone())
            }
        };
        let tab_ix = self.project(project)?.tab_of(current)?;
        // The new pane's size in the split layout, before its shell starts.
        const PLACEHOLDER: PaneId = PaneId::MAX;
        let mut planned = self.project(project)?.tabs[tab_ix].layout.clone();
        planned.split(current, PLACEHOLDER, dir);
        let size = self.grid_in(&planned, PLACEHOLDER);
        let new = self.new_pane(ctx, project, cwd, size);
        let p = self.project_mut(project)?;
        let tab = &mut p.tabs[tab_ix];
        tab.layout.split(current, new, dir);
        tab.zoomed = None;
        tab.focused = new;
        self.focus_request = Some(new);
        self.mark_dirty();
        self.fit_to_focus(ctx, project, false);
        Some(new)
    }

    /// Allocate a conversation without altering the selected tab or the project account.
    /// Background tasks and child sessions must not take focus from the parent.
    pub(crate) fn native_pane(&mut self, ctx: &egui::Context, project: ProjectId, cwd: PathBuf,
        preset: &Preset, profile: Option<String>, settings: &tc_core::model::ChatPaneSave,
    ) -> PaneId {
        let agent = preset.agent.expect("native provider");
        debug_assert!(tc_chat::supported(agent));
        let id = self.new_id();
        let size = self.grid_in(&Layout::Pane(0), 0);
        let mut pane = Pane::new(id, project, cwd, size, &self.spawn_ctx(ctx, None), false);
        pane.mode = tc_core::model::PaneMode::Chat;
        pane.preset = Some(preset.id.clone());
        pane.active_profile = profile;
        pane.tracker.agent = Some(agent);
        pane.last_agent = Some(agent);
        pane.agent_session.clone_from(&settings.session_id);
        let mut chat = crate::chat::ChatSession::new(agent, Some(settings), settings.session_id.clone());
        chat.needs_rehydrate = chat.session_id.is_some();
        self.chats.insert(id, chat);
        self.panes.insert(id, pane);
        id
    }

    /// Native conversations never spawn a shell, even briefly. A new tab owns its driver.
    pub(crate) fn create_native_tab(
        &mut self, ctx: &egui::Context, project: ProjectId, agent: AgentKind,
        profile: Option<String>, session: Option<String>,
    ) -> Option<PaneId> {
        if !tc_chat::supported(agent) { return None; }
        let cwd = self.project(project)?.path.clone();
        if !cwd.is_dir() {
            self.toast_err(t("Project folder is unavailable.").into());
            return None;
        }
        let profile = profile.or_else(|| self.preferred_profile_for(agent, Some(project)).map(|p| p.id));
        if !self.launch_account_available(agent, profile.as_deref()) { return None; }
        let preset = self.preset_for_agent(agent);
        let id = self.native_pane(ctx, project, cwd, &preset, profile.clone(), &tc_core::model::ChatPaneSave {
            agent: Some(agent), mode: self.default_chat_mode_for(agent), ..Default::default()
        });
        let pr = self.project_mut(project).unwrap();
        pr.preset = Some(preset.id);
        pr.active_profile = profile;
        pr.tabs.push(Tab { layout: Layout::Pane(id), focused: id, title: None, zoomed: None });
        pr.active_tab = pr.tabs.len() - 1;
        self.monitor_popover = false;
        self.attention_open = false;
        self.palette = None;
        self.active = Some(project);
        self.show_focus();
        self.ensure_terminals_visible();
        self.focus_pane(id);
        if let Some(sid) = session {
            self.chat_switch_session(id, sid);
        }
        self.mark_dirty();
        Some(id)
    }

    pub(crate) fn new_tab(&mut self, ctx: &egui::Context) -> Option<PaneId> {
        self.new_tab_in(ctx, None)
    }

    /// A new tab whose shell starts in `cwd` (the project folder by default), in the project
    /// commands act on (in the Grid, that of the tile typed into).
    pub(crate) fn new_tab_in(&mut self, ctx: &egui::Context, cwd: Option<PathBuf>) -> Option<PaneId> {
        let project = self.command_project()?;
        let cwd = cwd.unwrap_or(self.project(project)?.path.clone());
        if !cwd.is_dir() {
            self.toast_err(tf("Folder not found: {}", &[&cwd.display().to_string()]));
            return None;
        }
        let size = self.grid_in(&Layout::Pane(0), 0);
        let new = self.new_pane(ctx, project, cwd, size);
        let p = self.project_mut(project)?;
        p.tabs.push(Tab {
            layout: Layout::Pane(new),
            focused: new,
            title: None,
            zoomed: None,
        });
        p.active_tab = p.tabs.len() - 1;
        self.focus_request = Some(new);
        self.mark_dirty();
        Some(new)
    }

    pub(crate) fn close_pane(&mut self, ctx: &egui::Context, id: PaneId) {
        if self.team.inline(id) {
            self.archive_inline(id);
            self.drop_pane(id);
            self.mark_dirty();
            return;
        }
        // A page of a Browser panel.
        if self.browsers.contains_key(&id) {
            self.close_page(id);
            return;
        }
        let Some(project_id) = self.panes.get(&id).map(|p| p.project).or_else(|| self.browsers.get(&id).map(|b| b.project)) else {
            return;
        };
        // Only hand keyboard focus to the surviving/replacement terminal when the closed pane was
        // actively in the user's terminal focus context (avoid stealing keys from the editor,
        // browser, dialogs, overlays, other views, or background tabs/projects).
        let active_tab_of_open_project = self.view == View::Focus
            && self.active == Some(project_id)
            && self.project(project_id).is_some_and(|p| p.tab_of(id) == Some(p.active_tab));
        let in_focused_grid_tile = self.view == View::Grid && self.grid_focus == Some(id);
        let take_focus = self.terminals_take_keys()
            && !self.text_field_focused(ctx)
            && !self.files_tree_owns_clipboard(ctx)
            && (active_tab_of_open_project || in_focused_grid_tile);
        let Some(p) = self.project_mut(project_id) else {
            return;
        };
        let Some(tab_idx) = p.tab_of(id) else { return };
        let tab = &mut p.tabs[tab_idx];
        if tab.layout.remove(id) {
            if tab.focused == id {
                tab.focused = tab.layout.panes()[0];
            }
            if tab.zoomed == Some(id) || tab.layout.panes().len() <= 1 {
                tab.zoomed = None;
            }
        } else if p.tabs.len() > 1 {
            p.tabs.remove(tab_idx);
            // The tab in view stays in view when one before it closes.
            if tab_idx < p.active_tab {
                p.active_tab -= 1;
            }
            p.active_tab = p.active_tab.min(p.tabs.len() - 1);
        } else {
            // The project's last pane: keep the project, give it a fresh shell.
            self.drop_pane(id);
            let cwd = self.project(project_id).map(|p| p.path.clone()).unwrap_or_default();
            let size = self.grid_in(&Layout::Pane(0), 0);
            let new = self.new_pane(ctx, project_id, cwd, size);
            if let Some(p) = self.project_mut(project_id) {
                p.tabs[0] = Tab {
                    layout: Layout::Pane(new),
                    focused: new,
                    title: None,
                    zoomed: None,
                };
            }
            if take_focus {
                if in_focused_grid_tile {
                    self.grid_focus = Some(new);
                }
                self.focus_request = Some(new);
            }
            self.mark_dirty();
            return;
        }
        self.drop_pane(id);
        if take_focus {
            let next = if in_focused_grid_tile {
                self.project(project_id).and_then(Project::current_pane)
            } else {
                self.current_pane()
            };
            if in_focused_grid_tile {
                self.grid_focus = next;
            }
            self.focus_request = next;
        }
        self.mark_dirty();
        self.fit_to_focus(ctx, project_id, false);
    }

    /// Close controls share one impact check. Native chats and delegated children do not
    /// necessarily have a foreground PTY, so Pane::busy_with alone cannot protect them.
    fn close_impact(&self, id: PaneId) -> Vec<Busy> {
        let mut out = Vec::new();
        if let Some(pane) = self.panes.get(&id) {
            if let Some(what) = pane.busy_with() {
                out.push(Busy { text: what, file: false });
            }
            if let Some(chat) = self.chats.get(&id) {
                if chat.turn_state.is_busy() {
                    out.push(Busy { text: tf("{} · active turn", &[chat.agent.label()]), file: false });
                }
                if !chat.composer_text.trim().is_empty() || !chat.attachments.is_empty() || !chat.queued_prompts.is_empty() || chat.worktree_prompt.is_some() {
                    out.push(Busy { text: tf("{} · unsent draft", &[chat.agent.label()]), file: false });
                }
            }
            for child in self.team.children(id) {
                if let Some(child_pane) = self.panes.get(&child) {
                    let state = self.team.state(child).unwrap_or("active");
                    out.push(Busy {
                        text: tf("{} · child {} ({})", &[&child_pane.name(), &child.to_string(), t(state)]),
                        file: false,
                    });
                }
            }
        }
        out
    }

    fn request_close_pane(&mut self, id: PaneId) {
        let impact = self.close_impact(id);
        if impact.is_empty() {
            self.actions.push(Action::ClosePaneNow(id));
        } else {
            let name = self.panes.get(&id).map_or_else(|| t("session").to_string(), |p| p.name());
            self.dialog = Some(Dialog::ConfirmClosePane(id, format!("{} · {}", name, impact.iter().map(|x| x.text.as_str()).collect::<Vec<_>>().join(", "))));
        }
    }

    /// Starts a preset in a new pane of the active project: beside the current pane while the
    /// tab is not crowded, otherwise in a new tab.
    /// Starts a preset in a new pane: in a new tab, or split right or down (`place` 0, 1, 2;
    /// none: beside the pane in view, or a new tab when its tab is crowded). `resume` runs its
    /// command that continues the last session.
    fn run_preset(&mut self, ctx: &egui::Context, preset_id: &str, launch: crate::actions::Launch, place: Option<usize>) {
        self.run_preset_with_profile(ctx, preset_id, launch, place, None);
    }

    /// Starts `preset_id` optionally bound to an explicit multi-account `profile_id` (falling back
    /// to the project's or provider's preferred healthy profile).
    pub(crate) fn run_preset_with_profile(
        &mut self,
        ctx: &egui::Context,
        preset_id: &str,
        launch: crate::actions::Launch,
        place: Option<usize>,
        explicit_profile: Option<String>,
    ) {
        let preset = self
            .presets()
            .into_iter()
            .find(|p| p.id == preset_id)
            .or_else(|| AgentKind::from_slug(preset_id).map(|a| self.preset_for_agent(a)));
        let Some(preset) = preset else {
            self.skip_agent_check = false;
            return;
        };
        self.run_agent_preset_with_profile(ctx, preset, launch, place, explicit_profile);
    }

    pub(crate) fn run_agent_preset_with_profile(
        &mut self,
        ctx: &egui::Context,
        preset: Preset,
        launch: crate::actions::Launch,
        place: Option<usize>,
        explicit_profile: Option<String>,
    ) {
        let explicit_profile = match &launch {
            crate::actions::Launch::Model(m) => m.profile.clone(),
            _ => explicit_profile,
        };
        let check = !std::mem::take(&mut self.skip_agent_check);
        if self.active.is_none() {
            self.toast(t("Add a project first.").into());
            return;
        }
        // The agent's program is not on the PATH a new shell gets: say how to install it rather
        // than type a command the shell refuses.
        if let Some(agent) = preset.agent && !self.launch_account_available(agent, explicit_profile.as_deref()) {
            return;
        }
        if check && let Some((program, npm)) = self.missing_agent(&preset) {
            self.dialog = Some(Dialog::AgentMissing {
                preset: preset.id.clone(),
                launch,
                place,
                profile: explicit_profile,
                program,
                npm,
            });
            // Read the user's PATH again: it may change while the dialog shows (an install).
            #[cfg(not(windows))]
            self.lsp_find_path();
            return;
        }
        // A session already open in a pane: go there (two agents on one session would write
        // over each other).
        if let crate::actions::Launch::Session(id) = &launch
            && let Some(pane) = self
                .panes
                .values()
                .find(|p| p.is_live() && p.resume.is_none() && p.tracker.agent.or(p.last_agent) == preset.agent
                    && p.agent_session.as_deref() == Some(id.as_str()))
                .map(|p| p.id)
        {
            self.reveal_open_session(ctx, pane, explicit_profile.as_deref());
            return;
        }
        if let Some(agent) = preset.agent {
            if !tc_chat::supported(agent) {
                self.toast_err(t("Native chat supports Codex, Claude Code and Antigravity.").into());
                return;
            }
            let Some(project) = self.command_project() else { return };
            let session = match &launch {
                crate::actions::Launch::Session(id) => Some(id.clone()),
                _ => None,
            };
            let Some(id) = self.create_native_tab(ctx, project, agent, explicit_profile, session) else { return };
            self.panes.get_mut(&id).unwrap().preset = Some(preset.id);
            match launch {
                crate::actions::Launch::Model(m) => {
                    let (model, effort) = crate::model_catalog::chat_selection(agent, Some(&m.id), m.effort.as_deref());
                    let chat = self.chats.get_mut(&id).unwrap();
                    chat.model = model.map(str::to_owned);
                    chat.effort = effort.map(str::to_owned);
                }
                crate::actions::Launch::Last => self.chat_open_sessions(id),
                _ => {}
            }
            return;
        }
        let crowded = self
            .command_project()
            .and_then(|id| self.project(id))
            .and_then(Project::tab)
            .is_some_and(|tab| tab.layout.panes().len() >= 3);
        let here = match place {
            Some(0) => self.idle_command_pane(),
            Some(4) => self.run_dialog_idle_pane(),
            _ => self.fresh_command_pane(),
        };
        let here = here.filter(|id| self.pane_finds(*id, &preset));
        let pane = match (place, here) {
            (Some(0 | 4) | None, Some(id)) => {
                if self.panes.get(&id).is_some_and(|p| p.adopted) {
                    if let Some(p) = self.panes.get_mut(&id) {
                        p.drop_shell_for_respawn();
                    }
                    self.restart_shell(ctx, id);
                } else if self.panes.get(&id).is_some_and(Pane::dormant) {
                    self.wake(ctx, id);
                }
                Some(id)
            }
            // Run Agent's "New tab" (3), even when this tab's shell is idle.
            (Some(0 | 3 | 4), _) => self.new_tab(ctx),
            (Some(2), _) => self.split(ctx, SplitDir::Vertical),
            (Some(_), _) => self.split(ctx, SplitDir::Horizontal),
            (None, None) if crowded => self.new_tab(ctx),
            (None, None) => self.split(ctx, SplitDir::Horizontal),
        };
        let Some(pane) = pane else {
            self.toast_err(t("Could not open a shell.").into());
            return;
        };
        // An explicit launch must reveal its destination even from Overview or the editor.
        if place.is_some() { self.focus_pane(pane); } else { self.ensure_terminals_visible(); }
        // Only a plain shell preset reaches this path.
        if let Some(p) = place {
            self.last_agent_place = if p == 4 { 0 } else { p };
        }
        let mut project = None;
        let command = self.launch_command_for_profile(&preset, &preset.command, None);
        if let Some(p) = self.panes.get_mut(&pane) {
            p.preset = Some(preset.id.clone());
            p.active_profile = None;
            p.resume = None;
            p.rate_limit = None;
            p.last_limit_sig = None;
            p.last_trust_sig = None;
            p.rate_limit_dismissed = false;
            p.dismissed_limit_sigs.clear();
            p.dismissed_limit_patterns.clear();
            p.pre_turn_limit_count = 0;
            p.limit_ignore_until = None;
            p.turn_started_output_seq = p.output_seq;
            p.last_limit_scan_seq = p.output_seq;
            p.limit_wait_new_turn = false;
            p.type_command(command);
            project = Some(p.project);
        }
        if let Some(project) = project {
            self.push_agent_log(
                crate::profiles::LogLevel::Info,
                Some(project),
                Some(pane),
                None,
                tf("Requested launch of {}", &[&preset.name]),
            );
            self.actions
                .push(Action::SetProjectPreset(project, Some(preset.id)));
        }
    }

    /// A built-in agent's program missing from the PATH a new pane gets, and whether npm (that
    /// installs it) is missing too. None when it is there, when that PATH isn't known yet, or
    /// for a program TernaryCode knows no install for (an alias or a script is fine there).
    pub(crate) fn missing_agent(&self, preset: &Preset) -> Option<(String, bool)> {
        let install = preset.agent.and_then(tc_core::agent::install_command)?;
        let program = tc_core::agent::command_program(&preset.command)?;
        #[cfg(windows)]
        let path = crate::cli::pane_path()?;
        #[cfg(not(windows))]
        let path = self.lsp.path_env.clone()?;
        if tc_lsp::servers::resolve(program, &path).is_some() {
            return None;
        }
        let npm = tc_core::agent::needs_npm(install) && tc_lsp::servers::resolve("npm", &path).is_none();
        Some((program.to_string(), npm))
    }

    /// Whether a pane's shell finds the program a preset starts: false only when we know the
    /// PATH it started with (Windows) and the program isn't on it.
    fn pane_finds(&self, pane: PaneId, preset: &Preset) -> bool {
        let Some(path) = self.panes.get(&pane).and_then(|p| p.spawn_path.as_ref()) else { return true };
        let Some(program) = tc_core::agent::command_program(&preset.command) else { return true };
        preset.agent.and_then(tc_core::agent::install_command).is_none() || tc_lsp::servers::resolve(program, path).is_some()
    }

    /// Types `command` in the project's shell waiting at its prompt, or in a new tab.
    fn type_in_terminal(&mut self, ctx: &egui::Context, command: String) {
        let pane = match self.idle_command_pane() {
            Some(id) => {
                if self.panes.get(&id).is_some_and(Pane::dormant) {
                    self.wake(ctx, id);
                }
                Some(id)
            }
            None => self.new_tab(ctx),
        };
        let Some(pane) = pane else { return };
        if let Some(p) = self.panes.get_mut(&pane) {
            p.type_command(command);
        }
        self.focus_pane(pane);
    }

    pub fn launch_command(&self, preset: &Preset, command: &str) -> String {
        // Without the per-launch settings file (it could not be written) the flags would pass
        // empty arguments: the agent starts as typed.
        let integration = preset
            .agent
            .filter(|_| self.per_launch)
            .map(|a| self.settings.integration(a))
            .unwrap_or(Integration::Off);
        // Without permission prompts, when that was chosen for this agent in Run Agent.
        let mut command = command.trim().to_string();
        if let Some(flag) = preset.agent.filter(|a| self.skips_permissions(*a)).and_then(tc_agent::sessions::skip_permissions_flag)
            && !command.split_whitespace().any(|w| w == flag)
        {
            command = format!("{command} {flag}");
        }
        let command = integrate::launch_command_with(&command, preset.agent, integration, self.codex_hooks, self.codex_own_notify);
        // The preset's environment (Settings → Agents), set for this command.
        integrate::with_env(&command, &preset.env)
    }

    /// Run Agent starts this agent without its permission prompts.
    pub fn skips_permissions(&self, agent: AgentKind) -> bool {
        self.settings.skip_permissions.iter().any(|s| s == agent.slug())
    }

    /// Default Chat permission mode for `agent`, respecting global `skip_permissions`.
    pub(crate) fn default_chat_mode_for(&self, agent: AgentKind) -> Option<String> {
        self.skips_permissions(agent)
            .then(|| tc_chat::bypass_mode_id(agent).map(str::to_string))
            .flatten()
    }

    pub fn set_skips_permissions(&mut self, agent: AgentKind, on: bool) {
        const fn safe_default_chat_mode(agent: AgentKind) -> &'static str {
            match agent {
                AgentKind::Antigravity => "auto",
                AgentKind::Claude => "acceptEdits",
                AgentKind::Codex => "on-request",
                AgentKind::OpenCode => "build",
                AgentKind::Gemini | AgentKind::Custom | AgentKind::Devin => "default",
            }
        }
        self.settings.skip_permissions.retain(|s| s != agent.slug());
        if on {
            self.settings.skip_permissions.push(agent.slug().to_string());
        }
        let matching_panes: Vec<(tc_core::PaneId, Option<String>)> = self
            .chats
            .iter()
            .filter(|(_, chat)| chat.agent == agent)
            .map(|(&pane_id, chat)| (pane_id, chat.mode.clone()))
            .collect();
        for (pane_id, cur_mode) in matching_panes {
            if self.team.link(pane_id).is_some() { continue; }
            let is_plan = cur_mode
                .as_deref()
                .is_some_and(|m| m.to_ascii_lowercase().contains("plan"));
            if is_plan {
                continue;
            }
            if on {
                if let Some(bypass_id) = tc_chat::bypass_mode_id(agent) {
                    self.chat_select_mode(pane_id, bypass_id.to_string());
                } else if let Some(driver) = self.chats.get(&pane_id).and_then(|c| c.driver.as_ref()) {
                    driver.send(tc_chat::ChatCommand::SetBypass(true));
                }
            } else if cur_mode
                .as_deref()
                .is_some_and(|m| tc_chat::is_bypass_mode(agent, Some(m)))
            {
                let safe_mode = safe_default_chat_mode(agent).to_string();
                self.chat_select_mode(pane_id, safe_mode);
            } else if let Some(driver) = self.chats.get(&pane_id).and_then(|c| c.driver.as_ref()) {
                driver.send(tc_chat::ChatCommand::SetBypass(false));
            }
        }
        self.settings_changed();
    }

    fn resume(&mut self, ctx: &egui::Context, pane: PaneId) {
        if let Some((agent, _)) = self.panes.get(&pane).and_then(|p| p.resume.as_ref()) {
            if !tc_chat::supported(*agent) {
                self.toast_err(t("This saved provider has no native chat driver.").into());
                return;
            }
            self.execute_handoff_to_chat(ctx, pane, false);
        }
    }

    pub(crate) fn restart_shell(&mut self, ctx: &egui::Context, id: PaneId) {
        // Only a pane without a shell: a sleeping pane drawn as Enter is pressed asks both to
        // wake and to restart.
        if self.panes.get(&id).is_none_or(Pane::alive) {
            return;
        }
        let mut worker_env;
        let mut env = &self.base_env;
        if self.team.link(id).is_some_and(|link| link.provider == AgentKind::OpenCode) {
            let preset = self.preset_for_agent(AgentKind::OpenCode);
            match self.opencode_worker_config(preset.env.get(integrate::ENV_OPENCODE_CONFIG)) {
                Ok(Some(config)) => {
                    worker_env = self.base_env.clone();
                    worker_env.push((integrate::ENV_OPENCODE_CONFIG.into(), config));
                    env = &worker_env;
                }
                Ok(None) => {}
                Err(error) => { self.toast_err(error); return; }
            }
        }
        let spawn_hook = self.hooks.as_ref().map(|h| {
            (
                h.path().to_string_lossy().into_owned(),
                h.register(id),
            )
        });
        let dark = ctx.global_style().visuals.dark_mode;
        let palette = self.scheme(dark).into();
        let spawn = SpawnCtx {
            rt: self.rt.handle(),
            tx: &self.tx,
            ctx,
            env,
            hook: spawn_hook,
            scrollback: self.settings.scrollback,
            palette,
            cursor: cursor_style(self.settings.cursor_shape),
            blink: self.settings.cursor_blink,
            long_command: Duration::from_secs(self.settings.long_command_secs.max(1)),
        };
        if let Some(p) = self.panes.get_mut(&id) {
            p.start_shell(&spawn);
        }
    }

    /// Takes panes out of the attention queue as if looked at (a finished turn reads as idle
    /// after), without going to them.
    fn mark_seen(&mut self, panes: &[PaneId]) {
        let now = Instant::now();
        for id in panes {
            if let Some(p) = self.panes.get_mut(id) {
                p.tracker.mark_seen(now);
                self.notified.insert(*id, p.tracker.ask);
            }
        }
    }

    pub fn toast(&mut self, text: String) {
        self.toast_with(ToastKind::Info, text, None);
    }

    /// Something worked ("Saved app.rs.").
    pub fn toast_ok(&mut self, text: String) {
        self.toast_with(ToastKind::Ok, text, None);
    }

    /// Something failed.
    pub fn toast_err(&mut self, text: String) {
        self.toast_with(ToastKind::Err, text, None);
    }

    /// A message with an icon of its kind and, maybe, one action (Undo, Show…). A line break
    /// splits it into a title and a quieter line under it. The same message again replaces the
    /// one shown; more than three at once, the oldest goes.
    pub fn toast_with(&mut self, kind: ToastKind, text: String, action: Option<(String, Action)>) {
        let (text, body) = match text.split_once('\n') {
            Some((title, body)) => (title.trim_end().to_string(), Some(body.trim().to_string()).filter(|b| !b.is_empty())),
            None => (text, None),
        };
        self.toasts.retain(|t| t.text != text || t.body != body);
        self.toasts.push(Toast { text, body, kind, action, at: Instant::now() });
        let over = self.toasts.len().saturating_sub(TOASTS_AT_ONCE);
        self.toasts.drain(..over);
    }

    /// Editor files with changes not saved ("main.rs · not saved"), of one project or all.
    fn unsaved_files(&self, project: Option<ProjectId>) -> Vec<Busy> {
        self.editors
            .iter()
            .filter(|(id, _)| project.is_none_or(|p| p == **id))
            .flat_map(|(_, e)| e.files.iter())
            .filter(|f| f.dirty() && !f.read_only)
            .map(|f| Busy { text: tf("{} · not saved", &[&f.name()]), file: true })
            .collect()
    }

    /// Programs that quitting would stop.
    fn busy_panes(&self) -> Vec<Busy> {
        let mut out = Vec::new();
        for project in &self.projects {
            for id in project.panes() {
                if let Some(what) = self.panes.get(&id).and_then(Pane::busy_with) {
                    // "Claude Code · storefront": the dialog lists the program, its project at the right.
                    out.push(Busy { text: format!("{what} · {}", self.project_label(project.id)), file: false });
                } else if let Some(chat) = self.chats.get(&id)
                    && chat.turn_state.is_busy()
                {
                    out.push(Busy {
                        text: format!("{} · {}", chat.agent.label(), self.project_label(project.id)),
                        file: false,
                    });
                }
            }
        }
        out
    }

    /// The Center Stage shows a document and no terminal has the keyboard (⌘F then searches it).
    fn doc_has_keyboard(&self, ctx: &egui::Context) -> bool {
        let Some(pid) = self.active else { return false };
        if self.zen_mode {
            return false;
        }
        let on_file = self.project(pid).is_some_and(|p| matches!(p.stage_view, crate::project::StageView::File(_)))
            || (self.panel_expanded(pid) && self.panel_tab(pid) == Some(ui::panel::PanelTab::Files));
        if !on_file {
            return false;
        }
        let Some(e) = self.editors.get(&pid) else { return false };
        if e.file().and_then(|f| f.doc.as_ref()).is_none() {
            return false;
        }
        !self.terminal_focused(ctx) && !self.chat_focused(ctx)
    }

    /// Starts the update's installer and quits; the new version opens by itself and restores
    /// the workspace. On macOS and Linux (the .tar.gz) the update is put in place while the app
    /// runs, and the app then restarts in place: the programs in the panes keep running.
    fn install_update(&mut self, ctx: &egui::Context) {
        #[cfg(unix)]
        if crate::update::restarts_in_place()
            && let Some(prepared) = self.updater.prepared()
        {
            if !std::mem::replace(&mut self.updating, true) {
                self.toast(t("Installing the update…").to_string());
                let (tx, ctx) = (self.app_tx.clone(), ctx.clone());
                std::thread::spawn(move || {
                    let _ = tx.send(AppMsg::UpdateInstalled(crate::update::install_for_restart(&prepared)));
                    ctx.request_repaint();
                });
            }
            return;
        }
        match self.updater.launch_installer() {
            Ok(()) => self.quit_now(ctx),
            Err(e) => {
                self.dialog = Some(Dialog::Message(
                    t("Software Update").to_string(),
                    tf("The update could not be installed: {}", &[&e]),
                ))
            }
        }
    }

    fn quit_now(&mut self, ctx: &egui::Context) {
        self.save_and_wait();
        self.lsp_stop_all();
        self.end_programs();
        self.allow_close = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// Ends every pane's program as the app quits, the way closing its terminal does, and
    /// makes sure none is left behind (waits at most 1.5 s, only for those that do not end).
    fn end_programs(&mut self) {
        self.stop_all_chats();
        self.stop_all_automations();
        let ptys: Vec<_> = self.panes.values_mut().filter_map(Pane::take_for_quit).collect();
        tc_term::pty::hang_up_all(&ptys, Duration::from_millis(1500));
    }

    /// Restarts as `exe` (the new version, or this one) in this same process: the panes'
    /// programs keep running, and the new run takes them over (`crate::handoff`). Should that
    /// fail, `exe` opens once this run has quit, as after any update.
    #[cfg(unix)]
    pub(crate) fn restart_in_place(&mut self, ctx: &egui::Context, exe: &Path) {
        use std::os::unix::process::CommandExt;
        // Nothing is lost on the way: hooks sent from now on wait in the socket, and output in
        // the terminals, for the new run; what already arrived is taken in first.
        self.stop_all_chats();
        self.stop_background_automations();
        let hooks = self.hooks.take().and_then(|h| h.handoff().ok());
        for pane in self.panes.values() {
            pane.stop_reading();
        }
        self.process_messages(ctx);
        self.save_and_wait();
        self.lsp_stop_all();
        crate::handoff::clean();
        let now = Instant::now();
        let dir = crate::handoff::dir();
        let panes = self.panes.values_mut().filter_map(|p| p.hand_over(&dir, now)).collect();
        let handoff = crate::handoff::Handoff::new(hooks, panes);
        let err = match handoff.write() {
            Ok(path) => {
                let mut cmd = std::process::Command::new(exe);
                cmd.env(crate::handoff::ENV, path);
                // The rest of an end-to-end script runs in the new run.
                #[cfg(debug_assertions)]
                {
                    cmd.env("TERNARYCODE_DEV_SCRIPT", self.devtest.rest());
                    if let Some(tag) = self.devtest.remembered_chat {
                        cmd.env("TERNARYCODE_DEV_CHAT_TAG", tag.to_string());
                    }
                }
                cmd.exec()
            }
            Err(e) => e,
        };
        eprintln!("TernaryCode could not restart in place: {err}");
        // The fds kept for the new run close with this one; the new version opens after it.
        handoff.close();
        crate::handoff::clean();
        let _ = std::process::Command::new("/bin/sh")
            .args(["-c", r#"while kill -0 "$1" 2>/dev/null; do sleep 0.2; done; exec "$2""#, "ternarycode-restart"])
            .arg(std::process::id().to_string())
            .arg(exe)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .process_group(0)
            .spawn();
        self.quit_now(ctx);
    }

    /// Takes over the panes the previous run handed over: their programs go on in them. A pane
    /// that is not in the workspace any more has its program ended.
    #[cfg(unix)]
    fn adopt_panes(&mut self, ctx: &egui::Context, handed: Vec<crate::handoff::Handed>) {
        let dark = ctx.global_style().visuals.dark_mode;
        let spawn = SpawnCtx {
            rt: self.rt.handle(),
            tx: &self.tx,
            ctx,
            env: &self.base_env,
            hook: None,
            scrollback: self.settings.scrollback,
            palette: self.scheme(dark).into(),
            cursor: cursor_style(self.settings.cursor_shape),
            blink: self.settings.cursor_blink,
            long_command: Duration::from_secs(self.settings.long_command_secs.max(1)),
        };
        for h in handed {
            match self.panes.get_mut(&h.id) {
                Some(pane) => {
                    // What it asks was notified (or not) by the previous run: not again.
                    if pane.adopt(h, &spawn) {
                        self.notified.insert(pane.id, pane.tracker.ask);
                    }
                }
                None => {
                    let _ = std::fs::remove_file(&h.screen);
                    // Dropped: hung up, as a closed pane's.
                    drop(tc_term::pty::LocalPty::adopt(h.master, h.pid));
                }
            }
        }
        crate::handoff::clean();
    }

    pub(crate) fn install_record_path(agent: AgentKind) -> PathBuf {
        paths::integrations_dir().join(format!("{}-install.json", agent.slug()))
    }

    fn sync_devin_mcp(hooks: &integrate::Hooks, config: &Path) -> Result<(), String> {
        let path = config.with_file_name("mcp_config.json");
        if path.is_symlink() {
            return Err("Leaving symlinked mcp_config.json unchanged".into());
        }
        let plan = integrate::plan_devin_mcp(hooks, &path)?;
        if plan.before.as_deref() != Some(&plan.after) {
            let record = integrate::apply(&plan, &paths::integrations_dir().join("backup")).map_err(|e| e.to_string())?;
            tc_core::persist::save_json(&paths::integrations_dir().join("devin-mcp.json"), &record).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub(crate) fn sync_manual_integrations(&mut self) {
        self.base_env.retain(|(k, _)| !k.starts_with("TC_MANUAL_"));
        self.base_env.extend(tc_agent::manual::modes(&self.settings));
        if cfg!(test) || std::env::var_os("TERNARYCODE_DATA_DIR").is_some() {
            return;
        }
        if self.settings.integration(AgentKind::Devin) == Integration::Off {
            let path = paths::integrations_dir().join("devin-mcp.json");
            if let Ok(bytes) = std::fs::read(&path)
                && let Ok(record) = serde_json::from_slice::<InstallRecord>(&bytes)
            {
                match integrate::uninstall(&record, &self.hook_bin) {
                    Ok(_) => { let _ = std::fs::remove_file(path); }
                    Err(e) => self.toast(e),
                }
            }
        } else if let Some(config) = Self::agent_config_path(AgentKind::Devin)
            && (config.parent().is_some_and(Path::is_dir) || tc_agent::sessions::devin_executable(&paths::home_dir()).is_some())
            && let Err(e) = Self::sync_devin_mcp(&self.hook_bin, &config)
        {
            self.toast_err(e);
        }
    }

    pub(crate) fn agent_config_path(agent: AgentKind) -> Option<PathBuf> {
        let home = paths::home_dir();
        match agent {
            AgentKind::Claude => Some(home.join(".claude/settings.json")),
            AgentKind::Devin => Some(integrate::devin_config_dir(&home).join("config.json")),
            AgentKind::Codex => Some(home.join(".codex/config.toml")),
            AgentKind::Gemini => Some(home.join(".gemini/settings.json")),
            AgentKind::Antigravity => Some(home.join(".gemini/config/plugins/ternarycode/hooks.json")),
            AgentKind::OpenCode => Some(
                std::env::var_os("XDG_CONFIG_HOME")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| home.join(".config"))
                    .join("opencode/plugins/ternarycode.js"),
            ),
            _ => None,
        }
    }

    /// Rewrites per-launch integration files and refreshes the agent browser env vars in
    /// `self.base_env` when Settings → Browser → Agents can use the browser changes.
    pub fn refresh_browser_pane_env(&mut self) {
        let codex_config = std::fs::read_to_string(paths::home_dir().join(".codex/config.toml")).ok();
        let Ok(fresh) = self.hook_bin.pane_env(&paths::integrations_dir(), self.settings.browser_agents, codex_config.as_deref()) else {
            return;
        };
        const MANAGED: &[&str] = &[
            integrate::ENV_CLAUDE_SETTINGS,
            integrate::ENV_CLAUDE_INSTALLED_SETTINGS,
            integrate::ENV_CLAUDE_MCP,
            integrate::ENV_CODEX_HOOKS,
            integrate::ENV_CODEX_NOTIFY,
            integrate::ENV_CODEX_MCP,
            integrate::ENV_CODEX_GUIDE,
            integrate::ENV_OPENCODE_CONFIG,
            integrate::ENV_BROWSER_AGENTS,
        ];
        self.base_env.retain(|(k, _)| !MANAGED.contains(&k.as_str()));
        self.base_env.extend(fresh);
        // Restart idle Chat drivers on next interaction so toggled Browser MCP / hardening
        // takes effect immediately without losing conversation history or session IDs.
        let idle_chats: Vec<PaneId> = self
            .chats
            .iter()
            .filter(|(_, c)| c.driver.is_some() && !c.turn_state.is_busy())
            .map(|(&id, _)| id)
            .collect();
        for id in idle_chats {
            if let Some(chat) = self.chats.get_mut(&id) {
                chat.stop_driver();
            }
            if self.current_pane() == Some(id) {
                self.ensure_chat_driver(id);
            }
        }
    }

    pub fn installed(&self, agent: AgentKind) -> Option<InstallRecord> {
        let mut cache = self.installed_cache.borrow_mut();
        if let Some(cached) = cache.get(&agent) {
            return cached.clone();
        }
        let rec = std::fs::read(Self::install_record_path(agent))
            .ok()
            .and_then(|data| serde_json::from_slice::<InstallRecord>(&data).ok());
        cache.insert(agent, rec.clone());
        rec
    }

    pub(crate) fn invalidate_installed_cache(&self, agent: Option<AgentKind>) {
        let mut cache = self.installed_cache.borrow_mut();
        match agent {
            Some(a) => {
                cache.remove(&a);
            }
            None => cache.clear(),
        }
        self.installed_rev.set(self.installed_rev.get().wrapping_add(1));
    }

    pub fn dispatch(&mut self, ctx: &egui::Context, action: Action) {
        // A shortcut or stale popover must respect the same ownership as the composer.
        match &action {
            Action::ChatSend { pane, .. } | Action::ChatSteer { pane, .. }
            | Action::ChatSelectModel { pane, .. } | Action::ChatSelectEffort { pane, .. }
            | Action::ChatSelectMode { pane, .. } | Action::ChatResolveApproval { pane, .. }
            | Action::ChatResolveQuestion { pane, .. }
            | Action::ChatDismissQuestion(pane) | Action::ChatPickAttachment(pane)
            | Action::ChatCompact(pane) | Action::ChatPasteClipboard(pane)
            | Action::ChatRetry(pane) | Action::ChatOpenSessions(pane)
            | Action::ChatProvider(pane, ..) | Action::SetPaneProfile(pane, _)
                if self.team.read_only(*pane) => return,
            _ => {}
        }
        match action {
            Action::InitGit(id) => {
                let Some(p) = self.project(id).filter(|p| !p.missing && p.git.is_none() && p.worktree.is_none()) else { return };
                if crate::project::can_init_git(&p.path) {
                    self.dialog = Some(Dialog::InitGit(id, p.path.clone()));
                } else {
                    self.dispatch(ctx, Action::AddProject);
                }
            }
            Action::AddProject => {
                self.dialog = Some(Dialog::AddProject {
                    path: String::new(),
                    then: 0,
                    found: None,
                })
            }
            Action::AddProjectPath(path) => self.add_project(ctx, path),
            Action::OpenTarget(target) => self.open_target(ctx, &target),
            Action::SelectProject(id) => {
                if let Some(path) = self.project(id).map(|p| p.path.clone()) {
                    self.reveal_sidebar_project(id);
                    // A folder that could not be watched (not there at launch) is tried again.
                    self.watchers.watch(id, path, self.app_tx.clone(), ctx.clone());
                    self.active = Some(id);
                    self.request_project_sessions_refresh(id, Duration::from_secs(10));
                    self.show_focus();
                    self.focus_request = self.current_pane();
                    self.mark_dirty();
                }
            }
            Action::MoveProject(id, up) => self.move_project(id, up),
            Action::MoveActiveProject(up) => {
                if let Some(id) = self.active.and_then(|id| self.root_project(id)).map(|x| x.id) {
                    self.move_project(id, up);
                }
            }
            Action::SelectProjectIndex(i) => {
                if let Some(id) = self.top_order().get(i).copied() {
                    self.dispatch(ctx, Action::SelectProject(id));
                }
            }
            Action::RemoveProject(id) => {
                // Its worktrees leave the list with it (their folders stay).
                let worktrees = self.worktrees_of(id);
                let mut busy: Vec<Busy> = std::iter::once(id)
                    .chain(worktrees.iter().copied())
                    .filter_map(|x| self.project(x))
                    .flat_map(|p| p.panes())
                    .flat_map(|pid| self.close_impact(pid))
                    .collect();
                for pid in std::iter::once(id).chain(worktrees.iter().copied()) {
                    busy.extend(self.unsaved_files(Some(pid)));
                }
                for w in &worktrees {
                    if let Some(name) = self.project(*w).map(|p| p.name.clone()) {
                        busy.push(Busy { text: tf("{} · worktree, its folder stays", &[&name]), file: false });
                    }
                }
                if busy.is_empty() {
                    self.remove_project(id);
                } else {
                    self.dialog = Some(Dialog::ConfirmRemove(id, busy));
                }
            }
            Action::RemoveProjectNow(id) => self.remove_project(id),
            Action::RenamePane(id, title) => {
                let mut project = None;
                if let Some(p) = self.panes.get_mut(&id) {
                    p.title = Some(title.trim().to_string()).filter(|t| !t.is_empty());
                    project = Some(p.project);
                }
                // A tab shows its own title before its focused pane's: a stale one (from the saved
                // workspace) would hide the rename.
                if let Some(p) = project.and_then(|pid| self.project_mut(pid)) {
                    for tab in p.tabs.iter_mut().filter(|t| t.focused == id) {
                        tab.title = None;
                    }
                }
                self.mark_dirty();
            }
            Action::SetProjectColor(id, c) => {
                if let Some(p) = self.project_mut(id) {
                    p.color = c;
                }
                self.mark_dirty();
            }
            a @ (Action::SetWebProfile(..)
            | Action::SetGlobalWebProfile(_)
            | Action::NewWebProfile(_)
            | Action::EditWebProfile(_)
            | Action::CreateWebProfile { .. }
            | Action::SaveWebProfile { .. }
            | Action::ClearWebProfile(_)
            | Action::ClearWebProfileNow(_)
            | Action::DeleteWebProfile(_)
            | Action::DeleteWebProfileNow(_)
            | Action::ManageWebProfiles) => self.web_profile_action(a),
            Action::SetProjectPreset(id, preset) => {
                if let Some(p) = self.project_mut(id) {
                    p.preset = preset;
                }
                self.mark_dirty();
            }
            Action::RevealProject(id) => {
                if let Some(p) = self.project(id) {
                    platform::reveal(&p.path);
                }
            }
            Action::NewTab => {
                if let Some(p) = self.active.and_then(|id| self.project_mut(id)) {
                    p.stage_view = crate::project::StageView::Terminal;
                    p.prune_inactive_stage_tools();
                }
                self.ensure_terminals_visible();
                self.new_tab(ctx);
            }
            Action::SelectTab(i) => {
                if let Some(p) = self.active.and_then(|id| self.project_mut(id))
                    && i < p.tabs.len()
                {
                    p.active_tab = i;
                    p.stage_view = crate::project::StageView::Terminal;
                    p.prune_inactive_stage_tools();
                    self.ensure_terminals_visible();
                    self.focus_request = self.current_pane();
                    self.mark_dirty();
                }
            }
            Action::NextTab | Action::PrevTab => {
                if let Some(p) = self.active.and_then(|id| self.project_mut(id))
                    && !p.tabs.is_empty()
                {
                    let n = p.tabs.len();
                    p.active_tab = if action == Action::NextTab {
                        (p.active_tab + 1) % n
                    } else {
                        (p.active_tab + n - 1) % n
                    };
                    p.stage_view = crate::project::StageView::Terminal;
                    p.prune_inactive_stage_tools();
                    self.ensure_terminals_visible();
                    self.focus_request = self.current_pane();
                    self.mark_dirty();
                }
            }
            Action::MoveTab { from, to } => {
                if let Some(p) = self.active.and_then(|id| self.project_mut(id))
                    && from < p.tabs.len()
                    && to <= p.tabs.len()
                    && to != from
                    && to != from + 1
                {
                    let active = p.tabs.get(p.active_tab).map(|t| t.focused);
                    let tab = p.tabs.remove(from);
                    let to = if to > from { to - 1 } else { to };
                    p.tabs.insert(to.min(p.tabs.len()), tab);
                    if let Some(f) = active {
                        p.active_tab = p.tabs.iter().position(|t| t.focused == f).unwrap_or(0);
                    }
                    self.mark_dirty();
                }
            }
            Action::MergeTab { tab, target, dir, before } => {
                if let Some(p) = self.active.and_then(|id| self.project_mut(id))
                    && tab < p.tabs.len()
                    && tab != p.active_tab
                    && p.tab().is_some_and(|t| t.layout.contains(target))
                {
                    let moved = p.tabs.remove(tab);
                    if tab < p.active_tab {
                        p.active_tab -= 1;
                    }
                    let focused = moved.focused;
                    if let Some(t) = p.tab_mut()
                        && t.layout.insert(target, moved.layout, dir, before)
                    {
                        t.zoomed = None;
                        t.focused = focused;
                    }
                    self.focus_request = Some(focused);
                    self.mark_dirty();
                }
            }
            Action::CloseTab(i) => {
                let busy: Vec<Busy> = self
                    .active_project()
                    .and_then(|p| p.tabs.get(i))
                    .map(|tab| {
                        tab.layout.panes().iter().flat_map(|id| self.close_impact(*id)).collect()
                    })
                    .unwrap_or_default();
                if busy.is_empty() {
                    self.dispatch(ctx, Action::CloseTabNow(i));
                } else {
                    let panes = self.active_project().and_then(|p| p.tabs.get(i)).map(|t| t.layout.panes()).unwrap_or_default();
                    self.dialog = Some(Dialog::ConfirmCloseTab(panes, busy));
                }
            }
            Action::ClosePanesNow(panes) => {
                for id in panes {
                    if self.panes.contains_key(&id) {
                        self.request_close_pane(id);
                    }
                }
            }
            Action::CloseTabNow(i) => {
                let panes = self
                    .active_project()
                    .and_then(|p| p.tabs.get(i))
                    .map(|t| t.layout.panes())
                    .unwrap_or_default();
                let impact: Vec<_> = panes.iter().flat_map(|id| self.close_impact(*id)).collect();
                if impact.is_empty() {
                    for id in panes {
                        self.close_pane(ctx, id);
                    }
                } else {
                    self.dialog = Some(Dialog::ConfirmCloseTab(panes, impact));
                }
            }
            Action::MovePane { pane, target, dir, before } => {
                if let Some(p) = self.active.and_then(|id| self.project_mut(id))
                    && let Some(tab) = p.tab_mut()
                    && pane != target
                    && tab.layout.contains(pane)
                    && tab.layout.contains(target)
                    && tab.layout.remove(pane)
                {
                    tab.layout.insert(target, Layout::Pane(pane), dir, before);
                    tab.zoomed = None;
                    tab.focused = pane;
                    self.focus_request = Some(pane);
                    self.mark_dirty();
                }
            }
            Action::PaneToTab(pane) => {
                if let Some(p) = self
                    .panes
                    .get(&pane)
                    .map(|x| x.project)
                    .or_else(|| self.browsers.get(&pane).map(|b| b.project))
                    .and_then(|id| self.projects.iter_mut().find(|p| p.id == id))
                    && let Some(i) = p.tab_of(pane)
                    && p.tabs[i].layout.remove(pane)
                {
                    if p.tabs[i].focused == pane {
                        p.tabs[i].focused = p.tabs[i].layout.panes()[0];
                    }
                    if p.tabs[i].zoomed == Some(pane) || p.tabs[i].layout.panes().len() <= 1 {
                        p.tabs[i].zoomed = None;
                    }
                    p.tabs.insert(
                        i + 1,
                        Tab {
                            layout: Layout::Pane(pane),
                            focused: pane,
                            title: None,
                            zoomed: None,
                        },
                    );
                    p.active_tab = i + 1;
                    self.focus_request = Some(pane);
                    self.mark_dirty();
                }
            }
            Action::ToggleZoomPane(pane) => {
                if let Some(pid) = self.panes.get(&pane).map(|x| x.project).or_else(|| self.browsers.get(&pane).map(|b| b.project))
                    && let Some(p) = self.projects.iter_mut().find(|p| p.id == pid)
                    && let Some(ti) = p.tab_of(pane)
                {
                    let tab = &mut p.tabs[ti];
                    if tab.layout.panes().len() > 1 {
                        tab.zoomed = if tab.zoomed == Some(pane) { None } else { Some(pane) };
                        tab.focused = pane;
                        self.focus_request = Some(pane);
                    } else {
                        tab.zoomed = None;
                    }
                }
            }
            Action::MoveEditorTab { project, from, to } => {
                if let Some(ed) = self.editors.get_mut(&project)
                    && from < ed.files.len()
                    && to <= ed.files.len()
                {
                    let target = if from < to { to.saturating_sub(1) } else { to }.min(ed.files.len() - 1);
                    if from != target {
                        let active_path = ed.files.get(ed.active).map(|f| f.path.clone());
                        let moved = ed.files.remove(from);
                        ed.files.insert(target, moved);
                        if let Some(ap) = active_path
                            && let Some(idx) = ed.files.iter().position(|f| f.path == ap)
                        {
                            ed.active = idx;
                        }
                    }
                }
            }
            Action::MoveBrowserTab { project, from, to } => {
                if let Some(panel) = self.panel_mut(project)
                    && from < panel.pages.len()
                    && to <= panel.pages.len()
                {
                    let target = if from < to { to.saturating_sub(1) } else { to }.min(panel.pages.len() - 1);
                    if from != target {
                        let moved = panel.pages.remove(from);
                        panel.pages.insert(target, moved);
                        self.mark_dirty();
                    }
                }
            }
            Action::SelectStageFile(path) => {
                if let Some(pid) = self.active {
                    self.release_page_keyboard();
                    if let Some(e) = self.editors.get_mut(&pid)
                        && let Some(idx) = e.files.iter().position(|f| f.path == path)
                    {
                        e.select_file(idx);
                        if let Some(p) = self.project_mut(pid) {
                            p.stage_view = crate::project::StageView::File(path);
                            p.prune_inactive_stage_tools();
                        }
                    }
                }
            }
            Action::SelectStageTool(tool) => {
                if let Some(pid) = self.active {
                    self.release_page_keyboard();
                    if let Some(p) = self.project_mut(pid) {
                        p.open_stage_tool(tool);
                    }
                }
            }
            Action::CloseStageTool(tool) => {
                if let Some(pid) = self.active
                    && let Some(p) = self.project_mut(pid)
                {
                    p.close_stage_tool(&tool);
                    let to_term = p.stage_view == crate::project::StageView::Terminal;
                    if to_term {
                        self.focus_request = self.current_pane();
                    }
                }
            }
            Action::ToggleStageSplit => {
                if let Some(p) = self.active.and_then(|id| self.project_mut(id)) {
                    p.stage_split = !p.stage_split;
                }
            }
            Action::SplitRight => {
                if let Some(p) = self.active.and_then(|id| self.project_mut(id)) {
                    p.stage_view = crate::project::StageView::Terminal;
                    p.prune_inactive_stage_tools();
                }
                self.ensure_terminals_visible();
                self.split(ctx, SplitDir::Horizontal);
            }
            Action::SplitDown => {
                if let Some(p) = self.active.and_then(|id| self.project_mut(id)) {
                    p.stage_view = crate::project::StageView::Terminal;
                    p.prune_inactive_stage_tools();
                }
                self.ensure_terminals_visible();
                self.split(ctx, SplitDir::Vertical);
            }
            Action::ClosePane => {
                // ⌘W closes what has the keyboard: the browser page, else the active non-terminal
                // Center Stage tab (file/diff/history/logs), else the terminal pane typed into
                // (in the Grid, the tile), asking first when a program runs there.
                if !self.overlay_open()
                    && let Some(id) = self.browser_focused_page(ctx)
                {
                    ctx.memory_mut(|m| {
                        if let Some(f) = m.focused() {
                            m.surrender_focus(f);
                        }
                    });
                    self.close_page_from_keyboard(id);
                    return;
                }
                if self.view == View::Focus && !self.overlay_open() {
                    let term_focused = self.terminal_focused(ctx) || self.chat_focused(ctx);
                    let stage_state = self
                        .active
                        .and_then(|id| self.project(id))
                        .map(|p| (p.stage_view.clone(), p.stage_split));
                    if let Some((stage_view, split)) = stage_state
                        && (!split || !term_focused)
                    {
                        match stage_view {
                            crate::project::StageView::File(path) => {
                                if let Some(i) = self
                                    .active
                                    .and_then(|id| self.editors.get(&id))
                                    .and_then(|e| e.files.iter().position(|f| f.path == path))
                                {
                                    self.dispatch(ctx, Action::CloseFile(i));
                                    return;
                                }
                            }
                            crate::project::StageView::ChangesDiff => {
                                self.dispatch(ctx, Action::CloseStageTool(crate::project::StageTool::ChangesDiff));
                                self.last_panel_close_at = Some(Instant::now());
                                return;
                            }
                            crate::project::StageView::HistoryDetail => {
                                self.dispatch(ctx, Action::CloseStageTool(crate::project::StageTool::HistoryDetail));
                                self.last_panel_close_at = Some(Instant::now());
                                return;
                            }
                            crate::project::StageView::Terminal => {}
                        }
                    }
                    if !term_focused && (self.editor_keyboard || self.editor_has_keyboard(ctx))
                        && let Some(i) = self.editor_mut().filter(|e| !e.files.is_empty()).map(|e| e.active)
                    {
                        self.dispatch(ctx, Action::CloseFile(i));
                        return;
                    }
                }
                let chat_close = self.view == View::Focus
                    && self.chat_focused(ctx)
                    && !self.overlay_open()
                    && !self.inspect.preview_open()
                    && self.chat_switch_modal_pane().is_none()
                    && !self.review_full()
                    && !egui::Popup::is_any_open(ctx)
                    && self.current_pane().is_some_and(|id| {
                        self.pane_mode(id) == tc_core::model::PaneMode::Chat
                            && ctx.memory(|m| m.has_focus(egui::Id::new(("chat-composer", id)))
                                || m.has_focus(egui::Id::new(("chat-search-input", id))))
                    });
                if (self.terminals_take_keys() || chat_close)
                    && let Some(id) = self.target_pane()
                {
                    // Brief safety cooldown right after closing the last Browser tab or Stage
                    // file/tool tab so an extra reflex ⌘W tap never kills a running Agent/terminal pane.
                    if self.last_panel_close_at.is_some_and(|t| t.elapsed() < Duration::from_millis(450)) {
                        return;
                    }
                    self.request_close_pane(id);
                }
            }
            Action::ClosePaneId(id) => self.request_close_pane(id),
            Action::ClosePaneNow(id) => self.close_pane(ctx, id),
            Action::PanelSideBySide(project) => {
                if let Some(panel) = self.panel_mut(project) {
                    panel.side_by_side = true;
                }
            }
            Action::FocusPane(id) => self.focus_pane(id),
            Action::GridShowTab(project, index) => {
                let chosen = self.project(project).and_then(|p| {
                    let pane = p.tabs.get(index)?.focused;
                    let asks = p.panes().iter().filter_map(|id| self.panes.get(id)).map(|x| x.tracker.ask).max().unwrap_or(0);
                    let typing = self.grid_focus.is_some_and(|f| p.tab_of(f).is_some());
                    Some((pane, asks, typing))
                });
                if let Some((pane, asks, typing)) = chosen {
                    // Typing into this tile: the keyboard follows to the tab chosen.
                    if typing {
                        self.grid_focus = None;
                        self.focus_request = (self.pane_mode(pane) == tc_core::model::PaneMode::Terminal).then_some(pane);
                    }
                    self.grid_pick.insert(project, crate::app::GridPick { pane, manual: true, asks });
                }
            }
            Action::OpenGridTile => {
                if self.view == View::Grid
                    && let Some(pane) = self.grid_focus
                {
                    self.focus_pane(pane);
                }
            }
            // A page with the keyboard: ⌘[ ⌘] go back and forward in it.
            Action::NextPane | Action::PrevPane if self.browser_focus.is_some_and(|id| self.browsers.contains_key(&id)) => {
                if let Some(b) = self.browser_focus.and_then(|id| self.browsers.get(&id)) {
                    if action == Action::NextPane {
                        b.forward();
                    } else {
                        b.back();
                    }
                }
            }
            Action::NextPane | Action::PrevPane => {
                if let Some(p) = self.active.and_then(|id| self.project_mut(id))
                    && let Some(tab) = p.tab_mut()
                {
                    tab.focused = tab.layout.neighbor(tab.focused, action == Action::NextPane);
                    let f = tab.focused;
                    tab.zoomed = tab.zoomed.map(|_| f);
                    self.ensure_terminals_visible();
                    self.focus_request = Some(f);
                    self.mark_dirty();
                }
            }
            Action::RunPreset(id) => {
                if let Some(project) = self.command_project()
                    && let Some(agent) = self.run_agent_presets().into_iter().find(|p| p.id == id).and_then(|p| p.agent)
                {
                    self.create_native_tab(ctx, project, agent, None, None);
                } else {
                    self.run_preset(ctx, &id, crate::actions::Launch::New, None);
                }
            }
            Action::RunAgent(id, launch, place, profile) => self.run_preset_with_profile(ctx, &id, launch, Some(place), profile),
            Action::RunPresetAnyway(id, launch, place, profile) => {
                self.skip_agent_check = true;
                self.run_preset_with_profile(ctx, &id, launch, place, profile);
            }
            Action::TypeInTerminal(command) => self.type_in_terminal(ctx, command),
            Action::Resume(id) => self.resume(ctx, id),
            Action::DismissResume(id) => {
                // Not offered again after the next restart either.
                if let Some(p) = self.panes.get_mut(&id) {
                    p.resume = None;
                    p.last_agent = None;
                }
                self.mark_dirty();
            }
            Action::WakePane(id) => self.wake(ctx, id),
            Action::GridFilter(f) => {
                self.grid_filter = f;
                self.mark_dirty();
            }
            Action::GridColumns(n) => {
                self.grid_columns = n.min(4);
                self.mark_dirty();
            }
            Action::RestartShell(id) => self.restart_shell(ctx, id),
            Action::NextAttention => {
                let queue = self.attention_queue();
                match self.jumps.next(self.command_pane(), &queue) {
                    Some(pane) => self.focus_pane(pane),
                    None => self.toast(t("No agent is waiting for you.").into()),
                }
            }
            Action::BackAttention => {
                if let Some(pane) = self.jumps.back().filter(|p| self.panes.contains_key(p)) {
                    self.focus_pane(pane);
                }
            }
            Action::ToggleAttention => {
                // The Inbox view (⌥⌘J); again, back to where it was opened from.
                let v = if self.view == View::Inbox { self.inbox_back() } else { View::Inbox };
                self.dialog = None;
                self.dispatch(ctx, Action::SetView(v));
            }
            Action::ToggleAutomations => {
                let v = if self.view == View::Automations {
                    self.automations_back()
                } else {
                    View::Automations
                };
                self.dialog = None;
                self.dispatch(ctx, Action::SetView(v));
            }
            Action::NewAutomation(template_ix) => {
                self.dialog = None;
                self.palette = None;
                if self.view != View::Automations {
                    self.dispatch(ctx, Action::SetView(View::Automations));
                }
                self.open_new_automation_modal(template_ix);
            }
            Action::RunAutomation(id) => {
                self.start_automation_run(&id, crate::automations::RunTrigger::Manual);
            }
            Action::StopAutomation(id) => {
                self.stop_automation_run(&id);
            }
            Action::MarkSeen(id) => self.mark_seen(&[id]),
            Action::MarkAllSeen => {
                let all: Vec<PaneId> = self.attention_queue().iter().map(|e| e.pane).collect();
                self.mark_seen(&all);
                self.mark_all_automation_alerts_reviewed();
            }
            Action::ToggleSidebar => {
                self.settings.sidebar_hidden = !self.settings.sidebar_hidden;
                self.settings_changed();
            }
            Action::Palette => self.open_palette(PaletteMode::All),
            Action::OpenPrompts => self.open_palette(PaletteMode::Prompts),
            Action::AskAgentSelection => self.start_editor_ask_agent(),
            Action::SendPromptTemplate { title, body, submit } => self.send_prompt_template(ctx, &title, &body, submit),
            Action::SwitchProject => self.open_palette(PaletteMode::Projects),
            Action::PickPreset => {
                let Some(project) = self.command_project() else {
                    self.toast(t("Add a project first.").into());
                    return;
                };
                let agent = self.project(project).and_then(|p| p.preset.as_deref())
                    .and_then(|id| self.run_agent_presets().into_iter().find(|p| p.id == id))
                    .and_then(|p| p.agent)
                    .or_else(|| self.project(project)?.active_profile.as_deref()
                        .and_then(|id| self.profile_by_id(id)).map(|p| p.agent).filter(|a| tc_chat::supported(*a)))
                    .unwrap_or(AgentKind::Codex);
                self.create_native_tab(ctx, project, agent, None, None);
            }
            Action::ChatBranch(source) => { self.branch_chat(ctx, source); }
            Action::ChatProvider(pane, agent, model) => {
                if !tc_chat::supported(agent) { return; }
                let Some(c) = self.chats.get_mut(&pane) else { return };
                c.active_popover = crate::chat::ChatPopover::None;
                if c.agent == agent { return; }
                if c.turn_state.is_busy() && c.turn_state != tc_chat::TurnState::Connecting {
                    self.toast(t("Stop or wait for the current turn before switching accounts").into());
                    return;
                }
                let project = self.panes.get(&pane).map(|p| p.project);
                if let Some(target) = self.preferred_profile_for(agent, project) {
                    self.switch_pane_profile_and_resume(ctx, pane, &target.id, false);
                    if let Some(c) = self.chats.get(&pane)
                        && c.agent == agent
                        && self.panes.get(&pane).and_then(|pn| pn.active_profile.as_ref()) == Some(&target.id)
                    {
                        if let Some(model) = model {
                            if c.models.iter().any(|m| m.id == model) {
                                self.chat_select_model(pane, model);
                            } else {
                                self.toast(t("Model unavailable for this account").into());
                            }
                        } else if let Some(c) = self.chats.get_mut(&pane) {
                            c.active_popover = crate::chat::ChatPopover::AgentModel;
                        }
                    }
                } else {
                    self.toast(t("Enable an account for this provider in Accounts first.").into());
                }
            }
            Action::TerminalPreset | Action::PickWorktree(_) => {
                let worktree_requested = if let Action::PickWorktree(id) = action {
                    if !self.project(id).is_some_and(|p| p.git.is_some() && !p.missing) {
                        self.toast_err(t("Git repository unavailable").into());
                        return;
                    }
                    self.dispatch(ctx, Action::SelectProject(id));
                    // The dialog owns the keyboard until it closes. Otherwise a terminal
                    // selected above keeps requesting focus while its input is disabled.
                    self.focus_request = None;
                    true
                } else {
                    false
                };
                if self.active.is_none() {
                    self.toast(t("Add a project first.").into());
                } else {
                    self.monitor_popover = false;
                    self.attention_open = false;
                    self.palette = None;
                    let preferred = self.active_project().and_then(|p| p.preset.clone());
                    let selected = preferred.and_then(|id| self.run_agent_presets().iter().position(|p| p.id == id)).unwrap_or(0);
                    // Listed again each time it opens (sessions change while agents run).
                    self.session_lists.clear();
                    // A sidebar request overrides the saved choice for this dialog only.
                    self.worktree_facts.clear();
                    let root = self.active.and_then(|id| self.root_project(id));
                    let on = worktree_requested || root.is_some_and(|r| r.new_worktree && r.git.is_some() && !r.missing);
                    let wt = crate::worktree::Form { on, quick: worktree_requested, ..Default::default() };
                    let place = if self.run_dialog_idle_pane().is_some() && self.last_agent_place == 3 {
                        0
                    } else {
                        self.last_agent_place
                    };
                    self.dialog = Some(Dialog::RunAgent { selected, place, wt, options: Default::default() });
                }
            }
            Action::SetView(v) => {
                self.monitor_popover = false;
                self.drawer_maximized = false;
                if matches!(v, View::Inbox | View::Automations) && self.view != v {
                    // Back (Esc, shortcut again) goes where it was opened from. The terminal or page that
                    // had the keyboard lets go of it so the list's keys take over.
                    self.prev_view = self.view;
                    self.attention_open = false;
                    self.palette = None;
                    ctx.memory_mut(|m| {
                        if let Some(f) = m.focused() {
                            m.surrender_focus(f);
                        }
                    });
                    self.release_page_keyboard();
                    // Out of the Grid: the panes get their Focus size back, as on the way to Focus.
                    if self.view == View::Grid {
                        self.fit_all_to_focus(ctx);
                        self.grid_pick.clear();
                    }
                    if v == View::Automations && self.automation_sel.is_none() {
                        self.automation_sel = self.automations.first().map(|a| a.id.clone());
                        self.automation_run_ix = 0;
                    }
                }
                if v != View::Focus {
                    self.release_page_keyboard();
                }
                if v == View::Focus {
                    self.show_focus();
                } else {
                    self.exit_zen_mode();
                    self.view = v;
                }
                self.grid_focus = None;
                self.focus_request = if v == View::Focus { self.current_pane() } else { None };
                self.mark_dirty();
            }
            Action::ToggleGrid => {
                let v = if self.view == View::Grid { View::Focus } else { View::Grid };
                self.dispatch(ctx, Action::SetView(v));
            }
            Action::Settings => {
                self.monitor_popover = false;
                self.attention_open = false;
                self.palette = None;
                self.release_page_keyboard();
                self.dialog = Some(Dialog::Settings(ui::settings::SettingsPage::General));
            }
            Action::Integrations => {
                self.monitor_popover = false;
                self.attention_open = false;
                self.palette = None;
                self.release_page_keyboard();
                self.dialog = Some(Dialog::Settings(ui::settings::SettingsPage::Integrations));
            }
            Action::About => {
                self.monitor_popover = false;
                self.attention_open = false;
                self.palette = None;
                self.release_page_keyboard();
                self.dialog = Some(Dialog::Settings(ui::settings::SettingsPage::About));
            }
            Action::PlanInstall(agent) => {
                let Some(path) = Self::agent_config_path(agent) else {
                    return;
                };
                let plan = match agent {
                    AgentKind::Claude => integrate::plan_claude(&self.hook_bin, &path),
                    AgentKind::Devin => integrate::plan_devin(&self.hook_bin, &path),
                    AgentKind::Codex => integrate::plan_codex(&self.hook_bin, &path),
                    AgentKind::Gemini => integrate::plan_gemini(&self.hook_bin, &path),
                    AgentKind::Antigravity => integrate::plan_antigravity(&self.hook_bin, &path),
                    AgentKind::OpenCode => integrate::plan_opencode(&self.hook_bin, &path),
                    _ => Err(t("This agent cannot be installed yet.").to_string()),
                };
                match plan {
                    Ok(plan) => {
                        let diff = integrate::diff(&plan);
                        self.dialog = Some(Dialog::Install(Box::new(plan), diff));
                    }
                    Err(e) => {
                        self.dialog = Some(Dialog::Message(t("Cannot install hooks").into(), e))
                    }
                }
            }
            Action::ConfirmInstall => {
                if let Some(Dialog::Install(plan, _)) = self.dialog.take() {
                    if plan.agent == AgentKind::Devin
                        && let Err(e) = Self::sync_devin_mcp(&self.hook_bin, &plan.path)
                    {
                        self.dialog = Some(Dialog::Message(t("Cannot install browser tools").into(), e));
                        return;
                    }
                    match integrate::apply(&plan, &paths::integrations_dir().join("backup")) {
                        Ok(record) => {
                            let saved = tc_core::persist::save_json(
                                &Self::install_record_path(plan.agent),
                                &record,
                            );
                            self.invalidate_installed_cache(Some(plan.agent));
                            // The agent reads its hooks when it starts: the ones running now
                            // connect after a restart.
                            let running = self.unconnected_agents().iter().filter(|(_, a)| *a == plan.agent).count();
                            self.settings
                                .integrations
                                .insert(plan.agent.slug().into(), Integration::Installed);
                            self.sync_manual_integrations();
                            self.settings_changed();
                            self.toast_ok(match saved {
                                Ok(()) if running > 0 => format!(
                                    "{} {}",
                                    tf("Hooks installed for {}.", &[plan.agent.label()]),
                                    crate::i18n::count(
                                        running,
                                        t("Restart the one already running to connect it."),
                                        t("Restart the {} already running to connect them."),
                                    )
                                ),
                                Ok(()) => tf("Hooks installed for {}.", &[plan.agent.label()]),
                                // Without the record, Uninstall cannot put the file back.
                                Err(e) => tf(
                                    "Hooks installed for {}, but their record could not be saved ({}): Uninstall will not restore {}.",
                                    &[plan.agent.label(), &e.to_string(), &paths::contract_tilde(&plan.path)],
                                ),
                            });
                        }
                        Err(e) => {
                            self.dialog = Some(Dialog::Message(
                                t("Cannot install hooks").into(),
                                e.to_string(),
                            ))
                        }
                    }
                    if self.dialog.is_none() {
                        self.dialog =
                            Some(Dialog::Settings(ui::settings::SettingsPage::Integrations));
                    }
                }
            }
            Action::Uninstall(agent) => {
                if self.installed(agent).is_some() {
                    self.dialog = Some(Dialog::ConfirmUninstall(agent));
                }
            }
            Action::UninstallNow(agent) => {
                if let Some(record) = self.installed(agent) {
                    match integrate::uninstall(&record, &self.hook_bin) {
                        Ok(how) => {
                            let _ = std::fs::remove_file(Self::install_record_path(agent));
                            self.invalidate_installed_cache(Some(agent));
                            self.toast(match how {
                                integrate::Uninstalled::Restored => tf(
                                    "{} restored exactly as it was.",
                                    &[&paths::contract_tilde(&record.path)],
                                ),
                                integrate::Uninstalled::Removed => tf(
                                    "TernaryCode's hooks removed from {}; your later changes were kept.",
                                    &[&paths::contract_tilde(&record.path)],
                                ),
                            });
                        }
                        Err(e) => {
                            // The hooks may still be in the file: the agent stays as installed
                            // (per-launch flags on top would report every event twice).
                            self.toast(e);
                            return;
                        }
                    }
                }
                let after = if matches!(agent, AgentKind::Claude | AgentKind::Codex) {
                    Integration::PerLaunch
                } else {
                    Integration::Off
                };
                self.settings.integrations.insert(agent.slug().into(), after);
                self.sync_manual_integrations();
                self.settings_changed();
            }
            Action::OpenFile(path, line) => {
                if ui::inspect::media(&path) {
                    self.open_web_here(&crate::browser::file_url(&path));
                    return;
                }
                self.open_file_inner(path.clone(), line, false, false);
                self.lsp_file_opened(ctx, &path);
            }
            Action::OpenFilePreview(path) => {
                if ui::inspect::media(&path) {
                    self.open_web_here(&crate::browser::file_url(&path));
                    return;
                }
                self.open_file_inner(path.clone(), None, true, false);
                self.lsp_file_opened(ctx, &path);
            }
            Action::PinEditorFile(i) => {
                if let Some(e) = self.editor_mut()
                    && let Some(f) = e.files.get_mut(i)
                {
                    f.preview = false;
                }
            }
            Action::GotoLocation(path, line, col) => {
                self.goto_location(path.clone(), line, col);
                self.lsp_file_opened(ctx, &path);
            }
            Action::Ide(cmd) => self.ide_cmd(ctx, cmd),
            Action::CloseFile(i) => {
                let had_editor_focus = self.editor_keyboard || self.editor_has_keyboard(ctx);
                let Some(project) = self.active else { return };
                let dirty_info = self
                    .editors
                    .get_mut(&project)
                    .filter(|e| i < e.files.len())
                    .and_then(|e| {
                        if e.files[i].dirty() {
                            e.select_file(i);
                            Some((e.files[i].name(), e.files[i].path.clone()))
                        } else {
                            None
                        }
                    });
                if let Some((name, path)) = dirty_info {
                    self.dialog = Some(Dialog::ConfirmCloseFile(project, path, name));
                } else {
                    self.close_editor_file(ctx, project, i, had_editor_focus);
                }
            }
            Action::DiscardAndCloseFile(project, path) => {
                if let Some(i) = self.editors.get(&project).and_then(|e| e.files.iter().position(|f| f.path == path)) {
                    self.close_editor_file(ctx, project, i, self.active == Some(project));
                }
            }
            Action::SaveAndCloseFile(project, path) => {
                // Saving acts on the file in front of the project in view: that project and
                // file again (another project may have been opened while the dialog showed).
                if !self.editors.get(&project).is_some_and(|e| e.files.iter().any(|f| f.path == path)) {
                    return;
                }
                if self.active != Some(project) {
                    self.dispatch(ctx, Action::SelectProject(project));
                }
                let Some(e) = self.editor_mut() else { return };
                let Some(i) = e.files.iter().position(|f| f.path == path) else { return };
                e.select_file(i);
                // Closed by `file_saved` once it is saved (not saved: it stays open, edits kept).
                self.close_after_save.retain(|(_, p, _)| *p != path);
                self.close_after_save.push((project, path, Instant::now()));
                self.dispatch(ctx, Action::SaveFile);
            }
            Action::SaveFile | Action::ForceSave => {
                if let Some(f) = self.active.and_then(|id| self.editors.get(&id)).and_then(|e| e.file()).filter(|f| f.dirty())
                    && self.reader.remember(&f.path, &f.saved, false)
                {
                    self.reader.persist(&self.saver, &self.rt);
                }
                // A document view has nothing to save.
                if self.editor_mut().and_then(|e| e.file_mut()).is_some_and(|f| f.doc.is_some()) {
                    return;
                }
                if let Some(f) = self.editor_mut().and_then(|e| e.file_mut()) {
                    f.preview = false;
                }
                let force = action == Action::ForceSave;
                // Formatted first (the answer saves) when asked for and a server can.
                if !force && self.settings.lsp && self.settings.format_on_save && self.format_then_save() {
                    return;
                }
                let result = self.editor_mut().and_then(|e| e.file_mut()).map(|f| (crate::editor::save(f, force), f.name(), f.path.clone()));
                if let Some((Ok(()), _, path)) = &result {
                    self.file_saved(path);
                }
                match result.map(|(r, n, _)| (r, n)) {
                    Some((Ok(()), name)) => self.toast_ok(tf("Saved {}.", &[&name])),
                    Some((Err(crate::editor::SaveError::ChangedOnDisk), _)) => {
                        self.toast_err(t("Not saved: the file changed on disk. Choose what to keep in the editor.").into())
                    }
                    Some((Err(crate::editor::SaveError::Io(e)), _)) => self.toast_err(e),
                    None => {}
                }
            }
            Action::ReloadFile => {
                if let Some(f) = self.editor_mut().and_then(|e| e.file_mut()) {
                    crate::editor::reload(f);
                }
            }
            Action::ToggleEditor => {
                self.exit_zen_mode();
                self.switch_panel(crate::ui::panel::PanelTab::Files, true);
            }
            Action::ReferencesPanel => self.switch_panel(ui::panel::PanelTab::References, true),
            Action::ToggleFiles => {
                // Toggles the far-right Files tree navigator panel.
                self.exit_zen_mode();
                self.switch_panel(crate::ui::panel::PanelTab::Files, true);
                self.show_focus();
            }
            Action::InsertPath(path) => {
                if let Some(id) = self.current_pane().filter(|id| !self.team.read_only(*id)) {
                    if self.pane_mode(id) == tc_core::model::PaneMode::Chat {
                        let cwd = self.panes.get(&id).map(|p| p.cwd.clone()).unwrap_or_default();
                        let shown = path
                            .strip_prefix(&cwd)
                            .map(Path::to_path_buf)
                            .unwrap_or_else(|_| path.clone());
                        let mention = format!("@{} ", shown.to_string_lossy());
                        if let Some(chat) = self.chats.get_mut(&id) {
                            if !chat.composer_text.is_empty() && !chat.composer_text.ends_with([' ', '\n']) {
                                chat.composer_text.push(' ');
                            }
                            chat.composer_text.push_str(&mention);
                            chat.focus_composer = true;
                            chat.cursor_to_end = true;
                        }
                        self.show_focus();
                        self.ensure_terminals_visible();
                        self.focus_request = Some(id);
                    } else {
                        self.wake(ctx, id);
                        if let Some(pane) = self.panes.get_mut(&id) {
                            let shown = path
                                .strip_prefix(&pane.cwd)
                                .map(Path::to_path_buf)
                                .unwrap_or_else(|_| path.clone());
                            let text = format!("{} ", platform::shell_quote(&shown.to_string_lossy()));
                            pane.input(text.into_bytes());
                            self.show_focus();
                            self.ensure_terminals_visible();
                            self.focus_request = Some(id);
                        }
                    }
                }
            }
            Action::RevealPath(path) => platform::reveal_in_folder(&path),
            Action::OpenInBrowser(path) => self.open_web_here(&crate::browser::file_url(&path)),
            Action::NewFileIn(ref dir) | Action::NewFolderIn(ref dir) => {
                let folder = matches!(action, Action::NewFolderIn(_));
                let dir = dir.clone();
                if let Some(pid) = self.active {
                    self.show_focus();
                    self.review = None;
                    self.history = None;
                    self.ensure_editor_for_project(pid, 0.0);
                    if let Some(e) = self.editors.get_mut(&pid) {
                        e.visible = true;
                    }
                    self.settings.files_hidden = false;
                    if let Some(ex) = self.explorer_mut(pid) {
                        ex.start_new(&dir, folder);
                    }
                }
            }
            Action::RenamePath(path) => {
                if let Some(ex) = self.active.and_then(|pid| self.explorer_mut(pid)) {
                    ex.start_rename(&path);
                }
            }
            Action::PathRenamed { old, new } => {
                let mut moved = Vec::new();
                for e in self.editors.values_mut() {
                    for f in e.files.iter_mut() {
                        if let Ok(rest) = f.path.strip_prefix(&old) {
                            f.path = if rest.as_os_str().is_empty() { new.clone() } else { new.join(rest) };
                            if let Some(doc) = f.doc.as_deref_mut() {
                                doc.path = f.path.clone();
                            }
                            f.syntax = crate::editor::syntax_for(&f.path);
                            f.highlight = Default::default();
                            moved.push(f.path.clone());
                        }
                    }
                }
                for p in &mut self.projects {
                    if let crate::project::StageView::File(ref cur) = p.stage_view
                        && let Ok(rest) = cur.strip_prefix(&old)
                    {
                        let next = if rest.as_os_str().is_empty() { new.clone() } else { new.join(rest) };
                        p.stage_view = crate::project::StageView::File(next);
                    }
                }
                // The language server closes the old name (the next sync) and opens the new.
                for path in moved {
                    self.lsp_file_opened(ctx, &path);
                }
            }
            Action::DuplicatePath(path) => {
                let copy = crate::explorer::duplicate_name(&path);
                match std::fs::copy(&path, &copy) {
                    Ok(_) => {
                        if let Some(ex) = self.active.and_then(|pid| self.explorer_mut(pid)) {
                            ex.invalidate(std::slice::from_ref(&copy));
                            ex.reveal(&copy);
                        }
                    }
                    Err(e) => self.toast(e.to_string()),
                }
            }
            Action::CopyFiles(paths) => self.copy_files_action(paths),
            Action::PasteFilesInto(dir) => {
                let files = platform::clipboard_files();
                if files.is_empty() {
                    self.toast(t("No files on the clipboard.").to_string());
                } else {
                    self.paste_files_into(dir, files);
                }
            }
            Action::TrashPath(path) => self.dialog = Some(Dialog::ConfirmTrash(path)),
            Action::TrashPaths(paths) => {
                let pruned = crate::explorer::Explorer::prune_descendants(&paths);
                match pruned.len() {
                    0 => {}
                    1 => self.dialog = Some(Dialog::ConfirmTrash(pruned.into_iter().next().unwrap())),
                    _ => self.dialog = Some(Dialog::ConfirmTrashMany(pruned)),
                }
            }
            Action::TrashPathNow(path) => match platform::trash(&path) {
                Ok(()) => {
                    if let Some(ex) = self.active.and_then(|pid| self.explorer_mut(pid)) {
                        ex.invalidate(std::slice::from_ref(&path));
                    }
                    // Open files that went with it close, unless they hold unsaved edits.
                    for e in self.editors.values_mut() {
                        let gone: Vec<usize> = e
                            .files
                            .iter()
                            .enumerate()
                            .filter(|(_, f)| f.path.starts_with(&path) && !f.dirty())
                            .map(|(i, _)| i)
                            .collect();
                        for i in gone.into_iter().rev() {
                            e.close(i);
                        }
                    }
                    self.toast_ok(tf("{} moved to the Trash.", &[&paths::contract_tilde(&path)]));
                }
                Err(e) => self.toast_err(e),
            },
            Action::TrashPathsNow(paths) => {
                let pruned = crate::explorer::Explorer::prune_descendants(&paths);
                let mut trashed = Vec::new();
                let mut first_err: Option<String> = None;
                for path in pruned {
                    match platform::trash(&path) {
                        Ok(()) => {
                            for e in self.editors.values_mut() {
                                let gone: Vec<usize> = e
                                    .files
                                    .iter()
                                    .enumerate()
                                    .filter(|(_, f)| f.path.starts_with(&path) && !f.dirty())
                                    .map(|(i, _)| i)
                                    .collect();
                                for i in gone.into_iter().rev() {
                                    e.close(i);
                                }
                            }
                            trashed.push(path);
                        }
                        Err(e) if first_err.is_none() => first_err = Some(e),
                        Err(_) => {}
                    }
                }
                if !trashed.is_empty()
                    && let Some(ex) = self.active.and_then(|pid| self.explorer_mut(pid))
                {
                    ex.invalidate(&trashed);
                    ex.clear_multi();
                }
                if let Some(err) = first_err {
                    self.toast_err(err);
                } else if !trashed.is_empty() {
                    self.toast_ok(tf("{} items moved to the Trash.", &[&trashed.len().to_string()]));
                }
            }
            Action::NewTabAt(dir) => {
                self.show_focus();
                self.new_tab_in(ctx, Some(dir));
            }
            Action::QuickOpen => self.open_palette(PaletteMode::Files),
            // Settings open: its search takes priority over background editor/terminal.
            Action::Find if matches!(self.dialog, Some(Dialog::Settings(_))) => {
                self.ctx.memory_mut(|m| m.request_focus(egui::Id::new("settings-search")));
            }
            Action::Find if self.dialog.is_some() => {}
            // A page with the keyboard: its find bar.
            Action::Find if self.page_with_keys().is_some() => {
                if let Some(id) = self.page_with_keys() {
                    self.open_page_find(id);
                }
            }
            Action::Find if self.view == View::Focus && self.doc_has_keyboard(ctx) => {
                if let Some(v) = self.active.and_then(|id| self.editors.get_mut(&id)).and_then(|e| e.file_mut()).and_then(|f| f.doc.as_deref_mut()) {
                    v.open_find();
                }
            }
            Action::Find
                if self.view == View::Focus
                    && !self.terminal_focused(ctx)
                    && !self.chat_focused(ctx)
                    && (self.editor_keyboard
                        || self
                            .active
                            .and_then(|id| self.project(id))
                            .is_some_and(|p| matches!(p.stage_view, crate::project::StageView::File(_)))) =>
            {
                if let Some(e) = self.active.and_then(|id| self.editors.get_mut(&id)) {
                    e.find.get_or_insert_with(Default::default).focus = true;
                }
            }
            Action::Find => {
                if let Some(pane) = self.command_pane() {
                    // From the Grid: the tile typed into, in the Focus view (its find bar is there).
                    if self.view == View::Grid {
                        self.focus_pane(pane);
                    } else {
                        self.ensure_terminals_visible();
                    }
                    if self.pane_mode(pane) == tc_core::model::PaneMode::Chat
                        && let Some(chat) = self.chats.get_mut(&pane)
                    {
                        chat.search_open = true;
                        chat.search_focus = true;
                        self.pane_search = None;
                        ctx.request_repaint();
                        return;
                    }
                    self.pane_search = Some(PaneSearch {
                        pane,
                        query: String::new(),
                        current: None,
                        opened: true,
                        missing: false,
                        count: None,
                    });
                }
            }
            Action::FindAll => self.open_palette(PaletteMode::Search),
            // Toggle Changes slim navigator in the right panel (and Diff tab in Center Stage).
            Action::Review => {
                if self.view == View::Focus
                    && self.active.is_some_and(|id| self.panel_tab(id) == Some(crate::ui::panel::PanelTab::Changes))
                {
                    self.switch_panel(crate::ui::panel::PanelTab::Changes, true);
                } else {
                    self.open_review(None);
                }
            }
            Action::History => {
                if self.view == View::Focus
                    && self.active.is_some_and(|id| self.panel_tab(id) == Some(crate::ui::panel::PanelTab::History))
                {
                    self.switch_panel(crate::ui::panel::PanelTab::History, true);
                } else {
                    self.open_history();
                }
            }
            Action::ReviewAgent => self.open_review_with(None, true),
            Action::Commit => self.ship_open(),
            Action::OpenPullRequest => {
                if let Some(url) = self.active.and_then(|id| self.ship.get(&id)).and_then(|s| s.pr.as_ref()).map(|pr| pr.url.clone()) {
                    self.actions.push(Action::OpenWeb(url));
                }
            }
            Action::NewBrowserTab => self.new_browser_tab(),
            Action::ReopenClosedPage => self.reopen_closed_page(),
            Action::ShowBrowser => self.show_browser(false),
            Action::BrowserAddress => self.show_browser(true),
            Action::BrowserReload => self.reload_browser(),
            Action::BrowserPickElement => {
                if let Some(id) = self.active.and_then(|p| self.panel_page(p)) {
                    self.toggle_element_picker(id);
                } else {
                    self.toast(t("Open a page in the Browser panel first.").to_string());
                }
            }
            Action::OpenWeb(url) => {
                let url = url.trim();
                if platform::web_url(url) || url.starts_with("file://") {
                    if matches!(self.dialog, Some(Dialog::Settings(_))) { self.dialog = None; }
                    self.open_web_here(url);
                } else {
                    platform::open_mailto(url);
                }
            }
            Action::OpenInDefaultBrowser(path) => platform::open_in_browser(&path),
            Action::NewWorktree { preset, name, base, model, profile } => {
                if let Some(root) = self.active.and_then(|id| self.root_project(id)).map(|p| p.id) {
                    self.create_worktree(root, preset, name, base, model, profile, None, None);
                }
            }
            Action::ToggleWorktrees(id) => {
                if let Some(p) = self.project_mut(id) {
                    p.folded = !p.folded;
                }
                self.mark_dirty();
            }
            Action::RemoveWorktree(id) => {
                if self.project(id).is_some_and(|p| p.worktree.is_some()) {
                    self.list_worktree_dirty(id);
                    self.dialog = Some(Dialog::RemoveWorktree(id, None));
                }
            }
            Action::RemoveWorktreeNow(id, branch) => self.remove_worktree_now(id, branch),
            Action::MergeWorktree(id) => {
                if let Some(parent) = self.merge_destination(id).map(|p| p.id) {
                    Self::clear_merge_preview(ctx, id);
                    self.list_worktree_dirty(id);
                    self.refresh_git(id);
                    self.refresh_git(parent);
                    self.dialog = Some(Dialog::MergeWorktree {
                        id,
                        check: Default::default(),
                        commit_first: None,
                        message: String::new(),
                        message_init: false,
                        committing: false,
                        error: None,
                    });
                }
            }
            Action::MergeWorktreeNow(id) => self.merge_worktree_now(ctx, id),
            Action::CommitAndMergeWorktree(id, message) => self.commit_and_merge_worktree(id, message),
            Action::WorktreeSetup(id) => {
                let setup = self.worktree_setup_of(id);
                let fresh = self.project(id).is_some_and(|p| p.worktree_setup.is_none());
                self.dialog = Some(Dialog::WorktreeSetup { id, copy: setup.copy, adding: None, run: setup.run, fresh });
            }
            Action::SetWorktreeSetup(id, setup) => {
                if let Some(p) = self.project_mut(id) {
                    p.worktree_setup = Some(setup);
                }
                self.mark_dirty();
            }
            Action::RevealMatch(pane, m) => {
                use crate::actions::PaneMatch;
                self.focus_pane(pane);
                match m {
                    PaneMatch::Terminal(hit) => {
                        if let Some(p) = self.panes.get(&pane) {
                            tc_term::search::reveal(&p.shared, &hit);
                        }
                    }
                    PaneMatch::Chat { item, query } => {
                        self.pane_search = None;
                        if let Some(chat) = self.chats.get_mut(&pane) {
                            chat.search_open = true;
                            chat.search_focus = true;
                            chat.search_query = query;
                            chat.search_cache = None;
                            let cursor = chat.cached_search_match_ids().iter().position(|id| *id == item);
                            chat.search_cursor = cursor.unwrap_or_default();
                            chat.search_scroll_item = cursor.map(|_| item);
                        }
                    }
                }
            }
            // A page with the keyboard: its zoom.
            Action::FontBigger if self.page_with_keys().is_some() => {
                if let Some(id) = self.page_with_keys() {
                    self.zoom_page(id, 1);
                }
            }
            Action::FontSmaller if self.page_with_keys().is_some() => {
                if let Some(id) = self.page_with_keys() {
                    self.zoom_page(id, -1);
                }
            }
            Action::FontReset if self.page_with_keys().is_some() => {
                if let Some(id) = self.page_with_keys() {
                    self.zoom_page(id, 0);
                }
            }
            Action::FontBigger | Action::FontSmaller | Action::FontReset
                if (self.view == View::Grid && !self.text_field_focused(ctx) && self.overview_chat_hovered(ctx))
                    || (self.view == View::Focus
                        && self.current_pane().is_some_and(|id| self.pane_mode(id) == tc_core::model::PaneMode::Chat)
                        && (self.chat_focused(ctx)
                            || (!self.editor_keyboard && !self.text_field_focused(ctx)
                                && self.active.and_then(|id| self.project(id)).is_some_and(|p| p.stage_view == crate::project::StageView::Terminal)))) =>
            {
                let size = match action {
                    Action::FontBigger => self.settings.chat_font_size + 1.0,
                    Action::FontSmaller => self.settings.chat_font_size - 1.0,
                    _ => Settings::DEFAULT_CHAT_FONT_SIZE,
                };
                self.settings.set_chat_font_size(size);
                self.settings_changed();
            }
            Action::Copy if self.page_has_keys("copy") => {}
            Action::Paste if self.page_has_keys("paste") => {}
            Action::SelectAll if self.page_has_keys("selectAll") => {}
            Action::Copy => {
                // Route ⌘C strictly by keyboard focus (single source of truth in egui's focused
                // widget) so a highlighted file in the Files tree or a lingering document label
                // selection never hijacks Copy from a focused terminal pane.
                if self.text_field_focused(ctx) {
                    ctx.send_viewport_cmd(egui::ViewportCommand::RequestCopy);
                } else if self.files_tree_owns_clipboard(ctx)
                    && let Some(pid) = self.active
                    && let Some(ex) = self.explorers.get_mut(&pid)
                {
                    let paths = ex.selected_paths_in_order();
                    if !paths.is_empty() {
                        self.copy_files_action(paths);
                    }
                } else if self.terminals_take_keys()
                    && self.terminal_focused(ctx)
                    && let Some(p) = self.target_pane().and_then(|id| self.panes.get(&id))
                {
                    tc_term::widget::copy_selection(ctx, &p.shared);
                } else if ui::docview_ui::has_doc_selection(ctx) {
                    ctx.send_viewport_cmd(egui::ViewportCommand::RequestCopy);
                } else if self.terminals_take_keys()
                    && let Some(p) = self.target_pane().and_then(|id| self.panes.get(&id))
                {
                    tc_term::widget::copy_selection(ctx, &p.shared);
                }
            }
            Action::Paste => {
                // Only paste files when the Files tree itself owns keyboard focus (never on
                // incidental mouse hover while typing in a terminal or editor).
                if self.files_tree_owns_clipboard(ctx) {
                    if let Some(dir) = self.files_paste_target_dir() {
                        let files = platform::clipboard_files();
                        if !files.is_empty() {
                            self.paste_files_into(dir, files);
                        }
                    }
                    return;
                }
                // In Chat mode, pasting a copied screenshot/image or Finder files attaches them
                // cleanly to the composer only when Chat actually owns keyboard context (never
                // stealing Cmd+V from Code Editor, Commit box, Automations, or open overlays).
                let chat_owns_paste = self.view == View::Focus
                    && !self.overlay_open()
                    && (self.chat_focused(ctx)
                        || (!self.text_field_focused(ctx)
                            && !self.editor_keyboard
                            && !self.terminal_focused(ctx)));
                if chat_owns_paste
                    && let Some(pane_id) = self.current_pane()
                    && self.pane_mode(pane_id) == tc_core::model::PaneMode::Chat
                    && self.chat_paste_clipboard(pane_id)
                {
                    return;
                }
                // A terminal pastes the clipboard as text (on Windows and Linux a paste event
                // without Shift would reach it as a typed Ctrl+V); a text field gets egui's own.
                match self.target_pane().filter(|_| !self.text_field_focused(ctx) && self.terminals_take_keys()) {
                    Some(id) if let Some(p) = self.panes.get_mut(&id) => p.view.request_paste(ctx),
                    _ => ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste),
                }
            }
            Action::SelectAll => {
                if self.text_field_focused(ctx) {
                    // The key the menu took, given to the text field (actions run before the
                    // widgets of this frame).
                    ctx.input_mut(|i| {
                        i.events.push(egui::Event::Key {
                            key: egui::Key::A,
                            physical_key: Some(egui::Key::A),
                            pressed: true,
                            repeat: false,
                            modifiers: egui::Modifiers::COMMAND,
                        })
                    });
                } else if self.files_tree_owns_clipboard(ctx) {
                    // Files tree owns focus: do not leak ⌘A into an unfocused terminal.
                } else if self.terminals_take_keys()
                    && let Some(p) = self.target_pane().and_then(|id| self.panes.get(&id))
                {
                    tc_term::widget::select_all(&p.shared);
                }
            }
            Action::ClearScrollback => {
                if self.terminals_take_keys()
                    && let Some(p) = self.target_pane().and_then(|id| self.panes.get(&id))
                {
                    tc_term::widget::clear_scrollback(&p.shared);
                }
            }
            Action::FontBigger | Action::FontSmaller | Action::FontReset => {
                self.settings.font_size = match action {
                    Action::FontBigger => (self.settings.font_size + 1.0).min(32.0),
                    Action::FontSmaller => (self.settings.font_size - 1.0).max(8.0),
                    _ => 13.0,
                };
                self.settings_changed();
            }
            Action::Quit => {
                let mut busy = self.busy_panes();
                busy.extend(self.unsaved_files(None));
                if busy.is_empty() {
                    self.quit_now(ctx);
                } else {
                    self.dialog = Some(Dialog::ConfirmQuit(busy));
                }
            }
            Action::QuitNow => self.quit_now(ctx),
            Action::CheckForUpdates => self.updater.check_now(ctx),
            Action::ShowUpdate => self.updater.open_dialog(),
            Action::RestartToUpdate => {
                // Restarting in place, the programs keep running: only unsaved files are lost.
                let mut busy = if crate::update::restarts_in_place() { Vec::new() } else { self.busy_panes() };
                busy.extend(self.unsaved_files(None));
                if busy.is_empty() {
                    self.install_update(ctx);
                } else {
                    self.dialog = Some(Dialog::ConfirmUpdate(busy));
                }
            }
            Action::RestartToUpdateNow => self.install_update(ctx),
            Action::ToggleZenMode => self.toggle_zen_mode(),
            Action::ToggleDrawer => {
                // ⇧⌘L: the right panel goes, or comes back (Changes when there are some, else Files).
                self.exit_zen_mode();
                if let Some(pid) = self.active {
                    if self.panel_tab(pid).is_some() {
                        self.close_panel(pid);
                    } else {
                        let changed = self.project(pid).and_then(|x| x.git.as_ref()).is_some_and(|g| g.changed > 0);
                        let tab = if changed { crate::ui::panel::PanelTab::Changes } else { crate::ui::panel::PanelTab::Files };
                        self.switch_panel(tab, false);
                    }
                }
            }
            Action::TogglePanelExpanded => {
                self.exit_zen_mode();
                self.toggle_panel_expanded();
            }
            Action::SetDrawerDock(dock) => {
                self.exit_zen_mode();
                self.settings.drawer_dock = dock;
                self.settings.drawer_open = true;
                self.drawer_maximized = false;
                self.settings_changed();
            }
            Action::SetDrawerTab(tab) => {
                self.exit_zen_mode();
                self.drawer_tab = tab;
                self.settings.drawer_open = true;
                self.settings_changed();
            }
            // Accounts and the phone live in Settings.
            Action::OpenProfiles | Action::OpenMonitor => self.open_settings_at(ui::settings::SettingsPage::Accounts),
            Action::OpenPhonePairing => self.open_settings_at(ui::settings::SettingsPage::Phone),
            Action::ToggleProjectSessions(pid) => {
                let mut scan_path = None;
                if let Some(p) = self.project_mut(pid) {
                    p.sessions_expanded = !p.sessions_expanded;
                    if p.sessions_expanded {
                        scan_path = Some(p.path.clone());
                    }
                }
                if let Some(path) = scan_path {
                    self.refresh_project_sessions(pid, path);
                }
                self.mark_dirty();
            }
            Action::ResumeProjectSession { project, agent, session_id, profile_id } => {
                self.resume_project_session(ctx, project, agent, session_id, profile_id);
            }
            Action::NewProjectSession { project, profile_id } => {
                self.new_project_session(ctx, project, profile_id);
            }
            Action::SetPaneProfile(pane, profile_id) => {
                let Some(prof) = self.profile_by_id(&profile_id).filter(|p| p.enabled) else {
                    self.toast_err(tf("Profile {} not found.", &[&profile_id]));
                    return;
                };
                // Validate before touching the device-wide Antigravity login.
                if self.chats.get(&pane).is_some_and(|c| c.turn_state.is_busy()) {
                    self.toast(t("Stop or wait for the current turn before switching accounts").into());
                    return;
                }
                if prof.agent == AgentKind::Antigravity && !self.is_agy_profile_active(&prof.id) {
                    if self.agy_vault_busy || self.agy_login_pending.is_some() {
                        self.toast(t("Wait for the Antigravity login change to finish.").into());
                        return;
                    }
                    if self.is_agy_profile_saved(&prof.id) {
                        let Some(p) = self.panes.get(&pane) else { return };
                        self.pending_agy_pane_handoff = Some((pane, p.generation, p.agent_session.clone(), prof.id.clone()));
                        self.agy_switch_account(prof.id);
                    } else {
                        self.pending_agy_pane_handoff = None;
                        self.agy_login_profile(&prof.id);
                    }
                    return;
                }
                // If an agent with multi-profile support is actively running OR paused on a rate
                // limit in this pane, perform a live account switch + seamless session resume.
                let should_live_switch = self.panes.get(&pane).is_some_and(|p| {
                    let is_limited = p.rate_limit.as_ref().is_some_and(|b| b.auto_switched_to.is_none());
                    let is_running_agent = p.alive()
                        && p.tracker.agent.is_some_and(crate::profiles::supports_profile)
                        && !matches!(p.tracker.fg, tc_core::status::Foreground::Shell | tc_core::status::Foreground::Gone);
                    is_limited || is_running_agent
                });
                if self.pane_mode(pane) == tc_core::model::PaneMode::Chat || should_live_switch {
                    self.switch_pane_profile_and_resume(ctx, pane, &prof.id, false);
                } else {
                    let mut proj = None;
                    if let Some(p) = self.panes.get_mut(&pane) {
                        if p.resume.as_ref().is_some_and(|(a, _)| *a != prof.agent) {
                            p.resume = None;
                        }
                        p.active_profile = Some(prof.id.clone());
                        proj = Some(p.project);
                    }
                    if let Some(pid) = proj
                        && let Some(pr) = self.project_mut(pid)
                    {
                        pr.active_profile = Some(prof.id.clone());
                    }
                    self.toast(tf("Active profile set to {}.", &[&prof.id]));
                    self.mark_dirty();
                    self.push_companion_now();
                }
            }
            Action::ResumeWithProfile { pane, profile_id } => {
                if matches!(self.dialog, Some(Dialog::Settings(_))) { self.dialog = None; }
                self.switch_pane_profile_and_resume(ctx, pane, &profile_id, false);
            }
            Action::DismissRateLimit(pane) => {
                self.dismiss_pane_rate_limit(pane, Instant::now());
            }
            Action::DismissNotice(pane) => {
                let now = Instant::now();
                let had_limit = self.panes.get(&pane).is_some_and(|p| p.rate_limit.is_some());
                if had_limit {
                    self.dismiss_pane_rate_limit(pane, now);
                }
                if let Some(p) = self.panes.get_mut(&pane) {
                    if let Some(sig) = p.last_limit_sig.clone() {
                        p.remember_dismissed_limit(sig);
                    }
                    p.last_words = None;
                    p.done_stats = None;
                    p.tracker.dismiss_notice(now);
                    self.notified.insert(pane, p.tracker.ask);
                }
                self.push_companion_now();
            }
            Action::TestProfile(id) => self.test_profile(id),
            Action::LoginProfile(id) => self.login_profile(ctx, &id),
            Action::ClearProfileCooldown(id) => {
                self.clear_profile_rate_limit(&id, Instant::now());
                self.toast_ok(tf("Cleared cooldown for {}.", &[&id]));
            }
            Action::AgySaveAccount(id) => {
                self.agy_save_profile_snapshot(id);
            }
            Action::AgySwitchAccount(id) => {
                self.agy_switch_account(id);
            }
            Action::AgyRestartChats => {
                self.agy_restart_idle_chats();
            }
            Action::ToggleCompanionServer => {
                self.settings.companion.enabled = !self.settings.companion.enabled;
                if !self.settings.companion.enabled {
                    self.settings.companion.relay_enabled = false;
                }
                self.sync_companion_server();
                self.settings_changed();
            }
            Action::ToggleCompanionRelay => {
                self.settings.companion.relay_enabled = !self.settings.companion.relay_enabled;
                if self.settings.companion.relay_enabled {
                    self.settings.companion.enabled = true;
                    if self.settings.companion.relay_host_id.trim().is_empty() {
                        self.settings.companion.relay_host_id = crate::companion::random_relay_id();
                    }
                    if self.settings.companion.relay_secret.trim().is_empty() {
                        self.settings.companion.relay_secret = crate::companion::random_relay_secret();
                    }
                }
                self.sync_companion_server();
                self.settings_changed();
            }
            Action::RegeneratePairingToken => {
                if let Some(c) = &self.companion {
                    c.regenerate_token();
                    self.toast_ok(t("New pairing QR code generated.").into());
                }
            }
            Action::RevokeDevice(id) => {
                self.settings.companion.devices.retain(|d| d.id != id);
                if let Some(c) = &self.companion {
                    c.revoke_device(&id);
                }
                self.settings_changed();
                self.toast(t("Device access revoked.").into());
            }
            Action::ConfirmWaitAndSwitch(pane) => {
                self.confirm_wait_and_switch(pane);
            }
            Action::ConfirmInterruptAndSwitch(pane) => {
                self.confirm_interrupt_and_switch(ctx, pane);
            }
            Action::CancelPendingSwitch(pane) => {
                self.cancel_pending_switch(pane);
            }
            Action::CloseSwitchModal => {
                self.close_switch_modal();
            }
            Action::ChatSend { pane, text } => {
                self.chat_send_prompt(pane, text);
            }
            Action::ChatSteer { pane, text } => {
                self.chat_steer(pane, text);
            }
            Action::ChatStop(pane) => {
                self.chat_stop(pane);
            }
            Action::ChatSelectModel { pane, model } => {
                self.chat_select_model(pane, model);
            }
            Action::ChatSelectEffort { pane, effort } => {
                self.chat_select_effort(pane, effort);
            }
            Action::ChatSelectMode { pane, mode } => {
                self.chat_select_mode(pane, mode);
            }
            Action::ChatResolveApproval {
                pane,
                request_id,
                decision,
                option_id,
            } => {
                self.chat_resolve_approval(pane, request_id, decision, option_id);
            }
            Action::ChatResolveQuestion {
                pane,
                request_id,
                answers,
            } => {
                self.chat_resolve_question(pane, request_id, answers);
            }
            Action::ChatDismissQuestion(pane) => {
                self.chat_dismiss_question(pane);
            }
            Action::ChatRefreshUsage { pane, item_id } => {
                self.chat_refresh_usage_card(pane, item_id);
            }
            Action::ChatPickAttachment(pane) => {
                self.chat_pick_attachments(pane);
            }
            Action::ChatNewSession(pane) => {
                if let Some(p) = self.panes.get(&pane) && let Some(c) = self.chats.get_mut(&pane) {
                    c.active_popover = crate::chat::ChatPopover::None;
                    self.create_native_tab(ctx, p.project, p.last_agent.unwrap_or(AgentKind::Codex), p.active_profile.clone(), None);
                }
            }
            Action::ChatCompact(pane) => {
                self.chat_compact(pane, false);
            }
            Action::ChatPasteClipboard(pane) => {
                self.chat_paste_clipboard(pane);
            }
            Action::ChatRetry(pane) => {
                self.chat_retry_last(pane);
            }
            Action::ChatOpenSessions(pane) => {
                self.chat_open_sessions(pane);
            }
        }
    }

    /// Lists the project's files for the Files filter, unless a list less than a minute old is
    /// at hand.
    pub fn want_project_files(&mut self, id: ProjectId) {
        let fresh = self.project_files_at.get(&id).is_some_and(|t| t.elapsed() < Duration::from_secs(60));
        if fresh {
            return;
        }
        self.project_files_at.insert(id, Instant::now());
        let Some(root) = self.project(id).map(|p| p.path.clone()) else { return };
        let (tx, ctx) = (self.app_tx.clone(), self.ctx.clone());
        self.rt.spawn_blocking(move || {
            let _ = tx.send(AppMsg::ProjectFiles(id, crate::editor::project_files(&root, 20_000)));
            ctx.request_repaint();
        });
    }

    pub fn open_palette(&mut self, mode: PaletteMode) {
        self.pane_search = None;
        self.attention_open = false;
        self.monitor_popover = false;
        self.dialog = None;
        self.release_page_keyboard();
        if let Some(root) = self.command_project().and_then(|id| self.project(id)).map(|p| p.path.clone()) {
            self.repo_prompts = crate::worktree::read_repo_prompts(&root);
        } else {
            self.repo_prompts.clear();
        }
        if mode == PaletteMode::Files && self.active.is_none() {
            return;
        }
        // Listing a big repository's files (`git ls-files`) takes a while: off the UI thread.
        let loading = mode == PaletteMode::Files;
        if let Some(p) = self.active_project().filter(|_| loading) {
            let (tx, root, id) = (self.app_tx.clone(), p.path.clone(), p.id);
            let ctx = self.ctx.clone();
            self.rt.spawn_blocking(move || {
                let _ = tx.send(AppMsg::ProjectFiles(id, crate::editor::project_files(&root, 20_000)));
                ctx.request_repaint();
            });
        }
        self.palette = Some(Palette {
            loading,
            files: Vec::new(),
            searched: String::new(),
            results: Vec::new(),
            mode,
            query: String::new(),
            selected: 0,
            opened: true,
            enter_shift: None,
            title: String::new(),
            locations: Vec::new(),
            from_editor: self.editor_keyboard || mode == PaletteMode::Locations,
        });
    }

    /// Merges project `.ternarycode.toml` prompts, saved user prompts, and built-in prompts.
    pub fn all_prompt_templates(&self) -> Vec<(tc_core::model::PromptTemplate, &'static str)> {
        let mut out: Vec<(tc_core::model::PromptTemplate, &'static str)> = Vec::new();
        let mut seen_ids: HashSet<String> = HashSet::new();
        let mut seen_titles: HashSet<String> = HashSet::new();
        let mut push = |tpl: tc_core::model::PromptTemplate, source: &'static str| {
            let title_key = tpl.title.trim().to_ascii_lowercase();
            if title_key.is_empty() || tpl.body.trim().is_empty() {
                return;
            }
            if (!tpl.id.is_empty() && seen_ids.contains(&tpl.id)) || seen_titles.contains(&title_key) {
                return;
            }
            if !tpl.id.is_empty() {
                seen_ids.insert(tpl.id.clone());
            }
            seen_titles.insert(title_key);
            out.push((tpl, source));
        };
        for tpl in &self.repo_prompts {
            push(tpl.clone(), "Project");
        }
        for tpl in &self.settings.prompts {
            push(tpl.clone(), "Saved");
        }
        for tpl in tc_core::model::builtin_prompts() {
            push(tpl, "Built-in");
        }
        out
    }

    /// Opens the inline "Ask Agent" composer for the active editor selection (or current line).
    pub fn start_editor_ask_agent(&mut self) {
        let Some(pid) = self.active else { return };
        let Some(root) = self.project(pid).map(|p| p.path.clone()) else { return };
        let Some(file) = self.editors.get(&pid).and_then(|e| e.file()) else {
            self.toast(t("Open a file in the editor first.").to_string());
            return;
        };
        let extracted = file
            .selection
            .and_then(|sel| crate::editor::extract_selection(&file.text, sel))
            .or_else(|| crate::editor::extract_line(&file.text, file.caret.0));
        let Some((start_line, end_line, snippet)) = extracted else {
            self.toast(t("Select some code in the editor first.").to_string());
            return;
        };
        let rel_path = file
            .path
            .strip_prefix(&root)
            .unwrap_or(&file.path)
            .to_string_lossy()
            .replace('\\', "/");
        self.editor_ask = Some(EditorAskDraft {
            project: pid,
            path: file.path.clone(),
            rel_path,
            start_line,
            end_line,
            syntax: file.syntax.clone(),
            snippet,
            question: String::new(),
            focus: true,
        });
    }

    /// Sends (or inserts without Enter) a prompt template to the active project's agent/terminal pane.
    pub fn send_prompt_template(&mut self, ctx: &egui::Context, title: &str, body: &str, submit: bool) {
        let target = match (self.view, self.grid_focus) {
            (View::Grid, Some(id)) => Some(id),
            _ => self.command_project().and_then(|p| self.ship_agent_pane(p).map(|a| a.0)).or_else(|| self.command_pane()),
        };
        let Some(target) = target else {
            self.toast_err(t("No terminal pane available to receive this prompt.").to_string());
            return;
        };
        if self.send_prompt_to_pane(ctx, target, body, submit) {
            let who = self.panes.get(&target).map(Pane::label).unwrap_or_else(|| t("terminal").to_string());
            self.toast_ok(if submit {
                tf("Sent “{}” to {}", &[title, &who])
            } else {
                tf("Inserted “{}” into {}", &[title, &who])
            });
        } else {
            self.toast_err(t("Select an available agent and try again.").to_string());
        }
    }

    // ----- input ------------------------------------------------------------------------------

    fn handle_menu(&mut self) {
        #[cfg(target_os = "macos")]
        if let Some((menu, rx)) = &self.menu {
            while let Ok(event) = rx.try_recv() {
                if let Some(a) = menu.action(event.id()) {
                    self.actions.push(a);
                }
            }
        }
    }

    /// Shortcuts egui handles itself: everything on Windows and Linux (Ctrl+Shift, since plain
    /// Ctrl belongs to the terminal); on macOS the menu has them, except ⌘1–9.
    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        use egui::{Key, KeyboardShortcut, Modifiers};
        if !ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Key { pressed: true, .. }))) {
            return;
        }
        let cmd = if cfg!(target_os = "macos") {
            Modifiers::MAC_CMD
        } else {
            Modifiers::CTRL | Modifiers::SHIFT
        };
        let digits = [
            Key::Num1,
            Key::Num2,
            Key::Num3,
            Key::Num4,
            Key::Num5,
            Key::Num6,
            Key::Num7,
            Key::Num8,
            Key::Num9,
        ];
        for (i, key) in digits.iter().enumerate() {
            if ctx.input_mut(|inp| inp.consume_shortcut(&KeyboardShortcut::new(cmd, *key))) {
                self.actions.push(Action::SelectProjectIndex(i));
            }
        }
        // Shift+1 reads as "!" where egui knows that key (the other digits fall back to the
        // physical key).
        if !cfg!(target_os = "macos")
            && ctx.input_mut(|inp| inp.consume_shortcut(&KeyboardShortcut::new(cmd, Key::Exclamationmark)))
        {
            self.actions.push(Action::SelectProjectIndex(0));
        }
        if cfg!(target_os = "macos") {
            // Not in the menu: a terminal in Focus keeps ⌘↵ for itself.
            if self.view == View::Grid
                && self.grid_focus.is_some()
                && ctx.input_mut(|inp| inp.consume_shortcut(&KeyboardShortcut::new(cmd, Key::Enter)))
            {
                self.actions.push(Action::OpenGridTile);
            }
            return;
        }
        // The editor's text keeps Ctrl+Shift+- for its own Forward (as in VS Code on Linux).
        let forward = self.settings.lsp && self.editor_has_keyboard(ctx);
        for (mods, key, action) in shortcuts() {
            if *action == Action::FontSmaller && forward {
                continue;
            }
            // Elsewhere Ctrl+Shift+Enter stays the terminal's.
            if *action == Action::OpenGridTile && (self.view != View::Grid || self.grid_focus.is_none()) {
                continue;
            }
            if ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(*mods, *key))) {
                self.actions.push(action.clone());
            }
        }
    }

    /// Closing the window hides the app (FR-L1); only Quit ends the panes.
    fn handle_close_request(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if !platform::hide_app() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
            }
        }
    }

    /// Whether the Code Editor's Files tree is visible and currently owns keyboard focus for
    /// file Copy/Paste. Never triggered by mere mouse hover while a terminal or editor is focused.
    fn files_tree_owns_clipboard(&self, ctx: &egui::Context) -> bool {
        if self.files_rect.is_none()
            || self.view != View::Focus
            || self.overlay_open()
            || egui::Popup::is_any_open(ctx)
            || self.browser_focus.is_some()
        {
            return false;
        }
        self.active.is_some_and(|pid| {
            ctx.memory(|m| m.focused()) == Some(ui::explorer_ui::files_tree_focus_id(pid))
        })
    }

    /// The destination folder for pasting files in the active project's Files tree: the selected
    /// folder itself, the selected file's parent folder, or the project root.
    fn files_paste_target_dir(&self) -> Option<PathBuf> {
        let pid = self.active?;
        let root = self.project(pid)?.path.clone();
        let target = self
            .explorers
            .get(&pid)
            .and_then(|e| e.selected.clone())
            .map(|s| if s.is_dir() { s } else { s.parent().map(Path::to_path_buf).unwrap_or_default() })
            .filter(|d| d.starts_with(&root) && d.is_dir())
            .unwrap_or(root);
        Some(target)
    }

    /// Copies files/folders onto the OS clipboard and shows confirmation.
    fn copy_files_action(&mut self, paths: Vec<PathBuf>) {
        let pruned = crate::explorer::Explorer::prune_descendants(&paths);
        if pruned.is_empty() {
            return;
        }
        if platform::copy_files_to_clipboard(&pruned) {
            if pruned.len() == 1 {
                let name = pruned[0].file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                self.toast_ok(tf("Copied {} to clipboard", &[&name]));
            } else {
                self.toast_ok(tf("Copied {} items to clipboard", &[&pruned.len().to_string()]));
            }
        }
    }

    /// Copies `sources` into `dest_dir` off the UI thread so large Finder copies never stall frames.
    pub fn paste_files_into(&mut self, dest_dir: PathBuf, sources: Vec<PathBuf>) {
        let Some(project) = self.active else { return };
        let Some(root) = self.project(project).map(|p| p.path.clone()) else { return };
        let dest_dir = if dest_dir.is_dir() {
            dest_dir
        } else {
            dest_dir.parent().map(Path::to_path_buf).unwrap_or_else(|| root.clone())
        };
        if !dest_dir.starts_with(&root) {
            return;
        }
        let (tx, ctx) = (self.app_tx.clone(), self.ctx.clone());
        self.rt.spawn_blocking(move || {
            let (created, errors) = crate::explorer::copy_items_into(&sources, &dest_dir);
            let _ = tx.send(AppMsg::FilesPasted { project, dest_dir, created, errors });
            ctx.request_repaint();
        });
    }

    /// Resolves where an OS file drop at `pos` lands: a terminal pane, a folder in the Code
    /// Editor file tree, or the workspace as a new project.
    pub fn drop_target_at(&self, pos: egui::Pos2) -> DropTarget {
        if let Some((id, rect)) = self.term_rects.iter().find(|(_, r)| r.contains(pos)) {
            if self.panes.get(id).is_some_and(|p| p.mode == tc_core::model::PaneMode::Chat) {
                return DropTarget::Chat(*id, *rect);
            }
            return DropTarget::Terminal(*id);
        }
        if let Some(files_rect) = self.files_rect
            && files_rect.contains(pos)
            && let Some(pid) = self.active
            && let Some(root) = self.project(pid).map(|p| p.path.clone())
        {
            if let Some((dir, row_rect)) = self.files_drop_rows.iter().find(|(_, r)| r.contains(pos)) {
                return DropTarget::FilesDir(dir.clone(), *row_rect);
            }
            return DropTarget::FilesDir(root, files_rect);
        }
        DropTarget::Project
    }

    /// Files dragged over the window, and dropped: onto a terminal their paths are typed there;
    /// onto a folder in the Code Editor file tree they are copied into that folder; elsewhere they
    /// become projects (`route_drop`). While they are dragged, the window hears of no pointer
    /// movement: where the pointer is is asked of the system.
    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let (dropped, hovering): (Vec<PathBuf>, bool) = ctx.input(|i| {
            (i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect(), !i.raw.hovered_files.is_empty())
        });
        if dropped.is_empty() && !hovering {
            self.drag_over = None;
            return;
        }
        let target = platform::pointer_in_window(ctx).map(|p| self.drop_target_at(p)).unwrap_or(DropTarget::Project);
        if dropped.is_empty() {
            self.drag_over = Some(target);
            ctx.request_repaint_after(Duration::from_millis(33));
            return;
        }
        self.drag_over = None;
        self.route_drop(target, dropped);
    }

    /// Files dropped on a terminal: their paths are typed there, as a paste. Files dropped on a
    /// folder in the Code Editor file tree: copied into that folder. Anywhere else: added as a
    /// project (FR-P1).
    pub fn route_drop(&mut self, target: DropTarget, paths: Vec<PathBuf>) {
        match target {
            DropTarget::Chat(id, _) => {
                self.chat_attach_paths(id, paths);
                self.actions.push(Action::FocusPane(id));
                self.mark_dirty();
                return;
            }
            DropTarget::Terminal(id) => {
                if self.team.read_only(id) { return; }
                if let Some(p) = self.panes.get_mut(&id)
                    && p.alive()
                {
                    let mut text = paths.iter().map(|p| platform::dropped_path(&p.to_string_lossy())).collect::<Vec<_>>().join(" ");
                    text.push(' ');
                    let bytes = tc_term::widget::paste_bytes(&p.shared, &text);
                    p.input(bytes);
                    self.actions.push(Action::FocusPane(id));
                    return;
                }
            }
            DropTarget::FilesDir(dir, _) => {
                self.paste_files_into(dir, paths);
                return;
            }
            DropTarget::Project => {}
        }
        for path in paths {
            let dir = if path.is_dir() {
                path
            } else {
                match path.parent() {
                    Some(p) => p.to_path_buf(),
                    None => continue,
                }
            };
            self.actions.push(Action::AddProjectPath(dir));
        }
    }

    /// While files are dragged over the window: where they would go. The terminal under the
    /// pointer is outlined ("Drop to insert the path"); a folder in the Files tree says "Drop to
    /// copy into <folder>"; elsewhere the window says they would become projects.
    fn drop_overlay(&self, ctx: &egui::Context) {
        let Some(target) = &self.drag_over else { return };
        let p = crate::ui::style::palette(ctx.global_style().visuals.dark_mode);
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("drop-overlay")));
        let screen = ctx.content_rect();
        let (rect, icon, text): (egui::Rect, &str, String) = match target {
            DropTarget::Chat(_, rect) => (*rect, crate::ui::icons::PLUS, t("Drop to attach to chat").to_owned()),
            DropTarget::Terminal(id) => match self.term_rects.iter().find(|(p, _)| p == id) {
                Some((_, r)) => (*r, crate::ui::icons::TERMINAL_WINDOW, t("Drop to insert the path").to_string()),
                None => (screen.shrink(6.0), crate::ui::icons::FOLDER_PLUS, t("Drop to add as a project").to_string()),
            },
            DropTarget::FilesDir(dir, r) => {
                let name = dir
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| paths::contract_tilde(dir));
                (*r, crate::ui::icons::FOLDER_SIMPLE_PLUS, tf("Drop to copy into {}", &[&name]))
            }
            DropTarget::Project => (screen.shrink(6.0), crate::ui::icons::FOLDER_PLUS, t("Drop to add as a project").to_string()),
        };
        painter.rect_filled(rect, egui::CornerRadius::same(crate::ui::style::RADIUS), crate::ui::style::soft(p.accent, 0.08));
        painter.rect_stroke(rect, egui::CornerRadius::same(crate::ui::style::RADIUS), egui::Stroke::new(2.0, p.accent), egui::StrokeKind::Inside);
        let font = crate::ui::style::medium(13.0);
        let g = painter.layout_no_wrap(text, font, egui::Color32::WHITE);
        let ig = painter.layout_no_wrap(icon.to_string(), crate::ui::style::icon_font(14.0), egui::Color32::WHITE);
        let size = egui::vec2(ig.size().x + 8.0 + g.size().x + 28.0, 32.0);
        let pill_center = if rect.height() < 48.0 {
            self.files_rect.map_or(rect.center(), |fr| fr.center())
        } else {
            rect.center()
        };
        let pill = egui::Rect::from_center_size(pill_center, size);
        painter.rect_filled(pill, egui::CornerRadius::same(16), p.accent);
        let x = pill.left() + 14.0;
        let ig_w = ig.size().x;
        painter.galley(egui::pos2(x, pill.center().y - ig.size().y / 2.0), ig, egui::Color32::WHITE);
        painter.galley(egui::pos2(x + ig_w + 8.0, pill.center().y - g.size().y / 2.0), g, egui::Color32::WHITE);
        #[cfg(debug_assertions)]
        crate::devtest::record("drop-overlay", pill);
    }

    /// A notification was clicked: open its pane (FR-N4).
    fn handle_notification_clicks(&mut self) {
        let clicked: Vec<PaneId> = self
            .clicked_rx
            .as_ref()
            .map(|rx| rx.try_iter().collect())
            .unwrap_or_default();
        for pane in clicked {
            if self.panes.contains_key(&pane) {
                self.actions.push(Action::FocusPane(pane));
            }
        }
    }

    fn handle_instance(&mut self) {
        if let Some(rx) = &self.instance_rx {
            while let Ok(args) = rx.try_recv() {
                for a in args {
                    self.actions.push(Action::OpenTarget(a));
                }
            }
        }
    }

    /// Everything that must go on while the window is hidden (FR-L1): messages from the PTYs and
    /// hooks, foreground checks, statuses, notifications, the badge, saving. eframe calls this
    /// before each frame and, while the window is hidden, whenever a repaint is requested.
    fn frame_logic(&mut self, ctx: &egui::Context) {
        // The folders restored at launch are watched once the window is up, a few a frame.
        if !self.watch_later.is_empty() && ctx.cumulative_pass_nr() > 0 {
            let n = self.watch_later.len().saturating_sub(4);
            for (id, path) in self.watch_later.split_off(n) {
                self.watchers.watch(id, path, self.app_tx.clone(), ctx.clone());
            }
            ctx.request_repaint();
        }
        self.window_focused = window_looked_at(ctx);
        self.sync_term_palette(ctx);
        self.sync_backdrop(ctx);
        self.handle_menu();
        self.handle_instance();
        self.handle_notification_clicks();
        self.process_messages(ctx);
        #[cfg(unix)]
        if let Some(exe) = self.restart_to.take() {
            self.restart_in_place(ctx, &exe);
        }
        // The shells started at launch (those of the panes in view; the rest sleep).
        let started = self.panes.values().filter(|p| !p.dormant()).count();
        if !self.shells_ready_logged
            && started > 0
            && self.panes.values().all(|p| p.ready() || p.exit.is_some() || p.dormant())
        {
            self.shells_ready_logged = true;
            if std::env::var_os("TERNARYCODE_STARTUP_LOG").is_some()
                && let Some(d) = since_start()
            {
                eprintln!("{started} shells ready after {} ms", d.as_millis());
            }
        }
        #[cfg(debug_assertions)]
        self.run_devtest(ctx);
        for action in std::mem::take(&mut self.actions) {
            self.dispatch(ctx, action);
        }
        self.review_follow();
        self.history_follow();
        self.update_attention();
        self.ade_tick(ctx);
        self.finish_model_calls(ctx);
        self.sync_worker_questions();
        self.sync_chat_workers(ctx);
        self.coordinate_children();
        self.team.tick(ctx, &mut self.panes);
        self.chat_tick(ctx);
        self.answer_jobs_tick(ctx);
        self.automations_tick(ctx);
        self.take_run_snapshots();
        self.lsp_tick(ctx);
        self.navigation_tick();
        if let Some(d) = self.lsp_repaint_after.take() {
            ctx.request_repaint_after(d);
        }
        self.release_editor_memory(ctx);
        self.enforce_scrollback_budget();
        self.schedule_wakeups(ctx, false);
    }

    /// Terminals answer colour queries (OSC 4/10/11) with the scheme in use: programs that ask
    /// after a theme switch, or after the system turned dark under "System", get the new one.
    fn sync_term_palette(&mut self, ctx: &egui::Context) {
        let dark = ctx.global_style().visuals.dark_mode;
        let scheme = self.scheme(dark);
        if self.term_scheme != scheme.name {
            self.term_scheme = scheme.name;
            for p in self.panes.values() {
                *p.shared.palette.lock() = scheme.into();
            }
        }
    }

    /// Synchronizes the native OS window backdrop (`Solid`, `Glass` vibrancy/acrylic, or `Image`)
    /// and kicks off background wallpaper decode + blur whenever the image or blur radius changes.
    pub(crate) fn sync_backdrop(&mut self, ctx: &egui::Context) {
        let dark = ctx.global_style().visuals.dark_mode;
        let chrome = ui::style::opaque_palette(dark).chrome;
        let chrome_rgb = [chrome.r(), chrome.g(), chrome.b()];
        let win_key = (self.settings.backdrop, self.settings.glass_style, dark, chrome_rgb);
        if self.backdrop_window_key != Some(win_key)
            && platform::set_window_backdrop(self.settings.backdrop, self.settings.glass_style, dark, chrome_rgb)
        {
            self.backdrop_window_key = Some(win_key);
        }

        if self.settings.backdrop != tc_core::model::BackdropMode::Image {
            if self.backdrop.texture.is_some() || self.backdrop.requested.is_some() {
                self.backdrop.clear();
            }
            return;
        }
        let Some(path_str) = self.settings.backdrop_image.clone().filter(|s| !s.trim().is_empty()) else {
            if self.backdrop.texture.is_some() || self.backdrop.requested.is_some() {
                self.backdrop.clear();
            }
            return;
        };
        let blur_px = self.settings.backdrop_blur.clamp(0.0, 36.0);
        let key = (path_str.clone(), blur_px.round() as u32);
        if self.backdrop.requested.as_ref() == Some(&key) || self.backdrop.loading {
            return;
        }
        self.backdrop.requested = Some(key.clone());
        self.backdrop.loading = true;
        self.backdrop.error = None;
        let tx = self.app_tx.clone();
        let repaint = ctx.clone();
        self.rt.spawn_blocking(move || {
            let result = crate::backdrop::decode_and_blur(std::path::Path::new(&path_str), blur_px);
            let _ = tx.send(AppMsg::BackdropLoaded { key, result });
            repaint.request_repaint();
        });
    }

    /// When an agent appears in a pane, the working tree is recorded (off the UI thread, outside
    /// the user's index) so its changes can be reviewed later.
    fn take_run_snapshots(&mut self) {
        let mut todo = Vec::new();
        for pane in self.panes.values_mut() {
            match pane.tracker.agent {
                None => pane.snapshot_armed = true,
                Some(agent) if pane.snapshot_armed && !pane.snapshot_pending => {
                    pane.snapshot_armed = false;
                    pane.snapshot_pending = true;
                    todo.push((pane.id, pane.project, agent));
                }
                _ => {}
            }
        }
        for (pane, project, agent) in todo {
            let Some(folder) = self.project(project).map(|p| p.path.clone()) else {
                if let Some(p) = self.panes.get_mut(&pane) {
                    p.snapshot_pending = false;
                }
                continue;
            };
            let tx = self.app_tx.clone();
            let ctx = self.ctx.clone();
            // Finding the repository runs git too: all of it off the UI thread.
            self.rt.spawn_blocking(move || {
                let result = match tc_git::repo_root(&folder) {
                    Some(root) => tc_git::snapshot(&root),
                    None => Err("not a git repository".into()),
                };
                let _ = tx.send(AppMsg::Snapshot(pane, agent, result));
                ctx.request_repaint();
            });
        }
    }

    /// Captures a lightweight working-tree snapshot before an agent turn starts (off the UI thread).
    pub(crate) fn spawn_turn_before_snapshot(&mut self, pane: PaneId, project: ProjectId) {
        let Some(p) = self.panes.get_mut(&pane) else { return };
        p.reset_turn_snapshot();
        p.turn_before_pending = true;
        let turn = p.snapshot_turn;
        let Some(folder) = self.project(project).map(|p| p.path.clone()) else { return };
        let tx = self.app_tx.clone();
        let ctx = self.ctx.clone();
        self.rt.spawn_blocking(move || {
            let result = match tc_git::repo_root(&folder) {
                Some(root) => tc_git::snapshot(&root),
                None => Err("not a git repository".into()),
            };
            let _ = tx.send(AppMsg::TurnBefore(pane, turn, result));
            ctx.request_repaint();
        });
    }

    /// Records a per-turn checkpoint (tree before -> tree after + diff stats) off the UI thread.
    pub(crate) fn spawn_turn_checkpoint(
        &mut self,
        pane: PaneId,
        project: ProjectId,
        agent: AgentKind,
        label: String,
        before_tree: Option<String>,
    ) {
        // Without a baseline from this turn a restore could remove pre-existing edits.
        let Some(before) = before_tree else { return };
        let Some(turn) = self.panes.get(&pane).map(|p| p.snapshot_turn) else { return };
        let Some(folder) = self.project(project).map(|p| p.path.clone()) else { return };
        let tx = self.app_tx.clone();
        let ctx = self.ctx.clone();
        self.rt.spawn_blocking(move || {
            let Some(root) = tc_git::repo_root(&folder) else { return };
            let Ok(after) = tc_git::snapshot(&root) else { return };
            let (files, additions, deletions) = if before == after.tree {
                (0, 0, 0)
            } else {
                match tc_git::changes(&root, &before, &after.tree) {
                    Ok(list) => {
                        let a = list.iter().filter_map(|c| c.additions).sum();
                        let d = list.iter().filter_map(|c| c.deletions).sum();
                        (list.len(), a, d)
                    }
                    Err(_) => (0, 0, 0),
                }
            };
            let _ = tx.send(AppMsg::TurnCheckpoint {
                pane, turn,
                agent,
                label,
                before_tree: before,
                after_tree: after.tree,
                head: after.head,
                files,
                additions,
                deletions,
            });
            ctx.request_repaint();
        });
    }

    /// Restores the working tree of `project` to `target_tree` off the UI thread, preserving
    /// gitignored files and keeping `HEAD` / `.git/index` untouched.
    pub(crate) fn spawn_restore_checkpoint(
        &mut self,
        project: ProjectId,
        root: PathBuf,
        target_tree: String,
        label: String,
    ) {
        let tx = self.app_tx.clone();
        let ctx = self.ctx.clone();
        let root_c = root.clone();
        self.rt.spawn_blocking(move || {
            let result = tc_git::restore_tree(&root_c, &target_tree);
            let _ = tx.send(AppMsg::CheckpointRestored {
                project,
                root: root_c,
                label,
                result,
            });
            ctx.request_repaint();
        });
    }

    /// Keeps all panes' scrollback within the budget (NFR "Memori"): panes out of view lose
    /// their oldest lines first, the least recently active first. A pane back on screen may
    /// keep the configured length again.
    fn enforce_scrollback_budget(&mut self) {
        let now = Instant::now();
        if now.duration_since(self.budget_checked) < Duration::from_secs(10) {
            return;
        }
        self.budget_checked = now;
        let blink = self.settings.cursor_blink;
        let configured = self.settings.scrollback;
        // On screen in the last frame (a Grid tile too), not only the open project's tab.
        let shown = |p: &Pane| p.shown.load(std::sync::atomic::Ordering::Relaxed) != crate::pane::Shown::Hidden as u8;
        // Release GPU/Galley render caches for panes hidden off-screen for >30 s (or exited).
        for pane in self.panes.values_mut() {
            if !shown(pane)
                && (!pane.alive() || now.duration_since(pane.last_output) > Duration::from_secs(30))
            {
                pane.view.release_render_caches();
            }
        }
        for pane in self.panes.values_mut().filter(|p| shown(p) && p.scrollback_limit < configured) {
            pane.scrollback_limit = configured;
            tc_term::core::limit_scrollback(&pane.shared, configured, cursor_style(self.settings.cursor_shape), blink);
        }
        let budget = self.settings.scrollback_budget_mb.max(16) * 1024 * 1024;
        let mut total: usize = self
            .panes
            .values()
            .map(|p| tc_term::core::scrollback_bytes(&p.shared))
            .sum();
        if total <= budget {
            return;
        }
        let mut order: Vec<(Instant, PaneId)> = self
            .panes
            .values()
            .filter(|p| !shown(p))
            .map(|p| (p.last_output, p.id))
            .collect();
        order.sort();
        for (_, id) in order {
            if total <= budget {
                break;
            }
            let Some(pane) = self.panes.get_mut(&id) else { continue };
            let before = tc_term::core::scrollback_bytes(&pane.shared);
            let lines = (pane.scrollback_limit / 2).max(1000);
            if lines >= pane.scrollback_limit {
                continue;
            }
            pane.scrollback_limit = lines;
            tc_term::core::limit_scrollback(&pane.shared, lines, cursor_style(self.settings.cursor_shape), blink);
            total = total.saturating_add(tc_term::core::scrollback_bytes(&pane.shared)).saturating_sub(before);
        }
    }

    fn schedule_wakeups(&mut self, ctx: &egui::Context, commit_resizes: bool) {
        let now = Instant::now();
        let live_window_resize = platform::window_in_live_resize();
        let dragging = ctx.input(|i| i.pointer.any_down()) || live_window_resize;
        let just_released = commit_resizes && self.was_pointer_down && !dragging;
        if commit_resizes {
            self.was_pointer_down = dragging;
        }
        let mut resize_due: Option<Instant> = None;
        let mut any_pending_resize = false;
        for pane in self.panes.values_mut() {
            if pane.pending_resize.is_some() {
                any_pending_resize = true;
            }
            let due = if commit_resizes {
                pane.apply_resize(now, dragging, just_released)
            } else {
                pane.pending_resize_due(dragging)
            };
            if let Some(d) = due {
                resize_due = Some(resize_due.map_or(d, |x| x.min(d)));
            }
        }
        // During macOS live window resize, AppKit may not fire an extra frame when the user
        // releases the mouse without moving it; poll gently so `inLiveResize() == false` is
        // noticed within ~32 ms and commits the settled resize promptly.
        if live_window_resize && any_pending_resize {
            let poll = now + Duration::from_millis(32);
            resize_due = Some(resize_due.map_or(poll, |x| x.min(poll)));
        }
        // In `frame_logic` (`!commit_resizes`), avoid scheduling a 0 ms repaint for an already-due
        // resize: `frame_ui` runs right after in the same pass, commits the resize + SIGWINCH, and
        // schedules a single coalesced repaint after the post-SIGWINCH redraw hold.
        if let Some(d) = resize_due
            && (commit_resizes || d > now)
        {
            ctx.request_repaint_after(d.saturating_duration_since(now));
        }
        let due: Vec<ProjectId> = self.git_due.iter().filter(|(_, t)| **t <= now).map(|(id, _)| *id).collect();
        for id in due {
            self.git_due.remove(&id);
            self.refresh_git(id);
        }
        if let Some(t) = self.git_due.values().min() {
            ctx.request_repaint_after(t.saturating_duration_since(now));
        }
        if let Some(due) = self.panes.values().filter_map(|p| p.fg_due).min() {
            ctx.request_repaint_after(due.saturating_duration_since(now));
        }
        self.probe_servers(ctx, now);
        self.read_session_titles(ctx, now);
        self.ship_tick(ctx);
        // A write that failed (disk full, folder gone) is tried again a little later.
        for path in self.saver.take_failed() {
            if tc_core::persist::is_protected(&path) { continue; }
            if path == paths::workspace_file() {
                self.saved_workspace.clear();
            } else if path == paths::settings_file() {
                self.settings_dirty = true;
            } else if path == paths::automations_file() {
                self.automations_dirty = true;
            }
            self.save_due.get_or_insert(now + Duration::from_secs(5));
        }
        if let Some(due) = self.save_due {
            if now >= due {
                // Never serialize workspace/settings JSON synchronously in the middle of a drag.
                if dragging {
                    ctx.request_repaint_after(Duration::from_millis(250));
                } else {
                    self.save_now();
                }
            } else {
                ctx.request_repaint_after(due - now);
            }
        }
    }

    fn frame_ui(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        #[cfg(debug_assertions)]
        crate::devtest::begin_frame();
        static DEBUG_FRAMES: std::sync::LazyLock<bool> =
            std::sync::LazyLock::new(|| std::env::var_os("TERNARYCODE_DEBUG_FRAMES").is_some());
        if *DEBUG_FRAMES {
            let (events, wants) = ctx.input(|i| (i.raw.events.len(), i.pointer.has_pointer()));
            eprintln!(
                "frame at {:?}: {events} events, pointer {wants}, cause {:?}",
                since_start().unwrap_or_default(),
                ctx.repaint_causes()
            );
        }
        self.window_focused = window_looked_at(&ctx);
        self.remember_window(&ctx);
        self.handle_dropped_files(&ctx);
        self.handle_shortcuts(&ctx);
        self.handle_close_request(&ctx);
        if self.first_frame
            && std::env::var_os("TERNARYCODE_STARTUP_LOG").is_some()
            && let Some(d) = since_start()
        {
            eprintln!("first frame after {} ms", d.as_millis());
        }
        for action in std::mem::take(&mut self.actions) {
            self.dispatch(&ctx, action);
        }
        ui::docview_ui::end_doc_selection_frame(&ctx);

        #[cfg(debug_assertions)]
        let drawing = Instant::now();
        self.tabs_hot = false;
        // Where panes are is learned again as they are drawn (a pane not drawn has no place:
        // its find bar closes instead of floating over another view).
        self.pane_rects.clear();
        self.term_rects.clear();
        self.files_rect = None;
        self.files_drop_rows.clear();
        // A drag the view it began in no longer sees (⌘0 or ⌘B while dragging) ends with the
        // button: otherwise its ghost would follow the pointer, repainting, until a later click.
        if !ctx.input(|i| i.pointer.any_down() || i.pointer.any_released()) {
            self.tab_drag = None;
            self.pane_drag = None;
            self.tab_spring = None;
            self.end_tab_drag_view();
        }
        self.inspect.hovered = None;
        self.draw(ui);
        self.inspect_ui(&ctx);
        // Release Files tree focus whenever the tree is no longer shown, the active project
        // changed, or the user clicked outside the tree on non-focusable window chrome.
        if let Some(fid) = ctx.memory(|m| m.focused())
            && self.is_files_tree_widget(fid)
        {
            let hidden_or_other = self.files_rect.is_none()
                || self.active.is_none_or(|pid| ui::explorer_ui::files_tree_focus_id(pid) != fid);
            let clicked_outside = !self.overlay_open()
                && !egui::Popup::is_any_open(&ctx)
                && ctx
                    .input(|i| i.pointer.primary_pressed().then(|| i.pointer.interact_pos()).flatten())
                    .is_some_and(|pos| self.files_rect.is_none_or(|r| !r.contains(pos)));
            if hidden_or_other || clicked_outside {
                ctx.memory_mut(|m| m.surrender_focus(fid));
            }
        }
        if platform::custom_caption() {
            ui::caption::resize_edges(&ctx);
        }
        self.drop_overlay(&ctx);
        // The title bar region moves the window, except over the tabs (they can be dragged).
        let movable = !self.tabs_hot && self.tab_drag.is_none() && self.pane_drag.is_none();
        if self.window_movable != Some(movable) {
            platform::set_window_movable(movable);
            self.window_movable = Some(movable);
        }
        #[cfg(debug_assertions)]
        crate::devtest_run::frame_drawn(&ctx, drawing.elapsed());
        // Panes say how they were drawn as they are drawn; the reader threads see it once the
        // frame is done (so a read during the frame still sees the last one).
        for (id, p) in self.panes.iter_mut() {
            let how = self.shown_now.get(id).copied().unwrap_or(crate::pane::Shown::Hidden);
            p.shown.store(how as u8, std::sync::atomic::Ordering::Relaxed);
            // Not drawn any more (its tab or project left) while it had the keyboard: a program
            // that asked for focus reports hears that it lost focus.
            if how == crate::pane::Shown::Hidden {
                let alive = p.alive();
                let out = p.view.blur(&p.shared, alive);
                p.write(out);
            }
        }
        self.shown_now.clear();

        for action in std::mem::take(&mut self.actions) {
            self.dispatch(&ctx, action);
        }
        // Focus changes made while drawing count at once (no notification for a pane just
        // looked at).
        self.update_attention();
        self.schedule_wakeups(&ctx, true);
    }
}

/// The app's action for a key pressed with `mods` (Windows, Linux), if it has one.
pub(crate) fn shortcut_for(mods: egui::Modifiers, key: egui::Key) -> Option<Action> {
    shortcuts()
        .iter()
        .find(|(m, k, _)| *k == key && m.ctrl == mods.ctrl && m.shift == mods.shift && m.alt == mods.alt)
        .map(|(_, _, a)| a.clone())
}

/// The app's own keys on Windows and Linux: Ctrl+Shift where macOS has ⌘ (⌥ stays Alt), as
/// `kit::keys` names them. Most specific first: `consume_shortcut` ignores an extra Shift or
/// Alt, so Ctrl+Shift+J would also take Ctrl+Shift+Alt+J.
fn shortcuts() -> &'static [(egui::Modifiers, egui::Key, Action)] {
    static SHORTCUTS: std::sync::OnceLock<Vec<(egui::Modifiers, egui::Key, Action)>> = std::sync::OnceLock::new();
    SHORTCUTS.get_or_init(|| {
        use egui::{Key, Modifiers};
        let cmd = Modifiers::CTRL | Modifiers::SHIFT;
        let mut keys = vec![
            (cmd | Modifiers::ALT, Key::J, Action::ToggleAttention),
            (cmd | Modifiers::ALT, Key::A, Action::ToggleAutomations),
            (cmd | Modifiers::ALT, Key::K, Action::ClearScrollback),
            (cmd | Modifiers::ALT, Key::B, Action::ShowBrowser),
            (cmd | Modifiers::ALT, Key::T, Action::ReopenClosedPage),
            (cmd | Modifiers::ALT, Key::C, Action::Commit),
        ];
        let map = [
            (Key::J, Action::NextAttention),
            (Key::K, Action::Palette),
            (Key::P, Action::SwitchProject),
            (Key::A, Action::PickPreset),
            (Key::B, Action::ToggleSidebar),
            (Key::T, Action::NewTab),
            (Key::W, Action::ClosePane),
            (Key::D, Action::SplitRight),
            (Key::E, Action::SplitDown),
            (Key::C, Action::Copy),
            (Key::V, Action::Paste),
            (Key::N, Action::AddProject),
            (Key::O, Action::QuickOpen),
            (Key::Comma, Action::Settings),
            (Key::Q, Action::Quit),
            (Key::Num0, Action::ToggleGrid),
            (Key::Enter, Action::OpenGridTile),
            (Key::S, Action::SaveFile),
            (Key::F, Action::Find),
            (Key::G, Action::FindAll),
            (Key::R, Action::Review),
            (Key::Y, Action::ToggleEditor),
            (Key::L, Action::ToggleDrawer),
            // GNOME Terminal's tab keys, with Shift (Shift+PageUp alone still scrolls).
            (Key::PageDown, Action::NextTab),
            (Key::PageUp, Action::PrevTab),
            // As kitty has them. Shift turns `]` into `}` where the layout has it there; else
            // the key comes as itself.
            (Key::CloseBracket, Action::NextPane),
            (Key::CloseCurlyBracket, Action::NextPane),
            (Key::OpenBracket, Action::PrevPane),
            (Key::OpenCurlyBracket, Action::PrevPane),
            (Key::Equals, Action::FontBigger),
            (Key::Plus, Action::FontBigger),
            (Key::Minus, Action::FontSmaller),
            (Key::Backspace, Action::FontReset),
        ];
        keys.extend(map.map(|(key, action)| (cmd, key, action)));
        keys.push((Modifiers::CTRL | Modifiers::ALT, Key::J, Action::BackAttention));
        keys.push((Modifiers::CTRL | Modifiers::ALT, Key::Z, Action::ToggleZenMode));
        keys.push((Modifiers::CTRL | Modifiers::ALT, Key::E, Action::TogglePanelExpanded));
        keys.push((Modifiers::CTRL | Modifiers::ALT, Key::ArrowUp, Action::MoveActiveProject(true)));
        keys.push((Modifiers::CTRL | Modifiers::ALT, Key::ArrowDown, Action::MoveActiveProject(false)));
        keys
    })
}

impl App {
    /// On macOS, Option composes characters (Option+B types "∫") unless winit is told it is
    /// Alt; the terminal's Option-as-Meta needs the key itself (ESC b, not ESC ∫). So it is Alt
    /// while a terminal has the keyboard and the setting is on; text fields and the editor keep
    /// Option's characters (such as @ on a German keyboard).
    #[cfg(target_os = "macos")]
    fn sync_option_as_alt(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let terminal = ctx
            .memory(|m| m.focused())
            .is_some_and(|id| self.panes.keys().any(|p| tc_term::widget::pane_widget_id(*p) == id));
        let want = self.settings.option_as_meta && terminal;
        if self.option_as_alt != Some(want)
            && let Some(w) = frame.winit_window()
        {
            use winit::platform::macos::{OptionAsAlt, WindowExtMacOS};
            w.set_option_as_alt(if want { OptionAsAlt::Both } else { OptionAsAlt::None });
            self.option_as_alt = Some(want);
        }
    }
}

/// Someone may be looking at the window: it has the keyboard and is on screen (not hidden,
/// minimized or covered). Asked of the window itself, not told by frames drawn: an idle window
/// draws none, and the logic also runs while it is hidden (FR-L1).
fn window_looked_at(ctx: &egui::Context) -> bool {
    // The viewport's own facts first: while hidden, the rest of the input is the last frame's.
    // macOS: the user types in a page, whose window is then the key window, not the app's
    // (`browser_host`): the app is still the one in use.
    #[cfg(target_os = "macos")]
    let in_page = crate::browser_host::typing_in_page();
    #[cfg(not(target_os = "macos"))]
    let in_page = false;
    ctx.input(|i| ((i.raw.focused && i.viewport().focused != Some(false)) || in_page) && i.viewport().visible() != Some(false))
}

/// How long the next try waits after `n` frames in a row panicked: none for a one-off, then
/// longer each time, up to two seconds (a bug hit on every frame must not spin the CPU).
fn panic_backoff(n: u32) -> Duration {
    match n {
        0..=2 => Duration::ZERO,
        _ => Duration::from_millis(50 << (n - 3).min(6)).min(Duration::from_secs(2)),
    }
}

pub fn apply_fonts(ctx: &egui::Context, settings: &Settings) {
    let choice = tc_term::prefs::FontChoice {
        name: settings.font_name.clone(),
        path: settings.font_path.clone(),
        index: 0,
    };
    tc_term::fonts::apply(ctx, &tc_term::fonts::effective_choice(&choice), false);
}

impl eframe::App for App {
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        if self.settings.backdrop == tc_core::model::BackdropMode::Glass {
            [0.0, 0.0, 0.0, 0.0]
        } else {
            ui::style::opaque_palette(visuals.dark_mode).chrome.to_normalized_gamma_f32()
        }
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.frame_logic(ctx)));
        if result.is_err() {
            self.logic_panics = self.logic_panics.saturating_add(1);
            ctx.request_repaint_after(panic_backoff(self.logic_panics));
        } else {
            self.logic_panics = 0;
        }
    }

    #[cfg(debug_assertions)]
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        self.devtest_screenshot(ctx, raw_input);
        raw_input.events.extend(crate::devtest::take_injected());
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        // A bug while drawing must not take every pane down: the panic hook wrote a report; the
        // frame is skipped and the app carries on.
        let result =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.frame_ui(ui)));
        if result.is_err() {
            self.toast(tf(
                "Something went wrong and TernaryCode recovered. A report was saved in {}.",
                &[&paths::contract_tilde(&paths::logs_dir())],
            ));
            self.ui_panics = self.ui_panics.saturating_add(1);
            ui.ctx().request_repaint_after(panic_backoff(self.ui_panics));
        } else {
            self.ui_panics = 0;
        }
        // A covered composer (overview, terminal, another tab) must never record in the background.
        let active = self.current_pane();
        for (id, chat) in &mut self.chats {
            if let Some(d) = chat.dictation.as_mut() {
                let shown = std::mem::take(&mut d.visible);
                if !shown || Some(*id) != active || (!self.window_focused && !d.pending) {
                    d.suspend();
                }
            }
        }
        // Browser panes: what their pages said, and their web views laid where they are drawn.
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.browser_events(ui.ctx());
            self.sync_browsers(ui.ctx(), frame);
        }))
        .is_err()
        {
            self.toast(tf(
                "Something went wrong and TernaryCode recovered. A report was saved in {}.",
                &[&paths::contract_tilde(&paths::logs_dir())],
            ));
        }
        #[cfg(target_os = "macos")]
        {
            self.sync_option_as_alt(ui.ctx(), frame);
            let ppp_bits = ui.ctx().pixels_per_point().to_bits();
            let win_key = ui.ctx().input(|i| {
                let sz = i.viewport().inner_rect.map(|r| (r.width().to_bits(), r.height().to_bits()));
                let fs = i.viewport().fullscreen;
                (sz, fs, ppp_bits)
            });
            type WinBtnKey = (Option<(u32, u32)>, Option<bool>, u32);
            thread_local! {
                static LAST_BTN_KEY: std::cell::Cell<Option<WinBtnKey>> =
                    const { std::cell::Cell::new(None) };
            }
            if self.first_frame || LAST_BTN_KEY.get() != Some(win_key) {
                LAST_BTN_KEY.set(Some(win_key));
                crate::platform::place_window_buttons(frame, f64::from(crate::ui::sidebar::TOP_H));
            }
        }
        #[cfg(not(target_os = "macos"))]
        let _ = frame;
        self.first_frame = false;
    }

    #[cfg(target_os = "macos")]
    fn on_exit(&mut self) {
        self.save_and_wait();
        // Language servers too, whichever way the app ends (they would outlive it).
        self.lsp_stop_all();
        self.end_programs();
        self.shutdown_runtime();
    }

    #[cfg(not(target_os = "macos"))]
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_and_wait();
        self.lsp_stop_all();
        self.end_programs();
        self.shutdown_runtime();
    }
}

impl App {
    fn shutdown_runtime(&mut self) {
        self.companion = None;
        self.hooks = None;
        if !self.rt_shut_down {
            self.rt_shut_down = true;
            // SAFETY: taken at most once during exit/drop after stopping servers.
            let rt = unsafe { std::mem::ManuallyDrop::take(&mut self.rt) };
            rt.shutdown_timeout(Duration::from_millis(500));
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.shutdown_runtime();
    }
}

/// A path given on the command line, made absolute (the running instance has another
/// directory).
pub fn absolute(arg: &str) -> PathBuf {
    let p = paths::expand_tilde(arg);
    let p = if p.is_absolute() {
        p
    } else {
        std::env::current_dir().unwrap_or_default().join(p)
    };
    paths::canonical(&p)
}


/// The terminal's cursor for the setting.
fn cursor_style(shape: tc_core::model::CursorShape) -> tc_term::prefs::CursorStyle {
    use tc_core::model::CursorShape as S;
    use tc_term::prefs::CursorStyle as C;
    match shape {
        S::Block => C::Block,
        S::Beam => C::Beam,
        S::Underline => C::Underline,
    }
}

#[cfg(test)]
mod shortcut_tests {
    use super::*;

    #[test]
    fn windows_and_linux_keys_are_the_ones_shown() {
        let keys = shortcuts();
        for (mods, key, action) in keys {
            let mut chord = String::new();
            for (on, name) in [(mods.ctrl, "Ctrl+"), (mods.shift, "Shift+"), (mods.alt, "Alt+")] {
                if on {
                    chord.push_str(name);
                }
            }
            // egui writes a minus as U+2212, and the arrows as triangles (shown as words).
            chord.push_str(&key.symbol_or_name().replace('\u{2212}', "-").replace('⏶', "Up").replace('⏷', "Down"));
            let (_, label) = ui::kit::key_labels(action).unwrap_or_default();
            // The first key of an action is the one shown; the rest stand in for it on other
            // layouts (Shift+`]` reads as `}`, Shift+`=` as `+`).
            let first = keys.iter().find(|(_, _, a)| a == action).map(|(_, k, _)| k);
            if first == Some(key) {
                assert_eq!(label, chord, "{action:?}");
            }
        }
        // No chord is taken by one checked before it (which would match it, extra Alt or
        // Shift ignored).
        for (i, (m, k, _)) in keys.iter().enumerate() {
            for (m2, k2, a2) in &keys[i + 1..] {
                assert!(k != k2 || !m2.matches_logically(*m), "{a2:?} is taken before it");
            }
        }
    }
}
