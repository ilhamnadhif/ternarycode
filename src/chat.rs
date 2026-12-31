//! Hybrid Agent Chat runtime bridge: connects `tc-chat` structured drivers (`claude stream-json`,
//! `codex app-server`, and ACP for `agy`) to `App` panes,
//! profiles, Turn Checkpoints, attention indicators, and the `Chat <-> Terminal` handoff guard.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use eframe::egui;
use serde_json::Value;
use tc_chat::{
    AcpMcpServer, ApprovalDecision, ChatAgentConfig, ChatAttachment, ChatCommand, ChatEvent,
    ChatItem, ContextUsage, DriverHandle, HandoffGuard, ModeOption, ModelOption, PendingApproval,
    PendingQuestion, PlanStep, PlanStepStatus, ProviderCapabilities, QuestionSubmitMode,
    SessionSettings, SlashCommand, ToolStatus, TurnMetrics, TurnState, default_program,
    diff_line_counts, ensure_bypass_mode_option, fallback_models, fallback_modes,
    is_bypass_mode, parse_markdown_questions, resolve_effort, resolve_mode_id, resolve_model_id,
    split_command_line,
};
use tc_core::PaneId;
use tc_core::agent::AgentKind;
use tc_core::model::{ChatPaneSave, PaneMode};
use tc_core::status::Status;

use crate::app::{App, AppMsg};
use crate::i18n::t;

mod restore;

/// Bounded, in-memory progress reported by the provider, keyed by receiver thread ID.
#[derive(Default)]
pub(crate) struct Subagent {
    pub anchor: Option<u64>,
    pub task: Option<String>,
    pub status: Option<String>,
    pub message: Option<String>,
    background: bool,
    pub workflow: bool,
    pub task_id: Option<String>,
    pub parent_task: Option<String>,
    pub depth: Option<u8>,
    pub tokens: Option<u64>,
    reported_seconds: Option<u64>,
    pub model: Option<String>,
    pub activity: Vec<String>,
    started: Option<Instant>,
    elapsed: Option<u64>,
}

impl Subagent {
    pub fn seconds(&self) -> Option<u64> {
        let local = self.elapsed.or_else(|| self.started.map(|time| time.elapsed().as_secs()));
        self.reported_seconds.max(local)
    }

    fn update(&mut self, state: &str, message: Option<String>) {
        let state = match state {
            "in_progress" | "inProgress" => "running",
            "completed" | "done" => "completed",
            "cancelled" | "canceled" | "stopped" => "interrupted",
            "notFound" | "not_found" => "closed",
            other => other,
        };
        if self.elapsed.is_some() && self.task_id.is_some() && matches!(state, "running" | "pendingInit" | "background") {
            // Only a distinct run_id can reopen a completed Claude task.
            return;
        }
        if self.elapsed.is_some() && matches!(state, "running" | "pendingInit") {
            // A new turn on a reused Codex thread.
            self.started = None;
            self.elapsed = None;
            self.message = None;
            self.activity.clear();
        }
        let start = self.started.get_or_insert_with(Instant::now);
        if matches!(state, "completed" | "closed" | "shutdown" | "failed" | "errored" | "interrupted") {
            self.elapsed.get_or_insert_with(|| start.elapsed().as_secs());
        }
        self.status = Some(state.to_owned());
        if let Some(text) = message.filter(|s| !s.trim().is_empty()) {
            self.message = Some(text.chars().take(1600).collect());
        }
    }
}

/// Which floating popover is currently open in a Chat pane.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ChatPopover {
    #[default]
    None,
    Attach,
    Account(AgentKind),
    Effort,
    Context,
    WorkMode,
    AgentModel,
    Mode,
    Sessions,
    Agents,
}

/// A prompt queued by the user while the agent is still busy; auto-dispatches on turn completion.
#[derive(Clone, Debug, PartialEq)]
pub struct QueuedPrompt {
    pub text: String,
    pub attachments: Vec<ChatAttachment>,
}

/// A question is already a turn state. Only failures and explicit holds
/// need to block the FIFO beyond the lifetime of the current turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum QueueMode {
    Automatic,
    AwaitingRetry,
    NeedsResume,
}

/// A queued message stays in place until the driver confirms delivery.
/// Structural queue edits are locked during this short interval.
enum PendingSteer {
    Composer(QueuedPrompt),
    Queued(usize),
    Answer { request_id: String, text: String, caption: String },
}

/// Messages sent from `tc-chat` background driver tasks back into `App::process_messages`.
#[derive(Debug)]
pub enum ChatMsg {
    Event {
        pane: PaneId,
        generation: u64,
        event: ChatEvent,
    },
    Hydrated {
        agent: AgentKind,
        delegations: Vec<tc_chat::transcript::Delegation>,
        pane: PaneId,
        session_id: String,
        items: Vec<ChatItem>,
    },
    UsageLoaded {
        pane: PaneId,
        item_id: u64,
        profile_id: Option<String>,
        result: Result<tc_agent::sessions::AgyQuotaSnapshot, String>,
    },
    PickedAttachments {
        pane: PaneId,
        picker: u64,
        paths: Vec<PathBuf>,
    },
    SessionsLoaded {
        pane: PaneId,
        generation: u64,
        sessions: Vec<tc_agent::sessions::Session>,
    },
    /// Emitted once a `Terminal -> Chat` handoff settles (old TUI exited & flushed, missing
    /// session ID resolved if needed, and latest transcript + settings hydrated from TUI/disk).
    HandoffReady {
        pane: PaneId,
        agent: AgentKind,
        handoff_seq: u64,
        session_id: Option<String>,
        items: Vec<ChatItem>,
        settings: SessionSettings,
        force_replace: bool,
    },
}

/// In-progress multi-question selection state while the user steps through a Question Card.
#[derive(Clone, Debug, Default)]
pub struct QuestionDraft {
    pub active_step: usize,
    /// Highlighted option index for keyboard arrow (`↑` / `↓` + `Enter`) navigation.
    pub focused_opt: usize,
    /// Selected option labels keyed by question index (`0..questions.len()`).
    pub selections: BTreeMap<usize, Vec<String>>,
    /// Desktop input is independent of the composer, queued prompts and submitted choices.
    pub custom: BTreeMap<usize, String>,
}

impl QuestionDraft {
    pub fn answered(&self, step: usize) -> bool {
        self.selections.get(&step).is_some_and(|v| !v.is_empty())
            || self.custom.get(&step).is_some_and(|s| !s.trim().is_empty())
    }

    pub fn answers(&self, q: &PendingQuestion) -> Option<BTreeMap<String, Vec<String>>> {
        q.questions.iter().enumerate().map(|(i, item)| {
            let mut values = self.selections.get(&i).cloned().unwrap_or_default();
            if let Some(text) = self.custom.get(&i).map(|s| s.trim()).filter(|s| !s.is_empty()) {
                if !item.multi_select { values.clear(); }
                if !values.iter().any(|v| v == text) { values.push(text.to_owned()); }
            }
            (!values.is_empty()).then(|| (item.id.clone(), values))
        }).collect()
    }
}

/// Context carried over when a Chat pane switches to a different agent provider (e.g. Codex -> Antigravity).
#[derive(Clone, Debug)]
pub struct PendingChatHandoff {
    pub from_agent: AgentKind,
    pub from_profile: String,
    /// Keep picker changes silent until a driver accepts the next prompt.
    pub manual_switch: bool,
    pub source_session: Option<String>,
    pub full_context: Option<String>,
    pub inline_context: String,
}

/// Caps stored unified diffs per tool call at 64 KB so huge generated lockfile diffs never bloat RAM.
fn cap_tool_diff(df: String) -> String {
    const MAX_DIFF_BYTES: usize = 64 * 1024;
    if df.len() <= MAX_DIFF_BYTES {
        return df;
    }
    let mut cut = MAX_DIFF_BYTES;
    while cut > 0 && !df.is_char_boundary(cut) {
        cut -= 1;
    }
    format!("{}\n… (diff truncated)", &df[..cut])
}

/// Returns true when a non-empty task plan has every step finished (Completed or Skipped).
fn plan_all_done(steps: &[PlanStep]) -> bool {
    !steps.is_empty()
        && steps
            .iter()
            .all(|s| matches!(s.status, PlanStepStatus::Completed | PlanStepStatus::Skipped))
}

/// Per-pane live Chat session state (only allocated when a pane uses Chat mode).
pub struct ChatSession {
    restored_rows: Vec<restore::Row>,
    loading_history: Option<String>,
    pub agent: AgentKind,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub mode: Option<String>,
    pub session_id: Option<String>,
    pub models: Vec<ModelOption>,
    pub efforts: Vec<String>,
    pub modes: Vec<ModeOption>,
    /// Live slash commands & skills advertised by this agent's native SDK/protocol.
    pub commands: Vec<SlashCommand>,
    /// Live execution plan / todo checklist emitted by ACP `plan`, Codex `turn/plan/updated`,
    /// Claude `TodoWrite`, or Antigravity `update_steps`.
    pub plan: Vec<PlanStep>,
    /// Codex can send a complete Markdown plan without a progress checklist.
    pub proposed_plan: Option<String>,
    pub plan_explanation: Option<String>,
    pub plan_collapsed: bool,
    pub plan_dismissed: bool,
    /// Prompts queued while a turn is running (sent automatically when turn completes cleanly).
    pub queued_prompts: VecDeque<QueuedPrompt>,
    pub queue_collapsed: bool,
    /// While editing, the active composer owns the working copy. Keep the
    /// original queue entry intact and park the independent main draft here.
    pub queue_edit: Option<(usize, QueuedPrompt)>,
    attachment_picker: Option<u64>,
    pub(crate) queue_mode: QueueMode,
    pub(crate) stop_requested: bool,
    active_turn_id: Option<String>,
    pending_steer: Option<PendingSteer>,
    /// Recent past sessions for this `(agent, cwd)` loaded for the in-Chat Session Switcher.
    pub recent_sessions: Vec<tc_agent::sessions::Session>,
    pub sessions_loading: bool,
    pub session_filter: String,
    pub focus_session_filter: bool,
    pub session_cursor: Option<egui::Id>,
    pub session_order: HashMap<egui::Id, usize>,
    pub session_anchor_rect: Option<egui::Rect>,
    pub capabilities: ProviderCapabilities,
    pub turn_state: TurnState,
    pub turn_started_at: Option<Instant>,
    pub thinking_started_at: Option<Instant>,
    pub tool_started_at: HashMap<String, Instant>,
    pub last_turn_ms: Option<u64>,
    pub context_usage: ContextUsage,
    pub sdk_reports_session_totals: bool,
    pub copied_item: Option<(u64, Instant)>,
    pub copied_code_key: Option<(u64, Instant)>,
    pub items: Vec<ChatItem>,
    pub(crate) agents: crate::inline_agents::AgentView,
    pub(crate) subagents: BTreeMap<String, Subagent>,
    /// Per-tab return choices only. Session IDs and grants never cross providers.
    pub(crate) provider_choices: HashMap<AgentKind, (String, SessionSettings)>,
    pub next_item_id: u64,
    /// Exclusive item ID boundaries of earlier providers in this tab.
    pub provider_spans: Vec<(u64, AgentKind)>,
    pub pending_approval: Option<PendingApproval>,
    pub pending_question: Option<PendingQuestion>,
    pub question_draft: QuestionDraft,
    pub handoff: HandoffGuard,
    pub interrupt_deadline: Option<Instant>,
    pub remote_draft: crate::companion::native::DraftVersion,
    /// Some providers assign the first ID only after the user sends a prompt.
    remote_initial_session: Option<(u64, String)>,
    pub composer_text: String,
    pub(crate) dictation: Option<crate::dictation::Dictation>,
    pub attachments: Vec<ChatAttachment>,
    pub prompt_history: Vec<String>,
    pub history_cursor: Option<usize>,
    pub history_draft: String,
    pub ac_selected: usize,
    pub ac_dismissed_token: Option<String>,
    pub scrolled_up: bool,
    pub model_filter: String,
    pub active_popover: ChatPopover,
    pub expanded_activities: HashSet<u64>,
    pub expanded_tools: HashSet<String>,
    pub scroll_to_bottom: bool,
    pub scroll_snap_frames: u8,
    pub last_error: Option<String>,
    // Only an actual in-flight request is retryable. Restored history is display-only.
    retry_request: Option<(String, String, Vec<ChatAttachment>)>,
    pub worktree_prompt: Option<(Option<PaneId>, String, Instant)>,
    /// Only an unchanged, completed automation conversation may accept another scheduled turn.
    pub automation_owner: Option<(String, u64)>,
    pub driver_gen: u64,
    pub driver: Option<DriverHandle>,
    pub driver_ready: bool,
    /// Explicit /compact must never be retried as a prompt or a continuation.
    pub(crate) compact_requested: bool,
    /// Deferred silent driver reconnect requested mid-turn (e.g. after switching Antigravity OS
    /// keyring account while streaming); executes right when the active turn completes, keeping
    /// `session_id` and `items` intact.
    pub pending_driver_reconnect: bool,
    /// Account profile ID that spawned the currently running `driver` (prevents attributing
    /// an outgoing account's live SDK catalog to the newly active account mid-switch).
    pub driver_profile_id: Option<String>,
    /// Original account during a same-provider resume, until this driver is ready.
    pub resume_source: Option<String>,
    /// True while a driver handshake / account SDK catalog sync is in flight.
    pub sdk_syncing: bool,
    /// Cross-provider conversation context ready to be injected on the next prompt after switching
    /// a Chat pane from one agent provider to another (e.g. `Codex -> Antigravity`).
    pub pending_handoff: Option<PendingChatHandoff>,
    /// True once at least one user prompt or hydrated turn exists in this session (prevents
    /// passing an unpersisted empty Claude init UUID to `--resume` when switching back early).
    pub has_turns: bool,
    /// True if this Chat session was handed off from a live Terminal agent.
    pub from_terminal_agent: bool,
    /// True briefly during `Terminal -> Chat` handoff while waiting for the exiting TUI to flush
    /// its final turn and hydrating fresh history before starting the structured driver.
    pub handoff_syncing: bool,
    /// True whenever the next disk hydration or ACP `session/load` replay should merge into
    /// (and update) `items` instead of skipping because older Chat items are already present.
    pub needs_rehydrate: bool,
    /// Monotonic counter invalidating stale in-flight handoffs on rapid mode toggles.
    pub handoff_seq: u64,
    /// One-shot flag to focus the composer `TextEdit` on next frame (e.g. after switching to Chat).
    pub focus_composer: bool,
    /// One-shot flag to place the composer caret at the end of `composer_text` after programmatic edits.
    pub cursor_to_end: bool,
    /// Inline in-Chat search bar (`⌘F`) state.
    pub search_open: bool,
    pub search_focus: bool,
    pub search_query: String,
    pub search_cursor: usize,
    pub search_scroll_item: Option<u64>,
    /// Per-row measured height cache for viewport virtualization:
    /// `row_key -> (width_px, state_sig, height_px)`.
    pub sent_at: HashMap<u64, String>,
    pub row_heights: HashMap<u64, (u32, u64, f32)>,
    /// Cached inline-search match IDs `(query, items_len, last_item_bytes, matched_ids)`.
    pub search_cache: Option<(String, usize, usize, Vec<u64>)>,
}

pub(crate) fn manual_switch_note(text: &str) -> bool {
    text.starts_with("Switched to ") || text.starts_with("Switched account from ")
        || text.starts_with("Switched account to ") || text.starts_with("Switched from ")
}

impl ChatSession {
    pub fn new(agent: AgentKind, saved: Option<&ChatPaneSave>, session_id: Option<String>) -> Self {
        let models = fallback_models(agent);
        let modes = fallback_modes(agent);
        let capabilities = ProviderCapabilities::default_for(agent);
        // Leave unset unless restored from a saved workspace so synced TUI settings or each
        // agent's own real defaults are never overwritten by hardcoded placeholders.
        let model = saved.and_then(|s| s.model.clone());
        let efforts = models
            .iter()
            .find(|m| Some(m.id.as_str()) == model.as_deref())
            .or_else(|| models.first())
            .map(|m| m.efforts.clone())
            .unwrap_or_default();
        let effort = saved.and_then(|s| s.effort.clone());
        let mode = saved.and_then(|s| s.mode.clone());
        let sid = session_id.or_else(|| saved.and_then(|s| s.session_id.clone()));
        let agents = crate::inline_agents::restore(saved.and_then(|s| s.timeline.as_ref()));
        let mut chat = Self {
            restored_rows: Vec::new(),
            loading_history: None,
            agent,
            model,
            effort,
            mode,
            session_id: sid,
            models,
            efforts,
            modes,
            commands: Vec::new(),
            plan: Vec::new(),
            proposed_plan: None,
            plan_explanation: None,
            plan_collapsed: false,
            plan_dismissed: false,
            queued_prompts: VecDeque::new(),
            queue_collapsed: false,
            queue_edit: None,
            attachment_picker: None,
            queue_mode: QueueMode::Automatic,
            stop_requested: false,
            active_turn_id: None,
            pending_steer: None,
            recent_sessions: Vec::new(),
            sessions_loading: false,
            session_filter: String::new(),
            focus_session_filter: false,
            session_cursor: None,
            session_order: HashMap::new(),
            session_anchor_rect: None,
            capabilities,
            turn_state: TurnState::Idle,
            turn_started_at: None,
            thinking_started_at: None,
            tool_started_at: HashMap::new(),
            last_turn_ms: None,
            context_usage: ContextUsage::default(),
            sdk_reports_session_totals: false,
            copied_item: None,
            copied_code_key: None,
            next_item_id: 1,
            provider_spans: Vec::new(),
            items: Vec::new(), agents,
            subagents: BTreeMap::new(),
            provider_choices: HashMap::new(),
            pending_approval: None,
            pending_question: None,
            question_draft: QuestionDraft::default(),
            handoff: HandoffGuard::default(),
            interrupt_deadline: None,
            remote_draft: Default::default(),
            remote_initial_session: None,
            composer_text: saved.map(|s| s.draft.clone()).unwrap_or_default(),
            attachments: Vec::new(),
            prompt_history: Vec::new(),
            history_cursor: None,
            history_draft: String::new(),
            ac_selected: 0,
            ac_dismissed_token: None,
            scrolled_up: false,
            dictation: None,
            model_filter: String::new(),
            active_popover: ChatPopover::None,
            expanded_activities: HashSet::new(),
            expanded_tools: HashSet::new(),
            scroll_to_bottom: false,
            scroll_snap_frames: 0,
            last_error: None,
            retry_request: None,
            worktree_prompt: None,
            automation_owner: None,
            driver_gen: 0,
            driver: None,
            driver_ready: false,
            compact_requested: false,
            pending_driver_reconnect: false,
            driver_profile_id: None,
            resume_source: None,
            sdk_syncing: false,
            pending_handoff: saved.and_then(|s| {
                let (from, profile, text) = s.pending_context.as_ref()?;
                Some(PendingChatHandoff {
                    from_agent: *from, from_profile: profile.clone(), inline_context: text.clone(),
                    manual_switch: *from != agent || s.pending_provider_session.is_some(),
                    source_session: s.pending_provider_session.clone(),
                    full_context: None,
                })
            }),
            has_turns: saved.is_some_and(|s| s.session_id.is_some()),
            from_terminal_agent: false,
            handoff_syncing: false,
            needs_rehydrate: false,
            handoff_seq: 0,
            focus_composer: true,
            cursor_to_end: false,
            search_open: false,
            search_focus: false,
            search_query: String::new(),
            search_cursor: 0,
            search_scroll_item: None,
            sent_at: HashMap::new(),
            row_heights: HashMap::new(),
            search_cache: None,
        };
        if let Some(save) = saved.filter(|s| s.agent == Some(agent) && s.session_id == chat.session_id)
            && let Some(resume) = &save.resume
        {
            chat.restore_input(resume);
        }
        chat
    }

    /// Cached version of [`Self::search_match_ids`] so `⌘F` doesn't lowercase every message
    /// and 32 KB tool output twice per frame.
    pub fn cached_search_match_ids(&mut self) -> &[u64] {
        let last_len = self.items.last().map_or(0, |it| match it {
            ChatItem::User { text, .. }
            | ChatItem::Assistant { text, .. }
            | ChatItem::Thinking { text, .. }
            | ChatItem::SystemNote { text, .. } => text.len(),
            ChatItem::ToolCall { output, .. } => output.len(),
            _ => 0,
        });
        let hit = self.search_cache.as_ref().is_some_and(|(q, n, ll, _)| {
            *q == self.search_query && *n == self.items.len() && *ll == last_len
        });
        if !hit {
            let ids = self.search_match_ids();
            self.search_cache = Some((self.search_query.clone(), self.items.len(), last_len, ids));
        }
        self.search_cache.as_ref().map_or(&[], |(_, _, _, ids)| ids.as_slice())
    }

    /// Returns item IDs matching `self.search_query` (case-insensitive substring across messages & tools).
    pub fn search_match_ids(&self) -> Vec<u64> {
        self.matching_items(&self.search_query).map(|(id, _, _)| id).collect()
    }

    /// Match the visible transcript only, excluding wire prompts and attachment payloads.
    pub(crate) fn matching_items(&self, query: &str) -> impl DoubleEndedIterator<Item = (u64, &str, usize)> {
        let q = query.trim().to_ascii_lowercase();
        self.items.iter().filter_map(move |it| {
            if q.is_empty() { return None; }
            let locate = |s: &str| s.to_ascii_lowercase().find(&q);
            match it {
                ChatItem::User { id, text, .. }
                | ChatItem::Steer { id, text, .. }
                | ChatItem::Assistant { id, text, .. }
                | ChatItem::Thinking { id, text, .. }
                | ChatItem::SystemNote { id, text, .. } => {
                    Some((*id, text.as_str(), locate(text)?))
                }
                ChatItem::ToolCall { id, title, target, output, .. } => {
                    [title, target, output].into_iter().find_map(|field| {
                        Some((*id, field.as_str(), locate(field)?))
                    })
                }
                _ => None,
            }
        })
    }

    pub(crate) fn fresh_settings(&self) -> ChatPaneSave {
        ChatPaneSave {
            agent: Some(self.agent),
            model: self.model.clone(),
            effort: self.effort.clone(),
            mode: self.mode.clone(),
            ..Default::default()
        }
    }

    fn unconfirmed_composer(&self) -> Option<&QueuedPrompt> {
        match &self.pending_steer {
            Some(PendingSteer::Composer(prompt)) => Some(prompt),
            _ => None,
        }
    }

    fn append_draft(draft: &mut String, text: &str) {
        if !draft.is_empty() && !text.is_empty() { draft.push('\n'); }
        draft.push_str(text);
    }

    pub fn to_save(&self) -> ChatPaneSave {
        // If the app quits before confirmation, restore the input without retrying it.
        let mut draft = self.queue_edit.as_ref().map_or(&self.composer_text, |(_, q)| &q.text).clone();
        if let Some(prompt) = self.unconfirmed_composer() {
            Self::append_draft(&mut draft, &prompt.text);
        }
        ChatPaneSave {
            draft,
            session_id: self.session_id.clone(),
            pending_context: self.pending_handoff.as_ref().map(|h| (h.from_agent, h.from_profile.clone(), h.inline_context.clone())),
            pending_provider_session: self.pending_handoff.as_ref().and_then(|h| h.source_session.clone()),
            ..self.fresh_settings()
        }
    }

    pub(crate) fn can_receive_results(&self) -> bool {
        self.driver_ready && self.driver.is_some() && self.turn_state == TurnState::Idle
            && self.last_error.is_none() && !self.stop_requested && self.queue_mode == QueueMode::Automatic
            && self.pending_approval.is_none() && self.pending_question.is_none() && self.pending_steer.is_none()
            && self.pending_handoff.is_none() && !self.handoff_syncing && !self.sdk_syncing
            && self.queued_prompts.is_empty() && self.queue_edit.is_none()
            && self.composer_text.is_empty() && self.attachments.is_empty()
    }

    pub(crate) fn task_anchor(&self) -> Option<u64> {
        tc_chat::transcript::delegation_prompt(&self.items).map(|(id, _)| id)
    }

    pub fn alloc_id(&mut self) -> u64 {
        let id = self.next_item_id;
        self.next_item_id += 1;
        id
    }

    pub(crate) fn can_reply_directly(&self) -> bool {
        self.turn_state == TurnState::WaitingQuestion && self.turn_started_at.is_none()
            && self.pending_question.as_ref().is_some_and(|q| q.submit_mode == QuestionSubmitMode::ReplyMessage)
    }

    pub(crate) fn begin_queue_edit(&mut self, index: usize) -> bool {
        if self.queue_edit.is_some() || self.pending_steer.is_some() || self.dictation.is_some()
            || self.worktree_prompt.is_some() { return false; }
        let Some(q) = self.queued_prompts.get(index) else { return false };
        self.queue_edit = Some((index, QueuedPrompt {
            text: std::mem::replace(&mut self.composer_text, q.text.clone()),
            attachments: std::mem::replace(&mut self.attachments, q.attachments.clone()),
        }));
        self.reset_composer_selection();
        true
    }

    pub(crate) fn finish_queue_edit(&mut self, save: bool) -> bool {
        if self.dictation.is_some() || (save && self.composer_text.trim().is_empty() && self.attachments.is_empty()) {
            return false;
        }
        let Some((index, draft)) = self.queue_edit.take() else { return false };
        let text = std::mem::replace(&mut self.composer_text, draft.text);
        let attachments = std::mem::replace(&mut self.attachments, draft.attachments);
        if save && let Some(q) = self.queued_prompts.get_mut(index) {
            *q = QueuedPrompt { text: text.trim().to_owned(), attachments };
        }
        self.reset_composer_selection();
        true
    }

    fn reset_composer_selection(&mut self) {
        self.attachment_picker = None;
        self.history_cursor = None;
        self.history_draft.clear();
        self.ac_dismissed_token = None;
        self.ac_selected = 0;
        self.focus_composer = true;
        self.cursor_to_end = true;
    }

    pub(crate) fn queue_is_paused(&self) -> bool {
        self.queue_mode != QueueMode::Automatic || !self.turn_state.is_busy()
    }

    fn can_advance_queue(&self) -> bool {
        self.queue_mode == QueueMode::Automatic && self.turn_state == TurnState::Idle
            && self.last_error.is_none() && !self.queued_prompts.is_empty()
            && self.pending_question.is_none() && self.pending_approval.is_none()
            && self.queue_edit.is_none() && self.pending_steer.is_none()
    }

    fn queue_turn_failed(&mut self) {
        if self.queue_mode == QueueMode::Automatic {
            self.queue_mode = QueueMode::AwaitingRetry;
        }
    }

    // A failed dispatch must leave the queue untouched. Even after an accepted
    // retry, only its successful completion may send the next prompt.
    pub(crate) fn queue_retry_submitted(&mut self) {
        if self.queue_mode == QueueMode::AwaitingRetry {
            self.queue_mode = QueueMode::Automatic;
        }
    }

    pub(crate) fn should_queue(&self) -> bool {
        self.turn_state.is_busy() || self.pending_approval.is_some() || !self.queued_prompts.is_empty()
    }

