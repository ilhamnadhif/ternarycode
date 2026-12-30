//! Agent-agnostic canonical chat models, capabilities, events, and commands.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tc_core::agent::AgentKind;

/// Stdio MCP server definition passed to ACP agents in `session/new` and `session/load`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcpMcpServer {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

/// Launch configuration for a structured chat driver process.
#[derive(Clone, Debug)]
pub struct ChatAgentConfig {
    pub agent: AgentKind,
    /// Executable program name or path (e.g. `"claude"`, `"codex"`, `"agy"`, `"opencode"`, `"gemini"`).
    pub program: String,
    /// Optional extra CLI arguments (e.g. from a custom preset or TernaryCode MCP/hook flags).
    pub extra_args: Vec<String>,
    pub cwd: PathBuf,
    pub env: BTreeMap<String, String>,
    pub unset_env: Vec<String>,
    /// Optional stdio MCP servers forwarded to ACP `session/new` & `session/load` (e.g. TernaryCode Browser MCP).
    pub mcp_servers: Vec<AcpMcpServer>,
    /// Existing CLI session/thread/conversation ID to resume seamlessly.
    pub resume_session_id: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub mode: Option<String>,
    /// True when permission prompts should be bypassed automatically without user approval cards
    /// (ignored while explicitly in read-only `"plan"` mode).
    pub bypass_permissions: bool,
}

/// One selectable model advertised by an agent (or fallback defaults before init finishes).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelOption {
    pub id: String,
    pub label: String,
    pub tag: Option<String>,
    /// Reasoning effort levels supported by this specific model (empty if unsupported).
    pub efforts: Vec<String>,
}

/// One selectable execution / permission mode advertised by an agent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModeOption {
    pub id: String,
    pub label: String,
    pub description: String,
}

/// Active model / reasoning effort / execution mode synced across Terminal TUI <-> Chat UI.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionSettings {
    /// Model ID or display label (resolved against the driver's live `models` list).
    pub model: Option<String>,
    /// Normalized reasoning effort (`"low"`, `"medium"`, `"high"`, `"xhigh"`, `"max"`).
    pub effort: Option<String>,
    /// Execution / permission mode ID (`"default"`, `"plan"`, `"accept-edits"`, `"auto"`, etc.).
    pub mode: Option<String>,
}

impl SessionSettings {
    pub fn is_empty(&self) -> bool {
        self.model.is_none() && self.effort.is_none() && self.mode.is_none()
    }

    /// Merges `self` (higher priority, e.g. live TUI status bar) with `fallback` (e.g. disk transcript).
    pub fn merged_with(self, fallback: Self) -> Self {
        Self {
            model: self.model.or(fallback.model),
            effort: self.effort.or(fallback.effort),
            mode: self.mode.or(fallback.mode),
        }
    }
}

fn norm_key(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

pub fn hydrogen_alias_unambiguous(models: &[ModelOption]) -> bool {
    !models.iter().any(|m| m.id.starts_with("gemini-") && m.id.ends_with("-hydrogen")
        && !matches!(m.id.as_str(), "gemini-4-hydrogen" | "gemini-hydrogen"))
}

/// Matches a desired model ID or display name (e.g. `"Gemini 4 Hydrogen"`, `"gemini-4-hydrogen"`,
/// `"Opus 5.5"`, `"GPT-6-Luna"`, `"Grok 4.6 XHigh juan"`) against a driver's live `models` list.
pub fn resolve_model_id(models: &[ModelOption], wanted: &str) -> Option<String> {
    let w = wanted.trim();
    if w.is_empty() || w.eq_ignore_ascii_case("default") {
        return None;
    }
    // 1. Exact ID match (case-insensitive)
    if let Some(m) = models.iter().find(|m| m.id.eq_ignore_ascii_case(w)) {
        return Some(m.id.clone());
    }
    // Agy 1.6 can omit the generation in ACP while its CLI catalog includes it.
    if w == "gemini-4-hydrogen" && hydrogen_alias_unambiguous(models)
        && models.iter().any(|m| m.id == "gemini-hydrogen")
    {
        return Some("gemini-hydrogen".into());
    }
    // 2. Exact label match (case-insensitive)
    if let Some(m) = models.iter().find(|m| m.label.eq_ignore_ascii_case(w)) {
        return Some(m.id.clone());
    }
    // 3. Exact tag/resolvedModel match (e.g. Claude `claude-opus-4-6`)
    if let Some(m) = models
        .iter()
        .find(|m| m.tag.as_deref().is_some_and(|t| t.eq_ignore_ascii_case(w)))
    {
        return Some(m.id.clone());
    }
    // 4. Normalized alphanumeric match (handles `"Gemini 4 Hydrogen"` <-> `"gemini-4-hydrogen"`,
    //    `"Grok 4.6 XHigh juan"` <-> `"juan/grok-4.6-xhigh"`, `"Opus 5.5"` <-> `"Default (Opus 5.5)"`)
    let wn = norm_key(w);
    if wn.len() < 3 {
        return None;
    }
    if let Some(m) = models
        .iter()
        .find(|m| norm_key(&m.id) == wn || norm_key(&m.label) == wn)
    {
        return Some(m.id.clone());
    }
    // Handle trailing provider token from OpenCode status line:
    // - `"Grok 4.6 XHigh juan"` -> `"juan/grok-4.6-xhigh"`
    // - `"GLM-5.4 Z.AI Coding Plan"` -> `"Z.AI Coding Plan/GLM-5.4"`
    if let Some((head, prov)) = w.rsplit_once(' ') {
        let swapped = format!("{prov}/{head}");
        let sn = norm_key(&swapped);
        if let Some(m) = models
            .iter()
            .find(|m| norm_key(&m.id) == sn || norm_key(&m.label) == norm_key(head))
        {
            return Some(m.id.clone());
        }
    }
    if let Some(m) = models.iter().find(|m| {
        m.label
            .split_once('/')
            .is_some_and(|(prov, name)| norm_key(&format!("{name} {prov}")) == wn)
    }) {
        return Some(m.id.clone());
    }
    // Substring fallback (prefer non-"default" specific model entries first)
    models
        .iter()
        .filter(|m| !m.id.eq_ignore_ascii_case("default"))
        .find(|m| {
            let id_n = norm_key(&m.id);
            let lb_n = norm_key(&m.label);
            let tg_n = m.tag.as_deref().map(norm_key).unwrap_or_default();
            id_n.contains(&wn)
                || wn.contains(&id_n) && id_n.len() >= 4
                || lb_n.contains(&wn)
                || (!tg_n.is_empty() && (tg_n.contains(&wn) || wn.contains(&tg_n)))
        })
        .map(|m| m.id.clone())
}

/// Matches a desired effort string against a driver's supported efforts list (normalizing aliases).
pub fn resolve_effort(efforts: &[String], wanted: &str) -> Option<String> {
    let w = wanted.trim().to_ascii_lowercase();
    if w.is_empty() {
        return None;
    }
    let canonical = match w.as_str() {
        "med" => "medium",
        "extra" | "extra-high" | "extra_high" => "xhigh",
        "min" => "minimal",
        other => other,
    };
    efforts
        .iter()
        .find(|e| e.eq_ignore_ascii_case(canonical) || e.eq_ignore_ascii_case(&w))
        .cloned()
}

/// Matches a desired mode ID or label against a driver's supported modes list.
pub fn resolve_mode_id(modes: &[ModeOption], wanted: &str) -> Option<String> {
    let w = wanted.trim();
    if w.is_empty() {
        return None;
    }
    if let Some(m) = modes
        .iter()
        .find(|m| m.id.eq_ignore_ascii_case(w) || m.label.eq_ignore_ascii_case(w))
    {
        return Some(m.id.clone());
    }
    let wn = norm_key(w);
    if let Some(m) = modes
        .iter()
        .find(|m| norm_key(&m.id) == wn || norm_key(&m.label) == wn)
    {
        return Some(m.id.clone());
    }
    if matches!(wn.as_str(), "bypass" | "bypasspermissions" | "never" | "yolo") {
        return modes
            .iter()
            .find(|m| {
                matches!(
                    m.id.to_ascii_lowercase().as_str(),
                    "bypass" | "bypasspermissions" | "never" | "yolo"
                )
            })
            .map(|m| m.id.clone());
    }
    None
}

/// Canonical virtual mode ID injected for ACP agents whose server `configOptions` omit a full
/// permission-bypass option (e.g. `Antigravity` `auto`, `OpenCode` `build`).
pub const CHAT_BYPASS_MODE_ID: &str = "bypass";

/// Returns the canonical Chat mode ID representing full permission bypass for `agent`.
pub fn bypass_mode_id(agent: AgentKind) -> Option<&'static str> {
    match agent {
        AgentKind::Claude => Some("bypassPermissions"),
        AgentKind::Codex => Some("never"),
        AgentKind::Gemini => Some("yolo"),
        AgentKind::Antigravity | AgentKind::OpenCode => Some(CHAT_BYPASS_MODE_ID),
        AgentKind::Copilot | AgentKind::Custom | AgentKind::Devin => None,
    }
}

