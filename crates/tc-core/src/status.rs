//! The status of one pane, decided from several signals (PRD section 8): the PTY's foreground
//! process, agent hooks, OSC notifications and the bell, shell integration marks, the user's
//! own input, and the shell's exit. Every status records where it came from; without a
//! trustworthy signal it is `Unknown`, never a guess.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::agent::AgentKind;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Status {
    /// The shell waits at its prompt, or an agent waits for the next prompt.
    Idle,
    /// An agent or a command is working.
    Running,
    /// An agent asks for permission or an answer.
    NeedsInput,
    /// A process ended with a non-zero code.
    Failed(i32),
    /// An agent finished its turn and the user has not looked yet.
    Done,
    /// A long command finished and the user has not looked yet.
    CommandDone,
    /// An agent runs but nothing says what it is doing.
    Unknown,
    /// The pane's shell exited normally.
    Ended,
}

impl Status {
    /// Position in the attention queue (lower first); `None` for statuses that never need the
    /// user.
    pub fn priority(self) -> Option<u8> {
        match self {
            Status::NeedsInput => Some(0),
            Status::Failed(_) => Some(1),
            Status::Done => Some(2),
            Status::CommandDone => Some(3),
            _ => None,
        }
    }
}

/// Where a status came from (shown in the tooltip).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Source {
    None,
    /// The foreground process or the program's exit.
    Process,
    Hook(AgentKind),
    /// An OSC 9/99/777 notification.
    Osc,
    Bell,
    /// Shell integration (OSC 133).
    Shell,
    /// The user's own input in the pane.
    Input,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Foreground {
    /// The shell itself (at its prompt).
    Shell,
    /// A job in the foreground.
    Program {
        name: String,
        agent: Option<AgentKind>,
    },
    /// The program on the PTY has ended.
    Gone,
}

/// What an agent's hook said, after the per-agent mapping.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HookSignal {
    SessionStart,
    Working,
    NeedsInput,
    TurnDone,
    TurnFailed,
    SessionEnd,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellMark {
    /// OSC 133;C: a command was entered.
    CommandStart,
    /// OSC 133;D: it finished (with its exit code when the shell reports one).
    CommandFinished(Option<i32>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Foreground(Foreground),
    Hook {
        agent: AgentKind,
        signal: HookSignal,
        message: Option<String>,
    },
    /// An OSC desktop-notification request.
    Notify { message: Option<String> },
    /// Rate-limit pause detected for an account profile; forces NeedsInput even when hooks are active.
    RateLimited { message: Option<String> },
    Bell,
    Shell(ShellMark),
    /// The user pressed Enter in the pane.
    Enter,
    /// The pane's program (the shell) exited.
    Exited(Option<i32>),
}

/// A command that ran at least this long is worth a "finished" notice.
pub const LONG_COMMAND: Duration = Duration::from_secs(10);

/// The open question reported again this soon is the same question, not a new one (Claude
/// reports a permission prompt by two hooks).
pub const ASK_REPEAT: Duration = Duration::from_secs(10);

/// Numbers for [`Tracker::ask`], unique in the process: a pane whose shell restarts gets a new
/// tracker, which must not repeat an ask already notified.
static ASKS: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug)]
pub struct Tracker {
    pub status: Status,
    pub source: Source,
    /// When the status last changed.
    pub since: Instant,
    /// The status wants the user's attention: they have not looked at the pane since, or it is
    /// a question still open (looking does not answer it).
    pub unseen: bool,
    /// Short text from the signal (for example the agent's permission question).
    pub message: Option<String>,
    /// The latest ask for the user's attention (0: none yet): a new number whenever a signal
    /// asks anew, a second question while the first is still open included (`since` stays
    /// put while the status does). Notifications are posted once per ask.
    pub ask: u64,
    asked_at: Option<Instant>,
    pub fg: Foreground,
    fg_since: Instant,
    /// The agent in the foreground, when there is one.
    pub agent: Option<AgentKind>,
    /// Hooks arrived from the current agent run.
    pub hooks_active: bool,
    /// Lifecycle/working hooks (`SessionStart` / `Working`) arrived from the current agent run
    /// (as opposed to Codex notify-only mode, which only emits `TurnDone` / `NeedsInput`).
    working_hooks: bool,
    /// Shell integration marks were seen in this pane.
    pub shell_marks: bool,
    command_started: Option<Instant>,
    /// The user is looking at this pane (focused, window active).
    focused: bool,
    /// Commands at least this long get a "finished" notice (settings, default `LONG_COMMAND`).
    pub long_command: Duration,
    /// Running only because Enter was pressed: unless the agent confirms it (a hook) by this
    /// time, the status goes back to what it was (Enter on an empty line, `/help`, a paste).
    provisional: Option<(Instant, Status)>,
}

/// How long Running-after-Enter waits for the agent to confirm it.
pub const ENTER_CONFIRM: Duration = Duration::from_secs(8);