    pub(crate) fn steer_unavailable(&self) -> Option<&'static str> {
        if !self.capabilities.supports_steer {
            Some(t("This provider does not support Steer."))
        } else if self.pending_approval.is_some() || self.turn_state == TurnState::WaitingApproval {
            Some(t("Resolve the approval before steering."))
        } else if self.pending_question.as_ref().is_some_and(|q| q.submit_mode == QuestionSubmitMode::Rpc) {
            Some(t("Answer the blocking question before steering."))
        } else if self.pending_steer.is_some() {
            Some(t("Waiting for the agent to confirm delivery."))
        } else if self.stop_requested || self.compact_requested {
            Some(t("Steer is unavailable while stopping or compacting."))
        } else if !self.turn_state.is_busy() || self.can_reply_directly() {
            Some(t("Steer needs a running turn."))
        } else if self.active_turn_id.is_none() || self.driver.is_none() {
            Some(t("Waiting for the agent to start the turn."))
        } else {
            None
        }
    }

    pub(crate) fn steer_prompt_blocker(&self, text: &str, attachments: &[ChatAttachment]) -> Option<&'static str> {
        self.steer_unavailable().or_else(|| {
            if is_local_chat_command(text) {
                Some(t("Local commands cannot be steered."))
            } else if !self.capabilities.supports_images && attachments.iter().any(|a| a.is_image) {
                Some(t("This provider does not accept images."))
            } else if text.trim().is_empty() && attachments.is_empty() {
                Some(t("Add a message or file to steer this turn."))
            } else {
                None
            }
        })
    }

    pub(crate) fn sending_answer(&self, id: &str) -> bool {
        matches!(&self.pending_steer, Some(PendingSteer::Answer { request_id, .. }) if request_id == id)
    }

    pub(crate) fn steering_row(&self) -> Option<usize> {
        match self.pending_steer {
            Some(PendingSteer::Queued(i)) => Some(i),
            _ => None,
        }
    }

    pub(crate) fn can_steer_row(&self, i: usize) -> bool {
        self.queue_edit.is_none() && self.queued_prompts.get(i)
            .is_some_and(|q| self.steer_prompt_blocker(&q.text, &q.attachments).is_none())
    }

    fn send_steer(&self, text: &str, attachments: &[ChatAttachment]) -> bool {
        let (Some(driver), Some(turn_id)) = (&self.driver, &self.active_turn_id) else { return false };
        self.steer_unavailable().is_none() && driver.send(ChatCommand::Steer {
            turn_id: turn_id.clone(), text: text.into(), attachments: attachments.to_vec(),
        })
    }

    fn finish_steer(&mut self, accepted: bool) {
        let mut question = None;
        let prompt = match self.pending_steer.take() {
            Some(PendingSteer::Answer { request_id, text, caption }) => {
                if !accepted {
                    self.push_system(t("Answer not confirmed. Check the question before trying again.").into(), true);
                    return;
                }
                // A new card (or approval) may have arrived while waiting for the ack.
                question = Some(caption);
                if self.pending_question.as_ref().is_some_and(|q| q.request_id == request_id) {
                    self.pending_question = None;
                    self.question_draft = QuestionDraft::default();
                    if self.turn_state == TurnState::WaitingQuestion { self.turn_state = TurnState::Running; }
                }
                QueuedPrompt { text, attachments: vec![] }
            }
            Some(PendingSteer::Composer(prompt)) => prompt,
            Some(PendingSteer::Queued(i)) if accepted => {
                let Some(prompt) = self.queued_prompts.remove(i) else { return };
                prompt
            }
            Some(PendingSteer::Queued(_)) => {
                self.queue_mode = QueueMode::NeedsResume;
                self.push_system(t("Steer was not confirmed. The message is still in the queue.").into(), true);
                return;
            }
            None => return,
        };
        if accepted {
            let id = self.alloc_id();
            self.items.push(ChatItem::Steer { id, text: prompt.text, attachments: prompt.attachments, question });
            self.jump_to_bottom();
        } else {
            Self::append_draft(&mut self.composer_text, &prompt.text);
            self.attachments.extend(prompt.attachments);
            self.cursor_to_end = true;
            self.push_system(t("Steer was not confirmed. Your draft is back in the composer.").into(), true);
        }
    }

    fn end_turn_controls(&mut self) {
        // A late or missing acknowledgement must not trigger an automatic duplicate send.
        if self.steering_row().is_some() { self.queue_mode = QueueMode::NeedsResume; }
        self.active_turn_id = None;
        self.stop_requested = false;
        self.finish_steer(false);
    }

    /// Provider events, not prompt keywords or reasoning levels, identify live native work.
    pub(crate) fn live_provider_tasks(&self) -> impl Iterator<Item = &Subagent> {
        self.subagents.values().filter(|a| a.started.is_some() && a.elapsed.is_none())
    }

    // Completed history must not crowd a new launch out of the activity guard.
    fn track_provider_task(&mut self, id: &str) -> bool {
        if id.is_empty() { return false; }
        if self.subagents.len() < 128 || self.subagents.contains_key(id) { return true; }
        let oldest = self.subagents.iter().filter(|(_, a)| a.elapsed.is_some())
            .min_by_key(|(_, a)| a.started).map(|(key, _)| key.clone());
        let Some(key) = oldest else { return false; };
        self.subagents.remove(&key);
        true
    }

    fn interrupt_subagents(&mut self) {
        for a in self.subagents.values_mut().filter(|a| a.elapsed.is_none()) {
            // A disconnected CLI cannot confirm that a remote task stopped.
            if a.background {
                a.elapsed = Some(a.seconds().unwrap_or_default());
                a.status = Some("unconfirmed".into());
            } else {
                a.update("interrupted", None);
            }
        }
    }

    pub fn stop_driver(&mut self) {
        self.interrupt_subagents();
        self.end_turn_controls();
        self.driver_gen = self.driver_gen.wrapping_add(1);
        if let Some(d) = self.driver.take() {
            d.shutdown();
        }
        self.driver_ready = false;
        self.compact_requested = false;
        self.driver_profile_id = None;
        self.resume_source = None;
        self.sdk_syncing = false;
    }

    /// Applies `(model, effort, mode)` captured from a live Terminal TUI or on-disk session
    /// metadata, preserving raw labels when the driver hasn't reported live `models` yet so the
    /// driver resolves them accurately on `Ready`.
    pub fn apply_synced_settings(&mut self, settings: &SessionSettings) {
        if let Some(m) = settings.model.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            self.model = resolve_model_id(&self.models, m).or_else(|| Some(m.to_string()));
        }
        if let Some(e) = settings.effort.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            self.effort =
                resolve_effort(&self.efforts, e).or_else(|| Some(e.to_ascii_lowercase()));
        }
        if let Some(md) = settings.mode.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            self.mode = resolve_mode_id(&self.modes, md).or_else(|| Some(md.to_string()));
        }
    }

    fn unlisted_codex_model(&self) -> Option<&str> {
        let id = self.model.as_deref()?;
        (self.agent == AgentKind::Codex && !id.is_empty() && id != "default"
            && !self.models.iter().any(|m| m.id.eq_ignore_ascii_case(id))).then_some(id)
    }

    /// Reconcile provider choices without changing a pinned Codex model.
    pub fn reconcile_model_and_effort(&mut self, preferred_model: Option<&str>) {
        if self.models.is_empty() {
            return;
        }
        let find_valid = |models: &[ModelOption], target: &str| -> Option<String> {
            models
                .iter()
                .find(|opt| opt.id.eq_ignore_ascii_case(target))
                .map(|opt| opt.id.clone())
                .or_else(|| resolve_model_id(models, target))
        };
        // A Codex model ID belongs to the conversation. The destination may
        // have a different default, a stale catalog, or only a placeholder.
        if self.unlisted_codex_model().is_some() {
            self.efforts.clear();
            self.capabilities.supports_effort = false;
            return;
        }
        let valid_current = self
            .model
            .as_deref()
            .and_then(|m| find_valid(&self.models, m));
        let fallback = preferred_model
            .and_then(|m| find_valid(&self.models, m))
            .or_else(|| self.models.first().map(|m| m.id.clone()));
        self.model = valid_current.or(fallback);
        if let Some(m_id) = self.model.as_deref()
            && let Some(found) = self.models.iter().find(|m| m.id == m_id)
            && !found.efforts.is_empty()
        {
            self.efforts = found.efforts.clone();
            self.capabilities.supports_effort = true;
        }
        if self.efforts.is_empty() {
            self.effort = None;
        } else if self
            .effort
            .as_deref()
            .is_none_or(|cur| resolve_effort(&self.efforts, cur).is_none())
        {
            self.effort = self
                .efforts
                .iter()
                .find(|e| e.eq_ignore_ascii_case("high"))
                .cloned()
                .or_else(|| self.efforts.first().cloned());
        }
    }

    /// A cached default seeds a new chat. It must not displace the current
    /// conversation's model, including when another pane refreshes the cache.
    pub fn apply_profile_sdk_catalog(&mut self, catalog: &crate::ade::ProfileSdkCatalog) {
        if !catalog.models.is_empty() {
            self.models = catalog.models.clone();
            self.capabilities.supports_models = true;
        }
        let requested_effort = self.effort.clone();
        self.efforts = catalog.efforts.clone();
        self.capabilities.supports_effort = !self.efforts.is_empty();
        if self.efforts.is_empty() {
            self.effort = None;
        }
        if !catalog.modes.is_empty() {
            self.modes = catalog.modes.clone();
            ensure_bypass_mode_option(self.agent, &mut self.modes);
            self.capabilities.supports_modes = true;
            if self
                .mode
                .as_deref()
                .is_none_or(|md| resolve_mode_id(&self.modes, md).is_none())
            {
                self.mode = self.modes.first().map(|m| m.id.clone());
            }
        }
        self.reconcile_model_and_effort(catalog.default_model.as_deref());
        if self.agent == AgentKind::Codex && requested_effort.is_some() {
            // Only the live model list can establish supported reasoning levels.
            self.effort = requested_effort;
        }
    }

    /// Discard stale choices without changing the model or effort sent on resume.
    pub fn reset_models_for_uncached_account_switch(&mut self) {
        self.models = fallback_models(self.agent);
        self.efforts = self
            .models
            .first()
            .map(|m| m.efforts.clone())
            .unwrap_or_default();
        self.capabilities.supports_effort = !self.efforts.is_empty();
        self.sdk_syncing = true;
    }

    /// Do not use fuzzy model search for delegated or scheduled work.
    pub(crate) fn matches_selection(&self, agent: AgentKind, model: Option<&str>, effort: Option<&str>) -> bool {
        if self.agent != agent { return false; }
        let (model, effort) = crate::model_catalog::chat_selection(agent, model, effort);
        let (active, level) = crate::model_catalog::chat_selection(agent, self.model.as_deref(), self.effort.as_deref());
        if effort.is_some_and(|e| !level.is_some_and(|a| a.eq_ignore_ascii_case(e))) { return false; }
        let Some(expected) = model else { return true };
        let Some(actual) = active else { return false };
        if actual.eq_ignore_ascii_case(expected) { return true; }
        if agent == AgentKind::Antigravity && expected == "gemini-4-hydrogen" && actual == "gemini-hydrogen" {
            return tc_chat::hydrogen_alias_unambiguous(&self.models);
        }
        self.models.iter().any(|m| m.id == actual && m.tag.as_deref() == Some(expected))
    }

    pub(crate) fn active_question_id(&self) -> Option<String> {
        if self.turn_state != TurnState::WaitingQuestion || self.pending_approval.is_some() {
            return None;
        }
        let q = self.pending_question.as_ref()?;
        q.questions.get(self.question_draft.active_step)?;
        Some(crate::companion::native::question_id(self.driver_gen, &q.request_id, self.question_draft.active_step))
    }

    /// Validate the provider request, driver generation and step before changing
    /// the answer. Approval decisions never pass through this path.
    fn select_answer(&mut self, id: &str, option: Option<usize>, text: Option<String>,
        checked: Option<Vec<usize>>) -> bool
    {
        if self.active_question_id().as_deref() != Some(id) { return false; }
        let Some(q) = &self.pending_question else { return false };
        let draft = &mut self.question_draft;
        let step = draft.active_step;
        let question = &q.questions[step];
        let mut choices = checked.unwrap_or_default();
        choices.extend(option);
        choices.sort_unstable();
        choices.dedup();
        let Some(mut values) = choices.iter().map(|&i| question.options.get(i).map(|o| o.label.clone()))
            .collect::<Option<Vec<_>>>() else { return false };
        if let Some(s) = text.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            values.push(s.into());
        }
        if values.is_empty() || (!question.multi_select && values.len() != 1) { return false; }
        draft.custom.remove(&step);
        draft.selections.insert(step, values);
        true
    }

    pub fn previous_provider(&self, item: u64) -> Option<AgentKind> {
        let i = self.provider_spans.partition_point(|(end, _)| *end <= item);
        self.provider_spans.get(i).map(|&(_, agent)| agent)
    }

    pub fn current_model_label(&self) -> String {
        if let Some(id) = self.model.as_deref()
            && let Some(opt) = self.models.iter().find(|m| m.id == id)
        {
            return opt.label.clone();
        }
        self.model
            .clone()
            .unwrap_or_else(|| self.agent.label().to_string())
    }

    pub fn current_mode_label(&self) -> String {
        if let Some(id) = self.mode.as_deref()
            && let Some(opt) = self.modes.iter().find(|m| m.id == id)
        {
            return opt.label.clone();
        }
        self.mode
            .clone()
            .or_else(|| self.modes.first().map(|m| m.label.clone()))
            .unwrap_or_else(|| "Default".into())
    }

    /// Requests jumping back to the latest message at the bottom of the feed
    /// (used for explicit user actions like sending a prompt, clicking "Jump to latest",
    /// or initial session hydration).
    pub fn jump_to_bottom(&mut self) {
        self.scrolled_up = false;
        self.scroll_to_bottom = true;
        self.scroll_snap_frames = 2;
    }

    pub fn push_user(&mut self, text: String) {
        self.push_user_with_attachments(text, Vec::new());
    }

    pub fn push_user_with_attachments(&mut self, text: String, attachments: Vec<ChatAttachment>) {
        self.has_turns = true;
        let id = self.alloc_id();
        self.sent_at.insert(id, chrono::Local::now().format("%-I:%M %p").to_string());
        self.items.push(ChatItem::User { id, text, attachments });
        self.jump_to_bottom();
    }

    pub fn push_trace(&mut self, ok: bool, label: String, detail: String) {
        let id = self.alloc_id();
        self.items.push(ChatItem::ResolvedTrace { id, ok, label, detail });
    }

    // Older sessions can contain only provider-switch notices. Keep errors
    // and every other kind of history visible, including before the first send.
    pub(crate) fn show_onboarding(&self) -> bool {
        self.plan.is_empty() && self.items.iter().all(|item| matches!(item,
            ChatItem::SystemNote { is_error: false, text, .. } if manual_switch_note(text)
        ))
    }

    pub fn push_system(&mut self, text: String, is_error: bool) {
        // A driver can report the same failure both immediately and at turn completion.
        if is_error && matches!(self.items.last(),
            Some(ChatItem::SystemNote { text: previous, is_error: true, .. })
                if previous.trim() == text.trim())
        {
            return;
        }
        let id = self.alloc_id();
        self.items.push(ChatItem::SystemNote { id, text, is_error });
    }

    pub fn plan_text(&self) -> String {
        if let Some(body) = &self.proposed_plan {
            return body.clone();
        }
        self.plan.iter().enumerate().map(|(i,step)| format!("{}. {}",i+1,step.label))
            .collect::<Vec<_>>().join("\n")
    }

    pub fn plan_execution_mode(&self) -> Option<&str> {
        if self.turn_state != TurnState::Idle || self.mode.as_deref() != Some("plan")
            || self.pending_approval.is_some() || self.pending_question.is_some()
            || self.last_error.is_some() || self.pending_handoff.is_some()
            || (self.plan.is_empty() && self.proposed_plan.is_none())
            || self.plan_dismissed
            || !self.plan.iter().all(|s| s.status == PlanStepStatus::Pending)
            || !self.driver_ready || self.driver.is_none()
        {
            return None;
        }
        let mode = if self.agent == AgentKind::Codex { "on-request" } else { "default" };
        self.modes.iter().any(|m| m.id == mode).then_some(mode)
    }

    fn clear_plan(&mut self) {
        self.plan.clear();
        self.proposed_plan = None;
        self.plan_explanation = None;
        self.plan_collapsed = false;
        self.plan_dismissed = false;
    }

    fn accept_provider_session(&mut self, id: String) {
        if self.session_id.is_none() {
            self.remote_initial_session = Some((self.driver_gen, id.clone()));
        } else if self.session_id.as_ref() != Some(&id) {
            self.remote_initial_session = None;
        }
        self.session_id = Some(id);
    }

    /// Keep the phone's draft, queue and history cursors valid when the current
    /// driver names a new chat. Resuming a chat or switching IDs still invalidates them.
    pub(crate) fn remote_session_key(&self) -> Option<&str> {
        self.session_id.as_deref().filter(|id| !self.remote_initial_session.as_ref()
            .is_some_and(|(generation, first)| *generation == self.driver_gen && first == id))
    }

    pub fn apply_event(&mut self, event: ChatEvent) {
        match event {
            ChatEvent::Ready {
                session_id,
                models,
                current_model,
                efforts,
                current_effort,
                modes,
                current_mode,
                capabilities,
            } => {
                self.resume_source = None;
                self.driver_ready = true;
                self.sdk_syncing = false;
                self.last_error = None;
                if let Some(sid) = session_id {
                    self.accept_provider_session(sid);
                }
                if !models.is_empty() {
                    self.models = models;
                }
                if let Some(m) = current_model {
                    self.model = Some(m);
                }
                if !efforts.is_empty() {
                    self.efforts = efforts;
                } else if let Some(m_id) = self.model.as_deref()
                    && let Some(found) = self.models.iter().find(|m| m.id == m_id)
                {
                    self.efforts = found.efforts.clone();
                }
                if let Some(e) = current_effort {
                    self.effort = Some(e);
                } else if !self.efforts.is_empty()
                    && self
                        .effort
                        .as_deref()
                        .is_none_or(|cur| !self.efforts.iter().any(|e| e.eq_ignore_ascii_case(cur)))
                {
                    self.effort = self
                        .efforts
                        .iter()
                        .find(|e| e.eq_ignore_ascii_case("high"))
                        .cloned()
                        .or_else(|| self.efforts.first().cloned());
                }
                if !modes.is_empty() {
                    self.modes = modes;
                    ensure_bypass_mode_option(self.agent, &mut self.modes);
                }
                if let Some(md) = current_mode {
                    self.mode = Some(md);
                }
                self.capabilities = capabilities;
                self.reconcile_model_and_effort(None);
                if self.turn_state == TurnState::Connecting {
                    self.turn_state = TurnState::Idle;
                }
            }
            ChatEvent::SessionId(sid) => {
                self.accept_provider_session(sid);
            }
            ChatEvent::Title(_) => {}
            ChatEvent::CommandsUpdated(cmds) => {
                self.commands = cmds;
            }
            ChatEvent::ProposedPlan(body) => {
                if self.mode.as_deref() == Some("plan") && !self.plan_dismissed {
                    self.plan.clear();
                    self.plan_explanation = None;
                    self.proposed_plan = Some(body);
                }
            }
            ChatEvent::PlanUpdated { explanation, steps } => {
                self.proposed_plan = None;
                if steps.is_empty() || plan_all_done(&steps) {
                    self.clear_plan();
                } else {
                    let has_active = steps.iter().any(|s| s.status == PlanStepStatus::InProgress);
                    self.plan = steps;
                    self.plan_explanation = explanation;
                    if has_active {
                        self.plan_collapsed = false;
                    }
                }
            }
            ChatEvent::Compacted { summary } => {
                let detail = summary.unwrap_or_else(|| "Conversation context summarized".into());
                self.push_trace(true, "Compacted context".into(), detail);
            }
            ChatEvent::HistoryReplayed(items) => {
                let existing_has_rich = self.items.iter().any(|it| {
                    matches!(it, ChatItem::Thinking { .. } | ChatItem::ToolCall { .. })
                });
                let replay_has_rich = items.iter().any(|it| {
                    matches!(it, ChatItem::Thinking { .. } | ChatItem::ToolCall { .. })
                });
                let upgrade_rich = !existing_has_rich && replay_has_rich && self.turn_state == TurnState::Idle;
                if (self.items.is_empty() || self.needs_rehydrate || upgrade_rich) && !items.is_empty() {
                    let was_empty = self.items.is_empty();
                    self.install_history(items);
                    if was_empty || !self.scrolled_up {
                        self.jump_to_bottom();
                    }
                }
            }
            ChatEvent::ConfigUpdated {
                models,
                current_model,
                efforts,
                current_effort,
                modes,
                current_mode,
            } => {
                if let Some(ms) = models {
                    self.models = ms;
                }
                if let Some(m) = current_model {
                    self.model = Some(m);
                }
                if let Some(ef) = efforts {
                    self.capabilities.supports_effort = !ef.is_empty();
                    if ef.is_empty() {
                        self.effort = None;
                    }
                    self.efforts = ef;
                }
                if let Some(e) = current_effort {
                    self.effort = Some(e);
                }
                if let Some(mds) = modes {
                    self.modes = mds;
                    if !self.modes.is_empty() {
                        ensure_bypass_mode_option(self.agent, &mut self.modes);
                    }
                }
                if let Some(md) = current_mode {
                    self.mode = Some(md);
                }
                self.reconcile_model_and_effort(None);
            }
            ChatEvent::SteerResult { turn_id, accepted } => {
                if self.active_turn_id.as_ref() == Some(&turn_id) { self.finish_steer(accepted); }
            }
            ChatEvent::TurnInterrupted => self.queue_mode = QueueMode::NeedsResume,
            ChatEvent::TurnStarted { turn_id } => {
                self.active_turn_id = turn_id.filter(|id| !id.is_empty());
                // A click on Stop can precede Codex's first turn/started notification.
                if self.stop_requested && self.agent == AgentKind::Codex
                    && let Some(driver) = &self.driver
                {
                    driver.send(ChatCommand::Interrupt);
                }
                self.turn_state = TurnState::Running;
                if self.turn_started_at.is_none() {
                    self.turn_started_at = Some(Instant::now());
                }
                self.thinking_started_at = None;
                self.tool_started_at.clear();
                self.last_error = None;
                self.plan_dismissed = self.stop_requested;
                if plan_all_done(&self.plan) {
                    self.plan.clear();
                    self.plan_explanation = None;
                    self.plan_collapsed = false;
                }
            }
            ChatEvent::ThinkingDelta(delta) => {
                if let Some(ChatItem::Thinking { text, done: false, .. }) = self.items.last_mut() {
                    text.push_str(&delta);
                } else {
                    if let Some(ChatItem::Assistant { done, .. }) = self.items.last_mut() {
                        *done = true;
                    }
                    let id = self.alloc_id();
                    self.thinking_started_at = Some(Instant::now());
                    self.items.push(ChatItem::Thinking {
                        id,
                        text: delta,
                        done: false,
                        duration_ms: None,
                    });
                }
            }
            ChatEvent::TextDelta(delta) => {
                // Close any still-streaming thinking block cleanly with its exact duration.
                if let Some(ChatItem::Thinking { done, duration_ms, .. }) = self.items.last_mut()
                    && !*done
                {
                    *done = true;
                    *duration_ms = self
                        .thinking_started_at
                        .take()
                        .or(self.turn_started_at)
                        .map(|t| t.elapsed().as_millis() as u64);
                }
                if let Some(ChatItem::Assistant { text, done: false, .. }) = self.items.last_mut() {
                    text.push_str(&delta);
                } else {
                    let id = self.alloc_id();
                    self.items.push(ChatItem::Assistant {
                        id,
                        text: delta,
                        done: false,
                        metrics: None,
                    });
                }
            }
            ChatEvent::SubagentRun { thread, previous, restart, workflow, task_id, parent, depth, background, tokens, duration_ms } => {
                let old = previous.and_then(|id| self.subagents.remove(&id));
                if self.track_provider_task(&thread) {
                    let anchor = self.task_anchor();
                    let a = self.subagents.entry(thread).or_insert_with(|| Subagent { anchor, ..Default::default() });
                    if restart {
                        *a = Subagent { anchor, ..Default::default() };
                    } else if let Some(old) = old {
                        // A background snapshot can arrive before its tool_use_id.
                        if old.elapsed.is_some() || a.task_id.is_none() { *a = old; }
                    }
                    if a.status.as_deref() == Some("unconfirmed") {
                        a.elapsed = None;
                        a.status = None;
                    }
                    if task_id.is_some() { a.task_id = task_id; }
                    if parent.is_some() { a.parent_task = parent; }
                    if depth.is_some() { a.depth = depth; }
                    a.workflow |= workflow;
                    a.background |= background;
                    a.tokens = a.tokens.max(tokens);
                    a.reported_seconds = a.reported_seconds.max(duration_ms.map(|v| v / 1000));
                    if a.status.is_none() { a.update("running", None); }
                }
            }
            ChatEvent::Subagent { thread, task, status, message } => {
                if self.track_provider_task(&thread) {
                    let anchor = self.task_anchor();
                    let agent = self.subagents.entry(thread).or_insert_with(|| Subagent { anchor, ..Default::default() });
                    if let Some(task) = task.filter(|s| !s.trim().is_empty()) { agent.task = Some(task); }
                    if let Some(state) = status.as_deref() {
                        agent.update(state, message);
                    } else if message.is_some() {
                        agent.message = message;
                    } else if agent.status.is_none() {
                        agent.update("pendingInit", None);
                    }
                }
            }
            ChatEvent::SubagentActivity { thread, model, step } => {
                if let Some(a) = self.subagents.get_mut(&thread) && a.elapsed.is_none() {
                    if let Some(model) = model { a.model = Some(model.chars().take(100).collect()); }
                    if let Some(step) = step.filter(|s| !s.trim().is_empty()) {
                        let label: String = step.chars().take(180).collect();
                        if a.activity.last() != Some(&label) {
                            if a.activity.len() >= 12 { a.activity.remove(0); }
                            a.activity.push(label);
                        }
                    }
                }
            }
            ChatEvent::ToolStarted {
                call_id,
                kind,
                title,
                target,
                input_preview,
                diff,
            } => {
                // Claude and ACP identify the delegated task by tool call. Codex reports
                // receiver IDs separately, so its wait/send/close operations don't add rows.
                if self.agent != AgentKind::Codex && kind == tc_chat::ToolKind::Subagent && self.track_provider_task(&call_id)
                {
                    let anchor = self.task_anchor();
                    let a = self.subagents.entry(call_id.clone()).or_insert_with(|| Subagent { anchor, ..Default::default() });
                    a.workflow |= title.eq_ignore_ascii_case("workflow");
                    a.background |= a.workflow;
                    let input = input_preview.as_deref().and_then(|v| serde_json::from_str::<Value>(v).ok());
                    if let Some(input) = input {
                        a.background |= input["run_in_background"] == true;
                        let fields: &[&str] = if a.workflow { &["name", "description"] } else {
                            &["description", "prompt", "Prompt", "task", "Task", "objective"]
                        };
                        if let Some(text) = fields.iter()
                            .find_map(|key| input[*key].as_str().filter(|s| !s.trim().is_empty()))
                        {
                            a.task = Some(text.chars().take(800).collect());
                        }
                    }
                    if a.task.is_none() && a.workflow { a.task = Some(t("Workflow").into()); }
                    if a.task.is_none() && !target.is_empty() { a.task = Some(target.chars().take(240).collect()); }
                    if a.status.is_none() { a.update("running", None); }
                }
                if let Some(ChatItem::Thinking { done, duration_ms, .. }) = self.items.last_mut()
                    && !*done
                {
                    *done = true;
                    *duration_ms = self
                        .thinking_started_at
                        .take()
                        .or(self.turn_started_at)
                        .map(|t| t.elapsed().as_millis() as u64);
                } else if let Some(ChatItem::Assistant { done, .. }) = self.items.last_mut() {
                    *done = true;
                }
                if let Some(ChatItem::ToolCall {
                    target: t,
                    input_preview: ip,
                    diff: d,
                    lines_added,
                    lines_removed,
                    ..
                }) = self
                    .items
                    .iter_mut()
                    .rev()
                    .find(|it| matches!(it, ChatItem::ToolCall { call_id: c, .. } if *c == call_id))
                {
                    if !target.is_empty() {
                        *t = target;
                    }
                    if input_preview.is_some() {
                        *ip = input_preview;
                    }
                    if let Some(df) = diff {
                        let df = cap_tool_diff(df);
                        let (a, r) = diff_line_counts(&df);
                        *lines_added = a;
                        *lines_removed = r;
                        *d = Some(df);
                    }
                } else {
                    let diff = diff.map(cap_tool_diff);
                    let (lines_added, lines_removed) =
                        diff.as_deref().map(diff_line_counts).unwrap_or((0, 0));
                    self.tool_started_at
                        .entry(call_id.clone())
                        .or_insert_with(Instant::now);
                    let id = self.alloc_id();
                    self.items.push(ChatItem::ToolCall {
                        id,
                        call_id,
                        kind,
                        title,
                        target,
                        input_preview,
                        output: String::new(),
                        diff,
                        status: ToolStatus::Running,
                        lines_added,
                        lines_removed,
                        duration_ms: None,
                    });
                }
            }
            ChatEvent::ToolOutputDelta { call_id, delta } => {
                if self.agent != AgentKind::Codex && let Some(a) = self.subagents.get_mut(&call_id)
                    && a.elapsed.is_none() && !a.workflow
                {
                    let text = a.message.get_or_insert_with(String::new);
                    let room = 1600usize.saturating_sub(text.chars().count());
                    text.extend(delta.chars().take(room));
                }
                if let Some(ChatItem::ToolCall { output, .. }) = self
                    .items
                    .iter_mut()
                    .rev()
                    .find(|it| matches!(it, ChatItem::ToolCall { call_id: c, .. } if *c == call_id))
                {
                    // Cap stored tool output per item at 32 KB so huge builds never bloat RAM.
                    if output.len() < 32 * 1024 {
                        output.push_str(&delta);
                    }
                }
            }
            ChatEvent::ToolCompleted {
                call_id,
                output,
                diff,
                status,
            } => {
                if self.agent != AgentKind::Codex && let Some(agent) = self.subagents.get_mut(&call_id) {
                    // An Agent tool can acknowledge launch after its background
                    // completion notification. Never replace that final report.
                    if agent.elapsed.is_none() {
                        let state = match status {
                            ToolStatus::Error => "errored",
                            ToolStatus::Done if agent.background => "background",
                            ToolStatus::Done => "completed",
                            ToolStatus::Running => "running",
                        };
                        let summary = output.as_deref().filter(|_| !agent.workflow || status == ToolStatus::Error);
                        agent.update(state, summary.map(|s| s.chars().take(1600).collect()));
                    }
                }
                let elapsed = self
                    .tool_started_at
                    .remove(&call_id)
                    .map(|t| t.elapsed().as_millis() as u64);
                if let Some(ChatItem::ToolCall {
                    output: out,
                    diff: d,
                    status: st,
                    lines_added,
                    lines_removed,
                    duration_ms,
                    ..
                }) = self
                    .items
                    .iter_mut()
                    .rev()
                    .find(|it| matches!(it, ChatItem::ToolCall { call_id: c, .. } if *c == call_id))
                {
                    if let Some(o) = output {
                        *out = if o.len() > 32 * 1024 {
                            let mut cut = 32 * 1024;
                            while cut > 0 && !o.is_char_boundary(cut) {
                                cut -= 1;
                            }
                            format!("{}\n… (output truncated)", &o[..cut])
                        } else {
                            o
                        };
                    }
                    if let Some(df) = diff {
                        let df = cap_tool_diff(df);
                        let (a, r) = diff_line_counts(&df);
                        *lines_added = a;
                        *lines_removed = r;
                        *d = Some(df);
                    }
                    *st = status;
                    if duration_ms.is_none() {
                        *duration_ms = elapsed;
                    }
                }
            }
            ChatEvent::ApprovalRequested(req) => {
                for it in self.items.iter_mut().rev().take(6) {
                    match it {
                        ChatItem::Assistant { done, .. } | ChatItem::Thinking { done, .. } => *done = true,
                        ChatItem::User { .. } => break,
                        _ => {}
                    }
                }
                self.pending_approval = Some(req);
                self.turn_state = TurnState::WaitingApproval;
            }
            ChatEvent::QuestionRequested(q) => {
                for it in self.items.iter_mut().rev().take(6) {
                    match it {
                        ChatItem::Assistant { done, .. } | ChatItem::Thinking { done, .. } => *done = true,
                        ChatItem::User { .. } => break,
                        _ => {}
                    }
                }
                self.pending_question = Some(q);
                self.question_draft = QuestionDraft::default();
                self.turn_state = TurnState::WaitingQuestion;
            }
            ChatEvent::ServerRequestResolved { request_id } => {
                let cleared_app = self
                    .pending_approval
                    .as_ref()
                    .is_some_and(|a| a.request_id == request_id);
                if cleared_app {
                    self.pending_approval = None;
                }
                let cleared_q = self
                    .pending_question
                    .as_ref()
                    .is_some_and(|q| q.request_id == request_id);
                if cleared_q {
                    self.pending_question = None;
                    self.question_draft = QuestionDraft::default();
                }
                if (cleared_app && self.turn_state == TurnState::WaitingApproval)
                    || (cleared_q && self.turn_state == TurnState::WaitingQuestion)
                {
                    self.turn_state = TurnState::Running;
                }
            }
            ChatEvent::UsageUpdated(u) => {
                if u.used_tokens > 0 {
                    self.context_usage.used_tokens = u.used_tokens;
                }
                if u.window_tokens > 0 {
                    self.context_usage.window_tokens = u.window_tokens;
                }
                if u.session_total_tokens > 0 {
                    self.sdk_reports_session_totals = true;
                    self.context_usage.session_total_tokens = u.session_total_tokens;
                }
                if u.session_input_tokens > 0 {
                    self.context_usage.session_input_tokens = u.session_input_tokens;
                }
                if u.session_output_tokens > 0 {
                    self.context_usage.session_output_tokens = u.session_output_tokens;
                }
                if u.session_cached_tokens > 0 {
                    self.context_usage.session_cached_tokens = u.session_cached_tokens;
                }
                if u.session_cost_usd.is_some() {
                    self.context_usage.session_cost_usd = u.session_cost_usd;
                }
            }
            ChatEvent::TurnCompleted { error, usage } => {
                self.end_turn_controls();
                if self.queue_edit.is_some() {
                    self.queue_mode = QueueMode::NeedsResume;
                } else if error.is_some() {
                    self.queue_turn_failed();
                }
                if error.is_none() { self.compact_requested = false; self.retry_request = None; }
                let think_elapsed = self
                    .thinking_started_at
                    .take()
                    .map(|t| t.elapsed().as_millis() as u64);
                // Parallel tool bursts can exceed eight items. Stop at the turn boundary.
                for item in self.items.iter_mut().rev().take_while(|it| !matches!(it, ChatItem::User { .. })) {
                    match item {
                        ChatItem::Assistant { done, .. } => *done = true,
                        ChatItem::Thinking { done, duration_ms, .. } => {
                            if !*done && duration_ms.is_none() {
                                *duration_ms = think_elapsed;
                            }
                            *done = true;
                        }
                        ChatItem::ToolCall { call_id, status, duration_ms, .. }
                            if *status == ToolStatus::Running =>
                        {
                            *status = if error.is_some() { ToolStatus::Error } else { ToolStatus::Done };
                            if duration_ms.is_none() {
                                *duration_ms = self
                                    .tool_started_at
                                    .remove(call_id)
                                    .map(|t| t.elapsed().as_millis() as u64);
                            }
                        }
                        _ => {}
                    }
                }
                self.tool_started_at.clear();

                let wall_ms = self.turn_started_at.take().map(|t| t.elapsed().as_millis() as u64);
                let mut turn_metrics: TurnMetrics = usage.unwrap_or_default();
                if turn_metrics.duration_ms.is_none() {
                    turn_metrics.duration_ms = wall_ms;
                }
                self.last_turn_ms = turn_metrics.duration_ms;
                turn_metrics.model_label.get_or_insert_with(|| self.current_model_label());
                if self.capabilities.supports_effort && !self.efforts.is_empty() {
                    turn_metrics.effort = self.effort.clone();
                }

                // Accumulate session totals for SDKs whose `usage_update` only reports context fill
                // (e.g. ACP `agy`/`opencode`, Claude `stream-json`). Codex pushes cumulative totals directly.
                if !self.sdk_reports_session_totals && turn_metrics.has_tokens() {
                    self.context_usage.session_total_tokens = self
                        .context_usage
                        .session_total_tokens
                        .saturating_add(turn_metrics.total_tokens);
                    self.context_usage.session_input_tokens = self
                        .context_usage
                        .session_input_tokens
                        .saturating_add(turn_metrics.input_tokens);
                    self.context_usage.session_output_tokens = self
                        .context_usage
                        .session_output_tokens
                        .saturating_add(turn_metrics.output_tokens);
                    self.context_usage.session_cached_tokens = self
                        .context_usage
                        .session_cached_tokens
                        .saturating_add(turn_metrics.cached_tokens);
                    if self.context_usage.used_tokens == 0 {
                        self.context_usage.used_tokens = turn_metrics.total_tokens;
                    }
                }
                if let Some(c) = turn_metrics.cost_usd
                    && self.context_usage.session_cost_usd.is_none()
                {
                    self.context_usage.session_cost_usd = Some(c);
                }

                self.pending_approval = None;
                self.interrupt_deadline = None;

                // Preserve or extract interactive reply-style questions (e.g. `agy acp` `ask_question`
                // tool calls or structured `[1] (Recommended)` choice blocks emitted as Markdown).
                let mut waiting_reply_question = false;
                if error.is_none() {
                    let already_reply_q = self
                        .pending_question
                        .as_ref()
                        .is_some_and(|q| q.submit_mode == QuestionSubmitMode::ReplyMessage);
                    let parsed_md = self.items.last().and_then(|it| match it {
                        ChatItem::Assistant { text, .. } => parse_markdown_questions(text),
                        _ => None,
                    });
                    if let Some((preamble, md_questions)) = parsed_md {
                        // Strip the raw `[1] (Recommended)` bullet wall from the feed since the
                        // sculpted interactive Question Card renders those choices cleanly.
                        if preamble.is_empty() {
                            self.items.pop();
                        } else if let Some(ChatItem::Assistant { text, .. }) = self.items.last_mut() {
                            *text = preamble;
                        }
                        if !already_reply_q {
                            let req_id = format!("md_q_{}", self.alloc_id());
                            self.pending_question = Some(PendingQuestion {
                                request_id: req_id,
                                submit_mode: QuestionSubmitMode::ReplyMessage,
                                questions: md_questions,
                            });
                            self.question_draft = QuestionDraft::default();
                        }
                        waiting_reply_question = true;
                    } else if already_reply_q {
                        waiting_reply_question = true;
                    }
                }

                if error.is_none()
                    && let Some(ChatItem::Assistant { metrics, .. }) = self
                        .items
                        .iter_mut()
                        .rev()
                        .take_while(|it| !matches!(it, ChatItem::User { .. }))
                        .find(|it| matches!(it, ChatItem::Assistant { .. }))
                {
                    *metrics = Some(turn_metrics);
                }

                if waiting_reply_question {
                    // WaitingQuestion blocks dispatch until the answer turn completes.
                    self.turn_state = TurnState::WaitingQuestion;
                } else {
                    self.turn_state = TurnState::Idle;
                    self.pending_question = None;
                    self.question_draft = QuestionDraft::default();
                }

                // Only a successful planning turn can leave an unexecuted proposal for review.
                let proposal = self.mode.as_deref() == Some("plan") && error.is_none() && !self.plan_dismissed
                    && self.plan.iter().all(|s| s.status == PlanStepStatus::Pending);
                if (!waiting_reply_question && !proposal) || plan_all_done(&self.plan) {
                    self.clear_plan();
                }

                if let Some(err) = error {
                    // Avoid showing the exact same error text twice when a CLI (like Claude Code)
                    // emits the error string in both an assistant text block and `result.is_error`.
                    if self.items.last().is_some_and(|it| {
                        matches!(it, ChatItem::Assistant { text, .. } if text.trim() == err.trim())
                    }) {
                        self.items.pop();
                    }
                    self.last_error = Some(err.clone());
                    self.push_system(err, true);
                }
            }
            ChatEvent::Error(msg) => {
                if self.turn_state.is_busy() { self.queue_turn_failed(); }
                self.sdk_syncing = false;
                self.last_error = Some(msg.clone());
                self.push_system(msg, true);
                if self.compact_requested {
                    self.turn_started_at = None;
                    self.turn_state = TurnState::Idle;
                } else if self.turn_state == TurnState::Connecting {
                    self.turn_state = TurnState::Idle;
                }
                if !self.driver_ready && self.driver.is_some() {
                    // Handshake failure (e.g. ACP `session/new` auth error): drop the broken process
                    // and reset turn state so a retry or auto-repair can spawn a clean driver.
                    self.stop_driver();
                    self.turn_state = TurnState::Idle;
                    self.turn_started_at = None;
                    self.thinking_started_at = None;
                }
            }
            ChatEvent::Exited { code, stderr_tail } => {
                self.interrupt_subagents();
                self.end_turn_controls();
                self.queue_turn_failed();
                self.driver = None;
                self.driver_ready = false;
                self.driver_profile_id = None;
                self.sdk_syncing = false;
                let was_busy = self.turn_state.is_busy() || self.turn_state == TurnState::Connecting;
                self.turn_state = TurnState::Idle;
                self.turn_started_at = None;
                self.thinking_started_at = None;
                self.tool_started_at.clear();
                self.pending_approval = None;
                self.pending_question = None;
                self.interrupt_deadline = None;
                self.handoff.clear();
                self.clear_plan();
                let failed = was_busy || code.is_some_and(|c| c != 0) || self.last_error.is_some();
                for item in self.items.iter_mut().rev() {
                    match item {
                        ChatItem::User { .. } => break,
                        ChatItem::Assistant { done, .. } => *done = true,
                        ChatItem::Thinking { done, .. } => *done = true,
                        ChatItem::ToolCall { status, .. } if *status == ToolStatus::Running => {
                            *status = if failed { ToolStatus::Error } else { ToolStatus::Done };
                        }
                        _ => {}
                    }
                }
                if was_busy && self.last_error.is_none() {
                    let detail = if stderr_tail.is_empty() {
                        crate::i18n::tf("{} exited before completing the request", &[self.agent.label()])
                    } else {
                        let tail_line = stderr_tail.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or(&stderr_tail);
                        format!("{} exited: {}", self.agent.label(), tail_line)
                    };
                    self.last_error = Some(detail.clone());
                    self.push_system(detail, true);
                }
            }
        }
    }
}