/// Returns true when `mode` represents full permission bypass for `agent` (never true in `plan`).
pub fn is_bypass_mode(agent: AgentKind, mode: Option<&str>) -> bool {
    let Some(m) = mode.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    if m.eq_ignore_ascii_case("plan") {
        return false;
    }
    match agent {
        AgentKind::Claude => {
            m.eq_ignore_ascii_case("bypassPermissions") || m.eq_ignore_ascii_case("bypass")
        }
        AgentKind::Codex => {
            m.eq_ignore_ascii_case("never")
                || m.eq_ignore_ascii_case("bypass")
                || m.eq_ignore_ascii_case("bypassPermissions")
        }
        AgentKind::Gemini => {
            m.eq_ignore_ascii_case("yolo")
                || m.eq_ignore_ascii_case("bypass")
                || m.eq_ignore_ascii_case("bypassPermissions")
        }
        AgentKind::Antigravity | AgentKind::OpenCode | AgentKind::Copilot | AgentKind::Custom | AgentKind::Devin => {
            m.eq_ignore_ascii_case("bypass") || m.eq_ignore_ascii_case("bypassPermissions")
        }
    }
}

/// Maps UI mode `ui_mode` to the underlying ACP server wire mode so virtual client-side `"bypass"`
/// never sends an unrecognized mode ID in `session/set_mode` / `session/set_config_option`.
pub fn acp_wire_mode(agent: AgentKind, ui_mode: &str) -> &str {
    if ui_mode.eq_ignore_ascii_case(CHAT_BYPASS_MODE_ID) {
        match agent {
            AgentKind::Antigravity => "auto",
            AgentKind::OpenCode => "build",
            AgentKind::Gemini => "yolo",
            _ => ui_mode,
        }
    } else {
        ui_mode
    }
}

/// Ensures `modes` exposes a selectable Bypass permissions option even when a server-provided ACP
/// `configOptions` list only advertises `default` / `accept-edits` / `auto` / `plan`.
pub fn ensure_bypass_mode_option(agent: AgentKind, modes: &mut Vec<ModeOption>) {
    let Some(bypass_id) = bypass_mode_id(agent) else {
        return;
    };
    if modes.iter().any(|m| m.id.eq_ignore_ascii_case(bypass_id)) {
        return;
    }
    modes.push(ModeOption {
        id: bypass_id.into(),
        label: "Bypass".into(),
        description: "Skip all permission prompts and auto-approve every tool".into(),
    });
}

/// Honest capabilities declared by each driver so the UI never displays fake controls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProviderCapabilities {
    pub protocol_label: &'static str,
    pub supports_resume: bool,
    pub supports_steer: bool,
    pub supports_interrupt: bool,
    pub supports_permissions: bool,
    pub supports_effort: bool,
    pub supports_models: bool,
    pub supports_modes: bool,
    pub supports_images: bool,
}

impl ProviderCapabilities {
    pub fn default_for(agent: AgentKind) -> Self {
        match agent {
            AgentKind::Claude => Self {
                protocol_label: "stream-json",
                supports_resume: true,
                supports_steer: false,
                supports_interrupt: true,
                supports_permissions: true,
                supports_effort: true,
                supports_models: true,
                supports_modes: true,
                supports_images: true,
            },
            AgentKind::Codex => Self {
                protocol_label: "app-server",
                supports_resume: true,
                supports_steer: true,
                supports_interrupt: true,
                supports_permissions: true,
                supports_effort: true,
                supports_models: true,
                supports_modes: true,
                supports_images: true,
            },
            AgentKind::Antigravity => Self {
                protocol_label: "acp",
                supports_resume: true,
                supports_steer: false,
                supports_interrupt: true,
                supports_permissions: true,
                supports_effort: true,
                supports_models: true,
                supports_modes: true,
                supports_images: true,
            },
            AgentKind::OpenCode => Self {
                protocol_label: "acp",
                supports_resume: true,
                supports_steer: false,
                supports_interrupt: true,
                supports_permissions: true,
                supports_effort: false,
                supports_models: true,
                supports_modes: true,
                supports_images: true,
            },
            AgentKind::Gemini => Self {
                protocol_label: "acp",
                supports_resume: true,
                supports_steer: false,
                supports_interrupt: true,
                supports_permissions: true,
                supports_effort: false,
                supports_models: true,
                supports_modes: true,
                supports_images: true,
            },
            AgentKind::Copilot | AgentKind::Custom | AgentKind::Devin => Self {
                protocol_label: "acp",
                supports_resume: false,
                supports_steer: false,
                supports_interrupt: true,
                supports_permissions: true,
                supports_effort: false,
                supports_models: false,
                supports_modes: false,
                supports_images: false,
            },
        }
    }
}