/// A tracker as the app's next run takes it over, when the app restarts in place (an update)
/// and the pane's program keeps running: its instants kept as how long ago they were (or, for
/// a deadline, how far ahead).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TrackerSave {
    status: Status,
    source: Source,
    since_ms: u64,
    unseen: bool,
    message: Option<String>,
    ask: u64,
    asked_ms: Option<u64>,
    fg: Foreground,
    fg_ms: u64,
    agent: Option<AgentKind>,
    hooks_active: bool,
    #[serde(default)]
    working_hooks: bool,
    shell_marks: bool,
    command_ms: Option<u64>,
    long_command_ms: u64,
    provisional: Option<(u64, Status)>,
}

fn ago(now: Instant, t: Instant) -> u64 {
    now.saturating_duration_since(t).as_millis() as u64
}

fn back(now: Instant, ms: u64) -> Instant {
    now.checked_sub(Duration::from_millis(ms)).unwrap_or(now)
}

impl Tracker {
    pub fn new(now: Instant) -> Self {
        Self {
            status: Status::Idle,
            source: Source::None,
            since: now,
            unseen: false,
            message: None,
            ask: 0,
            asked_at: None,
            fg: Foreground::Shell,
            fg_since: now,
            agent: None,
            hooks_active: false,
            working_hooks: false,
            shell_marks: false,
            command_started: None,
            focused: false,
            long_command: LONG_COMMAND,
            provisional: None,
        }
    }

    pub fn save(&self, now: Instant) -> TrackerSave {
        TrackerSave {
            status: self.status,
            source: self.source,
            since_ms: ago(now, self.since),
            unseen: self.unseen,
            message: self.message.clone(),
            ask: self.ask,
            asked_ms: self.asked_at.map(|t| ago(now, t)),
            fg: self.fg.clone(),
            fg_ms: ago(now, self.fg_since),
            agent: self.agent,
            hooks_active: self.hooks_active,
            working_hooks: self.working_hooks,
            shell_marks: self.shell_marks,
            command_ms: self.command_started.map(|t| ago(now, t)),
            long_command_ms: self.long_command.as_millis() as u64,
            provisional: self.provisional.map(|(at, s)| (at.saturating_duration_since(now).as_millis() as u64, s)),
        }
    }

    /// The tracker [`Tracker::save`] kept, in this run. Its asks stay unique: new ones are
    /// numbered after it.
    pub fn restore(save: TrackerSave, now: Instant) -> Self {
        ASKS.fetch_max(save.ask.min(u64::MAX - 1), Ordering::Relaxed);
        Self {
            status: save.status,
            source: save.source,
            since: back(now, save.since_ms),
            unseen: save.unseen,
            message: save.message,
            ask: save.ask,
            asked_at: save.asked_ms.map(|ms| back(now, ms)),
            fg: save.fg,
            fg_since: back(now, save.fg_ms),
            agent: save.agent,
            hooks_active: save.hooks_active,
            working_hooks: save.working_hooks,
            shell_marks: save.shell_marks,
            command_started: save.command_ms.map(|ms| back(now, ms)),
            focused: false,
            long_command: Duration::from_millis(save.long_command_ms),
            provisional: save.provisional.and_then(|(ms, s)| {
                let capped = Duration::from_millis(ms.min(ENTER_CONFIRM.as_millis() as u64));
                now.checked_add(capped).map(|at| (at, s))
            }),
        }
    }

    /// When a provisional status must be checked (see [`Tracker::expire`]).
    pub fn deadline(&self) -> Option<Instant> {
        self.provisional.map(|(at, _)| at)
    }

    /// Ends a Running that Enter set and nothing confirmed. Returns whether the status changed.
    pub fn expire(&mut self, now: Instant) -> bool {
        match self.provisional {
            Some((at, back)) if now >= at => {
                self.provisional = None;
                if self.status == Status::Running && self.source == Source::Input {
                    return self.set(back, Source::Input, false, now);
                }
                false
            }
            _ => false,
        }
    }

    /// Whether the pane belongs in the attention queue.
    pub fn wants_attention(&self) -> bool {
        self.unseen && self.status.priority().is_some()
    }

    pub fn is_focused(&self) -> bool {
        self.focused
    }

    /// How long the foreground (the shell, or a program) has been what it is.
    pub fn fg_for(&self, now: Instant) -> Duration {
        now.saturating_duration_since(self.fg_since)
    }

    fn new_ask(&mut self) {
        loop {
            self.ask = ASKS.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
            if self.ask != 0 { break; }
        }
    }

    /// Native chat identifies distinct requests itself. Do not debounce two different
    /// requests just because they arrived close together, as we do with terminal signals.
    pub fn chat_attention(&mut self, status: Status, message: Option<String>, now: Instant) {
        self.new_ask();
        self.asked_at = Some(now);
        self.since = now;
        self.status = status;
        self.source = Source::None;
        self.unseen = true;
        self.message = message;
    }