impl App {
    /// Returns the pane's current view mode (`Terminal` or `Chat`).
    pub(crate) fn pane_mode(&self, pane_id: PaneId) -> PaneMode {
        self.panes.get(&pane_id).map_or(PaneMode::Terminal, |p| p.mode)
    }

    /// True while any pane has an open Mid-Turn Switch Confirmation modal.
    pub(crate) fn chat_switch_modal_pane(&self) -> Option<PaneId> {
        self.chats
            .iter()
            .find_map(|(&id, c)| c.handoff.confirm_target.is_some().then_some(id))
            .or(self.term_switch_confirm.map(|(id, _)| id))
    }

    /// Resolves which agent a pane represents (live Terminal agent ALWAYS wins over stale Chat state).
    pub(crate) fn resolve_pane_agent(&self, pane_id: PaneId) -> AgentKind {
        if let Some(p) = self.panes.get(&pane_id)
            && p.mode == PaneMode::Terminal
            && let Some(live) = p.tracker.agent
        {
            return live;
        }
        if let Some(c) = self.chats.get(&pane_id) {
            return c.agent;
        }
        if let Some(p) = self.panes.get(&pane_id) {
            if let Some(a) = p.tracker.agent.or(p.last_agent) {
                return a;
            }
            if let Some(pid) = p.preset.as_deref()
                && let Some(pr) = self.settings.presets().into_iter().find(|x| x.id == pid)
                && let Some(a) = pr.agent
            {
                return a;
            }
            if let Some(proj) = self.project(p.project)
                && let Some(pid) = proj.preset.as_deref()
                && let Some(pr) = self.settings.presets().into_iter().find(|x| x.id == pid)
                && let Some(a) = pr.agent
            {
                return a;
            }
        }
        self.settings
            .presets()
            .into_iter()
            .find_map(|p| p.agent)
            .unwrap_or(AgentKind::Claude)
    }

    /// Ensures `pane_id` has a registered hook/MCP socket token (`TERNARYCODE_SOCK`,
    /// `TERNARYCODE_PANE`, `TERNARYCODE_TOKEN`) even if it was opened as a Pure Chat pane without
    /// ever spawning a Terminal PTY shell.
    fn ensure_pane_hook_env(&mut self, pane_id: PaneId) -> Option<(String, String)> {
        if let Some(existing) = self.panes.get(&pane_id).and_then(|p| p.hook_env.clone()) {
            return Some(existing);
        }
        let pair = self.hooks.as_ref().map(|h| {
            (
                h.path().to_string_lossy().into_owned(),
                h.register(pane_id),
            )
        })?;
        if let Some(pane) = self.panes.get_mut(&pane_id) {
            pane.hook_env = Some(pair.clone());
        }
        Some(pair)
    }

    /// Builds a [`ChatAgentConfig`] with full TUI parity: preset + multi-account profile env rules
    /// (`CLAUDE_CONFIG_DIR`, `CODEX_HOME`, `AGY_DATA_DIR`, …), per-pane TernaryCode hook/MCP auth
    /// (`TERNARYCODE_SOCK`, `TERNARYCODE_PANE`, `TERNARYCODE_TOKEN`), and every agent's Browser MCP
    /// and browser-hardening flags (`--mcp-config`/`--settings` for Claude, `-c` overrides for Codex,
    /// `OPENCODE_CONFIG_CONTENT` for OpenCode, and ACP `mcpServers` for Antigravity/Gemini).
    fn build_chat_config(
        &self,
        pane_id: PaneId,
        agent: AgentKind,
        model: Option<String>,
        effort: Option<String>,
        mode: Option<String>,
        resume_session_id: Option<String>,
    ) -> ChatAgentConfig {
        use tc_agent::integrate;
        use tc_core::model::Integration;

        let pane = self.panes.get(&pane_id);
        let cwd = pane
            .map(|p| p.cwd.clone())
            .or_else(|| self.active.and_then(|pid| self.project(pid)).map(|p| p.path.clone()))
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());

        let presets = self.settings.presets();
        let preset = pane
            .and_then(|p| p.preset.as_deref())
            .and_then(|id| presets.iter().find(|pr| pr.id == id && pr.agent == Some(agent)))
            .or_else(|| presets.iter().find(|pr| pr.agent == Some(agent)));

        let (program, mut extra_args) = preset
            .and_then(|pr| split_command_line(&pr.command))
            .unwrap_or_else(|| (default_program(agent).to_string(), Vec::new()));

        // Strip interactive-shell prompt overrides while preserving all TernaryCode MCP, hook,
        // `$BROWSER`, and integration env vars.
        const SKIP_SHELL_ENV: &[&str] = &["ZDOTDIR", "BASH_ENV", "ENV", "XDG_DATA_DIRS", "PROMPT_COMMAND"];
        let mut env: BTreeMap<String, String> = self
            .base_env
            .iter()
            .filter(|(k, _)| !SKIP_SHELL_ENV.contains(&k.as_str()))
            .cloned()
            .collect();
        if let Some(ref lsp_path) = self.lsp.path_env {
            let lsp_str = lsp_path.to_string_lossy();
            let merged = match env.get("PATH") {
                Some(existing) if !existing.is_empty() => {
                    let existing_dirs: Vec<PathBuf> = std::env::split_paths(existing).collect();
                    let lsp_dirs: Vec<PathBuf> = std::env::split_paths(lsp_path).collect();
                    // Keep app-bundle / custom non-system dirs, then login-shell PATH, then system dirs.
                    let (custom, sys): (Vec<PathBuf>, Vec<PathBuf>) = existing_dirs
                        .into_iter()
                        .partition(|d| !matches!(d.to_str(), Some("/usr/bin" | "/bin" | "/usr/sbin" | "/sbin")));
                    tc_lsp::servers::join_paths_once(&[custom, lsp_dirs, sys])
                        .map(|p| p.to_string_lossy().into_owned())
                        .unwrap_or_else(|| lsp_str.into_owned())
                }
                _ => lsp_str.into_owned(),
            };
            env.insert("PATH".into(), merged);
        }
        // Always expose `TERNARYCODE_HOOK` cross-platform (macOS, Linux, Windows).
        if self.hook_bin.bin.exists() {
            env.insert(
                "TERNARYCODE_HOOK".into(),
                self.hook_bin.bin.to_string_lossy().into_owned(),
            );
        }
        // Inject per-pane TernaryCode hook & MCP socket credentials so `ternarycode-hook mcp`,
        // browser hardening `PreToolUse` guards, `SessionStart` guides, and `$BROWSER` all know
        // this agent is running inside this exact TernaryCode pane.
        let hook_env = pane.and_then(|p| p.hook_env.clone());
        if let Some((ref sock, ref token)) = hook_env {
            env.insert(tc_agent::ENV_SOCK.into(), sock.clone());
            env.insert(tc_agent::ENV_PANE.into(), pane_id.to_string());
            env.insert(tc_agent::ENV_TOKEN.into(), token.clone());
        }