/// One live slash command or skill advertised by an agent's native SDK/protocol
/// (ACP `available_commands_update`, Claude `initialize.commands`, Codex `skills/list`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlashCommand {
    pub name: String,
    pub description: String,
    pub argument_hint: Option<String>,
    /// True for skills/workflows, false for built-in CLI slash commands.
    pub is_skill: bool,
    /// Invocation prefix (`'/'` for ACP & Claude, `'$'` for Codex skills).
    pub trigger_prefix: char,
}

/// A file or image attached to a Chat prompt (via drag-and-drop, clipboard paste, or `+` picker).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatAttachment {
    pub path: PathBuf,
    pub display_name: String,
    pub mime_type: String,
    pub is_image: bool,
}

impl ChatAttachment {
    pub fn from_path(path: PathBuf) -> Self {
        let display_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("attachment")
            .to_string();
        let (mime, is_image) = detect_mime_type(&path);
        Self {
            path,
            display_name,
            mime_type: mime.to_string(),
            is_image,
        }
    }
}

/// Immediate fallback models/modes shown before live discovery completes (overwritten on `Ready`).
pub fn fallback_models(agent: AgentKind) -> Vec<ModelOption> {
    let eff_all: Vec<String> = ["low", "medium", "high", "xhigh", "max"]
        .into_iter()
        .map(String::from)
        .collect();
    let eff_4: Vec<String> = ["low", "medium", "high", "max"]
        .into_iter()
        .map(String::from)
        .collect();
    match agent {
        AgentKind::Claude => vec![
            ModelOption { id: "default".into(), label: "Default".into(), tag: Some("Auto".into()), efforts: eff_all.clone() },
            ModelOption { id: "opus".into(), label: "Opus".into(), tag: Some("Deep".into()), efforts: eff_all.clone() },
            ModelOption { id: "sonnet".into(), label: "Sonnet".into(), tag: Some("Balanced".into()), efforts: eff_4 },
            ModelOption { id: "haiku".into(), label: "Haiku".into(), tag: Some("Fast".into()), efforts: Vec::new() },
        ],
        AgentKind::Codex => vec![
            ModelOption { id: "default".into(), label: "Default".into(), tag: Some("Codex".into()), efforts: eff_all },
        ],
        AgentKind::Antigravity => vec![
            ModelOption { id: "default".into(), label: "Default".into(), tag: Some("Antigravity".into()), efforts: ["low", "medium", "high", "xhigh"].into_iter().map(String::from).collect() },
        ],
        AgentKind::OpenCode => vec![
            ModelOption { id: "default".into(), label: "Default".into(), tag: Some("OpenCode".into()), efforts: Vec::new() },
        ],
        AgentKind::Gemini => vec![
            ModelOption { id: "gemini-2.5-pro".into(), label: "Gemini 2.5 Pro".into(), tag: Some("Pro".into()), efforts: Vec::new() },
            ModelOption { id: "gemini-2.5-flash".into(), label: "Gemini 2.5 Flash".into(), tag: Some("Flash".into()), efforts: Vec::new() },
        ],
        AgentKind::Copilot | AgentKind::Custom | AgentKind::Devin => vec![
            ModelOption { id: "default".into(), label: "Server default".into(), tag: Some("ACP".into()), efforts: Vec::new() },
        ],
    }
}

pub fn fallback_modes(agent: AgentKind) -> Vec<ModeOption> {
    let mut modes = match agent {
        AgentKind::Claude => vec![
            ModeOption { id: "default".into(), label: "Default".into(), description: "Prompt before edits and commands".into() },
            ModeOption { id: "acceptEdits".into(), label: "Accept edits".into(), description: "Auto-apply file edits, ask before shell commands".into() },
            ModeOption { id: "plan".into(), label: "Plan".into(), description: "Read-only planning before changing files".into() },
            ModeOption { id: "auto".into(), label: "Auto".into(), description: "Run edits and safe commands autonomously".into() },
            ModeOption { id: "bypassPermissions".into(), label: "Bypass".into(), description: "Skip all permission prompts and run tools without asking".into() },
        ],
        AgentKind::Codex => vec![
            ModeOption { id: "on-request".into(), label: "Ask on request".into(), description: "Prompt when a command or edit needs approval".into() },
            ModeOption { id: "plan".into(), label: "Plan".into(), description: "Read-only architecture & planning before changing files".into() },
            ModeOption { id: "untrusted".into(), label: "Strict".into(), description: "Confirm every non-read-only action".into() },
            ModeOption { id: "never".into(), label: "Bypass".into(), description: "Skip all permission prompts and run without approval".into() },
        ],
        AgentKind::Antigravity => vec![
            ModeOption { id: "default".into(), label: "Default".into(), description: "Ask before edits and commands".into() },
            ModeOption { id: "accept-edits".into(), label: "Accept edits".into(), description: "Approve workspace file edits automatically".into() },
            ModeOption { id: "auto".into(), label: "Auto".into(), description: "Approve edits and safe commands automatically".into() },
            ModeOption { id: "plan".into(), label: "Plan".into(), description: "Read-only architecture & planning mode".into() },
        ],
        AgentKind::OpenCode => vec![
            ModeOption { id: "build".into(), label: "Build".into(), description: "Edit files and run tools".into() },
            ModeOption { id: "plan".into(), label: "Plan".into(), description: "Read-only analysis and planning".into() },
        ],
        AgentKind::Gemini => vec![
            ModeOption { id: "default".into(), label: "Ask".into(), description: "Prompt before edits and commands".into() },
            ModeOption { id: "auto_edit".into(), label: "Accept edits".into(), description: "Auto-approve file edits".into() },
            ModeOption { id: "plan".into(), label: "Plan".into(), description: "Read-only mode".into() },
            ModeOption { id: "yolo".into(), label: "Bypass".into(), description: "Skip all permission prompts and auto-approve every tool".into() },
        ],
        AgentKind::Copilot | AgentKind::Custom | AgentKind::Devin => vec![
            ModeOption { id: "default".into(), label: "Default".into(), description: "Use the ACP server's default mode".into() },
        ],
    };
    ensure_bypass_mode_option(agent, &mut modes);
    modes
}

/// Default program name for an agent when no custom preset overrides it.
pub fn default_program(agent: AgentKind) -> &'static str {
    match agent {
        AgentKind::Claude => "claude",
        AgentKind::Codex => "codex",
        AgentKind::Antigravity => "agy",
        AgentKind::OpenCode => "opencode",
        AgentKind::Gemini => "gemini",
        AgentKind::Copilot => "copilot",
        AgentKind::Custom | AgentKind::Devin => "acp",
    }
}