    fn set(&mut self, status: Status, source: Source, attention: bool, now: Instant) -> bool {
        if attention {
            // Asked again in the same status: the open question reported a moment later, or a
            // finished turn or failure still waiting to be seen, is the same ask.
            let again = status == self.status
                && match status {
                    Status::NeedsInput => self.asked_at.is_some_and(|t| now.duration_since(t) < ASK_REPEAT),
                    _ => self.unseen,
                };
            if !again {
                self.new_ask();
            }
            self.asked_at = Some(now);
        }
        let unseen = attention && (!self.focused || status == Status::NeedsInput);
        let changed = status != self.status || source != self.source || unseen != self.unseen;
        if status != self.status {
            self.since = now;
            self.message = None;
        }
        self.status = status;
        self.source = source;
        // Nothing to bring to the user's attention while they look at the pane, except a
        // question: it waits until it is answered.
        self.unseen = unseen;
        changed
    }

    /// The user starts or stops looking at the pane. Looking clears the attention mark (a
    /// finished turn or command then simply reads as idle), but not an open question: that one
    /// is cleared by answering it, or by [`Tracker::mark_seen`].
    pub fn set_focused(&mut self, focused: bool, now: Instant) -> bool {
        let was = self.focused;
        self.focused = focused;
        if focused && self.unseen && self.status != Status::NeedsInput {
            self.mark_seen(now);
            return true;
        }
        was != focused
    }

    /// The user dismissed what the pane asked for (Mark as Seen), or looked at it. A finished
    /// turn or command then simply reads as idle.
    pub fn mark_seen(&mut self, now: Instant) {
        self.unseen = false;
        if matches!(self.status, Status::Done | Status::CommandDone) {
            self.status = Status::Idle;
            self.message = None;
            self.since = now;
        }
    }

    /// The user explicitly closed the pane's notice banner (`×`): clears attention and any stale
    /// prompt or rate-limit message, returning `NeedsInput`, `Done`, or `CommandDone` to `Idle`
    /// so the banner and amber attention ring disappear immediately.
    pub fn dismiss_notice(&mut self, now: Instant) {
        self.unseen = false;
        self.message = None;
        if matches!(self.status, Status::NeedsInput | Status::Done | Status::CommandDone) {
            self.status = Status::Idle;
            self.source = Source::Input;
            self.since = now;
        }
    }

    /// Applies one signal. Returns whether anything visible changed.
    pub fn apply(&mut self, event: Event, now: Instant) -> bool {
        match event {
            Event::Foreground(fg) => self.foreground(fg, now),
            Event::Hook {
                agent,
                signal,
                message,
            } => {
                self.provisional = None;
                if self.agent != Some(agent) {
                    self.working_hooks = false;
                }
                self.hooks_active = true;
                self.agent = Some(agent);
                if matches!(signal, HookSignal::SessionStart | HookSignal::Working) {
                    self.working_hooks = true;
                }
                let source = Source::Hook(agent);
                let changed = match signal {
                    HookSignal::SessionStart | HookSignal::SessionEnd => {
                        self.set(Status::Idle, source, false, now)
                    }
                    HookSignal::Working => self.set(Status::Running, source, false, now),
                    HookSignal::NeedsInput => self.set(Status::NeedsInput, source, true, now),
                    HookSignal::TurnFailed => self.set(Status::Failed(1), source, true, now),
                    // OpenCode emits both idle notifications after a session.error.
                    HookSignal::TurnDone if agent == AgentKind::OpenCode
                        && self.source == source && matches!(self.status, Status::Failed(_)) => return false,
                    HookSignal::TurnDone => {
                        if self.focused {
                            self.set(Status::Idle, source, false, now)
                        } else {
                            self.set(Status::Done, source, true, now)
                        }
                    }
                };
                if signal == HookSignal::SessionEnd {
                    self.hooks_active = false;
                    self.working_hooks = false;
                }
                // A question, or the agent's last words when it finished its turn.
                if matches!(self.status, Status::NeedsInput | Status::Done | Status::Failed(_)) {
                    let words = message.is_some() || signal == HookSignal::TurnDone;
                    if words {
                        self.message = message;
                        return true;
                    }
                }
                changed
            }
            Event::Notify { message } => {
                // An agent whose hooks report questions is better described by them. Codex's
                // hook (`notify`) only reports finished turns, so its approval notifications
                // still count.
                if self.hooks_active && self.agent != Some(AgentKind::Codex) {
                    return false;
                }
                self.provisional = None;
                let changed = self.set(Status::NeedsInput, Source::Osc, true, now);
                if message.is_some() {
                    self.message = message;
                    return true;
                }
                changed
            }
            Event::RateLimited { message } => {
                self.provisional = None;
                let source = self.agent.map(Source::Hook).unwrap_or(Source::Osc);
                let changed = self.set(Status::NeedsInput, source, true, now);
                if message.is_some() {
                    self.message = message;
                    return true;
                }
                changed
            }
            Event::Bell => {
                // Shells ring for a failed completion while the user types; only a bell from a
                // program the user isn't watching asks for attention.
                let program = matches!(self.fg, Foreground::Program { .. });
                if !program || self.focused || self.hooks_active {
                    return false;
                }
                self.provisional = None;
                self.set(Status::NeedsInput, Source::Bell, true, now)
            }
            Event::Shell(mark) => {
                self.shell_marks = true;
                match mark {
                    ShellMark::CommandStart => {
                        self.command_started = Some(now);
                        false
                    }
                    ShellMark::CommandFinished(code) => {
                        let Some(start) = self.command_started.take() else {
                            return false;
                        };
                        self.provisional = None;
                        // An agent's exit can emit OSC 133;D before the foreground poll notices
                        // the shell is back; don't turn that into a spurious command notice.
                        if self.agent.is_some()
                            || matches!(self.fg, Foreground::Program { agent: Some(_), .. })
                        {
                            return self.set(Status::Idle, Source::Shell, false, now);
                        }
                        let long = now.duration_since(start) >= self.long_command;
                        match code {
                            Some(c) if c != 0 && long => {
                                self.set(Status::Failed(c), Source::Shell, true, now)
                            }
                            _ if long => self.set(Status::CommandDone, Source::Shell, true, now),
                            _ => self.set(Status::Idle, Source::Shell, false, now),
                        }
                    }
                }
            }
            Event::Enter => {
                // The user answered the question or sent the agent a prompt.
                let answering = self.status == Status::NeedsInput;
                let prompting = self.hooks_active
                    && self.agent.is_some()
                    && matches!(self.status, Status::Idle | Status::Done);
                if answering || prompting {
                    // Only arm provisional confirmation when the agent's hooks actually emit
                    // `Working`/`SessionStart`; in Codex notify-only mode nothing emits `Working`.
                    if self.working_hooks {
                        let back = if answering { Status::Idle } else { self.status };
                        self.provisional = Some((now + ENTER_CONFIRM, back));
                    }
                    self.set(Status::Running, Source::Input, false, now)
                } else {
                    false
                }
            }
            Event::Exited(code) => {
                self.provisional = None;
                self.fg = Foreground::Gone;
                self.agent = None;
                self.hooks_active = false;
                self.working_hooks = false;
                match code {
                    Some(c) if c != 0 => self.set(Status::Failed(c), Source::Process, true, now),
                    _ => self.set(Status::Ended, Source::Process, false, now),
                }
            }
        }
    }