        // Apply per-agent TernaryCode Browser MCP + hardening flags matching TUI (`launch_command_with`).
        let base_val = |key: &str| -> Option<String> {
            self.base_env
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.clone())
                .filter(|v| !v.is_empty())
        };
        let integration = if self.per_launch {
            self.settings.integration(agent)
        } else {
            Integration::Off
        };
        match (agent, integration) {
            (AgentKind::Claude, Integration::PerLaunch) => {
                if !extra_args.iter().any(|a| a == "--mcp-config")
                    && let Some(mcp) = base_val(integrate::ENV_CLAUDE_MCP)
                {
                    extra_args.push("--mcp-config".into());
                    extra_args.push(mcp);
                }
                if !extra_args.iter().any(|a| a == "--settings")
                    && let Some(settings) = base_val(integrate::ENV_CLAUDE_SETTINGS)
                {
                    extra_args.push("--settings".into());
                    extra_args.push(settings);
                }
            }
            (AgentKind::Claude, Integration::Installed) => {
                if !extra_args.iter().any(|a| a == "--mcp-config")
                    && let Some(mcp) = base_val(integrate::ENV_CLAUDE_MCP)
                {
                    extra_args.push("--mcp-config".into());
                    extra_args.push(mcp);
                }
                if !extra_args.iter().any(|a| a == "--settings")
                    && let Some(settings) = base_val(integrate::ENV_CLAUDE_INSTALLED_SETTINGS)
                {
                    extra_args.push("--settings".into());
                    extra_args.push(settings);
                }
            }
            (AgentKind::Codex, Integration::PerLaunch) => {
                if self.codex_hooks
                    && let Some(hooks) = base_val(integrate::ENV_CODEX_HOOKS)
                {
                    extra_args.push("-c".into());
                    extra_args.push(hooks);
                }
                if let Some(mcp) = base_val(integrate::ENV_CODEX_MCP) {
                    extra_args.push("-c".into());
                    extra_args.push(mcp);
                }
                if let Some(guide) = base_val(integrate::ENV_CODEX_GUIDE) {
                    extra_args.push("-c".into());
                    extra_args.push(guide);
                }
            }
            (AgentKind::Codex, Integration::Installed) => {
                if let Some(guide) = base_val(integrate::ENV_CODEX_GUIDE) {
                    extra_args.push("-c".into());
                    extra_args.push(guide);
                }
            }
            _ => {}
        }

        // Forward TernaryCode's built-in Browser MCP server directly in ACP `session/new` &
        // `session/load` for ACP agents so Antigravity/Gemini always have live browser tools
        // pointing at this running app's `ternarycode-hook` (OpenCode gets it via
        // `OPENCODE_CONFIG_CONTENT` unless absent).
        let mut mcp_servers = Vec::new();
        let want_acp_mcp = self.settings.browser_agents
            && self.settings.integration(agent) != Integration::Off
            && self.hook_bin.bin.exists()
            && match agent {
                AgentKind::Antigravity | AgentKind::Gemini | AgentKind::Copilot => true,
                AgentKind::OpenCode => !env.contains_key(integrate::ENV_OPENCODE_CONFIG),
                _ => false,
            };
        if want_acp_mcp && let Some((sock, token)) = hook_env {
            mcp_servers.push(AcpMcpServer {
                name: "ternarycode".into(),
                command: self.hook_bin.bin.to_string_lossy().into_owned(),
                args: vec!["mcp".into(), agent.slug().into()],
                env: vec![
                    (tc_agent::ENV_SOCK.into(), sock),
                    (tc_agent::ENV_PANE.into(), pane_id.to_string()),
                    (tc_agent::ENV_TOKEN.into(), token),
                    (integrate::ENV_BROWSER_AGENTS.into(), "1".into()),
                ],
            });
        }

        if let Some(pr) = preset {
            for (k, v) in &pr.env {
                env.insert(k.clone(), v.clone());
            }
        }
        let mut unset_env: Vec<String> = Vec::new();
        let profiles = self.effective_profiles();
        let profile = pane
            .and_then(|p| self.resolved_pane_profile_id(p, agent, &profiles))
            .and_then(|pid| profiles.into_iter().find(|pr| pr.id == pid))
            .or_else(|| {
                let proj_id = pane.map(|p| p.project).or(self.active);
                self.preferred_profile_for(agent, proj_id)
            });

        if let Some(prof) = profile {
            let home = crate::paths::home_dir();
            let data = crate::paths::data_dir();
            let penv = crate::profiles::profile_env(&prof, &home, data);
            let punset = crate::profiles::profile_unset_env(&prof);
            for k in punset {
                if !penv.contains_key(k) {
                    env.remove(k);
                    unset_env.push(k.to_string());
                }
            }
            for (k, v) in penv {
                env.insert(k, v);
            }
        }

        // Another session can refresh this account's cached catalog while a
        // worker waits for a slot. Request the assignment's original selection.
        // The live driver's response still has to match before the first send.
        let (model, effort) = if self.team.read_only(pane_id)
            && let Some(link) = self.team.link(pane_id).filter(|l| l.provider == agent)
        {
            let (expected, level) = crate::model_catalog::chat_selection(agent, link.model.as_deref(), link.effort.as_deref());
            (expected.map(str::to_owned).or(model), level.map(str::to_owned).or(effort))
        } else {
            (model, effort)
        };
        let mode = self.team.child_mode(pane_id, agent, &self.chats).map(str::to_owned)
            .or(mode).or_else(|| self.default_chat_mode_for(agent));
        let bypass_permissions = is_bypass_mode(agent, mode.as_deref())
            || (mode.is_none() && self.skips_permissions(agent));
        ChatAgentConfig {
            agent,
            program,
            extra_args,
            cwd,
            env,
            unset_env,
            mcp_servers,
            resume_session_id,
            model,
            effort,
            mode,
            bypass_permissions,
        }
    }

    /// Read only the selected profile's local transcript without starting a driver or reconnecting any background tools.
    pub(crate) fn load_chat_history(&mut self, pane_id: PaneId) {
        let Some(chat) = self.chats.get_mut(&pane_id) else { return };
        if !chat.needs_rehydrate || chat.handoff_syncing || chat.last_error.is_some()
            || !tc_chat::interactive(chat.agent) { return; }
        let Some(session_id) = chat.session_id.clone() else { return };
        if chat.loading_history.as_ref() == Some(&session_id) { return; }
        let Some(pane) = self.panes.get(&pane_id) else { return };
        let agent = chat.agent;
        chat.loading_history = Some(session_id.clone());
        let resolved_prof_id = self.resolved_pane_profile_id(pane, agent, &self.effective_profiles());
        let roots = self.roots_for_profile(resolved_prof_id.as_deref());
        let cwd = self.panes[&pane_id].cwd.clone();
        let tx = self.app_tx.clone();
        let ctx = self.ctx.clone();
        let recover = agent == AgentKind::Codex && self.team.children(pane_id).any(|id| self.team.inline(id));
        self.rt.spawn_blocking(move || {
            let (items, delegations) = if recover {
                tc_chat::transcript::hydrate_delegations_with_images(&roots, &cwd, &session_id, restore::image)
            } else {
                (tc_chat::transcript::hydrate_with_images(agent, &roots, &cwd, &session_id, restore::image), vec![])
            };
            let _ = tx.send(AppMsg::Chat(ChatMsg::Hydrated { agent, pane: pane_id, session_id, items, delegations }));
            ctx.request_repaint();
        });
    }

    /// Spawns (or respawns) the live structured driver for a Chat pane.
    pub(crate) fn ensure_chat_driver(&mut self, pane_id: PaneId) {
        self.ensure_chat_driver_inner(pane_id, true);
    }

    /// Silently swaps in a refreshed background driver without flashing `TurnState::Connecting`.
    pub(crate) fn ensure_chat_driver_silent(&mut self, pane_id: PaneId) {
        self.ensure_chat_driver_inner(pane_id, false);
    }

    fn ensure_chat_driver_inner(&mut self, pane_id: PaneId, set_connecting: bool) {
        if self.team.detached_worker(pane_id) { return; }
        if matches!(self.team.state(pane_id), Some("paused" | "queued" | "budget" | "retrying")) { return; }
        if self.chats.get(&pane_id).is_some_and(|c| !tc_chat::interactive(c.agent) || c.driver.is_some()) {
            return;
        }
        if let Some(c) = self.chats.get(&pane_id)
            && let Some(profile) = self.panes.get(&pane_id).and_then(|p| p.active_profile.clone())
            && !self.launch_account_available(c.agent, Some(&profile))
        {
            if let Some(chat) = self.chats.get_mut(&pane_id) {
                chat.last_error = Some(t("This account is unavailable. Select another account.").into());
            }
            return;
        }
        // Never let a retired driver issue team commands on behalf of its replacement.
        if let Some(pane) = self.panes.get_mut(&pane_id) && !pane.alive() {
            pane.hook_env = None;
            self.team.reset_client(pane_id);
        }
        self.ensure_pane_hook_env(pane_id);
        let resolved_prof_id = self.chats.get(&pane_id).and_then(|c| {
            let agent = c.agent;
            if agent == AgentKind::Antigravity {
                self.active_agy_profile_id()
            } else {
                let profiles = self.effective_profiles();
                self.panes
                    .get(&pane_id)
                    .and_then(|pn| self.resolved_pane_profile_id(pn, agent, &profiles))
            }
        });
        if let Some((agent, needs_seed)) = self.chats.get(&pane_id).map(|c| {
            (
                c.agent,
                !c.models.iter().any(|m| !m.id.eq_ignore_ascii_case("default")),
            )
        }) && needs_seed
            && let Some(ref pid) = resolved_prof_id
        {
            // The cache populates choices. A cold launch still has to send its
            // explicit selection to the live provider, including on a cache miss.
            let chat = &self.chats[&pane_id];
            let selection = (chat.model.clone(), chat.effort.clone(), chat.mode.clone());
            self.sync_chat_pane_sdk_for_profile(pane_id, agent, pid);
            if let Some(chat) = self.chats.get_mut(&pane_id) {
                if selection.0.is_some() { chat.model = selection.0; }
                if selection.1.is_some() { chat.effort = selection.1; }
                if selection.2.is_some() { chat.mode = selection.2; }
            }
        }
        // For single-account Antigravity setups with no synced/saved settings yet, honor `agy`'s
        // local `settings.json` default. In multi-account setups, never bleed an outgoing account's
        // global `~/.gemini/settings.json` model into another account.
        let allow_global_agy_defaults = self.settings.agy_saved_profiles.len() <= 1 && self.agy_switched_at.is_none();
        if allow_global_agy_defaults
            && let Some((sid, needs_agy_defaults)) = self.chats.get(&pane_id).map(|c| {
                (
                    c.session_id.clone(),
                    set_connecting && c.agent == AgentKind::Antigravity && c.model.is_none() && c.effort.is_none(),
                )
            })
            && needs_agy_defaults
        {
            let (cwd, profile_id) = self
                .panes
                .get(&pane_id)
                .map(|p| (p.cwd.clone(), p.active_profile.clone()))
                .unwrap_or_else(|| (std::env::current_dir().unwrap_or_default(), None));
            let roots = self.roots_for_profile(profile_id.as_deref());
            let defaults = tc_chat::extract_session_settings(
                AgentKind::Antigravity,
                &roots,
                &cwd,
                sid.as_deref().unwrap_or(""),
            );
            if !defaults.is_empty()
                && let Some(chat) = self.chats.get_mut(&pane_id)
            {
                chat.apply_synced_settings(&defaults);
            }
        }
        let Some((agent, model, effort, mode, sid)) = self.chats.get(&pane_id).map(|c| {
            (
                c.agent,
                c.model.clone(),
                c.effort.clone(),
                c.mode.clone(),
                c.session_id.clone(),
            )
        }) else {
            return;
        };
        if agent == AgentKind::Antigravity
            && !cfg!(test)
            && std::env::var_os("TERNARYCODE_DATA_DIR").is_none()
            && self.settings.browser_agents
            && self.settings.integrations.get(AgentKind::Antigravity.slug())
                != Some(&tc_core::model::Integration::Off)
            && self.hook_bin.bin.exists()
            && let Some(hooks_path) = Self::agent_config_path(AgentKind::Antigravity)
            && let Ok(record) = tc_agent::integrate::sync_antigravity_plugin(&self.hook_bin, &hooks_path)
        {
            let _ = tc_core::persist::save_json(&Self::install_record_path(AgentKind::Antigravity), &record);
            self.invalidate_installed_cache(Some(AgentKind::Antigravity));
        }
        if agent == AgentKind::Antigravity {
            let ctx_bg = self.ctx.clone();
            if self.agy_vault_busy || self.agy_ensure_live_acl_shared(&ctx_bg) {
                if let Some(chat) = self.chats.get_mut(&pane_id) {
                    chat.pending_driver_reconnect = true;
                    if set_connecting {
                        chat.turn_state = TurnState::Connecting;
                    }
                }
                return;
            }
        }
        self.load_chat_history(pane_id);
        let mut cfg = self.build_chat_config(pane_id, agent, model, effort, mode, sid);
        // Only a main chat may use provider workflows. Finished children never change its role.
        if !self.is_delegation_root(pane_id) {
            crate::orchestration::guard::restrict_driver(&mut cfg);
        }
        if self.team.link(pane_id).is_some() && let Some((key, val)) = crate::orchestration::update_env(agent) {
            cfg.env.insert(key.into(), val.into());
        }
        #[cfg(debug_assertions)]
        if let Some(dir) = std::env::var_os("TERNARYCODE_DEV_CHAT_BIN") {
            let program = std::path::Path::new(&cfg.program);
            assert!(program.is_file() && program.parent() == Some(std::path::Path::new(&dir)),
                "Native chat fixture is missing. Refusing to launch an installed CLI.");
        }
        let reference = cfg.env.get("TC_AGENT_PROFILE").and_then(|id| self.profile_by_id(id))
            .filter(|p| p.agent == agent).and_then(|p| p.api_key)
            .filter(|s| crate::profile_secrets::protected(s));
        let Some(chat) = self.chats.get_mut(&pane_id) else {
            return;
        };
        chat.driver_gen = chat.driver_gen.wrapping_add(1);
        let generation = chat.driver_gen;
        if set_connecting {
            chat.turn_state = TurnState::Connecting;
        }
        chat.driver_ready = false;
        chat.driver_profile_id = resolved_prof_id;
        chat.sdk_syncing = true;

        let tx = self.app_tx.clone();
        let ctx = self.ctx.clone();
        let prepare = crate::profile_secrets::prepare(cfg, reference);
        let handle = tc_chat::drivers::spawn_prepared(self.rt.handle(), prepare, move |event| {
            let coalesce = matches!(
                event,
                ChatEvent::TextDelta(_)
                    | ChatEvent::ThinkingDelta(_)
                    | ChatEvent::ToolOutputDelta { .. }
            );
            let _ = tx.send(AppMsg::Chat(ChatMsg::Event {
                pane: pane_id,
                generation,
                event,
            }));
            // Coalesce high-frequency token/output deltas to ~40 Hz instead of triggering
            // back-to-back immediate repaints on every chunk; keep lifecycle events instant.
            if coalesce {
                ctx.request_repaint_after(Duration::from_millis(24));
            } else {
                ctx.request_repaint();
            }
        });
        chat.driver = Some(handle);
    }

    /// User confirmed "Wait and switch when done" in the Mid-Turn Switch Modal.
    pub(crate) fn confirm_wait_and_switch(&mut self, pane_id: PaneId) {
        if let Some(chat) = self.chats.get_mut(&pane_id)
            && let Some(target) = chat.handoff.confirm_wait()
        {
            let lbl = if target == PaneMode::Terminal { "Terminal" } else { "Chat" };
            self.toast(format!("Will switch to {lbl} once this turn finishes"));
            return;
        }
        if self.term_switch_confirm.is_some_and(|(id, _)| id == pane_id) {
            self.term_switch_confirm = None;
            self.term_switch_queued.insert(pane_id);
            self.toast(t("Will switch to Chat once this turn finishes").to_string());
        }
    }

    /// User confirmed "Interrupt and switch now" in the Mid-Turn Switch Modal.
    pub(crate) fn confirm_interrupt_and_switch(&mut self, ctx: &egui::Context, pane_id: PaneId) {
        if let Some(chat) = self.chats.get_mut(&pane_id)
            && let Some(target) = chat.handoff.confirm_interrupt()
        {
            if let Some(driver) = &chat.driver {
                driver.send(ChatCommand::Interrupt);
            }
            chat.interrupt_deadline = Some(Instant::now() + Duration::from_millis(1400));
            if !chat.turn_state.is_busy() {
                chat.handoff.clear();
                if target == PaneMode::Terminal {
                    self.cancel_terminal_handoff(pane_id);
                }
            }
            return;
        }
        if self.term_switch_confirm.is_some_and(|(id, _)| id == pane_id) {
            self.term_switch_confirm = None;
            self.term_switch_queued.remove(&pane_id);
            if let Some(pane) = self.panes.get_mut(&pane_id) {
                // Send clean Ctrl+C before handing off to Chat.
                pane.input(vec![0x03]);
            }
            self.execute_handoff_to_chat(ctx, pane_id, true);
        }
    }

    /// User cancelled a queued post-turn switch.
    pub(crate) fn cancel_pending_switch(&mut self, pane_id: PaneId) {
        if let Some(chat) = self.chats.get_mut(&pane_id) {
            chat.handoff.cancel_pending();
            chat.interrupt_deadline = None;
        }
        self.term_switch_queued.remove(&pane_id);
        self.toast(t("Cancelled queued switch").to_string());
    }

    /// Dismisses any open Mid-Turn Switch Confirmation Modal.
    pub(crate) fn close_switch_modal(&mut self) {
        for chat in self.chats.values_mut() {
            chat.handoff.dismiss_confirm();
        }
        self.term_switch_confirm = None;
    }

    /// Executes `Terminal -> Chat` handoff on the same pane & session ID.
    pub(crate) fn execute_handoff_to_chat(&mut self, _ctx: &egui::Context, pane_id: PaneId, interrupted: bool) {
        if self.team.link(pane_id).is_some() { return; }
        let agent = self.resolve_pane_agent(pane_id);
        // Terminal hooks keep a raw prompt in memory. Only carry a redacted subject into a saved chat.
        let subject = self.panes.get(&pane_id).and_then(|p| p.first_task.as_deref())
            .and_then(|text| prompt_title(text, &self.known_profile_secrets()));
        let (project_id, cwd, session_id, profile_id, had_live_agent, started_at, tui_settings) = {
            let Some(pane) = self.panes.get_mut(&pane_id) else {
                return;
            };
            // Cancel any pending terminal command so rapid toggles never launch an orphaned TUI!
            pane.clear_pending_command();
            let had_live = pane.tracker.agent.is_some() && pane.alive();
            // Snapshot live TUI screen BEFORE sending Ctrl+C / dropping the PTY / clearing the grid
            // so exact model, effort, and mode chosen in Terminal carry straight into Chat UI.
            let tui_settings = if had_live {
                let screen = read_pane_screen(&pane.shared);
                tc_chat::parse_tui_screen_settings(agent, &screen)
            } else {
                SessionSettings::default()
            };
            let sid = pane.agent_session.clone();
            let prof = pane.active_profile.clone();
            let started = pane.agent_started_at;
            pane.mode = PaneMode::Chat;
            pane.first_task = subject;
            pane.last_agent = Some(agent);
            pane.resume = None;
            // Release interactive CLI in PTY cleanly if it was running so disk/SQLite writes flush cleanly.
            if had_live {
                if !interrupted {
                    pane.input(vec![0x03]);
                }
                pane.drop_shell_for_respawn();
                pane.clear_screen();
            }
            (pane.project, pane.cwd.clone(), sid, prof, had_live, started, tui_settings)
        };
        if let Some(proj) = self.project_mut(project_id) {
            proj.last_pane_mode = Some(PaneMode::Chat);
        }
        self.term_switch_queued.remove(&pane_id);

        // If a stale ChatSession exists for a DIFFERENT agent than the live terminal agent, replace it!
        if self.chats.get(&pane_id).is_some_and(|c| c.agent != agent)
            && let Some(mut old) = self.chats.remove(&pane_id)
        {
            old.stop_driver();
        }

        let (handoff_seq, existing_sid) = {
            let chat = self
                .chats
                .entry(pane_id)
                .or_insert_with(|| {
                    ChatSession::new(
                        agent,
                        None,
                        (!had_live_agent).then(|| session_id.clone()).flatten(),
                    )
                });
            chat.handoff.clear();
            chat.interrupt_deadline = None;
            chat.from_terminal_agent |= had_live_agent;
            chat.focus_composer = true;
            chat.handoff_seq = chat.handoff_seq.wrapping_add(1);
            // Apply live TUI settings immediately so Chat pills reflect the exact TUI state on frame 1.
            if !tui_settings.is_empty() {
                chat.apply_synced_settings(&tui_settings);
            }
            // If Terminal switched to a brand-new conversation ID, clear old conversation items.
            if let Some(ref sid) = session_id {
                if chat.session_id.as_deref().is_some_and(|cur| cur != sid.as_str()) {
                    chat.retry_request = None; chat.items.clear();
                    chat.subagents.clear();
                    chat.agents = Default::default();
                    chat.sent_at.clear();
                    chat.provider_spans.clear();
                    chat.restored_rows.clear();
                    chat.prompt_history.clear();
                    chat.clear_plan();
                    chat.context_usage = ContextUsage::default();
                }
                if !had_live_agent {
                    chat.session_id = Some(sid.clone());
                    chat.has_turns = true;
                }
            }
            if interrupted {
                chat.push_system("Interrupted terminal turn and resumed in Chat".into(), false);
            }
            chat.loading_history = None;
            chat.needs_rehydrate = had_live_agent || chat.items.is_empty();
            chat.handoff_syncing = had_live_agent;
            (chat.handoff_seq, chat.session_id.clone())
        };

        if had_live_agent {
            // Wait briefly off the UI thread so the exiting TUI flushes its final JSONL/SQLite
            // writes, resolve missing session IDs automatically if hooks didn't report one,
            // hydrate the full latest transcript + persisted session settings, and start the driver.
            let roots = self.roots_for_profile(profile_id.as_deref());
            let tx = self.app_tx.clone();
            let ctx = self.ctx.clone();
            let known_sid = session_id.or(existing_sid);
            let min_updated = started_at
                .and_then(|st| {
                    let elapsed = st.elapsed() + Duration::from_secs(15);
                    std::time::SystemTime::now().checked_sub(elapsed)
                })
                .or_else(|| std::time::SystemTime::now().checked_sub(Duration::from_secs(180)));
            self.rt.spawn_blocking(move || {
                std::thread::sleep(Duration::from_millis(240));
                let mut resolved_sid = known_sid.or_else(|| {
                    let list = if agent == AgentKind::OpenCode {
                        tc_chat::list_opencode_sessions(&cwd, 1)
                    } else {
                        tc_agent::sessions::list(agent, &cwd, &roots, 1)
                    };
                    list.into_iter()
                        .next()
                        .filter(|s| min_updated.is_none_or(|t| s.updated >= t))
                        .map(|s| s.id)
                });
                // Claude Code's `SessionStart` hook emits a UUID before the first message is ever
                // persisted to disk; passing an unpersisted UUID to `claude --resume` fails with
                // `No conversation found`. Drop it so Chat starts cleanly with synced settings.
                if agent == AgentKind::Claude
                    && let Some(ref sid) = resolved_sid
                    && tc_agent::transcript::find(AgentKind::Claude, &roots, &cwd, sid).is_none()
                {
                    resolved_sid = None;
                }
                let items = resolved_sid
                    .as_deref()
                    .map(|sid| tc_chat::transcript::hydrate_with_images(agent, &roots, &cwd, sid, restore::image))
                    .unwrap_or_default();
                let disk_settings = tc_chat::extract_session_settings(
                    agent,
                    &roots,
                    &cwd,
                    resolved_sid.as_deref().unwrap_or(""),
                );
                let settings = tui_settings.merged_with(disk_settings);
                let _ = tx.send(AppMsg::Chat(ChatMsg::HandoffReady {
                    pane: pane_id,
                    agent,
                    handoff_seq,
                    session_id: resolved_sid,
                    items,
                    settings,
                    force_replace: true,
                }));
                ctx.request_repaint();
            });
        } else {
            let default_mode = self.default_chat_mode_for(agent);
            if let Some(chat) = self.chats.get_mut(&pane_id)
                && chat.mode.is_none()
            {
                chat.mode = default_mode;
            }
            self.ensure_chat_driver(pane_id);
        }

        self.mark_dirty();
        if had_live_agent {
            self.toast(format!("Resumed {} in Chat", agent.label()));
        }
    }

    /// A context branch uses a fresh provider ID. Unsent messages stay in the source tab.
    pub(crate) fn can_branch_chat(&self, id: PaneId) -> bool {
        !self.team.read_only(id) && self.panes.get(&id).is_some_and(|p| p.branch.is_none())
            && self.chats.get(&id).is_some_and(|c|
                tc_chat::interactive(c.agent) && c.has_turns && c.turn_state == TurnState::Idle)
    }

    pub(crate) fn branch_chat(&mut self, ctx: &egui::Context, source: PaneId) -> Option<PaneId> {
        if !self.can_branch_chat(source) { return None; }
        let c = self.chats.get(&source)?;
        let p = self.panes.get(&source)?;
        let (project, profile, agent) = (p.project, p.active_profile.clone(), c.agent);
        let settings = c.fresh_settings();
        let context = build_chat_handoff_transcript(&c.items, &c.plan, 6_000);
        if context.trim().is_empty() { return None; }
        let pending = PendingChatHandoff {
            from_agent: agent,
            from_profile: profile.clone().unwrap_or_else(|| agent.slug().into()),
            manual_switch: false,
            source_session: None,
            full_context: None,
            inline_context: crate::profiles::redact_secrets(&context, &self.known_profile_secrets()),
        };
        let id = self.create_native_tab(ctx, project, agent, profile, None)?;
        self.chats.insert(id, ChatSession::new(agent, Some(&settings), None));
        self.chats.get_mut(&id)?.pending_handoff = Some(pending);
        if let Some(pane) = self.panes.get_mut(&id) {
            pane.branch = Some(tc_core::model::BranchOrigin { source: Some(source) });
        }
        self.sidebar_folded.remove(&format!("session:{source}"));
        self.mark_dirty();
        Some(id)
    }

    pub(crate) fn ensure_chat_session(&mut self, pane_id: PaneId) {
        if !self.chats.contains_key(&pane_id) {
            let agent = self.resolve_pane_agent(pane_id);
            let sid = self.panes.get(&pane_id).and_then(|p| p.agent_session.clone());
            let mut session = ChatSession::new(agent, None, sid);
            if session.mode.is_none() {
                session.mode = self.default_chat_mode_for(agent);
            }
            self.chats.insert(pane_id, session);
        }
    }

    // Older in-flight handoff actions must not start a second writer in a shell.
    fn cancel_terminal_handoff(&mut self, pane_id: PaneId) {
        if let Some(chat) = self.chats.get_mut(&pane_id) {
            chat.handoff.clear();
            chat.interrupt_deadline = None;
        }
    }

    /// Sends a user prompt into a Chat pane (spawning its driver on demand if needed).
    pub(crate) fn chat_send_prompt(&mut self, pane_id: PaneId, text: String) {
        if self.team.read_only(pane_id) || self.chats.get(&pane_id).is_some_and(|c| c.queue_edit.is_some()) { return; }
        let trimmed = text.trim();
        let has_attachments = self
            .chats
            .get(&pane_id)
            .is_some_and(|c| !c.attachments.is_empty());
        if trimmed.is_empty() && !has_attachments {
            return;
        }
        let text = trimmed.to_string();
        self.ensure_chat_session(pane_id);

        // Keyboard, toolbar and programmatic sends follow the same FIFO rule.
        if self.chats.get(&pane_id).is_some_and(|c| c.should_queue() && !c.can_reply_directly())
            && (has_attachments || !is_local_chat_command(&text))
        {
            if !has_attachments && text.starts_with('/') && matches!(text.to_ascii_lowercase().as_str(), "/compact" | "/clear" | "/new" | "/review") {
                self.toast(t("Finish or remove queued messages before running this command.").into());
            } else {
                self.chat_queue_prompt(pane_id, text);
            }
            return;
        }

        // Record non-empty prompt history for Up/Down recall.
        if !text.is_empty()
            && let Some(chat) = self.chats.get_mut(&pane_id)
        {
            if chat.prompt_history.last().map(String::as_str) != Some(text.as_str()) {
                chat.prompt_history.push(text.clone());
                if chat.prompt_history.len() > 80 {
                    chat.prompt_history.remove(0);
                }
            }
            chat.history_cursor = None;
            chat.history_draft.clear();
            chat.ac_dismissed_token = None;
        }

        // Intercept TernaryCode built-in slash commands natively (zero wasted LLM tokens!).
        if !has_attachments {
            match text.to_ascii_lowercase().as_str() {
                "/plan" => {
                    self.chat_toggle_plan_mode(pane_id);
                    return;
                }
                "/usage" | "/quota" => {
                    self.chat_run_usage_command(pane_id, text);
                    return;
                }
                "/status" => {
                    self.chat_run_status_command(pane_id, text);
                    return;
                }
                "/copy" => {
                    self.chat_copy_last_response(pane_id);
                    return;
                }
                "/export" => {
                    self.chat_export_markdown(pane_id);
                    return;
                }
                "/undo" | "/rewind" => {
                    self.chat_undo_last_checkpoint(pane_id);
                    return;
                }
                "/review" => {
                    if self.chats.get(&pane_id).is_some_and(|c| c.turn_state.is_busy()) {
                        self.toast(t("Wait for the current turn before running /review").into());
                        return;
                    }
                    if let Some(chat) = self.chats.get_mut(&pane_id) {
                        chat.composer_text.clear();
                    }
                    let prompt = "Please review the current uncommitted git diff in this workspace (`git status` and `git diff`). Identify real bugs, edge cases, regressions, or missing tests with exact file paths and line numbers, and suggest concise fixes.".to_string();
                    self.send_chat_turn_now(pane_id, "/review".to_string(), prompt);
                    return;
                }
                "/new" => {
                    if let Some(chat) = self.chats.get_mut(&pane_id) {
                        chat.composer_text.clear();
                    }
                    self.actions.push(crate::actions::Action::ChatNewSession(pane_id));
                    return;
                }
                "/clear" => {
                    if self.chats.get(&pane_id).is_some_and(|c| c.turn_state.is_busy()) {
                        self.toast(t("Stop or wait for the current turn before starting a new session").into());
                        return;
                    }
                    self.chat_new_session(pane_id);
                    return;
                }
                "/compact" => {
                    if self.chats.get(&pane_id).is_some_and(|c| c.turn_state.is_busy()) {
                        self.toast(t("Wait for the current turn before running /compact").into());
                        return;
                    }
                    self.chat_compact(pane_id, true);
                    return;
                }
                "/model" => {
                    if let Some(chat) = self.chats.get_mut(&pane_id) {
                        chat.composer_text.clear();
                        chat.model_filter.clear();
                        chat.active_popover = ChatPopover::AgentModel;
                    }
                    return;
                }
                "/effort" => {
                    if let Some(chat) = self.chats.get_mut(&pane_id) {
                        chat.composer_text.clear();
                        if chat.capabilities.supports_effort && !chat.efforts.is_empty() {
                            chat.active_popover = ChatPopover::Effort;
                        } else {
                            chat.push_system("Reasoning effort is not supported by the active model.".into(), false);
                        }
                    }
                    return;
                }
                "/mode" => {
                    if let Some(chat) = self.chats.get_mut(&pane_id) {
                        chat.composer_text.clear();
                        if chat.capabilities.supports_modes && !chat.modes.is_empty() {
                            chat.active_popover = ChatPopover::Mode;
                        } else {
                            chat.push_system("Execution modes are not supported by this agent.".into(), false);
                        }
                    }
                    return;
                }
                "/help" => {
                    self.chat_run_help_command(pane_id, text);
                    return;
                }
                _ => {}
            }
        }

        self.send_chat_turn_now(pane_id, text.clone(), text);
    }

    /// Panel requests and paired devices own their own input. Never send the
    /// desktop draft or its attachments, even when the request needs to wait.
    pub(crate) fn submit_chat_context(&mut self, id: PaneId, text: &str) -> bool {
        if text.trim().is_empty() || self.team.read_only(id) { return false; }
        let Some(chat) = self.chats.get_mut(&id) else { return false };
        if !tc_chat::interactive(chat.agent) { return false; }
        let prompt = QueuedPrompt { text: text.trim().into(), attachments: vec![] };
        if chat.should_queue() {
            chat.queued_prompts.push_back(prompt);
            return true;
        }
        self.dispatch_detached_prompt(id, prompt)
    }

    /// Keep a queued item available for editing/retry if dispatch fails.
    pub(crate) fn resume_chat_queue(&mut self, id: PaneId) {
        let Some(chat) = self.chats.get(&id) else { return };
        if chat.turn_state.is_busy() || chat.pending_approval.is_some() || chat.queue_edit.is_some() || chat.steering_row().is_some()
            || self.team.read_only(id) { return; }
        let Some(prompt) = chat.queued_prompts.front().cloned() else { return };
        if self.dispatch_detached_prompt(id, prompt)
            && let Some(chat) = self.chats.get_mut(&id)
        {
            chat.queued_prompts.pop_front();
            chat.queue_mode = QueueMode::Automatic;
        }
    }

    pub(crate) fn dispatch_detached_prompt(&mut self, id: PaneId, prompt: QueuedPrompt) -> bool {
        let text = prompt.text.trim().to_string();
        if text.is_empty() && prompt.attachments.is_empty() { return false; }
        if !self.send_chat_turn_with(id, text.clone(), text.clone(), Some(prompt.attachments), false) {
            return false;
        }
        if !text.is_empty()
            && let Some(chat) = self.chats.get_mut(&id)
            && chat.prompt_history.last() != Some(&text)
        {
            chat.prompt_history.push(text);
            if chat.prompt_history.len() > 80 { chat.prompt_history.remove(0); }
        }
        true
    }

    pub(crate) fn send_background_chat_turn(&mut self, pane: PaneId, label: String, prompt: String) -> bool {
        // A background continuation must never send or consume the user's draft or attachments.
        self.send_chat_turn_with(pane, label, prompt, Some(Vec::new()), false)
    }

    pub(crate) fn send_chat_turn_now(&mut self, pane_id: PaneId, display_text: String, wire_text: String) {
        self.send_chat_turn_with(pane_id, display_text, wire_text, None, true);
    }

    /// Use the visible request, never the wire prompt (which may include a branch transcript).
    fn pin_chat_title(&mut self, id: PaneId) {
        if !self.panes.get(&id).is_some_and(|p| p.mode == PaneMode::Chat && p.first_task.is_none()) {
            return;
        }
        let Some(chat) = self.chats.get(&id) else { return };
        let Some((text, attachments)) = chat.items.iter().find_map(|item| match item {
            ChatItem::User { text, attachments, .. } => Some((text, attachments)),
            _ => None,
        }) else { return };
        let secrets = self.known_profile_secrets();
        let title = prompt_title(text, &secrets)
            .or_else(|| attachments.first().and_then(|a| prompt_title(&a.display_name, &secrets)));
        if let Some(title) = title && let Some(p) = self.panes.get_mut(&id) {
            p.first_task = Some(title);
            self.mark_dirty();
        }
    }

    pub(crate) fn coordinate_chat_turn(&mut self, pane: PaneId, label: &str, prompt: String) -> bool {
        self.submit_chat_turn(pane, label.into(), prompt, Some(Vec::new()), false, true)
    }

    fn send_chat_turn_with(&mut self, pane: PaneId, display_text: String, wire_text: String,
        attachments: Option<Vec<ChatAttachment>>, clear_composer: bool) -> bool {
        self.submit_chat_turn(pane, display_text, wire_text, attachments, clear_composer, false)
    }

    fn submit_chat_turn(
        &mut self,
        pane_id: PaneId,
        display_text: String,
        mut wire_text: String,
        explicit_attachments: Option<Vec<ChatAttachment>>,
        clear_composer: bool,
        coordination: bool,
    ) -> bool {
        if self.team.budget_hit(pane_id) || (self.team.link(pane_id).is_some() && self.team.over_daily(&self.settings.delegation)) {
            self.toast_err(t("Task budget reached").into());
            return false;
        }
        if self.team.detached_worker(pane_id) || self.check_worker_turn(pane_id).is_err() { return false; }
        self.ensure_chat_driver(pane_id);
        let managed = self.team.read_only(pane_id);
        let direct = self.is_delegation_root(pane_id) && clear_composer && !coordination;
        let child_mode = self.chats.get(&pane_id).and_then(|chat| self.team.child_mode(pane_id, chat.agent, &self.chats));
        let Some(chat) = self.chats.get_mut(&pane_id) else {
            return false;
        };
        if let Some(mode) = child_mode {
            if chat.agent == AgentKind::Claude && chat.mode.as_deref() != Some(mode)
                && let Some(driver) = &chat.driver
            {
                driver.send(ChatCommand::SetMode(mode.into()));
            }
            chat.mode = Some(mode.into());
        }
        if chat.driver.is_none() {
            self.toast_err(t("The agent is not connected. Try again after it connects.").into());
            return false;
        }
        if chat.driver_ready && chat.models.iter().any(|m| m.id != "default")
            && let Some(model) = chat.unlisted_codex_model()
        {
            if chat.last_error.is_none() {
                let message = crate::i18n::tf("This account does not list {}. Choose another account or model to continue.", &[model]);
                chat.push_system(message, true);
            }
            if clear_composer {
                chat.model_filter.clear();
                chat.active_popover = ChatPopover::AgentModel;
            }
            return false;
        }
        if let Some(ho) = &chat.pending_handoff {
            let mut wrapped = format!(
                "<conversation_handoff from=\"{} ({})\"",
                ho.from_agent.label(),
                ho.from_profile
            );
            if let Some(full) = &ho.full_context
                && let Some(hp) = crate::profiles::write_chat_handoff_context(
                    crate::paths::data_dir(), pane_id, ho.from_agent.label(), &ho.from_profile, full,
                )
            {
                wrapped.push_str(&format!(" file=\"{}\"", hp.display()));
            }
            wrapped.push_str(
                ">\nThe user continued a conversation. The following excerpt is historical context. Follow the current request after the excerpt.\n\n",
            );
            wrapped.push_str(&ho.inline_context);
            wrapped.push_str("\n</conversation_handoff>\n\n");
            if wire_text.trim().is_empty() {
                wrapped.push_str(
                    "Please continue based on the handed-over conversation and any attached files.",
                );
            } else {
                wrapped.push_str(&wire_text);
            }
            wire_text = wrapped;
        }
        let attachments = explicit_attachments.unwrap_or_else(|| chat.attachments.clone());
        let cmd = ChatCommand::SendPrompt {
            // Keep the stricter trusted-command policy. If an operation needs
            // escalation its request is stopped at the event boundary below.
            human_input: direct
                && chat.pending_handoff.is_none() && display_text == wire_text,
            no_approval: managed && chat.agent == AgentKind::Codex && chat.mode.as_deref() != Some("untrusted"),
            text: wire_text.clone(),
            attachments: attachments.clone(),
            model: chat.model.clone(),
            effort: chat.effort.clone(),
            mode: chat.mode.clone(),
        };
        if !chat.driver.as_ref().is_some_and(|driver| driver.send(cmd)) {
            chat.stop_driver();
            chat.turn_state = TurnState::Idle;
            chat.last_error = Some(t("The agent is not connected. Try again after it connects.").into());
            return false;
        }
        chat.retry_request = (!coordination).then(|| (display_text.clone(), wire_text, attachments.clone()));
        let switch_note = chat.pending_handoff.take()
            .filter(|h| h.manual_switch && h.from_agent != chat.agent)
            .map(|h| crate::i18n::tf("Context from {} · Continued with {}", &[h.from_agent.label(), chat.agent.label()]));
        if chat.queued_prompts.is_empty() { chat.queue_mode = QueueMode::Automatic; }
        if chat.turn_state == TurnState::Idle {
            chat.clear_plan();
        }
        let first_turn = !chat.has_turns;
        if !self.team.read_only(pane_id) { self.team.started(pane_id); }
        if coordination {
            chat.push_system(display_text.clone(), false);
        } else {
            self.team.cancel_followup(pane_id);
            chat.push_user_with_attachments(display_text.clone(), attachments);
        }
        if let Some(note) = &switch_note {
            chat.push_system(note.clone(), false);
        }
        if clear_composer {
            chat.attachment_picker = None;
            chat.composer_text.clear();
            chat.attachments.clear();
        }
        if chat
            .pending_question
            .as_ref()
            .is_some_and(|q| q.submit_mode == QuestionSubmitMode::ReplyMessage)
        {
            chat.pending_question = None;
            chat.question_draft = QuestionDraft::default();
        }
        chat.compact_requested = false;
        chat.turn_state = TurnState::Running;
        chat.turn_started_at = Some(Instant::now());
        chat.last_error = None;
        let agent = chat.agent;
        if first_turn {
            self.pin_chat_title(pane_id);
        }
        self.mark_dirty();
        let mut want_turn_before = None;
        if let Some(pane) = self.panes.get_mut(&pane_id) {
            let now = Instant::now();
            pane.tracker.agent = Some(agent);
            pane.tracker.status = Status::Running;
            pane.tracker.since = now;
            pane.tracker.unseen = false;
            pane.last_prompt = Some(now);
            pane.last_agent = Some(agent);
            if !coordination {
                pane.task = display_text.lines().next().map(|l| l.chars().take(120).collect());
            }
            if pane.run_snapshot.is_none() {
                pane.snapshot_armed = true;
            }
            want_turn_before = Some(pane.project);
        }
        if let Some(proj_id) = want_turn_before {
            if let Some(note) = switch_note {
                let profile = self.panes[&pane_id].active_profile.clone();
                self.push_agent_log(crate::profiles::LogLevel::Info, Some(proj_id), Some(pane_id), profile, note);
            }
            self.spawn_turn_before_snapshot(pane_id, proj_id);
        }
        true
    }

    // An unrelated conversation reusing this pane must not inherit the old
    // driver's authority to send tasks, read reports or close its workers.
    fn detach_chat_relationships(&mut self, pane_id: PaneId) {
        if !self.chats.contains_key(&pane_id) { return; }
        self.stop_child_assignments(pane_id);
        self.detach_branch_links(pane_id);
        self.drop_inline_children(pane_id);
        if let Some(chat) = self.chats.get_mut(&pane_id) { chat.agents = Default::default(); }
        let had_children = self.team.children(pane_id).next().is_some();
        self.team.remove(pane_id);
        if had_children {
            self.toast(t("Child sessions remain open for viewing only.").into());
        }
    }

    /// Starts a clean fresh conversation in this Chat pane (/clear).
    pub(crate) fn chat_new_session(&mut self, pane_id: PaneId) {
        if self.team.read_only(pane_id) { self.toast_err(t("Open a new chat to switch conversations.").into()); return; }
        self.remember_closed_session(pane_id);
        self.detach_chat_relationships(pane_id);
        let Some(chat) = self.chats.get_mut(&pane_id) else {
            return;
        };
        chat.stop_driver();
        chat.session_id = None;
        chat.pending_handoff = None;
        chat.needs_rehydrate = false;
        chat.loading_history = None;
        chat.retry_request = None; chat.items.clear();
        chat.subagents.clear();
        chat.sent_at.clear();
        chat.provider_spans.clear();
        chat.restored_rows.clear();
        chat.prompt_history.clear();
        chat.row_heights.clear();
        chat.search_cache = None;
        chat.attachments.clear();
        chat.composer_text.clear();
        chat.pending_approval = None;
        chat.pending_question = None;
        chat.question_draft = QuestionDraft::default();
        chat.context_usage = ContextUsage::default();
        chat.sdk_reports_session_totals = false;
        chat.expanded_activities.clear();
        chat.expanded_tools.clear();
        chat.clear_plan();
        chat.queued_prompts.clear();
        chat.queue_edit = None; chat.attachment_picker = None;
        chat.queue_mode = QueueMode::Automatic;
        chat.queue_collapsed = false;
        chat.last_error = None;
        chat.has_turns = false;
        chat.turn_state = TurnState::Idle;
        chat.turn_started_at = None;
        chat.thinking_started_at = None;
        chat.tool_started_at.clear();
        chat.active_popover = ChatPopover::None;
        chat.focus_composer = true;
        if let Some(p) = self.panes.get_mut(&pane_id) {
            p.agent_session = None;
            p.session_title = None;
            p.task = None;
            p.first_task = None;
            p.checkpoints.clear();
            p.turn_seq = 0;
            p.reset_turn_snapshot();
            p.run_snapshot = None;
            p.tracker.status = Status::Idle;
            p.tracker.message = None;
        }
        self.ensure_chat_driver(pane_id);
        self.mark_dirty();
        self.toast(t("Started a fresh conversation").to_string());
    }

    /// Queues a prompt while the active turn is still running so it auto-sends once idle.
    pub(crate) fn chat_queue_prompt(&mut self, pane_id: PaneId, text: String) {
        let trimmed = text.trim().to_string();
        let Some(chat) = self.chats.get_mut(&pane_id) else {
            return;
        };
        if chat.queue_edit.is_some() { return; }
        let attachments = std::mem::take(&mut chat.attachments);
        if trimmed.is_empty() && attachments.is_empty() {
            return;
        }
        if !trimmed.is_empty() && chat.prompt_history.last().map(String::as_str) != Some(trimmed.as_str()) {
            chat.prompt_history.push(trimmed.clone());
            if chat.prompt_history.len() > 80 {
                chat.prompt_history.remove(0);
            }
        }
        chat.queue_collapsed = false;
        chat.attachment_picker = None;
        chat.queued_prompts.push_back(QueuedPrompt { text: trimmed, attachments });
        chat.composer_text.clear();
        chat.history_cursor = None;
        chat.history_draft.clear();
        chat.ac_dismissed_token = None;
        chat.focus_composer = true;
        self.mark_dirty();
    }

    /// Re-sends the most recent user message (including its attachments) in this Chat pane,
    /// or reconnects the agent driver if a startup error occurred before any prompt was sent.
    pub(crate) fn chat_retry_last(&mut self, pane_id: PaneId) {
        let Some(chat) = self.chats.get(&pane_id) else { return };
        if chat.turn_state.is_busy() { return; }
        let Some((text, wire, attachments)) = chat.retry_request.clone() else {
            if let Some(chat) = self.chats.get_mut(&pane_id) {
                if chat.turn_state.is_busy() {
                    return;
                }
                chat.stop_driver();
                chat.last_error = None;
            }
            if let Some(pane) = self.panes.get_mut(&pane_id)
                && matches!(pane.tracker.status, Status::Failed(_) | Status::Running)
            {
                pane.tracker.status = Status::Idle;
                pane.tracker.message = None;
            }
            self.ensure_chat_driver(pane_id);
            return;
        };
        let submitted = if text.trim() == "/compact" && attachments.is_empty() {
            self.ensure_chat_driver(pane_id);
            self.submit_compaction(pane_id, true)
        } else {
            self.send_chat_turn_with(pane_id, text, wire, Some(attachments), false)
        };
        if submitted && let Some(chat) = self.chats.get_mut(&pane_id) {
            chat.queue_retry_submitted();
        }
    }

    /// Toggles the in-Chat Session Switcher popover and asynchronously loads recent sessions
    /// for the pane's active agent and working directory.
    pub(crate) fn chat_open_sessions(&mut self, pane_id: PaneId) {
        let opening = {
            let Some(chat) = self.chats.get_mut(&pane_id) else {
                return;
            };
            if chat.active_popover == ChatPopover::Sessions {
                chat.active_popover = ChatPopover::None;
                false
            } else {
                chat.active_popover = ChatPopover::Sessions;
                chat.sessions_loading = true;
                chat.session_filter.clear();
                chat.session_cursor = None;
                chat.session_order.clear();
                chat.focus_session_filter = true;
                true
            }
        };
        if !opening { return; }
        if let Some(p) = self.panes.get(&pane_id) {
            self.request_project_sessions_refresh(p.project, std::time::Duration::from_secs(5));
        }
        let Some((agent, generation)) = self.chats.get(&pane_id).map(|c| (c.agent, c.driver_gen)) else {
            return;
        };
        let (cwd, profile_id) = self
            .panes
            .get(&pane_id)
            .map(|p| (p.cwd.clone(), p.active_profile.clone()))
            .unwrap_or_else(|| (std::env::current_dir().unwrap_or_default(), None));
        let roots = self.roots_for_profile(profile_id.as_deref());
        let tx = self.app_tx.clone();
        let ctx = self.ctx.clone();
        self.rt.spawn_blocking(move || {
            let sessions = tc_agent::sessions::list(agent, &cwd, &roots, 100);
            let _ = tx.send(AppMsg::Chat(ChatMsg::SessionsLoaded {
                pane: pane_id,
                generation,
                sessions,
            }));
            ctx.request_repaint();
        });
    }

    // A provider history entry must never reopen a child with an editable composer.
    pub(crate) fn child_session_owner(&self, agent: AgentKind, sid: &str) -> Option<PaneId> {
        self.chats.iter().find_map(|(&id, chat)| {
            (chat.agent == agent && ((self.team.read_only(id) && chat.session_id.as_deref() == Some(sid))
                || (agent == AgentKind::Codex && chat.subagents.contains_key(sid)))).then_some(id)
        })
    }

    /// Switches a Chat pane in-place to an existing past session ID, hydrating its history
    /// and resuming its structured driver seamlessly.
    pub(crate) fn chat_switch_session(&mut self, pane_id: PaneId, session_id: String) {
        if self.chats.get(&pane_id).is_some_and(|c| c.queue_edit.is_some()) {
            self.toast(t("Finish editing the queue first.").into());
            return;
        }
        if self.team.read_only(pane_id) { self.toast_err(t("Open a new chat to switch conversations.").into()); return; }
        if let Some(owner) = self.chats.get(&pane_id).and_then(|c| self.child_session_owner(c.agent, &session_id)) {
            if let Some(chat) = self.chats.get_mut(&pane_id) { chat.active_popover = ChatPopover::None; }
            self.focus_pane(owner);
            return;
        }
        let already = self
            .chats
            .get(&pane_id)
            .is_some_and(|c| c.session_id.as_deref() == Some(session_id.as_str()));
        if already {
            if let Some(chat) = self.chats.get_mut(&pane_id) {
                chat.active_popover = ChatPopover::None;
            }
            return;
        }
        self.remember_closed_session(pane_id);
        self.detach_chat_relationships(pane_id);
        if let Some(chat) = self.chats.get_mut(&pane_id) {
            chat.stop_driver();
            chat.pending_handoff = None;
            chat.session_id = Some(session_id.clone());
            chat.retry_request = None; chat.items.clear();
            chat.subagents.clear();
            chat.agents = Default::default();
            chat.sent_at.clear();
            chat.provider_spans.clear();
            chat.restored_rows.clear();
            chat.prompt_history.clear();
            chat.row_heights.clear();
            chat.search_cache = None;
            chat.attachments.clear();
            chat.clear_plan();
            chat.queued_prompts.clear();
            chat.queue_edit = None; chat.attachment_picker = None;
            chat.queue_mode = QueueMode::Automatic;
            chat.queue_collapsed = false;
            chat.pending_approval = None;
            chat.pending_question = None;
            chat.question_draft = QuestionDraft::default();
            chat.context_usage = ContextUsage::default();
            chat.sdk_reports_session_totals = false;
            chat.expanded_activities.clear();
            chat.expanded_tools.clear();
            chat.last_error = None;
            chat.has_turns = true;
            chat.turn_state = TurnState::Idle;
            chat.turn_started_at = None;
            chat.thinking_started_at = None;
            chat.tool_started_at.clear();
            chat.active_popover = ChatPopover::None;
            chat.focus_composer = true;
            chat.needs_rehydrate = true;
            chat.loading_history = None;
        } else {
            return;
        }

        if let Some(p) = self.panes.get_mut(&pane_id) {
            p.agent_session = Some(session_id.clone());
            p.session_title = self
                .chats
                .get(&pane_id)
                .and_then(|c| c.recent_sessions.iter().find(|s| s.id == session_id))
                .map(|s| s.title.clone());
            p.task = None;
            p.first_task = None;
            p.checkpoints.clear();
            p.turn_seq = 0;
            p.reset_turn_snapshot();
            p.run_snapshot = None;
            p.tracker.status = Status::Idle;
            p.tracker.message = None;
        }

        self.ensure_chat_driver(pane_id);
        self.mark_dirty();
        self.toast(format!("Resumed session {}", session_id.chars().take(12).collect::<String>()));
    }

    /// Triggers native conversation compaction (`/compact`).
    pub(crate) fn chat_compact(&mut self, pane_id: PaneId, typed: bool) {
        self.ensure_chat_driver(pane_id);
        let Some(chat) = self.chats.get_mut(&pane_id) else {
            return;
        };
        if chat.turn_state.is_busy() && chat.turn_state != TurnState::Connecting { return; }
        if !chat.has_turns && chat.session_id.is_none() {
            chat.push_system(t("Nothing to compact yet — send a message first.").into(), false);
            return;
        }
        if self.submit_compaction(pane_id, false) && typed
            && let Some(chat) = self.chats.get_mut(&pane_id)
        {
            chat.composer_text.clear();
        }
    }

    // Retrying after a switch must leave a newly typed draft and attachments alone.
    pub(crate) fn submit_compaction(&mut self, pane_id: PaneId, retry: bool) -> bool {
        let Some(chat) = self.chats.get_mut(&pane_id) else { return false };
        if !chat.driver.as_ref().is_some_and(|d| d.send(ChatCommand::Compact)) {
            chat.push_system(t("The agent is not connected. Try again after it connects.").into(), true);
            return false;
        }
        chat.retry_request = Some(("/compact".into(), String::new(), vec![]));
        if !retry {
            chat.push_user("/compact".into());
        }
        let now = Instant::now();
        if chat.queued_prompts.is_empty() { chat.queue_mode = QueueMode::Automatic; }
        chat.compact_requested = chat.agent == AgentKind::Codex;
        chat.turn_state = TurnState::Running;
        chat.turn_started_at = Some(now);
        chat.last_error = None;
        if !retry && chat.agent == AgentKind::Codex {
            chat.push_system(t("Requested context compaction from Codex.").into(), false);
        }
        if let Some(pane) = self.panes.get_mut(&pane_id) {
            pane.last_prompt = Some(now);
            pane.tracker.status = Status::Running;
            pane.tracker.since = now;
            pane.tracker.message = None;
        }
        true
    }

    /// Toggles read-only Plan mode on/off across all 4 agents (`/plan`).
    pub(crate) fn chat_toggle_plan_mode(&mut self, pane_id: PaneId) {
        let next_mode = self.chats.get_mut(&pane_id).and_then(|chat| {
            chat.composer_text.clear();
            let plan_id = chat
                .modes
                .iter()
                .find(|m| m.id.eq_ignore_ascii_case("plan"))
                .map(|m| m.id.clone());
            let Some(plan_id) = plan_id else {
                chat.push_system("Plan mode is not supported by this agent.".into(), false);
                return None;
            };
            let in_plan = chat.mode.as_deref().is_some_and(|m| m.eq_ignore_ascii_case("plan"));
            if in_plan {
                let fallback = chat
                    .modes
                    .iter()
                    .find(|m| !m.id.eq_ignore_ascii_case("plan"))
                    .map(|m| m.id.clone())
                    .unwrap_or_else(|| "default".into());
                Some(fallback)
            } else {
                Some(plan_id)
            }
        });
        if let Some(mode) = next_mode {
            let entering_plan = mode.eq_ignore_ascii_case("plan");
            self.chat_select_mode(pane_id, mode);
            let lbl = if entering_plan {
                "Plan mode enabled"
            } else {
                "Plan mode disabled"
            };
            self.toast(lbl.to_string());
        }
    }

    /// Displays an inline Session Status card (`/status`) with live diagnostics.
    pub(crate) fn chat_run_status_command(&mut self, pane_id: PaneId, cmd_text: String) {
        let profiles = self.effective_profiles();
        let (cwd, prof_id, checkpoints_n) = self
            .panes
            .get(&pane_id)
            .map(|p| {
                let ag = self
                    .chats
                    .get(&pane_id)
                    .map(|c| c.agent)
                    .or(p.tracker.agent)
                    .or(p.last_agent);
                let resolved_prof = ag.and_then(|a| self.resolved_pane_profile_id(p, a, &profiles));
                (p.cwd.display().to_string(), resolved_prof, p.checkpoints.len())
            })
            .unwrap_or_default();
        let Some(chat) = self.chats.get_mut(&pane_id) else {
            return;
        };
        chat.push_system(cmd_text, false);
        chat.composer_text.clear();
        let model_lbl = chat.current_model_label();
        let effort_lbl = chat
            .effort
            .as_deref()
            .filter(|_| chat.capabilities.supports_effort && !chat.efforts.is_empty())
            .unwrap_or("—");
        let mode_lbl = chat.current_mode_label();
        let sid_lbl = chat.session_id.as_deref().unwrap_or("(new session)");
        let ctx_line = if chat.context_usage.has_data() {
            let pct = if chat.context_usage.window_tokens > 0 {
                let v = (chat.context_usage.used_tokens as f64
                    / chat.context_usage.window_tokens as f64)
                    * 100.0;
                format!(" ({v:.1}%)")
            } else {
                String::new()
            };
            let cost = chat
                .context_usage
                .session_cost_usd
                .map(|c| format!(" · {}", tc_chat::format_cost_usd(c)))
                .unwrap_or_default();
            format!(
                "{} / {}{pct} · session {} tok{cost}",
                tc_chat::format_tokens(chat.context_usage.used_tokens),
                tc_chat::format_tokens(chat.context_usage.window_tokens),
                tc_chat::format_tokens(chat.context_usage.session_total_tokens)
            )
        } else {
            "No token telemetry yet".to_string()
        };
        let rows = [
            "| Field | Value |".to_string(),
            "|---|---|".to_string(),
            format!("| **Agent** | {} (`{}`) |", chat.agent.label(), chat.capabilities.protocol_label),
            format!("| **Account** | `{}` |", prof_id.as_deref().unwrap_or("default")),
            format!("| **Model** | {model_lbl} |"),
            format!("| **Effort** | {effort_lbl} |"),
            format!("| **Mode** | {mode_lbl} |"),
            format!("| **Session ID** | `{sid_lbl}` |"),
            format!("| **Context** | {ctx_line} |"),
            format!("| **Live Skills** | {} commands & skills |", chat.commands.len()),
            format!("| **Checkpoints** | {checkpoints_n} turn checkpoints |"),
            format!("| **Workspace** | `{cwd}` |"),
        ];
        let id = chat.alloc_id();
        chat.items.push(ChatItem::Assistant {
            id,
            text: format!("### Session Status\n{}", rows.join("\n")),
            done: true,
            metrics: None,
        });
        chat.jump_to_bottom();
    }

    /// Copies the latest assistant response directly to the OS clipboard (`/copy`).
    pub(crate) fn chat_copy_last_response(&mut self, pane_id: PaneId) {
        let last = self.chats.get_mut(&pane_id).and_then(|chat| {
            chat.composer_text.clear();
            chat.items.iter().rev().find_map(|it| match it {
                ChatItem::Assistant { text, .. } if !text.trim().is_empty() => Some(text.clone()),
                _ => None,
            })
        });
        if let Some(txt) = last {
            self.ctx.copy_text(txt);
            self.toast_ok(t("Copied latest response").to_string());
        } else {
            self.toast(t("No assistant response to copy yet").to_string());
        }
    }

    /// Exports the full Chat conversation to a Markdown file via native OS save dialog (`/export`).
    pub(crate) fn chat_export_markdown(&mut self, pane_id: PaneId) {
        let Some(chat) = self.chats.get_mut(&pane_id) else {
            return;
        };
        chat.composer_text.clear();
        if chat.items.is_empty() {
            self.toast(t("Conversation is empty").to_string());
            return;
        }
        let mut md = format!(
            "# {} Conversation\n\n- **Model**: {}\n- **Mode**: {}\n",
            chat.agent.label(),
            chat.current_model_label(),
            chat.current_mode_label()
        );
        if let Some(sid) = chat.session_id.as_deref() {
            md.push_str(&format!("- **Session**: `{sid}`\n"));
        }
        md.push_str("\n---\n\n");
        for item in &chat.items {
            match item {
                ChatItem::User { text, .. } | ChatItem::Steer { text, .. } => {
                    md.push_str(&format!("## User\n\n{text}\n\n"));
                }
                ChatItem::Assistant { text, .. } => {
                    md.push_str(&format!("## {}\n\n{text}\n\n", chat.agent.label()));
                }
                ChatItem::ToolCall { title, target, output, .. } => {
                    md.push_str(&format!("> **Tool**: `{title}` — `{target}`\n"));
                    if !output.trim().is_empty() {
                        let snippet: String = output.chars().take(600).collect();
                        md.push_str(&format!("\n```\n{snippet}\n```\n\n"));
                    }
                }
                _ => {}
            }
        }
        let start_dir = self.panes.get(&pane_id).map(|p| p.cwd.clone());
        let file_name = format!(
            "{}-chat.md",
            chat.agent.slug()
        );
        self.rt.spawn_blocking(move || {
            let mut dlg = rfd::FileDialog::new()
                .set_title("Export conversation as Markdown")
                .set_file_name(&file_name);
            if let Some(dir) = start_dir {
                dlg = dlg.set_directory(dir);
            }
            if let Some(path) = dlg.save_file() {
                let _ = std::fs::write(path, md);
            }
        });
        self.toast(t("Choose destination to save Markdown export…").to_string());
    }

    /// Opens TernaryCode's Turn Checkpoint restore confirmation for the most recent turn (`/undo`).
    pub(crate) fn chat_undo_last_checkpoint(&mut self, pane_id: PaneId) {
        if let Some(chat) = self.chats.get_mut(&pane_id) {
            chat.composer_text.clear();
        }
        let cp_info = self.panes.get(&pane_id).and_then(|p| {
            let cp = p.checkpoints.last()?;
            Some((p.project, cp.before_tree.clone(), format!("before Turn {}", cp.turn)))
        });
        if let Some((proj_id, before_tree, label)) = cp_info {
            self.pending_restore = Some((proj_id, before_tree, label));
            self.open_review(None);
            self.toast(t("Opened Turn Checkpoint restore in Review").to_string());
        } else if let Some(chat) = self.chats.get_mut(&pane_id) {
            chat.push_system("No Turn Checkpoint recorded yet in this session (checkpoints are captured automatically on each completed turn in a git workspace).".into(), false);
        }
    }

    /// Renders a local `/help` overview card listing shortcuts, built-in commands, and live SDK skills.
    pub(crate) fn chat_run_help_command(&mut self, pane_id: PaneId, cmd_text: String) {
        let Some(chat) = self.chats.get_mut(&pane_id) else {
            return;
        };
        chat.push_system(cmd_text, false);
        chat.composer_text.clear();
        let mut lines = vec![
            format!("### {} Chat Shortcuts & Commands", chat.agent.label()),
            "- **`@file`** — Fuzzy-mention any workspace file or folder".into(),
            "- **`/command`** — Run built-in commands or live agent skills".into(),
            "- **`Shift+Tab`** — Cycle execution mode (including **Plan mode** on all 4 agents)".into(),
            "- **`⌘F`** — Search messages in this chat".into(),
            "- **`⌘V` / Drag & Drop** — Attach screenshots, images, or workspace files".into(),
            "- **`↑` / `↓`** — Recall previous prompts · **`Shift+Enter`** — New line".into(),
            "".into(),
            "### Built-in Commands".into(),
            "- `/plan` — Toggle read-only **Plan mode** on/off instantly".into(),
            "- `/usage` — Live account quota & session context usage".into(),
            "- `/status` — Active agent, account, model, effort, mode, tokens & checkpoints".into(),
            "- `/review` — Review uncommitted workspace git changes".into(),
            "- `/undo` — Revert workspace files via Turn Checkpoints".into(),
            "- `/compact` — Summarize & compact conversation context".into(),
            "- `/copy` · `/export` — Copy last reply or export conversation as Markdown".into(),
            "- `/clear` or `/new` — Start a fresh conversation".into(),
            "- `/model` · `/effort` · `/mode` — Open quick composer pickers".into(),
        ];
        if !chat.commands.is_empty() {
            lines.push("".into());
            lines.push(format!(
                "### {} Live Commands & Skills ({})",
                chat.agent.label(),
                chat.commands.len()
            ));
            for c in chat.commands.iter().take(16) {
                let desc = c.description.lines().next().unwrap_or("").trim();
                let short = if desc.chars().count() > 86 {
                    let s: String = desc.chars().take(85).collect();
                    format!("{s}…")
                } else {
                    desc.to_string()
                };
                if short.is_empty() {
                    lines.push(format!("- `{}{}`", c.trigger_prefix, c.name));
                } else {
                    lines.push(format!("- `{}{}` — {short}", c.trigger_prefix, c.name));
                }
            }
            if chat.commands.len() > 16 {
                lines.push(format!(
                    "- …and **{}** more (type `/` to search all)",
                    chat.commands.len() - 16
                ));
            }
        }
        let id = chat.alloc_id();
        chat.items.push(ChatItem::Assistant {
            id,
            text: lines.join("\n"),
            done: true,
            metrics: None,
        });
        chat.jump_to_bottom();
    }

    /// Opens native OS file picker (non-blocking) to attach images or files to the composer.
    pub(crate) fn chat_pick_attachments(&mut self, pane_id: PaneId) {
        static NEXT_PICKER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let picker = NEXT_PICKER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let Some(chat) = self.chats.get_mut(&pane_id) else { return };
        chat.attachment_picker = Some(picker);
        let start_dir = self
            .panes
            .get(&pane_id)
            .map(|p| p.cwd.clone())
            .or_else(|| self.active.and_then(|pid| self.project(pid)).map(|p| p.path.clone()));
        let tx = self.app_tx.clone();
        let ctx = self.ctx.clone();
        self.rt.spawn_blocking(move || {
            let mut dlg = rfd::FileDialog::new().set_title("Attach images or files");
            if let Some(dir) = start_dir {
                dlg = dlg.set_directory(dir);
            }
            if let Some(paths) = dlg.pick_files()
                && !paths.is_empty()
            {
                let _ = tx.send(AppMsg::Chat(ChatMsg::PickedAttachments { pane: pane_id, picker, paths }));
                ctx.request_repaint();
            }
        });
    }

    /// Attaches dropped/picked/pasted file paths: images become attachment chips, workspace files
    /// insert clean `@relative/path` mentions, and external non-image files become file chips.
    pub(crate) fn chat_attach_paths(&mut self, pane_id: PaneId, paths: Vec<PathBuf>) {
        let cwd = self.panes.get(&pane_id).map(|p| p.cwd.clone());
        let Some(chat) = self.chats.get_mut(&pane_id) else {
            return;
        };
        for path in paths {
            let att = ChatAttachment::from_path(path.clone());
            if att.is_image {
                if !chat.attachments.iter().any(|a| a.path == att.path) {
                    chat.attachments.push(att);
                }
            } else if let Some(ref root) = cwd
                && let Ok(rel) = path.strip_prefix(root)
            {
                let rel_s = rel.to_string_lossy().replace('\\', "/");
                if !chat.composer_text.is_empty() && !chat.composer_text.ends_with(char::is_whitespace) {
                    chat.composer_text.push(' ');
                }
                chat.composer_text.push('@');
                chat.composer_text.push_str(&rel_s);
                chat.composer_text.push(' ');
            } else if !chat.attachments.iter().any(|a| a.path == att.path) {
                chat.attachments.push(att);
            }
        }
        chat.focus_composer = true;
        chat.cursor_to_end = true;
        self.mark_dirty();
    }

    /// Pastes a screenshot/image or copied files from the OS clipboard into the Chat composer.
    /// Returns `true` if a clipboard image or file was attached.
    pub(crate) fn chat_paste_clipboard(&mut self, pane_id: PaneId) -> bool {
        let files = crate::platform::clipboard_files();
        if !files.is_empty() {
            self.chat_attach_paths(pane_id, files);
            return true;
        }
        if let Some(png) = crate::platform::clipboard_image_png() {
            let dir = crate::paths::data_dir().join("chat-attachments");
            if crate::paths::ensure_private_dir(&dir).is_ok() {
                let ts = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_millis());
                let path = dir.join(format!("clipboard-{ts}.png"));
                if crate::paths::write_private(&path, &png).is_ok() {
                    if let Some(chat) = self.chats.get_mut(&pane_id) {
                        chat.attachments.push(ChatAttachment {
                            path,
                            display_name: "pasted-image.png".into(),
                            mime_type: "image/png".into(),
                            is_image: true,
                        });
                        chat.focus_composer = true;
                        self.mark_dirty();
                    }
                    return true;
                }
            }
        }
        false
    }

    /// Executes `/usage` natively inside Chat mode (`agy usage --json` for Antigravity,
    /// or real account quota telemetry + live session SDK usage for other agents).
    pub(crate) fn chat_run_usage_command(&mut self, pane_id: PaneId, cmd_text: String) {
        if let Some(chat) = self.chats.get_mut(&pane_id) {
            chat.push_system(cmd_text, false);
            chat.composer_text.clear();
        }
        self.chat_show_usage(pane_id);
    }

    pub(crate) fn chat_show_usage(&mut self, pane_id: PaneId) {
        let Some((agent, item_id, sess_usage)) = self.chats.get_mut(&pane_id).map(|chat| {
            let id = chat.alloc_id();
            let su = chat.context_usage.has_data().then(|| chat.context_usage.clone());
            let subtitle = match chat.agent {
                AgentKind::Antigravity => "agy usage".to_string(),
                _ => format!("{} quota", chat.agent.label()),
            };
            chat.items.push(ChatItem::UsageCard {
                id,
                agent: chat.agent,
                title: "Account Quota Usage".to_string(),
                subtitle,
                loading: chat.agent == AgentKind::Antigravity,
                error: None,
                description: None,
                groups: Vec::new(),
                session_usage: su.clone(),
            });
            chat.jump_to_bottom();
            (chat.agent, id, su)
        }) else {
            return;
        };

        if agent == AgentKind::Antigravity {
            self.spawn_agy_usage_fetch(pane_id, item_id);
        } else {
            self.populate_non_agy_usage_card(pane_id, item_id, agent, sess_usage);
            self.request_usage_refresh(Instant::now());
        }
    }

    /// Re-fetches live quota in-place for an existing `ChatItem::UsageCard`.
    pub(crate) fn chat_refresh_usage_card(&mut self, pane_id: PaneId, item_id: u64) {
        let Some((agent, sess_usage)) = self.chats.get_mut(&pane_id).map(|chat| {
            let su = chat.context_usage.has_data().then(|| chat.context_usage.clone());
            if let Some(ChatItem::UsageCard { loading, error, session_usage, .. }) = chat
                .items
                .iter_mut()
                .find(|it| matches!(it, ChatItem::UsageCard { id, .. } if *id == item_id))
            {
                *loading = chat.agent == AgentKind::Antigravity;
                *error = None;
                *session_usage = su.clone();
            }
            (chat.agent, su)
        }) else {
            return;
        };
        if agent == AgentKind::Antigravity {
            crate::ade::invalidate_agy_quota_cache();
            self.spawn_agy_usage_fetch(pane_id, item_id);
        } else {
            self.populate_non_agy_usage_card(pane_id, item_id, agent, sess_usage);
            self.request_usage_refresh(Instant::now());
        }
    }

    fn spawn_agy_usage_fetch(&mut self, pane_id: PaneId, item_id: u64) {
        let cfg = self.build_chat_config(pane_id, AgentKind::Antigravity, None, None, None, None);
        let profiles = self.effective_profiles();
        let profile_id = self
            .panes
            .get(&pane_id)
            .and_then(|p| self.resolved_pane_profile_id(p, AgentKind::Antigravity, &profiles))
            .or_else(|| {
                profiles
                    .iter()
                    .find(|pr| pr.agent == AgentKind::Antigravity && pr.enabled)
                    .map(|pr| pr.id.clone())
            });
        let mut env: Vec<(String, String)> = cfg.env.into_iter().collect();
        let unset = cfg.unset_env;
        let program = cfg.program;
        let lsp_path = self.lsp.path_env.clone();
        let tx = self.app_tx.clone();
        let ctx = self.ctx.clone();
        self.rt.spawn_blocking(move || {
            let caller_path = lsp_path
                .as_deref()
                .map(|p| p.to_string_lossy().into_owned())
                .or_else(|| {
                    env.iter()
                        .find(|(k, _)| k.eq_ignore_ascii_case("PATH"))
                        .map(|(_, v)| v.clone())
                });
            let merged_path = tc_chat::merge_user_path(caller_path.as_deref());
            env.retain(|(k, _)| !k.eq_ignore_ascii_case("PATH"));
            env.push(("PATH".into(), merged_path));
            let result = tc_agent::sessions::fetch_agy_usage_live(&program, &env, &unset);
            let _ = tx.send(AppMsg::Chat(ChatMsg::UsageLoaded {
                pane: pane_id,
                item_id,
                profile_id,
                result,
            }));
            ctx.request_repaint();
        });
    }

    fn populate_non_agy_usage_card(
        &mut self,
        pane_id: PaneId,
        item_id: u64,
        agent: AgentKind,
        sess_usage: Option<ContextUsage>,
    ) {
        let profiles = self.effective_profiles();
        let prof = self
            .panes
            .get(&pane_id)
            .and_then(|p| self.resolved_pane_profile_id(p, agent, &profiles))
            .and_then(|pid| profiles.iter().find(|pr| pr.id == pid))
            .or_else(|| profiles.iter().find(|pr| pr.agent == agent && pr.enabled));

        let mut groups = Vec::new();
        let mut subtitle = format!("{} quota", agent.label());
        if let Some(pr) = prof
            && let Some(rt) = self.profiles_rt.get(&pr.id)
        {
            subtitle = format!("{} · {}", agent.label(), pr.id);
            let mut buckets = Vec::new();
            if let Some(p5) = rt.quota_5h_used_pct(pr) {
                buckets.push(tc_agent::sessions::QuotaBucket {
                    id: "5h".into(),
                    name: format!("{} Limit Remaining", rt.window_5h_label()),
                    description: None,
                    window: "5h".into(),
                    remaining_fraction: (1.0 - p5 / 100.0).clamp(0.0, 1.0),
                    resets_at_unix: rt.usage.window_5h.resets_at_unix,
                });
            }
            if let Some(pw) = rt.quota_weekly_used_pct(pr) {
                buckets.push(tc_agent::sessions::QuotaBucket {
                    id: "weekly".into(),
                    name: format!("{} Limit Remaining", rt.window_weekly_label()),
                    description: None,
                    window: "weekly".into(),
                    remaining_fraction: (1.0 - pw / 100.0).clamp(0.0, 1.0),
                    resets_at_unix: rt.usage.window_weekly.resets_at_unix,
                });
            }
            if !buckets.is_empty() {
                let g_desc = rt.effective_plan().map(|pl| format!("Plan: {pl}"));
                groups.push(tc_agent::sessions::QuotaGroup {
                    name: format!("{} Account", agent.label()),
                    description: g_desc,
                    buckets,
                });
            }
        }

        if let Some(chat) = self.chats.get_mut(&pane_id)
            && let Some(ChatItem::UsageCard {
                subtitle: sub,
                loading,
                error,
                groups: gs,
                session_usage,
                ..
            }) = chat
                .items
                .iter_mut()
                .find(|it| matches!(it, ChatItem::UsageCard { id, .. } if *id == item_id))
        {
            *sub = subtitle;
            *loading = false;
            *session_usage = sess_usage;
            if groups.is_empty() && session_usage.is_none() {
                *error = Some(format!("No account quota reported yet for {}.", agent.label()));
            } else {
                *error = None;
                *gs = groups;
            }
        }
    }

    /// Refreshes any open non-Antigravity `/usage` cards in Pure Chat feeds after a background
    /// `ProfileUsages` scan completes.
    pub(crate) fn refresh_non_agy_usage_cards(&mut self) {
        let targets: Vec<(PaneId, u64, AgentKind, Option<ContextUsage>)> = self
            .chats
            .iter()
            .flat_map(|(&pane_id, chat)| {
                let sess = (chat.context_usage.used_tokens > 0
                    || chat.context_usage.session_total_tokens > 0
                    || chat.context_usage.session_cost_usd.is_some())
                .then(|| chat.context_usage.clone());
                chat.items.iter().filter_map(move |it| match it {
                    ChatItem::UsageCard { id, agent, .. } if *agent != AgentKind::Antigravity => {
                        Some((pane_id, *id, *agent, sess.clone()))
                    }
                    _ => None,
                })
            })
            .collect();
        for (pane_id, item_id, agent, sess) in targets {
            self.populate_non_agy_usage_card(pane_id, item_id, agent, sess);
        }
    }

    pub(crate) fn steer_queued_prompt(&mut self, pane: PaneId, index: usize) {
        let Some(chat) = self.chats.get_mut(&pane) else { return };
        if self.team.read_only(pane) || !chat.can_steer_row(index) { return; }
        let q = &chat.queued_prompts[index];
        if chat.send_steer(q.text.trim(), &q.attachments) {
            chat.pending_steer = Some(PendingSteer::Queued(index));
        } else {
            self.toast(t("Steer is unavailable. The message is still in the queue.").into());
        }
    }

    pub(crate) fn chat_steer(&mut self, pane_id: PaneId, text: String) -> bool {
        let Some(chat) = self.chats.get_mut(&pane_id) else { return false };
        let text = text.trim();
        if self.team.read_only(pane_id) || chat.queue_edit.is_some() { return false; }
        if text.is_empty() && chat.attachments.is_empty() { return false; }
        if let Some(reason) = chat.steer_prompt_blocker(text, &chat.attachments) {
            self.toast(reason.into());
            return false;
        }
        if chat.send_steer(text, &chat.attachments) {
            chat.pending_steer = Some(PendingSteer::Composer(QueuedPrompt {
                text: text.into(), attachments: std::mem::take(&mut chat.attachments),
            }));
            chat.composer_text.clear();
            chat.history_cursor = None;
            chat.history_draft.clear();
            chat.focus_composer = true;
            return true;
        }
        self.toast(t("Steer is unavailable. Your draft was kept.").into());
        false
    }

    pub(crate) fn chat_stop(&mut self, pane_id: PaneId) {
        self.stop_child_assignments(pane_id);
        self.team.cancel_followup(pane_id);
        if let Some(chat) = self.chats.get_mut(&pane_id).filter(|c| c.can_reply_directly()) {
            chat.queue_mode = QueueMode::NeedsResume;
            self.chat_dismiss_question(pane_id);
            return;
        }
        if let Some(chat) = self.chats.get_mut(&pane_id)
            && chat.turn_state.is_busy()
            && let Some(driver) = &chat.driver
        {
            chat.queue_mode = QueueMode::NeedsResume;
            chat.stop_requested = true;
            chat.plan_dismissed = true;
            if chat.agent != AgentKind::Codex || chat.active_turn_id.is_some() {
                driver.send(ChatCommand::Interrupt);
            }
            self.toast(t("Stopping active turn…").to_string());
        }
    }

    pub(crate) fn chat_select_model(&mut self, pane_id: PaneId, model: String) {
        if let Some(chat) = self.chats.get_mut(&pane_id) {
            chat.model = Some(model.clone());
            let mut synced_effort: Option<String> = None;
            if let Some(opt) = chat.models.iter().find(|m| m.id == model) {
                chat.efforts = opt.efforts.clone();
                chat.capabilities.supports_effort = !opt.efforts.is_empty();
                if opt.efforts.is_empty() {
                    chat.effort = None;
                } else if chat
                    .effort
                    .as_deref()
                    .is_none_or(|e| !chat.efforts.iter().any(|x| x.eq_ignore_ascii_case(e)))
                {
                    let next_eff = chat
                        .efforts
                        .iter()
                        .find(|e| e.eq_ignore_ascii_case("high"))
                        .cloned()
                        .or_else(|| chat.efforts.first().cloned());
                    chat.effort = next_eff.clone();
                    synced_effort = next_eff;
                }
            }
            if let Some(driver) = &chat.driver {
                driver.send(ChatCommand::SetModel(model));
                if let Some(eff) = synced_effort {
                    driver.send(ChatCommand::SetEffort(eff));
                }
            }
            chat.active_popover = ChatPopover::None;
        }
        self.record_chat_pane_sdk_catalog(pane_id);
        self.mark_dirty();
    }

    pub(crate) fn chat_select_effort(&mut self, pane_id: PaneId, effort: String) {
        if let Some(chat) = self.chats.get_mut(&pane_id) {
            chat.effort = Some(effort.clone());
            if let Some(driver) = &chat.driver {
                driver.send(ChatCommand::SetEffort(effort));
            }
            chat.active_popover = ChatPopover::None;
        }
        self.record_chat_pane_sdk_catalog(pane_id);
        self.mark_dirty();
    }

    pub(crate) fn chat_approve_plan(&mut self, pane: PaneId) {
        let Some(chat) = self.chats.get(&pane) else { return };
        let Some(mode) = chat.plan_execution_mode() else { return };
        let mode = mode.to_owned();
        let plan = chat.plan_text();
        self.chat_select_mode(pane, mode);
        self.send_chat_turn_with(pane, t("Implement the plan").into(),
            format!("Implement this reviewed plan. Keep the configured permission checks.\n\n{plan}"),
            Some(Vec::new()), false);
    }

    pub(crate) fn chat_select_mode(&mut self, pane_id: PaneId, mode: String) {
        if self.team.link(pane_id).is_some() {
            self.toast_err(t("Child permissions are controlled by the parent.").into());
            return;
        }
        let mut needs_silent_respawn = false;
        if let Some(chat) = self.chats.get_mut(&pane_id) {
            let was_bypass = is_bypass_mode(chat.agent, chat.mode.as_deref());
            let next_bypass = is_bypass_mode(chat.agent, Some(&mode));
            chat.mode = Some(mode.clone());
            if was_bypass
                && !next_bypass
                && matches!(chat.agent, AgentKind::Antigravity | AgentKind::Gemini)
                && chat.driver.is_some()
            {
                // `agy acp` / `gemini --acp` bake bypass CLI flags onto argv at spawn; restart
                // silently when leaving Bypass so the child drops `--dangerously-skip-permissions`/`--yolo`.
                if chat.turn_state == TurnState::Idle {
                    chat.stop_driver();
                    needs_silent_respawn = true;
                } else {
                    chat.pending_driver_reconnect = true;
                }
            }
            if !needs_silent_respawn
                && let Some(driver) = &chat.driver
            {
                driver.send(ChatCommand::SetMode(mode));
                driver.send(ChatCommand::SetBypass(next_bypass));
            }
            chat.active_popover = ChatPopover::None;
        }
        if needs_silent_respawn {
            self.ensure_chat_driver_silent(pane_id);
        }
        self.record_chat_pane_sdk_catalog(pane_id);
        self.mark_dirty();
    }

    pub(crate) fn chat_resolve_approval(
        &mut self,
        pane_id: PaneId,
        request_id: String,
        decision: ApprovalDecision,
        option_id: Option<String>,
    ) {
        if self.team.read_only(pane_id) { return; }
        let Some(chat) = self.chats.get_mut(&pane_id) else {
            return;
        };
        if chat.turn_state != TurnState::WaitingApproval
            || chat.pending_approval.as_ref().is_none_or(|a| a.request_id != request_id)
        {
            return;
        }
        let Some(pending) = &chat.pending_approval else { return };
        if !chat.driver.as_ref().is_some_and(|driver| driver.send(ChatCommand::RespondApproval {
            request_id, decision, option_id, raw_input: pending.raw_input.clone(),
        })) {
            self.toast_err(t("The agent is not connected. Try again after it connects.").into());
            return;
        }
        let detail = pending.detail.clone();
        chat.pending_approval = None;
        let label = match decision {
            ApprovalDecision::AllowOnce => "Allowed",
            ApprovalDecision::AllowSession => "Allowed for session",
            ApprovalDecision::Deny => "Denied",
        };
        chat.push_trace(decision != ApprovalDecision::Deny, label.to_string(), detail);
        chat.turn_state = TurnState::Running;
        if let Some(pane) = self.panes.get_mut(&pane_id) {
            pane.tracker.status = Status::Running;
            pane.tracker.message = None;
        }
    }

    /// Callers first verify control of the pane (paired device or direct parent).
    pub(crate) fn answer_chat_step(&mut self, pane: PaneId, id: &str, option: Option<usize>,
        text: Option<String>, checked: Option<Vec<usize>>) -> bool
    {
        let Some(c) = self.chats.get_mut(&pane) else { return false };
        if !c.select_answer(id, option, text, checked) { return false; }
        let Some(q) = &c.pending_question else { return false };
        let draft = &mut c.question_draft;
        if let Some(next) = (0..q.questions.len()).find(|i| draft.selections.get(i).is_none_or(Vec::is_empty)) {
            draft.active_step = next;
            draft.focused_opt = 0;
            return true;
        }
        let answers = q.questions.iter().enumerate()
            .map(|(i, item)| (item.id.clone(), draft.selections[&i].clone())).collect();
        let request = q.request_id.clone();
        self.chat_resolve_question(pane, request, answers)
    }

    pub(crate) fn chat_resolve_question(
        &mut self,
        pane_id: PaneId,
        request_id: String,
        answers: BTreeMap<String, Vec<String>>,
    ) -> bool {
        let Some(chat) = self.chats.get_mut(&pane_id) else { return false };
        let Some(pending) = chat.pending_question.as_ref() else { return false };
        if chat.turn_state != TurnState::WaitingQuestion || pending.request_id != request_id {
            return false;
        }
        if let Some(i) = pending.questions.iter().position(|q| answers.get(&q.id).is_none_or(Vec::is_empty)) {
            chat.question_draft.active_step = i;
            chat.question_draft.focused_opt = 0;
            return false;
        }
        match pending.submit_mode {
            QuestionSubmitMode::Rpc => {
                let summary: String = pending
                    .questions
                    .iter()
                    .filter_map(|q| answers.get(&q.id).filter(|v| !v.is_empty()).map(|v| v.join(", ")))
                    .collect::<Vec<_>>()
                    .join(" · ");
                let prompt = pending.first_prompt().to_string();
                if !chat.driver.as_ref().is_some_and(|driver| {
                    driver.send(ChatCommand::RespondQuestion { request_id, answers })
                }) {
                    self.toast_err(t("The agent is not connected. Try again after it connects.").into());
                    return false;
                }
                chat.pending_question = None;
                chat.question_draft = QuestionDraft::default();
                chat.push_trace(
                    true,
                    if summary.is_empty() { "Answered".into() } else { format!("Answered: {summary}") },
                    prompt,
                );
                chat.turn_state = TurnState::Running;
                if let Some(pane) = self.panes.get_mut(&pane_id) {
                    pane.tracker.status = Status::Running;
                    pane.tracker.message = None;
                }
            }
            QuestionSubmitMode::ReplyMessage => {
                let formatted = if pending.questions.len() == 1 {
                    let q = &pending.questions[0];
                    answers
                        .get(&q.id)
                        .map(|v| v.join(", "))
                        .unwrap_or_default()
                } else {
                    pending
                        .questions
                        .iter()
                        .enumerate()
                        .filter_map(|(ix, q)| {
                            let vals = answers.get(&q.id).filter(|v| !v.is_empty())?;
                            Some(format!("{}. {} — {}", ix + 1, q.prompt, vals.join(", ")))
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                };
                // An async Codex question does not stop the current turn. Route the
                // answer to that exact turn without consuming a draft or queued prompt.
                if !chat.can_reply_directly() {
                    if let Some(reason) = chat.steer_unavailable() {
                        self.toast(reason.into());
                        return false;
                    }
                    if !chat.send_steer(&formatted, &[]) {
                        self.toast_err(t("Answer not sent. Check the agent connection.").into());
                        return false;
                    }
                    // Multiple questions already appear beside each answer in formatted.
                    // Capture the prompt now, before a newer card can replace it.
                    let caption = if pending.questions.len() == 1 && !pending.first_prompt().trim().is_empty() {
                        pending.first_prompt().trim().to_owned()
                    } else {
                        t("Answer").to_owned()
                    };
                    chat.pending_steer = Some(PendingSteer::Answer { request_id, text: formatted, caption });
                    return true;
                }
                // send_chat_turn_with clears the question only after accepting the reply.
                return self.dispatch_detached_prompt(pane_id, QueuedPrompt { text: formatted, attachments: vec![] });
            }
        }
        true
    }

    pub(crate) fn chat_dismiss_question(&mut self, pane_id: PaneId) {
        // RPC questions block the provider. Clearing only the UI would leave
        // the driver waiting forever. Wait for the interruption event instead.
        if self.chats.get(&pane_id).and_then(|c| c.pending_question.as_ref())
            .is_some_and(|q| q.submit_mode == QuestionSubmitMode::Rpc)
        {
            self.chat_stop(pane_id);
            return;
        }
        let held_for_reply = self.chats.get(&pane_id).is_some_and(ChatSession::can_reply_directly);
        if let Some(chat) = self.chats.get_mut(&pane_id) {
            chat.pending_question = None;
            chat.question_draft = QuestionDraft::default();
            if chat.turn_state == TurnState::WaitingQuestion {
                chat.turn_state = if chat.turn_started_at.is_some() { TurnState::Running } else { TurnState::Idle };
            }
        }
        if let Some(pane) = self.panes.get_mut(&pane_id)
            && pane.tracker.status == Status::NeedsInput
        {
            pane.tracker.status = if self.chats.get(&pane_id).is_some_and(|c| c.turn_state == TurnState::Running) {
                Status::Running
            } else { Status::Idle };
            pane.tracker.message = None;
        }
        if held_for_reply && self.chats.get(&pane_id).is_some_and(ChatSession::can_advance_queue) {
            self.resume_chat_queue(pane_id);
        }
    }

    /// Handles incoming async `ChatMsg` events during `App::process_messages`.
    pub(crate) fn handle_chat_msg(&mut self, ctx: &egui::Context, msg: ChatMsg) {
        match msg {
            ChatMsg::Hydrated { agent, pane, session_id, items, delegations } => {
                let Some(c) = self.chats.get_mut(&pane) else { return };
                if c.agent != agent || c.loading_history.as_ref() != Some(&session_id) { return; }
                if c.session_id.as_ref() != Some(&session_id) || items.is_empty() {
                    c.loading_history = None;
                    if c.session_id.as_ref() == Some(&session_id) { c.needs_rehydrate = false; }
                    return;
                }
                // The driver may have already replayed a richer copy of this session.
                if !delegations.is_empty() && agent == AgentKind::Codex {
                    self.recover_delegations(pane, &items, delegations);
                }
                if let Some(chat) = self.chats.get_mut(&pane) {
                    if chat.items.is_empty() || chat.needs_rehydrate {
                        chat.install_history(items);
                        if !chat.scrolled_up { chat.jump_to_bottom(); }
                    }
                    chat.loading_history = None;
                    self.pin_chat_title(pane);
                }
            }
            ChatMsg::HandoffReady {
                pane,
                agent,
                handoff_seq,
                session_id,
                items,
                settings,
                force_replace,
            } => {
                if self.pane_mode(pane) != PaneMode::Chat {
                    return;
                }
                let default_mode = self.default_chat_mode_for(agent);
                let proceed = {
                    let Some(chat) = self.chats.get_mut(&pane) else {
                        return;
                    };
                    if chat.handoff_seq != handoff_seq || chat.agent != agent {
                        return;
                    }
                    chat.handoff_syncing = false;
                    if !settings.is_empty() {
                        chat.apply_synced_settings(&settings);
                    }
                    if chat.mode.is_none() {
                        chat.mode = default_mode;
                    }
                    if let Some(ref sid) = session_id {
                        chat.session_id = Some(sid.clone());
                        chat.has_turns = true;
                    } else if agent == AgentKind::Claude {
                        chat.session_id = None;
                        chat.has_turns = false;
                    }
                    if !items.is_empty()
                        && (force_replace || chat.items.is_empty() || chat.needs_rehydrate)
                    {
                        chat.loading_history = None;
                        chat.install_history(items);
                        chat.jump_to_bottom();
                    }
                    true
                };
                if proceed {
                    if let Some(p) = self.panes.get_mut(&pane) {
                        if let Some(sid) = session_id {
                            p.agent_session = Some(sid);
                        } else if agent == AgentKind::Claude {
                            p.agent_session = None;
                        }
                    }
                    self.pin_chat_title(pane);
                    self.ensure_chat_driver(pane);
                }
            }
            ChatMsg::PickedAttachments { pane, picker, paths } => {
                if let Some(chat) = self.chats.get_mut(&pane) {
                    if chat.attachment_picker == Some(picker) {
                        chat.attachment_picker = None;
                        self.chat_attach_paths(pane, paths);
                    } else {
                        self.toast(t("The draft changed. Pick the files again to attach them.").into());
                    }
                }
            }
            ChatMsg::SessionsLoaded { pane, generation, mut sessions } => {
                if let Some(chat) = self.chats.get(&pane) {
                    sessions.retain(|s| self.child_session_owner(chat.agent, &s.id).is_none());
                }
                if let Some(chat) = self.chats.get_mut(&pane).filter(|c| c.driver_gen == generation) {
                    chat.recent_sessions = sessions;
                    chat.sessions_loading = false;
                }
            }
            ChatMsg::UsageLoaded {
                pane,
                item_id,
                profile_id,
                result,
            } => {
                match result {
                    Ok(snap) => {
                        if let Some(pid) = profile_id {
                            let rt = self.profiles_rt.entry(pid).or_default();
                            tc_agent::sessions::apply_agy_quota(&mut rt.usage, &snap);
                            rt.usage_updated = Some(Instant::now());
                        }
                        if let Some(chat) = self.chats.get_mut(&pane) {
                            let su = chat.context_usage.has_data().then(|| chat.context_usage.clone());
                            if let Some(ChatItem::UsageCard {
                                loading,
                                error,
                                description,
                                groups,
                                session_usage,
                                ..
                            }) = chat
                                .items
                                .iter_mut()
                                .find(|it| matches!(it, ChatItem::UsageCard { id, .. } if *id == item_id))
                            {
                                *loading = false;
                                *error = None;
                                *description = snap.description;
                                *groups = snap.groups;
                                *session_usage = su;
                            }
                        }
                    }
                    Err(err) => {
                        if let Some(chat) = self.chats.get_mut(&pane)
                            && let Some(ChatItem::UsageCard { loading, error, .. }) = chat
                                .items
                                .iter_mut()
                                .find(|it| matches!(it, ChatItem::UsageCard { id, .. } if *id == item_id))
                        {
                            *loading = false;
                            *error = Some(err);
                        }
                    }
                }
            }
            ChatMsg::Event { pane, generation, event } => {
                let Some(chat) = self.chats.get_mut(&pane) else {
                    return;
                };
                if chat.driver_gen != generation {
                    return;
                }
                // Some drivers still issue an interactive request in non-interactive
                // mode. Retire its generation so late events cannot revive the card
                // or mark this task successful. Never grant extra rights to a worker.
                let nested = matches!(&event,
                    ChatEvent::ToolStarted { kind: tc_chat::ToolKind::Subagent, .. }
                    | ChatEvent::SubagentRun { .. } | ChatEvent::Subagent { .. });
                let event = if self.team.read_only(pane) && nested {
                    chat.apply_event(event);
                    chat.stop_driver();
                    self.team.turn_ended(pane, Some("nested_delegation"));
                    ChatEvent::TurnCompleted {
                        error: Some(t("Nested delegation stopped. Check for provider background work.").into()),
                        usage: None,
                    }
                } else if self.team.read_only(pane) && matches!(event, ChatEvent::ApprovalRequested(_)) {
                    chat.stop_driver();
                    self.team.turn_ended(pane, Some("permission_required"));
                    ChatEvent::TurnCompleted {
                        error: Some(t("The provider requires extra permission. Continue in the main session or narrow the task.").into()),
                        usage: None,
                    }
                } else {
                    event
                };
                let is_turn_done = matches!(event, ChatEvent::TurnCompleted { .. });
                let replayed = matches!(event, ChatEvent::HistoryReplayed(_));
                let steered = matches!(event, ChatEvent::SteerResult { .. });
                let is_exited = matches!(event, ChatEvent::Exited { .. });
                let is_error = matches!(event, ChatEvent::Error(_));
                let is_ready = matches!(event, ChatEvent::Ready { .. });
                let is_config_models = matches!(event, ChatEvent::ConfigUpdated { models: Some(_), .. });
                let was_busy = chat.turn_state.is_busy() || chat.turn_state == TurnState::Connecting;
                let turn_err = match &event {
                    ChatEvent::TurnCompleted { error, .. } => error.clone(),
                    _ => None,
                };
                // A connection error can happen just by choosing an account.
                // Only an in-flight turn can require a failover and continuation.
                let started_at = chat.turn_started_at;
                let had_turn = started_at.is_some();
                // Codex can emit Error and TurnCompleted for the same quota hit.
                // Preserve the original notice through the rest of that turn.
                let limit_announced = started_at.is_some_and(|start| {
                    self.panes.get(&pane).and_then(|p| p.rate_limit.as_ref())
                        .is_some_and(|b| b.auto_switched_to.is_none() && b.created_at >= start)
                });
                let rate_limit_candidate = match &event {
                    ChatEvent::TurnCompleted { error: Some(e), .. } => Some(e.clone()),
                    ChatEvent::Error(e) => Some(e.clone()),
                    _ => None,
                };
                // Usage, title and other stream updates may arrive while a card is open.
                // Only a new provider request (or a newly parsed reply card) needs attention.
                let previous_state = chat.turn_state;
                let new_request = match &event {
                    ChatEvent::ApprovalRequested(a) => chat.pending_approval.as_ref().is_none_or(|old| old.request_id != a.request_id),
                    ChatEvent::QuestionRequested(q) => chat.pending_question.as_ref().is_none_or(|old| old.request_id != q.request_id),
                    _ => false,
                };
                let new_title = match &event {
                    ChatEvent::Title(t) => Some(t.clone()),
                    _ => None,
                };
                let new_sid = match &event {
                    ChatEvent::SessionId(s) => Some(s.clone()),
                    ChatEvent::Ready { session_id, .. } => session_id.clone(),
                    _ => None,
                };
                let agent = chat.agent;

                let source = if !chat.driver_ready && (is_error || is_exited) {
                    chat.resume_source.take()
                } else { None };
                chat.apply_event(event);
                if let Some(source) = source {
                    chat.resume_source = Some(source);
                    if self.restore_failed_chat_resume(pane) { return; }
                }
                let chat = self.chats.get_mut(&pane).unwrap();

                let unfinished_native = is_turn_done && chat.subagents.values()
                    .any(|a| a.background && a.elapsed.is_none());
                let post_switch = if is_turn_done {
                    chat.handoff.on_turn_finished()
                } else {
                    None
                };
                let new_turn_state = chat.turn_state;
                let last_error_after = chat.last_error.clone();
                let waiting_msg = match new_turn_state {
                    _ if !new_request && previous_state == new_turn_state => None,
                    TurnState::WaitingApproval => chat.pending_approval.as_ref().map(|a| format!("{}: {}", a.title, a.detail)),
                    TurnState::WaitingQuestion => chat.pending_question.as_ref().map(|q| q.first_prompt().to_string()),
                    _ => None,
                };

                let last_assistant_full = (is_turn_done && had_turn)
                    .then(|| {
                        chat.items.iter().rev().take_while(|it| !matches!(it, ChatItem::User { .. })).find_map(|it| match it {
                            ChatItem::Assistant { text, .. } if !text.trim().is_empty() => Some(text.trim().to_string()),
                            _ => None,
                        })
                    })
                    .flatten();
                let assistant_quota_hit = last_assistant_full
                    .as_deref()
                    .filter(|txt| crate::ui::chat_ui::is_quota_limit_text(txt))
                    .map(str::to_string);
                if let Some(ref qtxt) = assistant_quota_hit {
                    if chat.last_error.is_none() {
                        chat.last_error = Some(qtxt.clone());
                    }
                    // Collapse duplicate consecutive quota notices with no user turn in between
                    // (e.g. retries emitted back-to-back during the same quota window).
                    if chat.items.len() >= 2 {
                        let len = chat.items.len();
                        let prev_is_quota = matches!(
                            &chat.items[len - 2],
                            ChatItem::Assistant { text, .. } if crate::ui::chat_ui::is_quota_limit_text(text)
                        );
                        let last_is_quota = matches!(
                            &chat.items[len - 1],
                            ChatItem::Assistant { text, .. } if crate::ui::chat_ui::is_quota_limit_text(text)
                        );
                        if prev_is_quota && last_is_quota {
                            chat.items.remove(len - 2);
                        }
                    }
                }
                let rate_limit_candidate = rate_limit_candidate.or(assistant_quota_hit);

                let last_assistant_line = last_assistant_full.and_then(|text| {
                    text.lines()
                        .find(|l| !l.trim().is_empty())
                        .map(|l| l.trim().chars().take(160).collect::<String>())
                });

                if replayed {
                    self.pin_chat_title(pane);
                }
                if new_sid.is_some() || is_turn_done || steered {
                    self.mark_dirty();
                }
                let mut want_turn_checkpoint = None;
                if let Some(p) = self.panes.get_mut(&pane) {
                    p.tracker.agent = Some(agent);
                    p.last_agent = Some(agent);
                    if let Some(sid) = new_sid {
                        p.agent_session = Some(sid);
                    }
                    if let Some(title) = new_title && p.first_task.is_none() && p.session_title.is_none() {
                        p.session_title = Some(title);
                    }
                    match new_turn_state {
                        TurnState::Running | TurnState::Idle if limit_announced => {}
                        TurnState::Running => {
                            if p.tracker.status != Status::Running {
                                p.tracker.status = Status::Running;
                                p.tracker.since = Instant::now();
                            }
                            p.tracker.message = None;
                        }
                        TurnState::WaitingApproval | TurnState::WaitingQuestion => {
                            if waiting_msg.is_some() {
                                p.tracker.chat_attention(Status::NeedsInput, waiting_msg, Instant::now());
                            }
                        }
                        TurnState::Idle if is_turn_done => {
                            p.last_words = last_assistant_line;
                            if turn_err.is_none() {
                                let cp_label: String = p
                                    .task
                                    .as_deref()
                                    .unwrap_or("")
                                    .lines()
                                    .next()
                                    .unwrap_or("")
                                    .trim()
                                    .chars()
                                    .take(60)
                                    .collect();
                                let before = p.turn_before_tree.take();
                                p.turn_before_pending = false;
                                want_turn_checkpoint = Some((pane, p.project, agent, cp_label, before));
                            }
                            // A delegated turn may still be missing a report or awaiting
                            // file checks. Only the settled assignment can announce success.
                            if self.team.awaiting_outcome(pane)
                                || ((unfinished_native || self.team.read_only(pane) || self.team.following(pane)) && turn_err.is_none()) {
                                p.tracker.dismiss_notice(Instant::now());
                                p.tracker.status = Status::Idle;
                            } else {
                                let status = if turn_err.is_some() { Status::Failed(1) } else { Status::Done };
                                p.tracker.chat_attention(status, turn_err, Instant::now());
                            }
                        }
                        TurnState::Idle if is_exited || (is_error && was_busy) => {
                            if self.team.awaiting_outcome(pane) {
                                // A disconnected worker may be about to retry.
                                p.tracker.dismiss_notice(Instant::now());
                                p.tracker.status = Status::Idle;
                            } else if matches!(p.tracker.status, Status::Running | Status::NeedsInput)
                                || last_error_after.is_some()
                            {
                                if last_error_after.is_some() {
                                    if p.tracker.status != Status::Failed(1) || p.tracker.message != last_error_after {
                                        p.tracker.chat_attention(Status::Failed(1), last_error_after, Instant::now());
                                    }
                                } else {
                                    p.tracker.status = Status::Idle;
                                    p.tracker.since = Instant::now();
                                    p.tracker.unseen = false;
                                    p.tracker.message = None;
                                }
                            }
                        }
                        TurnState::Idle if is_ready && matches!(p.tracker.status, Status::Failed(_) | Status::Running) => {
                            p.tracker.status = Status::Idle;
                            p.tracker.since = Instant::now();
                            p.tracker.message = None;
                        }
                        TurnState::Idle if matches!(p.tracker.status, Status::Running | Status::NeedsInput) => {
                            p.tracker.status = Status::Idle;
                            p.tracker.since = Instant::now();
                            p.tracker.message = None;
                        }
                        _ => {}
                    }
                }
                if let Some((pid, proj_id, cp_agent, cp_label, before)) = want_turn_checkpoint {
                    self.spawn_turn_checkpoint(pid, proj_id, cp_agent, cp_label, before);
                }
                if let Some(err_text) = rate_limit_candidate {
                    if agent == AgentKind::Antigravity {
                        let lower = err_text.to_ascii_lowercase();
                        if lower.contains("authentication required")
                            || lower.contains("not logged into antigravity")
                        {
                            self.agy_repair_active_from_vault();
                        }
                    }
                    if had_turn && let Some(hit) = crate::profiles::detect_rate_limit(&err_text) {
                        if !limit_announced {
                            self.handle_rate_limit(ctx, pane, hit);
                        }
                        // The event belongs to the old account. Never drain a new driver's queue here.
                        return;
                    }
                }

                if let Some(target) = post_switch
                    && target == PaneMode::Terminal
                {
                    self.cancel_terminal_handoff(pane);
                } else {
                    if is_turn_done
                        && new_turn_state == TurnState::Idle
                        && self.chats.get(&pane).is_some_and(|c| c.pending_driver_reconnect)
                    {
                        let agent = self.chats.get(&pane).map(|c| c.agent);
                        if let Some(ag) = agent {
                            let prof_id = if ag == AgentKind::Antigravity {
                                self.active_agy_profile_id()
                            } else {
                                let profiles = self.effective_profiles();
                                self.panes
                                    .get(&pane)
                                    .and_then(|pn| self.resolved_pane_profile_id(pn, ag, &profiles))
                            };
                            if let Some(pid) = prof_id {
                                if ag == AgentKind::Antigravity && let Some(p) = self.panes.get_mut(&pane) {
                                    p.active_profile = Some(pid.clone());
                                }
                                self.sync_chat_pane_sdk_for_profile(pane, ag, &pid);
                            }
                        }
                        if let Some(chat) = self.chats.get_mut(&pane) {
                            chat.pending_driver_reconnect = false;
                            chat.stop_driver();
                        }
                        self.ensure_chat_driver_silent(pane);
                    }
                    if is_turn_done && had_turn && self.chats.get(&pane).is_some_and(ChatSession::can_advance_queue) {
                        self.resume_chat_queue(pane);
                    }
                }
                if is_ready || is_config_models {
                    self.record_chat_pane_sdk_catalog(pane);
                }
            }
        }
    }

    /// Periodic tick called from `frame_logic`: fires interrupt deadlines and queued Terminal -> Chat switches.
    pub(crate) fn chat_tick(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        let mut prepared = Vec::new();
        for (&id, chat) in &mut self.chats {
            let Some((setup, _, started)) = &chat.worktree_prompt else { continue };
            // A shell without OSC 133 cannot prove success. Return the task as an editable draft.
            let mut failed = chat.last_error.is_some() || now.saturating_duration_since(*started) >= Duration::from_secs(300);
            if let Some(shell) = setup {
                let pane = self.panes.get(shell);
                if !failed && pane.is_some_and(|p| p.alive() && (p.has_pending_command() || p.cmd_done_seq == p.typed_cmd_seq)) {
                    continue;
                }
                failed |= !pane.is_some_and(|p| p.last_cmd_exit == Some(0));
            }
            if !failed && !chat.driver_ready { continue; }
            let Some((_, prompt, _)) = chat.worktree_prompt.take() else { continue };
            if failed || chat.has_turns || chat.turn_state != TurnState::Idle {
                chat.push_system(t("Worktree task was not sent. Check setup and the active conversation.").into(), true);
                if chat.composer_text.is_empty() && chat.attachments.is_empty() {
                    chat.composer_text = prompt;
                } else {
                    chat.queued_prompts.push_front(QueuedPrompt { text: prompt, attachments: vec![] });
                    chat.queue_mode = QueueMode::NeedsResume;
                }
            } else {
                prepared.push((id, prompt));
            }
        }
        for (id, prompt) in prepared {
            if !self.send_background_chat_turn(id, prompt.clone(), prompt.clone())
                && let Some(chat) = self.chats.get_mut(&id)
            {
                chat.queued_prompts.push_front(QueuedPrompt { text: prompt, attachments: vec![] });
            }
        }
        // 1. Check interrupt-and-switch safety deadlines for Chat -> Terminal.
        let timed_out: Vec<PaneId> = self
            .chats
            .iter()
            .filter_map(|(&id, c)| {
                c.interrupt_deadline
                    .is_some_and(|dl| now >= dl && c.handoff.interrupting_to == Some(PaneMode::Terminal))
                    .then_some(id)
            })
            .collect();
        for id in timed_out {
            self.cancel_terminal_handoff(id);
        }

        // 2. Check queued Terminal -> Chat switches once the terminal agent becomes idle/done.
        let ready_for_chat: Vec<PaneId> = self
            .term_switch_queued
            .iter()
            .copied()
            .filter(|id| {
                self.panes.get(id).is_some_and(|p| {
                    p.tracker.agent.is_none()
                        || !matches!(p.tracker.status, Status::Running | Status::NeedsInput)
                })
            })
            .collect();
        for id in ready_for_chat {
            self.term_switch_queued.remove(&id);
            self.execute_handoff_to_chat(ctx, id, false);
        }
    }

    /// Stops all live structured chat driver subprocesses cleanly (called in `end_programs`).
    pub(crate) fn stop_all_chats(&mut self) {
        for chat in self.chats.values_mut() {
            chat.stop_driver();
        }
    }

    /// Compact plain-text transcript tail for the Command Palette mini-sheet
    /// and Mobile Companion streaming when a pane runs in Pure Chat mode.
    /// Walks items in reverse and stops as soon as `max_lines` are gathered (`O(max_lines)`).
    pub(crate) fn chat_preview_lines(&self, pane_id: PaneId, max_lines: usize) -> Vec<String> {
        let Some(chat) = self.chats.get(&pane_id) else {
            return Vec::new();
        };
        if max_lines == 0 {
            return Vec::new();
        }
        let mut tail_suffix: Vec<String> = Vec::new();
        if let Some(app) = &chat.pending_approval {
            tail_suffix.push(format!("? Approve: {}", app.title));
            if !app.detail.trim().is_empty() {
                tail_suffix.push(format!("  {}", app.detail.lines().next().unwrap_or("").trim()));
            }
        } else if let Some(q) = &chat.pending_question {
            let step = chat.question_draft.active_step.min(q.questions.len().saturating_sub(1));
            if let Some(first) = q.questions.get(step).or_else(|| q.questions.first()) {
                tail_suffix.push(format!("? {}", first.prompt));
            }
        } else if chat.turn_state == TurnState::Running {
            tail_suffix.push("… Working".to_string());
        }

        let need = max_lines.saturating_sub(tail_suffix.len());
        let mut rev_lines: Vec<String> = Vec::with_capacity(need.min(64));
        if need > 0 {
            for item in chat.items.iter().rev() {
                if rev_lines.len() >= need {
                    break;
                }
                match item {
                    ChatItem::User { text, .. } | ChatItem::Steer { text, .. } => {
                        let mut block: Vec<String> = Vec::new();
                        for (ix, ln) in text.lines().enumerate() {
                            let t = ln.trim();
                            if !t.is_empty() {
                                block.push(if ix == 0 { format!("› {t}") } else { format!("  {t}") });
                            }
                        }
                        for line in block.into_iter().rev() {
                            rev_lines.push(line);
                            if rev_lines.len() >= need {
                                break;
                            }
                        }
                    }
                    ChatItem::Assistant { text, .. } => {
                        for ln in text.lines().rev() {
                            let t = ln.trim_end();
                            if !t.is_empty() {
                                rev_lines.push(t.to_string());
                                if rev_lines.len() >= need {
                                    break;
                                }
                            }
                        }
                    }
                    ChatItem::ToolCall { title, target, status, .. } => {
                        let sym = match status {
                            tc_chat::ToolStatus::Running => "…",
                            tc_chat::ToolStatus::Done => "✓",
                            tc_chat::ToolStatus::Error => "✗",
                        };
                        let desc = if target.trim().is_empty() || target.trim() == title.trim() {
                            title.trim().to_string()
                        } else {
                            format!("{} {}", title.trim(), target.trim())
                        };
                        rev_lines.push(format!("[{sym} {desc}]"));
                    }
                    ChatItem::SystemNote { text, is_error, .. } => {
                        let prefix = if *is_error { "! " } else { "· " };
                        if let Some(first) = text.lines().next() {
                            rev_lines.push(format!("{prefix}{}", first.trim()));
                        }
                    }
                    ChatItem::Thinking { .. } | ChatItem::ResolvedTrace { .. } | ChatItem::UsageCard { .. } => {}
                }
            }
        }
        rev_lines.reverse();
        rev_lines.extend(tail_suffix);
        if rev_lines.is_empty() {
            rev_lines.push(format!("{} · Ready", chat.agent.label()));
        }
        if rev_lines.len() > max_lines {
            rev_lines.drain(..rev_lines.len() - max_lines);
        }
        rev_lines
    }

    /// Maps a Pure Chat pane's live pending approval/question & turn state into Companion's
    /// structured `AgentPrompt` + `AgentActivity` so mobile clients see & answer Chat prompts.
    pub(crate) fn chat_companion_prompt_and_activity(
        &self,
        pane_id: PaneId,
        secrets: &[String],
    ) -> (Option<crate::agent_prompt::AgentPrompt>, Option<crate::agent_prompt::AgentActivity>) {
        use crate::agent_prompt::{AgentActivity, AgentPrompt, DetailKind, OptionRole, PromptKind, PromptOption};
        let Some(chat) = self.chats.get(&pane_id) else {
            return (None, None);
        };
        let prompt = if let Some(app) = &chat.pending_approval {
            let mut options = vec![PromptOption {
                index: 0,
                label: "Allow once".into(),
                description: None,
                role: OptionRole::Allow,
                key: Some("y".into()),
                checked: None,
            }];
            let has_session = app.options.iter().any(|o| o.decision == ApprovalDecision::AllowSession);
            if has_session {
                options.push(PromptOption {
                    index: options.len(),
                    label: "Always allow".into(),
                    description: None,
                    role: OptionRole::AllowAlways,
                    key: Some("a".into()),
                    checked: None,
                });
            }
            options.push(PromptOption {
                index: options.len(),
                label: "Deny".into(),
                description: None,
                role: OptionRole::Deny,
                key: Some("n".into()),
                checked: None,
            });
            Some(AgentPrompt {
                id: crate::companion::native::approval_id(chat.driver_gen, &app.request_id),
                form_id: crate::companion::native::approval_id(chat.driver_gen, &app.request_id),
                kind: PromptKind::Permission,
                agent: Some(chat.agent.slug().into()),
                title: crate::profiles::redact_secrets(&app.title, secrets),
                question: Some("Approve this action?".into()),
                notes: Vec::new(),
                detail: (!app.detail.trim().is_empty())
                    .then(|| crate::profiles::redact_secrets(&app.detail, secrets)),
                detail_kind: Some(DetailKind::Command),
                step: None,
                multi: false,
                options,
                selected: 0,
                input: None,
                can_cancel: true,
                hint: None,
            })
        } else if let Some(q) = &chat.pending_question {
            let step = chat.question_draft.active_step.min(q.questions.len().saturating_sub(1));
            q.questions.get(step).or_else(|| q.questions.first()).map(|qi| {
                let options = qi
                    .options
                    .iter()
                    .enumerate()
                    .map(|(ix, opt)| PromptOption {
                        index: ix,
                        label: crate::profiles::redact_secrets(&opt.label, secrets),
                        description: opt
                            .description
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(|s| crate::profiles::redact_secrets(s, secrets)),
                        role: OptionRole::Neutral,
                        key: None,
                        checked: qi.multi_select.then(|| {
                            chat.question_draft
                                .selections
                                .get(&step)
                                .is_some_and(|s| s.iter().any(|sel| sel == &opt.label))
                        }),
                    })
                    .collect();
                AgentPrompt {
                    id: crate::companion::native::question_id(chat.driver_gen, &q.request_id, step),
                    form_id: format!("chat-q-{}-{}", chat.driver_gen, q.request_id),
                    kind: PromptKind::Question,
                    agent: Some(chat.agent.slug().into()),
                    title: crate::profiles::redact_secrets(qi.header.as_deref().unwrap_or("Question"), secrets),
                    question: Some(crate::profiles::redact_secrets(&qi.prompt, secrets)),
                    notes: Vec::new(),
                    detail: None,
                    detail_kind: None,
                    step: (q.questions.len() > 1).then(|| crate::agent_prompt::PromptStep {
                        index: step,
                        total: q.questions.len(),
                        labels: Vec::new(),
                        answered: (0..q.questions.len()).map(|i| chat.question_draft.selections.get(&i).is_some_and(|a| !a.is_empty())).collect(),
                    }),
                    multi: qi.multi_select,
                    options,
                    selected: 0,
                    input: None,
                    can_cancel: true,
                    hint: None,
                }
            })
        } else {
            None
        };
        let activity = Some(AgentActivity {
            working: chat.turn_state == TurnState::Running,
            label: match chat.turn_state {
                TurnState::Connecting => Some("Connecting…".into()),
                TurnState::Running => Some("Working…".into()),
                TurnState::WaitingApproval => Some("Waiting for approval".into()),
                TurnState::WaitingQuestion => Some("Waiting for answer".into()),
                TurnState::Idle => None,
            },
            detail: None,
            mode: chat.mode.clone(),
            model: Some(chat.current_model_label()),
        });
        (prompt, activity)
    }

    fn roots_for_profile(&self, profile_id: Option<&str>) -> tc_agent::sessions::Roots {
        let home = crate::paths::home_dir();
        let data = crate::paths::data_dir();
        let profiles = self.effective_profiles();
        let prof = profile_id.and_then(|id| profiles.iter().find(|p| p.id == id));
        crate::profiles::session_roots(prof, &home, data)
    }
}

/// True for local-only built-in slash commands that do not start a new agent turn and can
/// safely run immediately even while a turn is active (instead of being steered or queued).
pub(crate) fn is_local_chat_command(text: &str) -> bool {
    let text = text.trim();
    if !text.starts_with('/') { return false; }
    let cmd = text.to_ascii_lowercase();
    matches!(
        cmd.as_str(),
        "/usage"
            | "/quota"
            | "/plan"
            | "/status"
            | "/copy"
            | "/export"
            | "/undo"
            | "/rewind"
            | "/model"
            | "/effort"
            | "/mode"
            | "/help"
    )
}

/// Snapshots the currently visible terminal viewport text (available in both debug and release
/// builds) so `Terminal -> Chat` handoff can read live TUI footer settings (`model`/`effort`/`mode`).
fn read_pane_screen(shared: &tc_term::core::TermShared) -> String {
    use tc_term::alacritty_terminal::grid::Dimensions;
    use tc_term::alacritty_terminal::index::{Column, Line};
    let term = shared.term.lock();
    (0..term.screen_lines() as i32)
        .map(|l| {
            let row = &term.grid()[Line(l)];
            (0..term.columns())
                .map(|c| row[Column(c)].c)
                .collect::<String>()
                .trim_end()
                .to_string()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Extract a short subject locally. Keep identifiers intact and stop before follow-up
/// instructions, examples and logs. Never send a second model request to name a chat.
fn prompt_title(text: &str, secrets: &[String]) -> Option<String> {
    let mut text = text.trim();
    if text.starts_with("<conversation_handoff ") {
        text = text.split_once("</conversation_handoff>")?.1.trim();
    }
    let line = text.lines().map(str::trim).find(|s| !s.is_empty())?;
    let clean = crate::pane::clean_title(&crate::profiles::redact_secrets(line, secrets))?;
    let words: Vec<_> = clean.split_whitespace().collect();
    let mut start = 0;
    while start + 1 < words.len() && matches!(
        words[start].trim_end_matches([',', '!']).to_ascii_lowercase().as_str(),
        "tolong" | "coba" | "mohon" | "please" | "bantu" | "oke"
    ) {
        start += 1;
    }
    let mut title = String::new();
    for (i, word) in words[start..].iter().take(8).enumerate() {
        if i > 0 && title.chars().count() + 1 + word.chars().count() > 48 { break; }
        if i >= 3 && matches!(word.to_ascii_lowercase().as_str(), "supaya" | "agar" | "biar" | "kemudian" | "then") {
            break;
        }
        if i > 0 { title.push(' '); }
        title.push_str(word);
        if i >= 1 && word.ends_with(['.', '?', '!', ';', ',']) { break; }
    }
    let subject = title.trim_matches(['#', '*', '`', ' ']).trim_end_matches(['.', '?', '!', ';', ',']);
    let subject = if subject.is_empty() { &clean } else { subject };
    Some(subject.chars().take(48).collect())
}

/// Merges freshly hydrated transcript items into existing Chat items without losing rich
/// live `TurnMetrics` (duration, tokens, cost) recorded earlier in Chat mode while surfacing
/// every new turn completed in Terminal mode.
pub(crate) fn merge_hydrated_items(existing: &[ChatItem], mut hydrated: Vec<ChatItem>) -> Vec<ChatItem> {
    if hydrated.is_empty() {
        return existing.to_vec();
    }
    if !existing.is_empty() {
        let old_assistant_metrics: Vec<(&str, &TurnMetrics)> = existing
            .iter()
            .filter_map(|it| match it {
                ChatItem::Assistant { text, metrics: Some(m), .. } => Some((text.trim(), m)),
                _ => None,
            })
            .collect();
        let mut cursor = 0usize;
        for item in &mut hydrated {
            if let ChatItem::Assistant { text, metrics, .. } = item
                && metrics.as_ref().is_none_or(|m| m.duration_ms.is_none())
            {
                let t = text.trim();
                if let Some(pos) = old_assistant_metrics[cursor..]
                    .iter()
                    .position(|(old_t, _)| *old_t == t || (!t.is_empty() && old_t.starts_with(t)))
                {
                    *metrics = Some(old_assistant_metrics[cursor + pos].1.clone());
                    cursor += pos + 1;
                }
            }
        }
    }
    for (ix, item) in hydrated.iter_mut().enumerate() {
        let nid = ix as u64 + 1;
        match item {
            ChatItem::User { id, .. }
            | ChatItem::Steer { id, .. }
            | ChatItem::Thinking { id, .. }
            | ChatItem::ToolCall { id, .. }
            | ChatItem::Assistant { id, .. }
            | ChatItem::ResolvedTrace { id, .. }
            | ChatItem::UsageCard { id, .. }
            | ChatItem::SystemNote { id, .. } => *id = nid,
        }
    }
    hydrated
}

/// Builds a concise, UTF-8-safe Markdown transcript of recent Chat turns and active plan steps
/// for cross-provider Chat handoff (`Codex -> Antigravity`, `Claude -> Codex`, etc.).
pub(crate) fn build_chat_handoff_transcript(
    items: &[ChatItem],
    plan: &[PlanStep],
    max_chars: usize,
) -> String {
    let mut blocks: Vec<String> = Vec::new();
    let mut pending_tools: Vec<String> = Vec::new();
    let flush_tools = |tools: &mut Vec<String>, out: &mut Vec<String>| {
        if !tools.is_empty() {
            let shown: Vec<String> = tools.drain(..).take(8).collect();
            out.push(format!("_Actions: {}_", shown.join(" · ")));
        }
    };

    for item in items {
        match item {
            ChatItem::User { text, attachments, .. } | ChatItem::Steer { text, attachments, .. } => {
                flush_tools(&mut pending_tools, &mut blocks);
                let mut body = truncate_handoff_chars(text.trim(), 1_400);
                if !attachments.is_empty() {
                    let names: Vec<&str> = attachments.iter().map(|a| a.display_name.as_str()).collect();
                    if body.is_empty() {
                        body = format!("[Attachments: {}]", names.join(", "));
                    } else {
                        body.push_str(&format!("\n[Attachments: {}]", names.join(", ")));
                    }
                }
                if !body.is_empty() {
                    blocks.push(format!("**User:**\n{body}"));
                }
            }
            ChatItem::Assistant { text, .. } => {
                flush_tools(&mut pending_tools, &mut blocks);
                let body = truncate_handoff_chars(text.trim(), 1_800);
                if !body.is_empty() {
                    blocks.push(format!("**Assistant:**\n{body}"));
                }
            }
            ChatItem::ToolCall { title, target, status, .. } => {
                let t = title.trim();
                let g = truncate_handoff_chars(target.trim(), 90);
                let mark = if *status == ToolStatus::Error { " (failed)" } else { "" };
                let entry = if g.is_empty() || g == t {
                    format!("{t}{mark}")
                } else {
                    format!("{t} `{g}`{mark}")
                };
                if !entry.trim().is_empty() {
                    pending_tools.push(entry);
                }
            }
            _ => {}
        }
    }
    flush_tools(&mut pending_tools, &mut blocks);

    let mut plan_block = String::new();
    if !plan.is_empty() {
        plan_block.push_str("## Active Plan\n");
        for step in plan.iter().take(12) {
            let tag = match step.status {
                PlanStepStatus::Completed => "[x]",
                PlanStepStatus::InProgress => "[~]",
                PlanStepStatus::Skipped => "[-]",
                PlanStepStatus::Failed => "[!]",
                PlanStepStatus::Pending => "[ ]",
            };
            plan_block.push_str(&format!("- {tag} {}\n", step.label.trim()));
        }
    }

    // Keep the most recent blocks within `max_chars` so the new provider gets fresh, complete context.
    let budget = max_chars.saturating_sub(plan_block.len() + 64).max(400);
    let mut kept_rev: Vec<String> = Vec::new();
    let mut used = 0usize;
    let mut omitted = 0usize;
    for block in blocks.into_iter().rev() {
        let need = block.len() + 2;
        if used + need > budget && !kept_rev.is_empty() {
            omitted += 1;
            continue;
        }
        used += need;
        kept_rev.push(block);
    }
    kept_rev.reverse();

    let mut out = String::new();
    if !plan_block.is_empty() {
        out.push_str(&plan_block);
        out.push('\n');
    }
    if !kept_rev.is_empty() {
        out.push_str("## Prior Conversation\n");
        if omitted > 0 {
            out.push_str(&format!("_(Earlier {omitted} message(s) omitted for brevity.)_\n\n"));
        }
        out.push_str(&kept_rev.join("\n\n"));
    }
    out
}

fn truncate_handoff_chars(s: &str, max_chars: usize) -> String {
    let mut it = s.chars();
    let head: String = it.by_ref().take(max_chars).collect();
    if it.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

#[cfg(test)]
mod handoff_merge_tests {
    use super::*;

    #[test]
    fn provider_preview_keeps_the_source_session_across_restart() {
        let mut chat = ChatSession::new(AgentKind::Claude, None, None);
        chat.pending_handoff = Some(PendingChatHandoff {
            from_agent: AgentKind::Codex, from_profile: "one".into(),
            manual_switch: true, source_session: Some("original".into()),
            inline_context: "excerpt".into(), full_context: Some("longer excerpt".into()),
        });
        let saved = chat.to_save();
        let restored = ChatSession::new(AgentKind::Claude, Some(&saved), None);
        let pending = restored.pending_handoff.unwrap();
        assert!(pending.manual_switch);
        assert_eq!(pending.source_session.as_deref(), Some("original"));
        assert_eq!(pending.inline_context, "excerpt");
        assert!(pending.full_context.is_none());
        assert!(restored.items.is_empty());
    }

    #[test]
    fn onboarding_survives_legacy_switch_notices_but_never_hides_errors_or_messages() {
        let mut chat = ChatSession::new(AgentKind::Claude, None, None);
        chat.composer_text = "draft".into();
        chat.push_system("Switched to Claude Code (claude1)".into(), false);
        chat.push_system("Switched account from claude1 to claude2".into(), false);
        assert!(chat.show_onboarding());
        chat.push_system("Connection failed".into(), true);
        assert!(!chat.show_onboarding());
        chat.items.pop();
        chat.push_user("Hello".into());
        assert!(!chat.show_onboarding());
    }

    #[test]
    fn custom_answers_stay_with_their_step_and_combine_only_with_multiple_choices() {
        let cards = serde_json::json!([
            {"id":"format","question":"Format?", "options":["JSON","TOML"]},
            {"id":"os","question":"Targets?", "multiSelect":true, "options":["Mac","PC"]}
        ]);
        for mode in [QuestionSubmitMode::Rpc, QuestionSubmitMode::ReplyMessage] {
            let q = tc_chat::parse_questions_json("7", mode, &cards).unwrap();
            let mut draft = QuestionDraft::default();
            draft.custom.insert(0, "  ".into());
            assert!(!draft.answered(0));
            assert!(draft.answers(&q).is_none());
            draft.selections.insert(0, vec!["JSON".into()]);
            draft.custom.insert(0, "  YAML  ".into());
            assert!(draft.answers(&q).is_none());
            draft.custom.insert(1, "Linux".into());
            let answers = draft.answers(&q).unwrap();
            assert_eq!(answers["format"], ["YAML"]);
            assert_eq!(answers["os"], ["Linux"]);
            draft.selections.insert(1, vec!["Mac".into()]);
            assert_eq!(draft.answers(&q).unwrap()["os"], ["Mac", "Linux"]);
            draft.custom.insert(1, "Mac".into());
            assert_eq!(draft.answers(&q).unwrap()["os"], ["Mac"]);
        }
    }

    #[test]
    fn structured_answers_require_the_current_driver_step_and_question_state() {
        let mut chat = ChatSession::new(AgentKind::Codex, None, None);
        let cards = serde_json::json!([
            {"id":"first","question":"Format?", "options":["JSON","TOML"]},
            {"id":"second","question":"Targets?", "multiSelect":true, "options":["Mac","PC"]}
        ]);
        chat.pending_question = tc_chat::parse_questions_json("7", QuestionSubmitMode::Rpc, &cards);
        chat.turn_state = TurnState::WaitingQuestion;
        let first = chat.active_question_id().unwrap();
        assert!(!chat.select_answer(&first, Some(3), None, None));
        assert!(!chat.select_answer(&first, Some(1), Some("extra".into()), None));
        assert!(chat.question_draft.selections.is_empty());
        assert!(chat.select_answer(&first, Some(0), None, None));
        chat.question_draft.active_step = 1;
        assert!(!chat.select_answer(&first, Some(1), None, None));
        let second = chat.active_question_id().unwrap();
        assert!(chat.select_answer(&second, None, None, Some(vec![1, 0, 1])));
        assert_eq!(chat.question_draft.selections[&1], ["Mac", "PC"]);
        chat.driver_gen += 1;
        assert!(!chat.select_answer(&second, Some(0), None, None));
        let next = chat.active_question_id().unwrap();
        chat.turn_state = TurnState::WaitingApproval;
        assert!(!chat.select_answer(&next, Some(0), None, None));
    }

    #[test]
    fn agy_worker_matches_only_unambiguous_hydrogen_and_the_requested_effort() {
        let agy = AgentKind::Antigravity;
        let mut chat = ChatSession::new(agy, None, None);
        chat.model = Some("gemini-hydrogen".into());
        chat.effort = Some("low".into());
        chat.models = vec![ModelOption {
            id: "gemini-hydrogen".into(), label: "Gemini Hydrogen".into(), tag: None, efforts: vec![],
        }];
        assert_eq!(resolve_model_id(&chat.models, "gemini-4-hydrogen"), chat.model);
        assert!(chat.matches_selection(agy, Some("gemini-4-hydrogen-low"), None));
        assert!(!chat.matches_selection(agy, Some("gemini-4-hydrogen-high"), None));
        assert!(!chat.matches_selection(agy, Some("gemini-5-hydrogen-low"), None));
        assert!(!chat.matches_selection(AgentKind::Codex, None, None));
        chat.models.push(ModelOption {
            id: "gemini-5-hydrogen".into(), label: "Gemini 5 Hydrogen".into(), tag: None, efforts: vec![],
        });
        assert!(!chat.matches_selection(agy, Some("gemini-4-hydrogen-low"), None));
    }

    #[test]
    fn chat_title_extracts_the_request_and_skips_branch_context() {
        let prompt = "<conversation_handoff from=\"Codex\">Old subject\n</conversation_handoff>\n\nTolong Rapikan sidebar sesi agar mudah dibaca.\nLogs";
        assert_eq!(prompt_title(prompt, &[]).as_deref(), Some("Rapikan sidebar sesi"));
        assert_eq!(prompt_title("Please fix src/app.rs. Also test it.", &[]).as_deref(), Some("fix src/app.rs"));
        assert_eq!(prompt_title("  \n", &[]), None);
        assert_eq!(prompt_title("<conversation_handoff from=\"Codex\">history", &[]), None);
        let long = "設計".repeat(40);
        assert_eq!(prompt_title(&long, &[]).unwrap().chars().count(), 48);
        assert!(!prompt_title("Test demo-secret in chat", &["demo-secret".into()]).unwrap().contains("demo-secret"));
    }

    #[test]
    fn preserves_existing_turn_metrics_when_merging_new_terminal_turns() {
        let existing = vec![
            ChatItem::User { id: 1, text: "Reply ALPHA".into(), attachments: Vec::new() },
            ChatItem::Assistant {
                id: 2,
                text: "ALPHA".into(),
                done: true,
                metrics: Some(TurnMetrics {
                    duration_ms: Some(5100),
                    total_tokens: 10_200,
                    ..Default::default()
                }),
            },
        ];
        let hydrated = vec![
            ChatItem::User { id: 10, text: "Reply ALPHA".into(), attachments: Vec::new() },
            ChatItem::Assistant { id: 11, text: "ALPHA".into(), done: true, metrics: None },
            ChatItem::User { id: 12, text: "Reply BETA".into(), attachments: Vec::new() },
            ChatItem::Assistant { id: 13, text: "BETA".into(), done: true, metrics: None },
        ];
        let merged = merge_hydrated_items(&existing, hydrated);
        assert_eq!(merged.len(), 4);
        assert!(matches!(
            &merged[1],
            ChatItem::Assistant { text, metrics: Some(m), .. }
                if text == "ALPHA" && m.duration_ms == Some(5100) && m.total_tokens == 10_200
        ));
        assert!(matches!(&merged[2], ChatItem::User { text, .. } if text == "Reply BETA"));
        assert!(matches!(&merged[3], ChatItem::Assistant { text, metrics: None, .. } if text == "BETA"));
        // Never wipe existing items if hydration returns empty
        assert_eq!(merge_hydrated_items(&existing, Vec::new()).len(), 2);
    }

    #[test]
    fn full_provider_history_still_tracks_new_launches_and_preserves_live_tasks() {
        let mut chat = ChatSession::new(AgentKind::Codex, None, None);
        let event = |i, status: &str| ChatEvent::Subagent {
            thread: format!("agent-{i}"), task: None, status: Some(status.into()), message: None,
        };
        chat.apply_event(event(0, "running"));
        for i in 1..128 { chat.apply_event(event(i, "completed")); }
        chat.apply_event(event(128, "running"));
        assert_eq!(chat.subagents.len(), 128);
        assert_eq!(chat.live_provider_tasks().count(), 2);
        for i in [0, 128] { chat.apply_event(event(i, "completed")); }
        assert!(chat.live_provider_tasks().next().is_none());
    }

    #[test]
    fn launch_ack_and_late_snapshot_do_not_replace_workflow_results() {
        let mut chat = ChatSession::new(AgentKind::Claude, None, None);
        chat.apply_event(ChatEvent::ToolStarted {
            call_id: "wf".into(), kind: tc_chat::ToolKind::Subagent, title: "Workflow".into(),
            target: "Workflow".into(), input_preview: Some(r#"{"name":"Review","script":"private"}"#.into()), diff: None,
        });
        let run = |restart, tokens| ChatEvent::SubagentRun {
            thread: "wf".into(), previous: None, restart, workflow: true, task_id: Some("task".into()),
            parent: None, depth: None, background: true, tokens: Some(tokens), duration_ms: None,
        };
        let ack = || ChatEvent::ToolCompleted {
            call_id: "wf".into(), output: Some("async_launched".into()), diff: None, status: ToolStatus::Done,
        };
        chat.apply_event(run(false, 32));
        chat.apply_event(ack());
        assert!(chat.live_provider_tasks().any(|a| a.workflow));
        let task = &chat.subagents["wf"];
        assert_eq!(task.status.as_deref(), Some("background"));
        assert!(task.message.is_none() && task.elapsed.is_none());
        assert_eq!(task.task.as_deref(), Some("Review"));
        chat.apply_event(ChatEvent::Subagent {
            thread: "wf".into(), task: None, status: Some("completed".into()), message: Some("ready".into()),
        });
        chat.apply_event(run(false, 2));
        chat.apply_event(ChatEvent::Subagent {
            thread: "wf".into(), task: None, status: Some("running".into()), message: None,
        });
        chat.apply_event(ack());
        assert!(chat.live_provider_tasks().next().is_none());
        let task = &chat.subagents["wf"];
        assert_eq!(task.status.as_deref(), Some("completed"));
        assert_eq!(task.message.as_deref(), Some("ready"));
        assert_eq!(task.tokens, Some(32));
        chat.apply_event(run(true, 1));
        let task = &chat.subagents["wf"];
        assert_eq!(task.tokens, Some(1));
        assert!(task.message.is_none() && task.elapsed.is_none());
        chat.stop_driver();
        assert_eq!(chat.subagents["wf"].status.as_deref(), Some("unconfirmed"));
        chat.apply_event(run(false, 2));
        assert_eq!(chat.subagents["wf"].status.as_deref(), Some("running"));
    }

    #[test]
    fn provider_progress_is_per_agent_and_background_calls_are_not_completed_tasks() {
        let mut chat = ChatSession::new(AgentKind::Codex, None, None);
        for status in [Some("running"), Some("completed"), None] {
            chat.apply_event(ChatEvent::Subagent {
                thread: "worker".into(), task: Some("Audit".into()),
                status: status.map(str::to_owned), message: None,
            });
        }
        assert_eq!(chat.subagents.len(), 1);
        assert_eq!(chat.subagents["worker"].status.as_deref(), Some("completed"));
        let mut claude = ChatSession::new(AgentKind::Claude, None, None);
        claude.apply_event(ChatEvent::ToolStarted {
            call_id: "c1".into(), kind: tc_chat::ToolKind::Subagent, title: "Agent".into(),
            target: "Agent".into(), input_preview: Some(r#"{"description":"UI","run_in_background":true}"#.into()), diff: None,
        });
        claude.apply_event(ChatEvent::ToolCompleted {
            call_id: "c1".into(), output: None, diff: None, status: ToolStatus::Done,
        });
        assert_ne!(claude.subagents["c1"].status.as_deref(), Some("completed"));
        assert_eq!(claude.subagents["c1"].task.as_deref(), Some("UI"));
        for i in 0..15 {
            claude.apply_event(ChatEvent::SubagentActivity {
                thread: "c1".into(), model: Some("small".into()), step: Some(format!("Read {i}")),
            });
        }
        assert_eq!(claude.subagents["c1"].activity.len(), 12);
        assert_eq!(claude.subagents["c1"].activity[0], "Read 3");
        claude.apply_event(ChatEvent::Subagent {
            thread: "c1".into(), task: None, status: Some("completed".into()), message: Some("Report".into()),
        });
        claude.apply_event(ChatEvent::ToolCompleted {
            call_id: "c1".into(), output: Some("Started".into()), diff: None, status: ToolStatus::Done,
        });
        claude.apply_event(ChatEvent::Subagent {
            thread: "c2".into(), task: None, status: Some("running".into()), message: None,
        });
        claude.stop_driver();
        assert_eq!(claude.subagents["c1"].message.as_deref(), Some("Report"));
        assert_eq!(claude.subagents["c1"].status.as_deref(), Some("completed"));
        assert_eq!(claude.subagents["c2"].status.as_deref(), Some("interrupted"));
    }

    #[test]
    fn driver_error_and_exit_clears_running_state_and_deduplicates_banners() {
        let mut chat = ChatSession::new(AgentKind::Antigravity, None, None);
        chat.turn_state = TurnState::Running;
        chat.turn_started_at = Some(Instant::now());
        chat.items.push(ChatItem::ToolCall {
            id: 1,
            call_id: "c1".into(),
            kind: tc_chat::ToolKind::Bash,
            title: "Bash".into(),
            target: "cargo test".into(),
            input_preview: None,
            output: String::new(),
            diff: None,
            status: ToolStatus::Running,
            lines_added: 0,
            lines_removed: 0,
            duration_ms: None,
        });

        chat.apply_event(ChatEvent::Error("Could not start `agy acp`: No such file or directory".into()));
        // Identical consecutive error is deduplicated
        chat.apply_event(ChatEvent::Error("Could not start `agy acp`: No such file or directory".into()));
        assert_eq!(
            chat.items
                .iter()
                .filter(|it| matches!(it, ChatItem::SystemNote { is_error: true, .. }))
                .count(),
            1
        );

        chat.apply_event(ChatEvent::Exited {
            code: None,
            stderr_tail: "No such file or directory".into(),
        });
        assert_eq!(chat.turn_state, TurnState::Idle);
        assert!(chat.turn_started_at.is_none());
        assert!(chat.driver.is_none());
        assert!(matches!(
            &chat.items[0],
            ChatItem::ToolCall { status: ToolStatus::Error, .. }
        ));
    }

    #[test]
    fn builds_concise_chat_handoff_transcript_with_plan_and_tools() {
        let items = vec![
            ChatItem::User { id: 1, text: "Check git pull error".into(), attachments: vec![] },
            ChatItem::ToolCall {
                id: 2,
                call_id: "c1".into(),
                kind: tc_chat::ToolKind::Bash,
                title: "Ran".into(),
                target: "git pull".into(),
                input_preview: None,
                output: "fatal: read-only".into(),
                diff: None,
                status: ToolStatus::Error,
                lines_added: 0,
                lines_removed: 0,
                duration_ms: Some(120),
            },
            ChatItem::Assistant {
                id: 3,
                text: "Found hardcoded workspaceWrite in codex.rs.".into(),
                done: true,
                metrics: None,
            },
        ];
        let plan = vec![
            PlanStep { label: "Fix codex sandboxPolicy".into(), status: PlanStepStatus::Completed },
            PlanStep { label: "Run tests".into(), status: PlanStepStatus::InProgress },
        ];
        let md = build_chat_handoff_transcript(&items, &plan, 4_000);
        assert!(md.contains("## Active Plan"));
        assert!(md.contains("[x] Fix codex sandboxPolicy"));
        assert!(md.contains("[~] Run tests"));
        assert!(md.contains("**User:**\nCheck git pull error"));
        assert!(md.contains("Ran `git pull` (failed)"));
        assert!(md.contains("Found hardcoded workspaceWrite in codex.rs."));
    }

    #[test]
    fn plan_auto_closes_when_completed_or_job_finishes() {
        let mut chat = ChatSession::new(AgentKind::Antigravity, None, None);
        chat.apply_event(ChatEvent::TurnStarted { turn_id: None });
        chat.apply_event(ChatEvent::PlanUpdated {
            explanation: Some("Implement UI".into()),
            steps: vec![
                PlanStep { label: "Step 1".into(), status: PlanStepStatus::Completed },
                PlanStep { label: "Step 2".into(), status: PlanStepStatus::InProgress },
            ],
        });
        assert_eq!(chat.plan.len(), 2);
        assert!(!chat.plan_collapsed);

        // User collapses & expands freely during an active plan
        chat.plan_collapsed = true;
        assert!(chat.plan_collapsed);
        chat.plan_collapsed = false;
        assert!(!chat.plan_collapsed);

        // All steps finish while running -> auto-closes immediately
        chat.apply_event(ChatEvent::PlanUpdated {
            explanation: Some("Implement UI".into()),
            steps: vec![
                PlanStep { label: "Step 1".into(), status: PlanStepStatus::Completed },
                PlanStep { label: "Step 2".into(), status: PlanStepStatus::Completed },
            ],
        });
        assert!(chat.plan.is_empty(), "completed plan must auto-close immediately");

        // Unfinished plan when the job finishes -> auto-closes on TurnCompleted
        chat.apply_event(ChatEvent::TurnStarted { turn_id: None });
        chat.apply_event(ChatEvent::PlanUpdated {
            explanation: Some("Still pending".into()),
            steps: vec![PlanStep { label: "Step 1".into(), status: PlanStepStatus::InProgress }],
        });
        assert_eq!(chat.plan.len(), 1);
        chat.apply_event(ChatEvent::TurnCompleted { error: None, usage: None });
        assert!(chat.plan.is_empty(), "unfinished plan must auto-close when job finishes");

        // Driver exit also clears an active plan
        chat.apply_event(ChatEvent::TurnStarted { turn_id: None });
        chat.apply_event(ChatEvent::PlanUpdated {
            explanation: None,
            steps: vec![PlanStep { label: "Step 1".into(), status: PlanStepStatus::InProgress }],
        });
        assert_eq!(chat.plan.len(), 1);
        chat.apply_event(ChatEvent::Exited { code: Some(0), stderr_tail: String::new() });
        assert!(chat.plan.is_empty(), "active plan must clear when process exits");
    }

    #[test]
    fn codex_account_defaults_never_replace_the_conversation_selection() {
        let mut chat = ChatSession::new(AgentKind::Codex, None, None);
        let model = |id: &str| ModelOption {
            id: id.into(), label: id.into(), tag: None, efforts: vec!["low".into(), "high".into()],
        };
        let mut destination = crate::ade::ProfileSdkCatalog {
            models: vec![model("gpt-6-luna")],
            default_model: Some("gpt-6-luna".into()),
            efforts: vec!["low".into()],
            modes: fallback_modes(AgentKind::Codex),
        };
        chat.apply_profile_sdk_catalog(&destination);
        assert_eq!(chat.model.as_deref(), Some("gpt-6-luna"));
        chat.model = Some("gpt-6.3-astra".into());
        chat.effort = Some("high".into());
        for cache in [None, Some(false), Some(true)] {
            if let Some(includes_model) = cache {
                if includes_model { destination.models.push(model("gpt-6.3-astra")); }
                chat.apply_profile_sdk_catalog(&destination);
            } else {
                chat.reset_models_for_uncached_account_switch();
            }
            assert_eq!(chat.model.as_deref(), Some("gpt-6.3-astra"));
            assert_eq!(chat.effort.as_deref(), Some("high"));
        }
    }

    #[test]
    fn switching_account_sdk_catalogs_syncs_models_without_stale_pro_tier() {
        let pro_catalog = crate::ade::ProfileSdkCatalog {
            models: vec![
                ModelOption {
                    id: "gemini-4-neon".into(),
                    label: "Gemini 4 Neon".into(),
                    tag: None,
                    efforts: vec!["low".into(), "high".into()],
                },
                ModelOption {
                    id: "gemini-4-hydrogen".into(),
                    label: "Gemini 4 Hydrogen".into(),
                    tag: None,
                    efforts: vec!["low".into(), "medium".into(), "high".into()],
                },
            ],
            efforts: vec!["low".into(), "high".into()],
            modes: fallback_modes(AgentKind::Antigravity),
            default_model: Some("gemini-4-neon".into()),
        };
        let free_catalog = crate::ade::ProfileSdkCatalog {
            models: vec![ModelOption {
                id: "gemini-4-hydrogen".into(),
                label: "Gemini 4 Hydrogen".into(),
                tag: None,
                efforts: vec!["low".into(), "medium".into(), "high".into()],
            }],
            efforts: vec!["low".into(), "medium".into(), "high".into()],
            modes: fallback_modes(AgentKind::Antigravity),
            default_model: Some("gemini-4-hydrogen".into()),
        };

        let mut chat = ChatSession::new(AgentKind::Antigravity, None, None);
        chat.apply_profile_sdk_catalog(&pro_catalog);
        assert_eq!(chat.models.len(), 2);
        assert_eq!(chat.model.as_deref(), Some("gemini-4-neon"));

        // Switch Pro -> Free: Neon vanishes instantaneously and active model falls back to Hydrogen.
        chat.apply_profile_sdk_catalog(&free_catalog);
        assert_eq!(chat.models.len(), 1);
        assert_eq!(chat.models[0].id, "gemini-4-hydrogen");
        assert_eq!(chat.model.as_deref(), Some("gemini-4-hydrogen"));

        // Free -> Pro: both models are available, so keep the conversation on Hydrogen.
        chat.apply_profile_sdk_catalog(&pro_catalog);
        assert_eq!(chat.models.len(), 2);
        assert_eq!(chat.model.as_deref(), Some("gemini-4-hydrogen"));

        chat.model = Some("gemini-4-neon".into());
        // Even if Ready omits current_model or sends only Free models, reconcile evicts Neon.
        chat.apply_event(ChatEvent::ConfigUpdated {
            models: Some(free_catalog.models.clone()),
            current_model: None,
            efforts: Some(free_catalog.efforts.clone()),
            current_effort: None,
            modes: None,
            current_mode: None,
        });
        assert_eq!(chat.model.as_deref(), Some("gemini-4-hydrogen"));
    }

    #[test]
    fn bypass_mode_survives_server_updates_and_plan_blocks_bypass() {
        let mut chat = ChatSession::new(AgentKind::Antigravity, None, None);
        chat.mode = tc_chat::bypass_mode_id(AgentKind::Antigravity).map(str::to_string);
        assert!(is_bypass_mode(AgentKind::Antigravity, chat.mode.as_deref()));

        // Server reports modes without synthetic "bypass" + omits/sets current_mode -> Bypass option kept
        chat.apply_event(ChatEvent::Ready {
            session_id: Some("conv-1".into()),
            models: Vec::new(),
            current_model: None,
            efforts: Vec::new(),
            current_effort: None,
            modes: vec![
                ModeOption { id: "default".into(), label: "Ask".into(), description: String::new() },
                ModeOption { id: "auto".into(), label: "Auto".into(), description: String::new() },
                ModeOption { id: "plan".into(), label: "Plan".into(), description: String::new() },
            ],
            current_mode: Some("bypass".into()),
            capabilities: ProviderCapabilities::default_for(AgentKind::Antigravity),
        });
        assert!(chat.modes.iter().any(|m| m.id == "bypass"));
        assert_eq!(chat.mode.as_deref(), Some("bypass"));

        // Switching into Plan must never be treated as bypass.
        chat.apply_event(ChatEvent::ConfigUpdated {
            models: None,
            current_model: None,
            efforts: None,
            current_effort: None,
            modes: Some(vec![
                ModeOption { id: "auto".into(), label: "Auto".into(), description: String::new() },
                ModeOption { id: "plan".into(), label: "Plan".into(), description: String::new() },
            ]),
            current_mode: Some("plan".into()),
        });
        assert!(chat.modes.iter().any(|m| m.id == "bypass"));
        assert!(!is_bypass_mode(AgentKind::Antigravity, chat.mode.as_deref()));
    }

    #[test]
    fn account_switch_catalog_clears_stale_efforts_and_sync_flags() {
        let mut chat = ChatSession::new(AgentKind::Antigravity, None, None);
        chat.sdk_syncing = true;
        chat.driver_profile_id = Some("agy1".into());
        let rich = crate::ade::ProfileSdkCatalog {
            models: vec![ModelOption {
                id: "gemini-4-neon".into(),
                label: "Gemini 4 Neon".into(),
                tag: None,
                efforts: vec!["high".into(), "xhigh".into()],
            }],
            efforts: vec!["high".into(), "xhigh".into()],
            modes: fallback_modes(AgentKind::Antigravity),
            default_model: Some("gemini-4-neon".into()),
        };
        chat.apply_profile_sdk_catalog(&rich);
        assert_eq!(chat.effort.as_deref(), Some("high"));

        // Switching to a catalog with no efforts must clear stale `effort` immediately.
        let minimal = crate::ade::ProfileSdkCatalog {
            models: vec![ModelOption {
                id: "gemini-4-hydrogen".into(),
                label: "Gemini 4 Hydrogen".into(),
                tag: None,
                efforts: vec![],
            }],
            efforts: vec![],
            modes: fallback_modes(AgentKind::Antigravity),
            default_model: Some("gemini-4-hydrogen".into()),
        };
        chat.apply_profile_sdk_catalog(&minimal);
        assert!(chat.efforts.is_empty());
        assert!(chat.effort.is_none());
        assert!(!chat.capabilities.supports_effort);

        // Uncached switch drops previous models and flags syncing until live Ready arrives.
        chat.sdk_syncing = false;
        chat.reset_models_for_uncached_account_switch();
        assert!(chat.sdk_syncing);
        assert_eq!(chat.models[0].id, "default");

        chat.apply_event(ChatEvent::Ready {
            session_id: Some("conv-9".into()),
            models: minimal.models.clone(),
            current_model: Some("gemini-4-hydrogen".into()),
            efforts: Vec::new(),
            current_effort: None,
            modes: minimal.modes.clone(),
            current_mode: Some("auto".into()),
            capabilities: ProviderCapabilities::default_for(AgentKind::Antigravity),
        });
        assert!(!chat.sdk_syncing);
        assert!(chat.driver_ready);

        chat.sdk_syncing = true;
        chat.stop_driver();
        assert!(!chat.sdk_syncing);
        assert!(chat.driver_profile_id.is_none());
    }

    #[test]
    fn global_search_matches_local_message_and_tool_ids_without_changing_the_open_query() {
        let mut chat = ChatSession::new(AgentKind::Codex, None, None);
        chat.push_user("Cari 🔎 Sidebar".into());
        chat.apply_event(ChatEvent::ToolStarted {
            call_id: "read-1".into(), kind: tc_chat::ToolKind::Read,
            title: "Read".into(), target: "sidebar.rs".into(), input_preview: None, diff: None,
        });
        chat.search_query = "Cari".into();
        let matches: Vec<_> = chat.matching_items(" SIDEBAR ").collect();
        assert_eq!(matches.len(), 2);
        for (_, text, at) in &matches {
            assert!(text[*at..].to_ascii_lowercase().starts_with("sidebar"));
        }
        assert_eq!(chat.search_match_ids(), vec![matches[0].0]);
        let ids: Vec<_> = matches.into_iter().map(|(id, _, _)| id).collect();
        chat.search_query = "sidebar".into();
        assert_eq!(chat.search_match_ids(), ids);
        assert_eq!(chat.matching_items(" ").count(), 0);
    }

    #[test]
    fn reply_question_holds_the_queue_only_until_the_answer_completes() {
        let mut chat = ChatSession::new(AgentKind::Codex, None, None);
        chat.apply_event(ChatEvent::TurnStarted { turn_id: Some("ask".into()) });
        chat.queued_prompts.push_back(QueuedPrompt { text: "later".into(), attachments: vec![] });
        let cards = serde_json::json!([{"id":"format","question":"Format?", "options":["JSON","TOML"]}]);
        let q = tc_chat::parse_questions_json("7", QuestionSubmitMode::ReplyMessage, &cards).unwrap();
        chat.apply_event(ChatEvent::QuestionRequested(q));
        chat.apply_event(ChatEvent::TurnCompleted { error: None, usage: None });
        assert!(chat.can_reply_directly());
        assert!(!chat.can_advance_queue());
        chat.pending_question = None;
        chat.apply_event(ChatEvent::TurnStarted { turn_id: Some("reply".into()) });
        chat.apply_event(ChatEvent::TurnCompleted { error: None, usage: None });
        assert!(chat.can_advance_queue());
        assert_eq!(chat.queued_prompts[0].text, "later");
    }

    #[test]
    fn queue_waits_for_a_successful_retry_and_keeps_explicit_holds() {
        for held in [false, true] {
            let mut chat = ChatSession::new(AgentKind::Codex, None, None);
            chat.apply_event(ChatEvent::TurnStarted { turn_id: Some("original".into()) });
            chat.queued_prompts.push_back(QueuedPrompt { text: "next".into(), attachments: vec![] });
            if held { chat.queue_mode = QueueMode::NeedsResume; }
            for _ in 0..2 {
                chat.apply_event(ChatEvent::Error("usage limit".into()));
                chat.apply_event(ChatEvent::TurnCompleted { error: Some("usage limit".into()), usage: None });
                assert!(!chat.can_advance_queue());
                assert_eq!(chat.queue_mode, if held { QueueMode::NeedsResume } else { QueueMode::AwaitingRetry });
                chat.queue_retry_submitted();
                chat.apply_event(ChatEvent::TurnStarted { turn_id: Some("continuation".into()) });
                assert!(!chat.can_advance_queue());
                assert_eq!(chat.queue_is_paused(), held);
            }
            chat.apply_event(ChatEvent::TurnCompleted { error: None, usage: None });
            assert_eq!(chat.can_advance_queue(), !held);
        }
    }

    #[test]
    fn queue_waits_for_resume_after_error_interrupt_or_edit() {
        for reason in ["success", "error", "interrupted", "editing"] {
            let mut chat = ChatSession::new(AgentKind::Codex, None, None);
            assert!(!chat.should_queue());
            chat.apply_event(ChatEvent::TurnStarted { turn_id: Some("active".into()) });
            assert!(chat.should_queue());
            chat.queued_prompts.push_back(QueuedPrompt { text: "later".into(), attachments: vec![] });
            if reason == "interrupted" { chat.apply_event(ChatEvent::TurnInterrupted); }
            if reason == "editing" { assert!(chat.begin_queue_edit(0)); }
            let error = (reason == "error").then(|| "failure".into());
            chat.apply_event(ChatEvent::TurnCompleted { error, usage: None });
            assert!(chat.should_queue());
            assert_eq!(chat.can_advance_queue(), reason == "success");
            assert!(chat.active_turn_id.is_none());
        }
    }

    #[test]
    fn stale_steer_ack_cannot_discard_a_new_draft_or_create_a_user_turn() {
        let mut chat = ChatSession::new(AgentKind::Codex, None, None);
        chat.apply_event(ChatEvent::TurnStarted { turn_id: Some("current".into()) });
        chat.pending_steer = Some(PendingSteer::Composer(QueuedPrompt { text: "update".into(), attachments: vec![] }));
        chat.composer_text = "new draft".into();
        chat.apply_event(ChatEvent::SteerResult { turn_id: "previous".into(), accepted: true });
        assert!(matches!(&chat.pending_steer, Some(PendingSteer::Composer(s)) if s.text == "update"));
        chat.apply_event(ChatEvent::TurnCompleted { error: None, usage: None });
        chat.apply_event(ChatEvent::SteerResult { turn_id: "current".into(), accepted: true });
        assert_eq!(chat.composer_text, "new draft\nupdate");
        assert!(!chat.items.iter().any(|i| matches!(i, ChatItem::Steer { .. } | ChatItem::User { .. })));
    }

    #[test]
    fn async_answer_ack_only_closes_the_matching_question_and_preserves_input() {
        let cards = serde_json::json!([{"id":"format","question":"Format?\nJSON  or TOML?", "options":["JSON","TOML"]}]);
        let question = |id| tc_chat::parse_questions_json(id, QuestionSubmitMode::ReplyMessage, &cards).unwrap();
        for (accepted, replacement) in [(true, false), (false, false), (true, true)] {
            let mut chat = ChatSession::new(AgentKind::Codex, None, None);
            chat.apply_event(ChatEvent::TurnStarted { turn_id: Some("current".into()) });
            chat.apply_event(ChatEvent::QuestionRequested(question("7")));
            assert!(!chat.can_reply_directly());
            chat.composer_text = "draft".into();
            chat.attachments.push(ChatAttachment::from_path("draft.png".into()));
            chat.queued_prompts.push_back(QueuedPrompt { text: "later".into(), attachments: vec![] });
            chat.pending_steer = Some(PendingSteer::Answer { request_id: "7".into(), text: "JSON".into(), caption: question("7").first_prompt().into() });
            assert!(chat.sending_answer("7") && !chat.sending_answer("8"));
            if replacement { chat.apply_event(ChatEvent::QuestionRequested(question("8"))); }
            chat.question_draft.custom.insert(0, "typed".into());
            chat.apply_event(ChatEvent::SteerResult { turn_id: "current".into(), accepted });
            assert!(chat.pending_steer.is_none());
            assert_eq!(chat.composer_text, "draft");
            assert_eq!(chat.attachments[0].display_name, "draft.png");
            assert_eq!(chat.queued_prompts[0].text, "later");
            assert_eq!(chat.items.iter().filter(|i| matches!(i, ChatItem::Steer { text, .. } if text == "JSON")).count(),
                usize::from(accepted));
            if accepted {
                assert!(chat.items.iter().any(|item| matches!(item,
                    ChatItem::Steer { question: Some(q), .. } if q == "Format?\nJSON  or TOML?")));
            }
            if accepted && !replacement {
                assert!(chat.pending_question.is_none() && chat.question_draft.custom.is_empty());
                assert_eq!(chat.turn_state, TurnState::Running);
            } else {
                assert_eq!(chat.pending_question.as_ref().unwrap().request_id, if replacement { "8" } else { "7" });
                assert_eq!(chat.question_draft.custom[&0], "typed");
                assert_eq!(chat.turn_state, TurnState::WaitingQuestion);
                chat.apply_event(ChatEvent::TurnCompleted { error: None, usage: None });
                assert!(chat.can_reply_directly() && !chat.can_advance_queue());
            }
        }
    }

    #[test]
    fn blocking_questions_and_approvals_require_their_own_response() {
        let mut chat = ChatSession::new(AgentKind::Codex, None, None);
        chat.apply_event(ChatEvent::TurnStarted { turn_id: Some("current".into()) });
        let cards = serde_json::json!([{"id":"format","question":"Format?", "options":["JSON","TOML"]}]);
        let q = tc_chat::parse_questions_json("7", QuestionSubmitMode::Rpc, &cards).unwrap();
        chat.apply_event(ChatEvent::QuestionRequested(q));
        assert_eq!(chat.steer_unavailable(), Some(t("Answer the blocking question before steering.")));
        chat.turn_state = TurnState::WaitingApproval;
        assert_eq!(chat.steer_unavailable(), Some(t("Resolve the approval before steering.")));
    }

    #[test]
    fn queued_steer_only_consumes_the_selected_row_after_confirmation() {
        for result in [Some(true), Some(false), None] {
            let mut chat = ChatSession::new(AgentKind::Codex, None, None);
            chat.apply_event(ChatEvent::TurnStarted { turn_id: Some("active".into()) });
            for text in ["same", "middle", "same", "last"] {
                chat.queued_prompts.push_back(QueuedPrompt { text: text.into(), attachments: vec![] });
            }
            chat.composer_text = "draft".into();
            chat.pending_steer = Some(PendingSteer::Queued(2));
            chat.apply_event(ChatEvent::SteerResult { turn_id: "old".into(), accepted: true });
            assert_eq!(chat.steering_row(), Some(2));
            if let Some(accepted) = result {
                chat.apply_event(ChatEvent::SteerResult { turn_id: "active".into(), accepted });
            } else {
                chat.apply_event(ChatEvent::TurnCompleted { error: None, usage: None });
                assert_eq!(chat.queue_mode, QueueMode::NeedsResume);
            }
            chat.apply_event(ChatEvent::SteerResult { turn_id: "active".into(), accepted: true });
            let left: Vec<_> = chat.queued_prompts.iter().map(|q| q.text.as_str()).collect();
            if result == Some(true) {
                assert_eq!(left, ["same", "middle", "last"]);
            } else {
                assert_eq!(left, ["same", "middle", "same", "last"]);
            }
            assert_eq!(chat.steering_row(), None);
            assert_eq!(chat.composer_text, "draft");
            assert_eq!(chat.items.iter().filter(|it| matches!(it, ChatItem::Steer { .. })).count(), usize::from(result == Some(true)));
        }
    }

    #[test]
    fn completion_closes_all_parallel_tools_in_the_current_turn() {
        for error in [None, Some("disconnected".to_owned())] {
            let mut chat = ChatSession::new(AgentKind::Codex, None, None);
            chat.push_user("Read files".into());
            for n in 0..12 {
                chat.apply_event(ChatEvent::ToolStarted {
                    call_id: format!("read-{n}"), kind: tc_chat::ToolKind::Read,
                    title: "Read".into(), target: format!("file-{n}"), input_preview: None, diff: None,
                });
            }
            chat.pending_steer = Some(PendingSteer::Composer(QueuedPrompt { text: "use the sidebar".into(), attachments: vec![] }));
            chat.finish_steer(true);
            assert_eq!(chat.matching_items("sidebar").count(), 1);
            let expected = if error.is_some() { ToolStatus::Error } else { ToolStatus::Done };
            chat.apply_event(ChatEvent::TurnCompleted { error, usage: None });
            assert_eq!(chat.items.iter().filter(|it| matches!(it,
                ChatItem::ToolCall { status, .. } if *status == expected)).count(), 12);
        }
    }

    #[test]
    fn streaming_events_preserve_scrolled_up_position_until_explicit_jump() {
        let mut chat = ChatSession::new(AgentKind::Antigravity, None, None);
        chat.push_user("Explain this".into());
        assert!(!chat.scrolled_up);
        assert!(chat.scroll_to_bottom);
        chat.scroll_to_bottom = false;

        // Simulate user scrolling up while the turn streams.
        chat.scrolled_up = true;

        chat.apply_event(ChatEvent::TurnStarted { turn_id: None });
        chat.apply_event(ChatEvent::ThinkingDelta("thinking...".into()));
        chat.apply_event(ChatEvent::TextDelta("streaming line 1\n".into()));
        chat.apply_event(ChatEvent::TextDelta("streaming line 2\n".into()));
        chat.apply_event(ChatEvent::ToolStarted {
            call_id: "c1".into(),
            kind: tc_chat::ToolKind::Read,
            title: "Read".into(),
            target: "src/main.rs".into(),
            input_preview: None,
            diff: None,
        });
        chat.apply_event(ChatEvent::TurnCompleted {
            error: Some("err".into()),
            usage: None,
        });
        chat.apply_event(ChatEvent::Error("another err".into()));

        assert!(chat.scrolled_up, "streaming updates must not clear scrolled_up");
        assert!(!chat.scroll_to_bottom, "streaming updates must not force-scroll back to bottom");

        // Sending a new prompt or clicking jump-to-bottom explicitly resumes following bottom.
        chat.jump_to_bottom();
        assert!(!chat.scrolled_up);
        assert!(chat.scroll_to_bottom);
        assert!(chat.scroll_snap_frames > 0);
    }
}