/// Execution state of the active chat turn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TurnState {
    #[default]
    Idle,
    Connecting,
    Running,
    WaitingApproval,
    WaitingQuestion,
}

impl TurnState {
    pub fn is_busy(self) -> bool {
        matches!(self, TurnState::Running | TurnState::WaitingApproval | TurnState::WaitingQuestion)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToolKind {
    Read,
    Edit,
    Bash,
    Search,
    Web,
    Mcp,
    Subagent,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToolStatus {
    Running,
    Done,
    Error,
}

/// Per-turn realtime telemetry reported by the agent's native SDK (with wall-clock duration fallback).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TurnMetrics {
    pub duration_ms: Option<u64>,
    pub total_tokens: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cached_tokens: u64,
    pub thought_tokens: u64,
    pub cost_usd: Option<f64>,
    pub model_label: Option<String>,
    pub effort: Option<String>,
}

impl TurnMetrics {
    pub fn has_tokens(&self) -> bool {
        self.total_tokens > 0 || self.input_tokens > 0 || self.output_tokens > 0
    }
}

/// Live session context-window & cumulative token usage streamed from the agent's SDK.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ContextUsage {
    /// Current tokens occupying the model's active context window.
    pub used_tokens: u64,
    /// Model's maximum context window capacity (e.g. `258_400` or `1_048_576`).
    pub window_tokens: u64,
    /// Cumulative tokens processed in this session.
    pub session_total_tokens: u64,
    pub session_input_tokens: u64,
    pub session_output_tokens: u64,
    pub session_cached_tokens: u64,
    pub session_cost_usd: Option<f64>,
}

impl ContextUsage {
    /// Context window fill ratio in `0.0..=1.0`, or `None` if capacity is unknown.
    pub fn fill_ratio(&self) -> Option<f32> {
        if self.window_tokens == 0 {
            None
        } else {
            Some((self.used_tokens as f64 / self.window_tokens as f64).clamp(0.0, 1.0) as f32)
        }
    }