    fn foreground(&mut self, fg: Foreground, now: Instant) -> bool {
        if fg == self.fg {
            return false;
        }
        let prev = std::mem::replace(&mut self.fg, fg.clone());
        let ran = now.duration_since(self.fg_since);
        self.fg_since = now;
        match fg {
            Foreground::Shell => {
                let was_agent = self.agent.is_some();
                self.agent = None;
                self.hooks_active = false;
                self.working_hooks = false;
                self.provisional = None;
                match prev {
                    Foreground::Program { agent: Some(_), .. } => {
                        // The agent was quit: don't let its shell-integration finish mark turn
                        // into a spurious "command finished" notice.
                        self.command_started = None;
                        self.set(Status::Idle, Source::Process, false, now)
                    }
                    Foreground::Program { agent: None, .. } => {
                        if was_agent {
                            self.command_started = None;
                            return self.set(Status::Idle, Source::Process, false, now);
                        }
                        // With shell integration the finish mark reports this (with the code).
                        if self.shell_marks {
                            return matches!(self.status, Status::Running)
                                && self.set(Status::Idle, Source::Process, false, now);
                        }
                        if ran >= self.long_command {
                            self.set(Status::CommandDone, Source::Process, true, now)
                        } else {
                            self.set(Status::Idle, Source::Process, false, now)
                        }
                    }
                    _ => self.set(Status::Idle, Source::Process, false, now),
                }
            }
            Foreground::Program {
                agent: Some(agent), ..
            } => {
                if self.agent != Some(agent) {
                    self.hooks_active = false;
                    self.working_hooks = false;
                }
                self.agent = Some(agent);
                if self.hooks_active {
                    return false;
                }
                self.set(Status::Unknown, Source::Process, false, now)
            }
            // A wrapper or interpreter can be detected after the agent already asked a
            // question. Process polling is not an answer; the next hook or shell return is.
            Foreground::Program { agent: None, .. } if self.hooks_active && matches!(self.source, Source::Hook(_)) => false,
            Foreground::Program { agent: None, .. } => {
                self.set(Status::Running, Source::Process, false, now)
            }
            Foreground::Gone => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinct_chat_requests_notify_even_when_the_status_does_not_change() {
        let now = Instant::now();
        let mut t = Tracker::new(now);
        t.set_focused(true, now);
        t.chat_attention(Status::NeedsInput, Some("Choose one".into()), now);
        let first = t.ask;
        assert_ne!(first, 0);
        t.mark_seen(now);
        assert!(!t.wants_attention());
        assert_eq!(t.status, Status::NeedsInput);
        t.chat_attention(Status::NeedsInput, Some("Choose another".into()), now);
        assert!(t.wants_attention());
        assert_ne!(first, t.ask);
        let second = t.ask;
        t.set_focused(false, now);
        t.chat_attention(Status::Done, None, now);
        assert_ne!(second, t.ask);
        assert!(t.wants_attention());
        t.set_focused(true, now);
        assert!(!t.wants_attention());
    }

    fn prog(name: &str, agent: Option<AgentKind>) -> Event {
        Event::Foreground(Foreground::Program {
            name: name.into(),
            agent,
        })
    }

    fn hook(signal: HookSignal) -> Event {
        Event::Hook {
            agent: AgentKind::Claude,
            signal,
            message: None,
        }
    }

    #[test]
    fn late_wrapper_detection_keeps_a_hook_question_open() {
        let now = Instant::now();
        let mut t = Tracker::new(now);
        t.apply(Event::Hook {
            agent: AgentKind::Devin, signal: HookSignal::NeedsInput, message: Some("Which folder?".into()),
        }, now);
        t.apply(prog("python3", None), now);
        t.set_focused(true, now);
        assert_eq!(t.status, Status::NeedsInput);
        assert_eq!(t.message.as_deref(), Some("Which folder?"));
        assert!(t.wants_attention());
        t.apply(Event::Foreground(Foreground::Shell), now);
        assert!(!t.wants_attention());
        t.apply(prog("python3", None), now);
        assert_eq!(t.status, Status::Running);
    }

    #[test]
    fn agent_with_hooks_goes_through_its_turn() {
        let t0 = Instant::now();
        let mut t = Tracker::new(t0);
        t.apply(prog("claude", Some(AgentKind::Claude)), t0);
        assert_eq!(t.status, Status::Unknown, "no hook yet: unknown, not guessed");
        assert_eq!(t.source, Source::Process);
        t.apply(hook(HookSignal::SessionStart), t0);
        assert_eq!(t.status, Status::Idle);
        t.apply(hook(HookSignal::Working), t0);
        assert_eq!(t.status, Status::Running);
        assert!(!t.wants_attention());
        t.apply(
            Event::Hook {
                agent: AgentKind::Claude,
                signal: HookSignal::NeedsInput,
                message: Some("Allow Edit(src/main.rs)?".into()),
            },
            t0,
        );
        assert_eq!(t.status, Status::NeedsInput);
        assert_eq!(t.source, Source::Hook(AgentKind::Claude));
        assert!(t.wants_attention());
        assert_eq!(t.message.as_deref(), Some("Allow Edit(src/main.rs)?"));
        // The user looks: the question is still open, so it still waits for them.
        t.set_focused(true, t0);
        assert!(t.wants_attention());
        assert_eq!(t.status, Status::NeedsInput);
        // Answering (Enter) means the agent works again, and nothing waits.
        t.apply(Event::Enter, t0);
        assert_eq!(t.status, Status::Running);
        assert!(!t.wants_attention());
        // A question asked while the user looks waits too; Mark as Seen dismisses it.
        t.apply(hook(HookSignal::NeedsInput), t0);
        assert!(t.wants_attention());
        t.mark_seen(t0);
        assert!(!t.wants_attention());
        assert_eq!(t.status, Status::NeedsInput);
        t.apply(Event::Enter, t0);
        t.set_focused(false, t0);
        t.apply(hook(HookSignal::TurnDone), t0);
        assert_eq!(t.status, Status::Done);
        assert!(t.wants_attention());
        t.set_focused(true, t0);
        assert_eq!(t.status, Status::Idle, "a seen turn just reads as idle");
        // OSC notifications are ignored while the hooks describe the agent.
        t.set_focused(false, t0);
        assert!(!t.apply(Event::Notify { message: None }, t0));
        // Quitting the agent returns to the shell.
        t.apply(Event::Foreground(Foreground::Shell), t0);
        assert_eq!(t.status, Status::Idle);
        assert_eq!(t.agent, None);
        assert!(!t.hooks_active);
    }

    #[test]
    fn enter_alone_does_not_keep_an_agent_running() {
        let t0 = Instant::now();
        let mut t = Tracker::new(t0);
        t.apply(prog("claude", Some(AgentKind::Claude)), t0);
        t.apply(hook(HookSignal::SessionStart), t0);
        // `/help` or an empty line: Enter, and no hook follows.
        t.apply(Event::Enter, t0);
        assert_eq!(t.status, Status::Running);
        assert_eq!(t.deadline(), Some(t0 + ENTER_CONFIRM));
        assert!(!t.expire(t0 + Duration::from_secs(1)));
        assert!(t.expire(t0 + ENTER_CONFIRM));
        assert_eq!(t.status, Status::Idle);
        // A real prompt: the agent's hook confirms it, and it stays Running.
        t.apply(Event::Enter, t0);
        t.apply(hook(HookSignal::Working), t0);
        assert!(!t.expire(t0 + ENTER_CONFIRM * 2));
        assert_eq!(t.status, Status::Running);
    }

    #[test]
    fn opencode_idle_after_error_is_not_success() {
        let now = Instant::now();
        let mut tracker = Tracker::new(now);
        let event = |signal| Event::Hook { agent: AgentKind::OpenCode, signal, message: None };
        tracker.apply(event(HookSignal::Working), now);
        tracker.apply(event(HookSignal::TurnFailed), now);
        let ask = tracker.ask;
        tracker.apply(event(HookSignal::TurnDone), now);
        tracker.apply(event(HookSignal::TurnDone), now);
        assert!(matches!(tracker.status, Status::Failed(_)));
        assert_eq!(tracker.ask, ask);
        tracker.apply(event(HookSignal::Working), now);
        tracker.apply(event(HookSignal::TurnDone), now);
        assert_eq!(tracker.status, Status::Done);
    }

    #[test]
    fn agent_without_hooks_relies_on_osc_and_enter() {
        let t0 = Instant::now();
        let mut t = Tracker::new(t0);
        t.apply(prog("opencode", Some(AgentKind::OpenCode)), t0);
        assert_eq!(t.status, Status::Unknown);
        t.apply(
            Event::Notify {
                message: Some("Permission required".into()),
            },
            t0,
        );
        assert_eq!((t.status, t.source), (Status::NeedsInput, Source::Osc));
        assert!(t.wants_attention());
        t.apply(Event::Enter, t0);
        assert_eq!((t.status, t.source), (Status::Running, Source::Input));
    }

    #[test]
    fn codex_approvals_still_count_after_its_notify_hook() {
        let t0 = Instant::now();
        let mut t = Tracker::new(t0);
        t.apply(prog("codex", Some(AgentKind::Codex)), t0);
        t.apply(
            Event::Hook {
                agent: AgentKind::Codex,
                signal: HookSignal::TurnDone,
                message: None,
            },
            t0,
        );
        assert_eq!(t.status, Status::Done);
        t.apply(Event::Notify { message: None }, t0);
        assert_eq!(t.status, Status::NeedsInput);
    }

    #[test]
    fn long_commands_and_bells() {
        let t0 = Instant::now();
        let mut t = Tracker::new(t0);
        t.apply(prog("cargo", None), t0);
        assert_eq!(t.status, Status::Running);
        // Short: back to idle without a notice.
        t.apply(Event::Foreground(Foreground::Shell), t0 + Duration::from_secs(2));
        assert_eq!(t.status, Status::Idle);
        assert!(!t.wants_attention());
        // Long: "finished" until seen.
        let t1 = t0 + Duration::from_secs(3);
        t.apply(prog("cargo", None), t1);
        t.apply(Event::Foreground(Foreground::Shell), t1 + LONG_COMMAND);
        assert_eq!(t.status, Status::CommandDone);
        assert!(t.wants_attention());
        // A bell from the shell itself is ignored; from a program the user isn't watching, not.
        let mut b = Tracker::new(t0);
        assert!(!b.apply(Event::Bell, t0));
        b.apply(prog("make", None), t0);
        assert!(b.apply(Event::Bell, t0));
        assert_eq!((b.status, b.source), (Status::NeedsInput, Source::Bell));
        let mut c = Tracker::new(t0);
        c.set_focused(true, t0);
        c.apply(prog("make", None), t0);
        assert!(!c.apply(Event::Bell, t0), "the user is watching");
    }

    #[test]
    fn shell_integration_reports_codes_of_long_commands() {
        let t0 = Instant::now();
        let mut t = Tracker::new(t0);
        t.apply(Event::Shell(ShellMark::CommandStart), t0);
        t.apply(prog("cargo", None), t0);
        t.apply(
            Event::Shell(ShellMark::CommandFinished(Some(101))),
            t0 + LONG_COMMAND,
        );
        assert_eq!((t.status, t.source), (Status::Failed(101), Source::Shell));
        // The foreground change that follows does not override the reported failure.
        t.apply(Event::Foreground(Foreground::Shell), t0 + LONG_COMMAND);
        assert_eq!(t.status, Status::Failed(101));
        // A quick failure is not worth a notice.
        let mut q = Tracker::new(t0);
        q.apply(Event::Shell(ShellMark::CommandStart), t0);
        q.apply(Event::Shell(ShellMark::CommandFinished(Some(1))), t0);
        assert_eq!(q.status, Status::Idle);
    }

    #[test]
    fn every_new_question_is_a_new_ask() {
        let t0 = Instant::now();
        let s = |n: u64| t0 + Duration::from_secs(n);
        let mut t = Tracker::new(t0);
        t.apply(prog("claude", Some(AgentKind::Claude)), t0);
        t.apply(hook(HookSignal::Working), t0);
        assert_eq!(t.ask, 0, "nothing asked yet");
        t.apply(hook(HookSignal::NeedsInput), s(1));
        let first = t.ask;
        assert_ne!(first, 0);
        // The same prompt by its second hook: the same ask.
        t.apply(hook(HookSignal::NeedsInput), s(2));
        assert_eq!(t.ask, first);
        // Another question while the first is still open: the status and `since` stay, the
        // ask is new.
        let since = t.since;
        t.apply(hook(HookSignal::NeedsInput), s(30));
        assert_eq!((t.status, t.since), (Status::NeedsInput, since));
        let second = t.ask;
        assert_ne!(second, first);
        // A finished turn is an ask; reported twice, still one.
        t.apply(hook(HookSignal::TurnDone), s(31));
        let done = t.ask;
        assert_ne!(done, second);
        t.apply(hook(HookSignal::TurnDone), s(32));
        assert_eq!(t.ask, done);
        // A failure seen, then the same failure again: a new ask.
        let mut f = Tracker::new(t0);
        f.apply(Event::Exited(Some(2)), t0);
        let failed = f.ask;
        f.set_focused(true, t0);
        f.set_focused(false, t0);
        f.apply(Event::Exited(Some(2)), s(1));
        assert_ne!(f.ask, failed);
        // A new tracker (the shell restarted) never repeats an earlier ask.
        let mut r = Tracker::new(t0);
        r.apply(Event::Notify { message: None }, t0);
        assert!(![0, first, second, done, failed].contains(&r.ask));
    }

    #[test]
    fn exit_codes() {
        let t0 = Instant::now();
        let mut t = Tracker::new(t0);
        t.apply(Event::Exited(Some(0)), t0);
        assert_eq!(t.status, Status::Ended);
        assert!(!t.wants_attention());
        let mut f = Tracker::new(t0);
        f.apply(Event::Exited(Some(2)), t0);
        assert_eq!(f.status, Status::Failed(2));
        assert!(f.wants_attention());
    }

    /// A saved tracker comes back the same, and the asks after it get new numbers.
    #[test]
    fn a_saved_tracker_comes_back() {
        let t0 = Instant::now();
        let mut t = Tracker::new(t0);
        t.apply(Event::Foreground(Foreground::Program { name: "claude".into(), agent: Some(AgentKind::Claude) }), t0);
        t.apply(Event::Hook { agent: AgentKind::Claude, signal: HookSignal::NeedsInput, message: Some("Allow?".into()) }, t0);
        let json = serde_json::to_string(&t.save(t0 + Duration::from_secs(5))).unwrap();
        let later = Instant::now() + Duration::from_secs(60);
        let r = Tracker::restore(serde_json::from_str(&json).unwrap(), later);
        assert_eq!((r.status, r.source, r.unseen, r.ask), (t.status, t.source, t.unseen, t.ask));
        assert_eq!(r.message.as_deref(), Some("Allow?"));
        assert_eq!((r.fg.clone(), r.agent), (t.fg.clone(), t.agent));
        assert_eq!(later.duration_since(r.since), Duration::from_secs(5));
        let mut other = Tracker::new(later);
        other.apply(Event::Hook { agent: AgentKind::Claude, signal: HookSignal::NeedsInput, message: None }, later);
        assert!(other.ask > r.ask);
    }

    #[test]
    fn quitting_long_agent_and_non_agent_transitions_clean_up() {
        let t0 = Instant::now();
        let mut t = Tracker::new(t0);
        t.apply(Event::Shell(ShellMark::CommandStart), t0);
        t.apply(prog("claude", Some(AgentKind::Claude)), t0);
        t.apply(hook(HookSignal::SessionStart), t0);
        t.apply(Event::Foreground(Foreground::Shell), t0 + LONG_COMMAND);
        assert_eq!(t.status, Status::Idle);
        assert_eq!(t.agent, None);
        assert!(!t.hooks_active);
        t.apply(Event::Shell(ShellMark::CommandFinished(Some(0))), t0 + LONG_COMMAND);
        assert_eq!(t.status, Status::Idle, "exiting an agent must not trigger CommandDone");

        // Agent -> non-agent child -> shell still clears agent and hooks_active.
        t.apply(prog("claude", Some(AgentKind::Claude)), t0);
        t.apply(hook(HookSignal::SessionStart), t0);
        t.apply(prog("vim", None), t0);
        t.apply(Event::Foreground(Foreground::Shell), t0);
        assert_eq!(t.agent, None);
        assert!(!t.hooks_active);

        // OSC 133;D arriving BEFORE the foreground poll notices the agent exited must also stay Idle.
        let mut t2 = Tracker::new(t0);
        t2.apply(Event::Shell(ShellMark::CommandStart), t0);
        t2.apply(prog("claude", Some(AgentKind::Claude)), t0);
        t2.apply(hook(HookSignal::SessionStart), t0);
        t2.apply(Event::Shell(ShellMark::CommandFinished(Some(130))), t0 + LONG_COMMAND);
        assert_eq!(t2.status, Status::Idle);
        assert!(!t2.wants_attention());
    }

    #[test]
    fn rate_limited_event_forces_needs_input_even_with_hooks_active() {
        let t0 = Instant::now();
        let mut t = Tracker::new(t0);
        t.apply(prog("claude", Some(AgentKind::Claude)), t0);
        t.apply(hook(HookSignal::Working), t0);
        assert!(t.hooks_active);
        assert_eq!(t.status, Status::Running);
        let changed = t.apply(
            Event::RateLimited { message: Some("claude1 hit usage limit".into()) },
            t0 + Duration::from_secs(1),
        );
        assert!(changed);
        assert_eq!(t.status, Status::NeedsInput);
        assert!(t.wants_attention());
        assert_eq!(t.message.as_deref(), Some("claude1 hit usage limit"));
        // Dismissing the rate-limit / confirmation notice clears NeedsInput, message, and unseen immediately.
        t.dismiss_notice(t0 + Duration::from_secs(2));
        assert_eq!(t.status, Status::Idle);
        assert!(!t.wants_attention());
        assert_eq!(t.message, None);
    }

    #[test]
    fn mark_seen_and_status_transitions_do_not_leak_stale_messages() {
        let t0 = Instant::now();
        let mut t = Tracker::new(t0);
        t.apply(prog("claude", Some(AgentKind::Claude)), t0);
        t.apply(
            Event::Hook {
                agent: AgentKind::Claude,
                signal: HookSignal::TurnDone,
                message: Some("Finished refactor".into()),
            },
            t0,
        );
        assert_eq!(t.status, Status::Done);
        assert_eq!(t.message.as_deref(), Some("Finished refactor"));
        // Focusing marks Done as seen -> Idle, and clears the stale turn summary.
        t.set_focused(true, t0 + Duration::from_secs(1));
        assert_eq!(t.status, Status::Idle);
        assert_eq!(t.message, None);
        // Transitioning directly from Done (with message) to NeedsInput (without message) also clears it.
        t.set_focused(false, t0 + Duration::from_secs(2));
        t.apply(
            Event::Hook {
                agent: AgentKind::Claude,
                signal: HookSignal::TurnDone,
                message: Some("Old turn summary".into()),
            },
            t0 + Duration::from_secs(2),
        );
        t.apply(
            Event::Hook {
                agent: AgentKind::Claude,
                signal: HookSignal::NeedsInput,
                message: None,
            },
            t0 + Duration::from_secs(3),
        );
        assert_eq!(t.status, Status::NeedsInput);
        assert_eq!(t.message, None);
    }

    #[test]
    fn ignored_bell_and_notify_do_not_cancel_provisional_running() {
        let t0 = Instant::now();
        let mut t = Tracker::new(t0);
        t.set_focused(true, t0);
        t.apply(prog("claude", Some(AgentKind::Claude)), t0);
        t.apply(hook(HookSignal::SessionStart), t0);
        t.apply(Event::Enter, t0);
        assert_eq!(t.status, Status::Running);
        assert_eq!(t.deadline(), Some(t0 + ENTER_CONFIRM));
        // Ignored Bell (focused/hooks_active) and ignored Notify (hooks_active) must not clear provisional.
        assert!(!t.apply(Event::Bell, t0 + Duration::from_secs(1)));
        assert!(!t.apply(Event::Notify { message: Some("ignored".into()) }, t0 + Duration::from_secs(2)));
        assert_eq!(t.deadline(), Some(t0 + ENTER_CONFIRM));
        assert!(t.expire(t0 + ENTER_CONFIRM));
        assert_eq!(t.status, Status::Idle);
    }

    #[test]
    fn codex_notify_only_stays_running_after_enter() {
        let t0 = Instant::now();
        let mut t = Tracker::new(t0);
        t.apply(prog("codex", Some(AgentKind::Codex)), t0);
        t.apply(
            Event::Hook {
                agent: AgentKind::Codex,
                signal: HookSignal::TurnDone,
                message: None,
            },
            t0,
        );
        assert!(t.hooks_active);
        t.apply(Event::Enter, t0 + Duration::from_secs(1));
        assert_eq!(t.status, Status::Running);
        assert_eq!(t.deadline(), None);
        assert!(!t.expire(t0 + Duration::from_secs(30)));
        assert_eq!(t.status, Status::Running);
    }

    #[test]
    fn restore_handles_huge_provisional_and_max_ask_without_panic() {
        let now = Instant::now();
        let mut save = Tracker::new(now).save(now);
        save.ask = u64::MAX;
        save.provisional = Some((u64::MAX, Status::Idle));
        let t = Tracker::restore(save, now);
        assert_eq!(t.deadline(), Some(now + ENTER_CONFIRM));
    }
}