    pub fn has_data(&self) -> bool {
        self.used_tokens > 0 || self.session_total_tokens > 0
    }
}

/// A single structured timeline item rendered in the Chat feed.
#[derive(Clone, Debug)]
pub enum ChatItem {
    /// An acknowledged instruction within a turn, not a new turn boundary.
    Steer {
        id: u64,
        text: String,
        attachments: Vec<ChatAttachment>,
        /// A reply sent to an in-progress question, displayed with its context.
        question: Option<String>,
    },
    User {
        id: u64,
        text: String,
        attachments: Vec<ChatAttachment>,
    },
    Thinking {
        id: u64,
        text: String,
        done: bool,
        duration_ms: Option<u64>,
    },
    ToolCall {
        id: u64,
        call_id: String,
        kind: ToolKind,
        title: String,
        target: String,
        input_preview: Option<String>,
        output: String,
        diff: Option<String>,
        status: ToolStatus,
        lines_added: usize,
        lines_removed: usize,
        duration_ms: Option<u64>,
    },
    Assistant {
        id: u64,
        text: String,
        done: bool,
        metrics: Option<TurnMetrics>,
    },
    SystemNote {
        id: u64,
        text: String,
        is_error: bool,
    },
    /// Quiet 1-line monochrome trace appended after resolving an approval or question.
    ResolvedTrace {
        id: u64,
        ok: bool,
        label: String,
        detail: String,
    },
    /// Native provider quota & usage card (rendered when the user runs `/usage` in Chat mode).
    UsageCard {
        id: u64,
        agent: AgentKind,
        title: String,
        subtitle: String,
        loading: bool,
        error: Option<String>,
        description: Option<String>,
        groups: Vec<tc_agent::sessions::QuotaGroup>,
        session_usage: Option<ContextUsage>,
    },
}

impl ChatItem {
    pub fn id(&self) -> u64 {
        match self {
            ChatItem::User { id, .. }
            | ChatItem::Steer { id, .. }
            | ChatItem::Thinking { id, .. }
            | ChatItem::ToolCall { id, .. }
            | ChatItem::Assistant { id, .. }
            | ChatItem::SystemNote { id, .. }
            | ChatItem::ResolvedTrace { id, .. }
            | ChatItem::UsageCard { id, .. } => *id,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApprovalDecision {
    AllowOnce,
    AllowSession,
    Deny,
}

#[derive(Clone, Debug)]
pub struct ApprovalOption {
    pub id: String,
    pub label: String,
    pub decision: ApprovalDecision,
}

#[derive(Clone, Debug)]
pub struct PendingApproval {
    pub request_id: String,
    pub title: String,
    pub detail: String,
    pub cwd: Option<String>,
    pub options: Vec<ApprovalOption>,
    /// Original tool input / context needed by some drivers (e.g. Claude `updatedInput`).
    pub raw_input: Value,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuestionSubmitMode {
    /// Answer goes back over structured JSON-RPC (`AskUserQuestion`, Codex `requestUserInput`).
    Rpc,
    /// Turn ended with structured choices (`agy acp` `ask_question` or numbered Markdown choices);
    /// submitting sends the formatted choices as the next user message.
    ReplyMessage,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuestionOption {
    pub label: String,
    pub description: Option<String>,
    pub recommended: bool,
}

impl QuestionOption {
    /// Parses a raw option string, cleanly stripping `(Recommended)` / `(Disarankan)` markers into
    /// the structured `recommended` flag.
    pub fn from_raw(raw_label: &str, description: Option<String>) -> Self {
        let mut s = raw_label.trim().to_string();
        let mut recommended = description
            .as_deref()
            .is_some_and(|d| d.eq_ignore_ascii_case("recommended") || d.eq_ignore_ascii_case("disarankan"));
        for prefix in ["(Recommended)", "(recommended)", "[Recommended]", "(Disarankan)", "(disarankan)"] {
            if let Some(rest) = s.strip_prefix(prefix) {
                s = rest.trim().to_string();
                recommended = true;
            }
        }
        for suffix in ["(Recommended)", "(recommended)", "(Disarankan)", "(disarankan)"] {
            if let Some(rest) = s.strip_suffix(suffix) {
                s = rest.trim().to_string();
                recommended = true;
            }
        }
        let desc = description.filter(|d| {
            !(recommended && (d.eq_ignore_ascii_case("recommended") || d.eq_ignore_ascii_case("disarankan")))
        });
        Self {
            label: s,
            description: desc,
            recommended,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuestionItem {
    pub id: String,
    pub header: Option<String>,
    pub prompt: String,
    pub multi_select: bool,
    pub options: Vec<QuestionOption>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingQuestion {
    pub request_id: String,
    pub submit_mode: QuestionSubmitMode,
    pub questions: Vec<QuestionItem>,
}

impl PendingQuestion {
    pub fn first_prompt(&self) -> &str {
        self.questions
            .first()
            .map(|q| q.prompt.as_str())
            .unwrap_or("Question")
    }
}

/// Status of a single step in an agent's live execution plan / checklist
/// (ACP `plan`, Codex `turn/plan/updated`, Claude `TodoWrite`, Antigravity `update_steps`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlanStepStatus {
    Pending,
    InProgress,
    Completed,
    Skipped,
    Failed,
}

/// One step in an agent's live plan / todo checklist.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanStep {
    pub label: String,
    pub status: PlanStepStatus,
}

/// Parses a JSON array of plan/todo steps from any supported agent protocol:
/// - ACP `plan`: `[{ content, status: "pending"|"in_progress"|"completed" }]`
/// - Codex `turn/plan/updated`: `[{ step, status: "pending"|"inProgress"|"completed" }]`
/// - Claude `TodoWrite`: `[{ content, activeForm?, status }]`
/// - Antigravity `update_steps`: `[{ title, status: "pending"|"in_progress"|"done"|"skipped"|"failed" }]`
pub fn parse_plan_steps_json(v: &Value) -> Vec<PlanStep> {
    let parsed_str;
    let arr = if let Some(a) = v.as_array() {
        a
    } else if let Some(s) = v.as_str() {
        let Ok(val) = serde_json::from_str::<Value>(s) else {
            return Vec::new();
        };
        parsed_str = val;
        let Some(a) = parsed_str.as_array() else {
            return Vec::new();
        };
        a
    } else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let status_raw = item
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("pending")
            .trim();
        let status = match status_raw.to_ascii_lowercase().as_str() {
            "in_progress" | "inprogress" | "running" | "active" => PlanStepStatus::InProgress,
            "completed" | "done" | "finished" | "success" => PlanStepStatus::Completed,
            "skipped" | "cancelled" | "canceled" => PlanStepStatus::Skipped,
            "failed" | "error" => PlanStepStatus::Failed,
            _ => PlanStepStatus::Pending,
        };
        let label = if status == PlanStepStatus::InProgress {
            item.get("activeForm")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
        } else {
            None
        }
        .or_else(|| item.get("title").and_then(Value::as_str))
        .or_else(|| item.get("step").and_then(Value::as_str))
        .or_else(|| item.get("content").and_then(Value::as_str))
        .or_else(|| item.get("text").and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty());
        if let Some(lbl) = label {
            out.push(PlanStep {
                label: lbl.to_string(),
                status,
            });
        }
    }
    out
}

/// Events emitted asynchronously from a driver back to the UI thread.
#[derive(Clone, Debug)]
pub enum ChatEvent {
    /// One update per provider thread. A successful tool call need not mean the agent is done.
    Subagent { thread: String, task: Option<String>, status: Option<String>, message: Option<String> },
    /// Provider relationship and run counters, kept separate from billable session usage.
    SubagentRun {
        thread: String, previous: Option<String>, restart: bool, workflow: bool,
        task_id: Option<String>, parent: Option<String>, depth: Option<u8>,
        background: bool, tokens: Option<u64>, duration_ms: Option<u64>,
    },
    /// Provider metadata only. Never forward nested prompts, reasoning or raw tool input.
    SubagentActivity { thread: String, model: Option<String>, step: Option<String> },
    Ready {
        session_id: Option<String>,
        models: Vec<ModelOption>,
        current_model: Option<String>,
        efforts: Vec<String>,
        current_effort: Option<String>,
        modes: Vec<ModeOption>,
        current_mode: Option<String>,
        capabilities: ProviderCapabilities,
    },
    SessionId(String),
    Title(String),
    CommandsUpdated(Vec<SlashCommand>),
    /// A completed, reviewable Markdown proposal, distinct from execution progress.
    ProposedPlan(String),
    /// Live plan / task checklist update from ACP `plan`, Codex `turn/plan/updated`,
    /// Claude `TodoWrite`, or Antigravity `update_steps`.
    PlanUpdated {
        explanation: Option<String>,
        steps: Vec<PlanStep>,
    },
    /// Server-confirmed context compaction completed (Codex `contextCompaction` / `thread/compacted`,
    /// Claude `compact_boundary`).
    Compacted {
        summary: Option<String>,
    },
    /// Complete conversation history replayed by an ACP server during `session/load`
    /// (adopted only when local disk hydration did not already populate the pane).
    HistoryReplayed(Vec<ChatItem>),
    ConfigUpdated {
        models: Option<Vec<ModelOption>>,
        current_model: Option<String>,
        efforts: Option<Vec<String>>,
        current_effort: Option<String>,
        modes: Option<Vec<ModeOption>>,
        current_mode: Option<String>,
    },
    TurnStarted {
        turn_id: Option<String>,
    },
    /// Result of turn/steer, independent of the original turn's success.
    SteerResult { turn_id: String, accepted: bool },
    TurnInterrupted,
    TextDelta(String),
    ThinkingDelta(String),
    ToolStarted {
        call_id: String,
        kind: ToolKind,
        title: String,
        target: String,
        input_preview: Option<String>,
        diff: Option<String>,
    },
    ToolOutputDelta {
        call_id: String,
        delta: String,
    },
    ToolCompleted {
        call_id: String,
        output: Option<String>,
        diff: Option<String>,
        status: ToolStatus,
    },
    ApprovalRequested(PendingApproval),
    QuestionRequested(PendingQuestion),
    /// Server externally resolved/cancelled a pending approval or question request (e.g. Codex `serverRequest/resolved`).
    ServerRequestResolved {
        request_id: String,
    },
    UsageUpdated(ContextUsage),
    TurnCompleted {
        error: Option<String>,
        usage: Option<TurnMetrics>,
    },
    Error(String),
    Exited {
        code: Option<i32>,
        stderr_tail: String,
    },
}

/// Commands sent from the UI thread to the running driver task.
#[derive(Clone, Debug)]
pub enum ChatCommand {
    SendPrompt {
        /// Only unmodified human input can opt into a native workflow via a keyword.
        human_input: bool,
        /// Suppress Codex approval prompts without widening the assigned sandbox.
        no_approval: bool,
        text: String,
        attachments: Vec<ChatAttachment>,
        model: Option<String>,
        effort: Option<String>,
        mode: Option<String>,
    },
    Steer {
        turn_id: String,
        text: String,
        attachments: Vec<ChatAttachment>,
    },
    Compact,
    Interrupt,
    RespondApproval {
        request_id: String,
        decision: ApprovalDecision,
        option_id: Option<String>,
        raw_input: Value,
    },
    RespondQuestion {
        request_id: String,
        answers: BTreeMap<String, Vec<String>>,
    },
    SetModel(String),
    SetEffort(String),
    SetMode(String),
    SetBypass(bool),
    Shutdown,
}

/// Counts `+` and `-` lines in a unified diff string.
pub fn diff_line_counts(diff: &str) -> (usize, usize) {
    let mut add = 0usize;
    let mut del = 0usize;
    for line in diff.lines() {
        if line.starts_with("+++") || line.starts_with("---") {
            continue;
        }
        if line.starts_with('+') {
            add += 1;
        } else if line.starts_with('-') {
            del += 1;
        }
    }
    (add, del)
}

/// Classifies a tool name from Claude/Codex/ACP into a canonical [`ToolKind`].
pub fn classify_tool(name: &str) -> ToolKind {
    let low = name.to_ascii_lowercase();
    if matches!(low.as_str(), "agent" | "task" | "subagent" | "invoke_subagent" | "workflow" | "spawn_agent") {
        ToolKind::Subagent
    } else if low.contains("bash") || low.contains("shell") || low.contains("exec") || low.contains("command") || low.contains("terminal") {
        ToolKind::Bash
    } else if low.contains("edit") || low.contains("write") || low.contains("patch") || low.contains("filechange") || low.contains("replace") {
        ToolKind::Edit
    } else if low.contains("read") || low.contains("view") || low.contains("cat") || low.contains("open") {
        ToolKind::Read
    } else if low.contains("grep") || low.contains("glob") || low.contains("find") || low.contains("search") || low.contains("list") {
        ToolKind::Search
    } else if low.contains("web") || low.contains("fetch") || low.contains("http") || low.contains("browser") {
        ToolKind::Web
    } else if low.contains("mcp") {
        ToolKind::Mcp
    } else {
        ToolKind::Other
    }
}

/// Human-friendly short label for a reasoning effort string (compact trigger strip).
pub fn effort_short_label(effort: &str) -> &str {
    match effort.to_ascii_lowercase().as_str() {
        "low" | "minimal" => "Low",
        "medium" | "med" | "balanced" | "default" => "Med",
        "high" => "High",
        "xhigh" | "extra_high" | "extra-high" => "XHigh",
        "max" => "Max",
        "ultra" => "Ultra",
        "persistent" => "Persistent",
        _ => effort,
    }
}

/// Full unabbreviated label for reasoning effort menus.
pub fn effort_full_label(effort: &str) -> &str {
    match effort.to_ascii_lowercase().as_str() {
        "low" | "minimal" => "Low",
        "medium" | "med" | "balanced" | "default" => "Medium",
        "high" => "High",
        "xhigh" | "extra_high" | "extra-high" => "Extra High",
        "max" => "Max",
        "ultra" => "Ultra",
        "persistent" => "Persistent",
        _ => effort,
    }
}

/// Compact human duration string (e.g. `85ms`, `0.4s`, `3.9s`, `1m 12s`).
pub fn format_duration_ms(ms: u64) -> String {
    if ms < 100 {
        format!("{ms}ms")
    } else if ms < 60_000 {
        format!("{:.1}s", ms as f64 / 1000.0)
    } else {
        let secs = ms / 1000;
        let mins = secs / 60;
        let rem = secs % 60;
        if rem == 0 {
            format!("{mins}m")
        } else {
            format!("{mins}m {rem}s")
        }
    }
}

/// Compact token count formatting (e.g. `842`, `15.8k`, `258k`, `1.05M`).
pub fn format_tokens(n: u64) -> String {
    if n < 1_000 {
        format!("{n}")
    } else if n < 100_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else if n < 1_000_000 {
        format!("{:.0}k", n as f64 / 1_000.0)
    } else {
        let m = n as f64 / 1_000_000.0;
        if ((m * 100.0).round() as u64).is_multiple_of(10) {
            format!("{m:.1}M")
        } else {
            format!("{m:.2}M")
        }
    }
}

/// Compact USD cost formatting (e.g. `<$0.001`, `$0.012`, `$0.42`).
pub fn format_cost_usd(usd: f64) -> String {
    if usd < 0.001 {
        "<$0.001".to_string()
    } else if usd < 0.10 {
        format!("${usd:.3}")
    } else {
        format!("${usd:.2}")
    }
}

/// Returns `(mime_type, is_image)` for a file path based on extension.
pub fn detect_mime_type(path: &std::path::Path) -> (&'static str, bool) {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("png") => ("image/png", true),
        Some("jpg" | "jpeg") => ("image/jpeg", true),
        Some("webp") => ("image/webp", true),
        Some("gif") => ("image/gif", true),
        Some("pdf") => ("application/pdf", false),
        Some("json") => ("application/json", false),
        Some("md" | "markdown") => ("text/markdown", false),
        _ => ("application/octet-stream", false),
    }
}

/// Zero-dependency standard RFC 4648 base64 encoder for image attachments sent over ACP / Claude JSON.
pub fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// Reads an image file (up to 15 MB) and returns base64 data for protocol transport.
pub fn read_attachment_base64(path: &std::path::Path) -> Option<String> {
    const MAX_BYTES: u64 = 15 * 1024 * 1024;
    let meta = std::fs::metadata(path).ok()?;
    if meta.len() == 0 || meta.len() > MAX_BYTES {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    Some(encode_base64(&bytes))
}

/// One step per advertised tier. Keep short lists legible and bound unknown catalogs.
pub fn effort_meter_size(efforts: &[String]) -> u8 {
    efforts.len().clamp(4, 10) as u8
}

#[test]
fn seven_effort_levels_have_distinct_steps() {
    let levels = ["low", "medium", "high", "xhigh", "max", "ultra", "persistent"].map(str::to_owned);
    assert_eq!(effort_meter_size(&levels), 7);
    assert_eq!(levels.each_ref().map(|e| effort_meter_level(&levels, e)), [1,2,3,4,5,6,7]);
}

pub fn effort_meter_level(efforts: &[String], current: &str) -> u8 {
    if efforts.is_empty() { return 0; }
    let bars = usize::from(effort_meter_size(efforts));
    if let Some(idx) = efforts.iter().position(|e| e.eq_ignore_ascii_case(current)) {
        if efforts.len() == 1 { return bars as u8; }
        return (1 + (idx * (bars - 1) + (efforts.len() - 1) / 2) / (efforts.len() - 1)) as u8;
    }
    match current.to_ascii_lowercase().as_str() {
        "low" | "minimal" => 1,
        "medium" | "med" | "balanced" | "default" => 2,
        "high" => 3,
        "xhigh" | "extra_high" | "extra-high" => 4,
        "max" => bars as u8,
        _ => 2,
    }
}

/// Parses structured multi-question JSON payloads from Claude `AskUserQuestion`, Codex
/// `item/tool/requestUserInput`, and Antigravity/ACP `ask_question` (handles both JSON arrays
/// and JSON-encoded string arrays like `agy`'s `args.questions`).
pub fn parse_questions_json(
    request_id: &str,
    submit_mode: QuestionSubmitMode,
    raw_questions: &Value,
) -> Option<PendingQuestion> {
    let owned: Value;
    let arr = if let Some(a) = raw_questions.as_array() {
        a
    } else {
        let s = raw_questions.as_str()?;
        owned = serde_json::from_str(s).ok()?;
        owned.as_array()?
    };

    let mut questions = Vec::new();
    for q in arr {
        let Some(prompt) = q
            .get("question")
            .or_else(|| q.get("prompt"))
            .or_else(|| q.get("title"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let id = q
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| prompt.to_string());
        let header = q.get("header").and_then(Value::as_str).map(str::to_string);
        let multi_select = q
            .get("is_multi_select")
            .or_else(|| q.get("multiSelect"))
            .or_else(|| q.get("multi_select"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let options: Vec<QuestionOption> = q
            .get("options")
            .and_then(Value::as_array)
            .map(|opts| {
                opts.iter()
                    .filter_map(|o| {
                        if let Some(s) = o.as_str() {
                            let s = s.trim();
                            (!s.is_empty()).then(|| QuestionOption::from_raw(s, None))
                        } else {
                            let lbl = o
                                .get("label")
                                .or_else(|| o.get("name"))
                                .and_then(Value::as_str)?;
                            let desc = o
                                .get("description")
                                .and_then(Value::as_str)
                                .map(str::to_string);
                            Some(QuestionOption::from_raw(lbl, desc))
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        if options.is_empty() {
            continue;
        }
        questions.push(QuestionItem {
            id,
            header,
            prompt: prompt.to_string(),
            multi_select,
            options,
        });
    }

    (!questions.is_empty()).then(|| PendingQuestion {
        request_id: request_id.to_string(),
        submit_mode,
        questions,
    })
}

/// Parses structured numbered choice questions emitted in Markdown by ACP agents (such as
/// `agy acp`'s fallback output for `ask_question`, e.g. `Question?\n- [1] (Recommended) ...`).
/// Returns `(preamble_before_questions, parsed_questions)` only when confident it's a real
/// interactive multiple-choice block, never matching normal prose bullets.
pub fn parse_markdown_questions(text: &str) -> Option<(String, Vec<QuestionItem>)> {
    let lines: Vec<&str> = text.lines().collect();
    let mut questions: Vec<QuestionItem> = Vec::new();
    let mut first_q_line: Option<usize> = None;
    let mut i = 0;

    while i < lines.len() {
        let trimmed = lines[i].trim();
        let clean_q = trimmed
            .trim_start_matches('#')
            .trim()
            .trim_matches('*')
            .trim();
        let is_q_heading = !clean_q.is_empty() && clean_q.ends_with('?') && !clean_q.starts_with('-') && !clean_q.starts_with('•');
        if is_q_heading {
            // Look ahead for consecutive `[1] ...`, `[2] ...` choice lines (allowing blank lines).
            let mut j = i + 1;
            while j < lines.len() && lines[j].trim().is_empty() {
                j += 1;
            }
            let mut opts: Vec<QuestionOption> = Vec::new();
            let mut k = j;
            while k < lines.len() {
                let lt = lines[k].trim();
                if lt.is_empty() {
                    k += 1;
                    continue;
                }
                if let Some((num, rest)) = parse_bracketed_choice_line(lt)
                    && num == opts.len() + 1
                {
                    opts.push(QuestionOption::from_raw(rest, None));
                    k += 1;
                    continue;
                }
                break;
            }
            if opts.len() >= 2 {
                if first_q_line.is_none() {
                    first_q_line = Some(i);
                }
                let low = clean_q.to_ascii_lowercase();
                let multi_select = low.contains("apa saja")
                    || low.contains("pilih beberapa")
                    || low.contains("pilih semua")
                    || low.contains("select all")
                    || low.contains("select multiple")
                    || low.contains("which features")
                    || low.contains("what features")
                    || low.contains("mana saja");
                questions.push(QuestionItem {
                    id: format!("q{}", questions.len() + 1),
                    header: None,
                    prompt: clean_q.to_string(),
                    multi_select,
                    options: opts,
                });
                i = k;
                continue;
            }
        }
        i += 1;
    }

    if questions.is_empty() {
        return None;
    }
    let preamble = first_q_line
        .map(|cut| lines[..cut].join("\n").trim().to_string())
        .unwrap_or_default();
    Some((preamble, questions))
}

/// Parses lines like `- [1] (Recommended) Foo`, `* [2] Bar`, `• [3] Baz`, or `[1] Foo`.
fn parse_bracketed_choice_line(line: &str) -> Option<(usize, &str)> {
    let s = line
        .strip_prefix("- ")
        .or_else(|| line.strip_prefix("* "))
        .or_else(|| line.strip_prefix("• "))
        .unwrap_or(line)
        .trim_start();
    let rest = s.strip_prefix('[')?;
    let end = rest.find(']')?;
    let num: usize = rest[..end].trim().parse().ok()?;
    let label = rest[end + 1..].trim();
    (!label.is_empty()).then_some((num, label))
}

#[cfg(test)]
mod question_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_agy_markdown_multi_question_block() {
        let md = "\
Jenis kalkulator apa yang ingin Anda buat?
- [1] (Recommended) CLI (Command Line Interface / interaktif REPL)
- [2] TUI (Terminal UI dengan tombol/layout)
- [3] GUI (Desktop app)
- [4] Web app (HTML/JS atau Rust WASM)
Di mana kalkulator ini sebaiknya ditempatkan?
- [1] (Recommended) Crate/proyek terpisah atau sub-binary baru di workspace ini
- [2] Diintegrasikan sebagai fitur/modul di dalam ternarycode
Fitur apa saja yang ingin disertakan?
- [1] Operasi dasar (+, -, *, /, %)
- [2] Parser ekspresi matematika lengkap
- [3] Fungsi ilmiah (sin, cos, sqrt, pangkat, log)
- [4] Riwayat perhitungan (history) & variabel";
        let (preamble, qs) = parse_markdown_questions(md).expect("should parse 3 questions");
        assert!(preamble.is_empty());
        assert_eq!(qs.len(), 3);
        assert!(!qs[0].multi_select);
        assert_eq!(qs[0].options.len(), 4);
        assert!(qs[0].options[0].recommended);
        assert_eq!(qs[0].options[0].label, "CLI (Command Line Interface / interaktif REPL)");
        assert_eq!(qs[1].options.len(), 2);
        assert!(qs[2].multi_select);
        assert_eq!(qs[2].options.len(), 4);
    }

    #[test]
    fn parses_stringified_agy_ask_question_json() {
        let raw = json!(r#"[{"is_multi_select":false,"options":["(Recommended) CLI","Web"],"question":"Jenis?"}]"#);
        let pq = parse_questions_json("req1", QuestionSubmitMode::ReplyMessage, &raw).unwrap();
        assert_eq!(pq.questions.len(), 1);
        assert!(pq.questions[0].options[0].recommended);
        assert_eq!(pq.questions[0].options[0].label, "CLI");
    }

    #[test]
    fn normal_markdown_bullets_are_not_misclassified_as_questions() {
        let md = "Saya sudah menyiapkan kerangka:\n- Grid 4 kolom responsif\n- Dukungan keyboard penuh";
        assert!(parse_markdown_questions(md).is_none());
    }

    #[test]
    fn formats_durations_tokens_and_costs_cleanly() {
        assert_eq!(format_duration_ms(45), "45ms");
        assert_eq!(format_duration_ms(380), "0.4s");
        assert_eq!(format_duration_ms(3879), "3.9s");
        assert_eq!(format_duration_ms(72_000), "1m 12s");
        assert_eq!(format_duration_ms(120_000), "2m");
        assert_eq!(format_tokens(842), "842");
        assert_eq!(format_tokens(15_851), "15.9k");
        assert_eq!(format_tokens(258_400), "258k");
        assert_eq!(format_tokens(1_048_576), "1.05M");
        assert_eq!(format_cost_usd(0.0004), "<$0.001");
        assert_eq!(format_cost_usd(0.0124), "$0.012");
        assert_eq!(format_cost_usd(0.42), "$0.42");
        assert_eq!(encode_base64(b""), "");
        assert_eq!(encode_base64(b"f"), "Zg==");
        assert_eq!(encode_base64(b"fo"), "Zm8=");
        assert_eq!(encode_base64(b"foo"), "Zm9v");
        assert_eq!(encode_base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(detect_mime_type(std::path::Path::new("shot.PNG")), ("image/png", true));
        assert!(!detect_mime_type(std::path::Path::new("main.rs")).1);
    }

    #[test]
    fn parses_plan_steps_across_all_four_agent_schemas() {
        // Codex turn/plan/updated
        let codex = json!([
            {"step": "Read drivers", "status": "completed"},
            {"step": "Add checklist UI", "status": "inProgress"},
            {"step": "Run E2E", "status": "pending"}
        ]);
        let s = parse_plan_steps_json(&codex);
        assert_eq!(s.len(), 3);
        assert_eq!(s[0].status, PlanStepStatus::Completed);
        assert_eq!(s[1].status, PlanStepStatus::InProgress);
        assert_eq!(s[2].status, PlanStepStatus::Pending);

        // ACP plan (agy & opencode)
        let acp = json!([
            {"content": "Inspect workspace", "status": "completed", "priority": "high"},
            {"content": "Patch parser", "status": "in_progress"}
        ]);
        let s = parse_plan_steps_json(&acp);
        assert_eq!(s.len(), 2);
        assert_eq!(s[1].label, "Patch parser");
        assert_eq!(s[1].status, PlanStepStatus::InProgress);

        // Claude TodoWrite (prefers activeForm when in_progress)
        let claude = json!([
            {"content": "Run tests", "activeForm": "Running tests", "status": "in_progress"}
        ]);
        let s = parse_plan_steps_json(&claude);
        assert_eq!(s[0].label, "Running tests");

        // Antigravity update_steps
        let agy = json!([
            {"title": "Build", "status": "done"},
            {"title": "Skip old step", "status": "skipped"},
            {"title": "Lint", "status": "failed"}
        ]);
        let s = parse_plan_steps_json(&agy);
        assert_eq!(s[0].status, PlanStepStatus::Completed);
        assert_eq!(s[1].status, PlanStepStatus::Skipped);
        assert_eq!(s[2].status, PlanStepStatus::Failed);
    }

    #[test]
    fn resolves_model_effort_and_mode_labels_to_driver_ids() {
        let agy_models = vec![
            ModelOption { id: "gemini-4-neon".into(), label: "Gemini 4 Neon".into(), tag: None, efforts: vec![] },
            ModelOption { id: "gemini-4-hydrogen".into(), label: "Gemini 4 Hydrogen".into(), tag: None, efforts: vec![] },
        ];
        assert_eq!(resolve_model_id(&agy_models, "Gemini 4 Hydrogen").as_deref(), Some("gemini-4-hydrogen"));
        assert_eq!(resolve_model_id(&agy_models, "gemini-4-neon").as_deref(), Some("gemini-4-neon"));

        let oc_models = vec![
            ModelOption { id: "juan/grok-4.6-xhigh".into(), label: "juan/Grok 4.6 XHigh".into(), tag: None, efforts: vec![] },
            ModelOption { id: "zai-coding-plan/glm-5.4".into(), label: "Z.AI Coding Plan/GLM-5.4".into(), tag: None, efforts: vec![] },
        ];
        assert_eq!(resolve_model_id(&oc_models, "Grok 4.6 XHigh juan").as_deref(), Some("juan/grok-4.6-xhigh"));
        assert_eq!(resolve_model_id(&oc_models, "GLM-5.4 Z.AI Coding Plan").as_deref(), Some("zai-coding-plan/glm-5.4"));

        let effs: Vec<String> = ["low", "medium", "high", "xhigh"].into_iter().map(String::from).collect();
        assert_eq!(resolve_effort(&effs, "Low").as_deref(), Some("low"));
        assert_eq!(resolve_effort(&effs, "extra").as_deref(), Some("xhigh"));

        let agy_modes = fallback_modes(AgentKind::Antigravity);
        assert_eq!(resolve_mode_id(&agy_modes, "Accept edits").as_deref(), Some("accept-edits"));
        assert_eq!(resolve_mode_id(&agy_modes, "plan").as_deref(), Some("plan"));
    }

    #[test]
    fn parses_codex_async_user_input_questions_with_title_field() {
        let raw = json!([
            {
                "title": "Jenis kalkulator yang ingin dibuat?",
                "options": ["Kalkulator dasar", "Kalkulator ilmiah", "Kalkulator keuangan"]
            },
            {
                "title": "Platform yang dituju?",
                "options": ["Web", "Mobile (Android/iOS)", "Desktop"]
            }
        ]);
        let parsed = parse_questions_json("call_123", QuestionSubmitMode::ReplyMessage, &raw)
            .expect("should parse AsyncUserInputQuestion array");
        assert_eq!(parsed.submit_mode, QuestionSubmitMode::ReplyMessage);
        assert_eq!(parsed.questions.len(), 2);
        assert_eq!(parsed.questions[0].prompt, "Jenis kalkulator yang ingin dibuat?");
        assert_eq!(parsed.questions[0].options.len(), 3);
        assert_eq!(parsed.questions[1].prompt, "Platform yang dituju?");
        assert_eq!(parsed.questions[1].options[0].label, "Web");
    }
}
