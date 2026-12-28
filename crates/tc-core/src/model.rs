//! What TernaryCode saves: the workspace (projects, their tabs and split layouts, each pane's
//! directory and what ran in it) and the user's settings. Every field has a default so older
//! files keep loading as fields are added.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::agent::{AgentKind, Preset};
use crate::{PaneId, ProjectId};

pub const WORKSPACE_VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum View {
    /// One project: wide code editor + collapsible terminal/agent drawer.
    #[default]
    Focus,
    /// All projects at once. (Spotlight, one project large and the others as a strip, was
    /// removed: workspaces saved in it open in the Grid.)
    #[serde(alias = "spotlight")]
    Grid,
    /// Everything that waits for the user, from every project: a list and the chosen one's
    /// question, its terminal's last lines and what can be done about it.
    Inbox,
    /// Scheduled and recurring background agent automations with isolated runs and worktrees.
    Automations,
    /// Multi-account agent profiles and rate-limit failover configuration.
    Profiles,
    /// Unified real-time usage and status monitor across all agents and profiles.
    Monitor,
    /// Phone pairing and mobile companion server management.
    Pairing,
}

/// Where the secondary drawer (terminals, raw agent logs, inspectors) docks in Focus view.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DrawerDock {
    #[default]
    Bottom,
    Right,
}

/// Which tab is active in the secondary workspace drawer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DrawerTab {
    #[default]
    Terminals,
    Logs,
    Problems,
}

/// What happens when an active agent account hits its usage/rate limit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailoverMode {
    /// Automatically switch to the next healthy profile in the fallback chain and resume.
    #[default]
    Auto,
    /// Pause with an inline recovery banner for one-click profile selection and resume.
    Manual,
}

/// An independent agent account profile (e.g. `claude1`, `claude2`, `chatgpt1`, `agy1`),
/// isolated via its own auth/config directory and optional API key / environment overrides.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentProfile {
    pub id: String,
    pub name: String,
    pub agent: AgentKind,
    /// Isolated config/auth folder (`CLAUDE_CONFIG_DIR`, `CODEX_HOME`, `AGY_DATA_DIR`, …).
    /// `None` uses the provider's default folder for the first profile or `<data>/profiles/<id>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_dir: Option<PathBuf>,
    /// Optional API key injected for this profile only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    /// Extra environment variables injected for launches using this profile.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra_env: BTreeMap<String, String>,
    /// Priority in the fallback chain (lower runs first).
    pub fallback_order: u32,
    /// Whether this profile is active in the switcher and fallback chain.
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Optional token budget used to compute remaining quota percentage (legacy 24h fallback).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub daily_token_budget: Option<u64>,
    /// Optional 5-hour rolling window token limit (used when provider doesn't report server % quota).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_5h_tokens: Option<u64>,
    /// Optional 7-day weekly rolling token limit (used when provider doesn't report server % quota).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_weekly_tokens: Option<u64>,
    /// Optional human account label / email hint (e.g. `work@gmail.com` or `Plus #2`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_hint: Option<String>,
    /// Last detected account email from local auth metadata (persisted so inactive vault accounts
    /// still display which email owns them across restarts; never stores credentials).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_email: Option<String>,
    /// Last detected subscription plan tier (e.g. `ULTRA`, `AI PRO`, `FREE`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_plan: Option<String>,
    /// Uses the system default auth folder (`~/.claude`, `~/.codex`, `~/.gemini/antigravity-cli`)
    /// rather than an isolated subfolder.
    #[serde(default)]
    pub use_default_auth: bool,
}

impl Default for AgentProfile {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            agent: AgentKind::Claude,
            config_dir: None,
            api_key: None,
            extra_env: BTreeMap::new(),
            fallback_order: 0,
            enabled: true,
            daily_token_budget: None,
            limit_5h_tokens: None,
            limit_weekly_tokens: None,
            account_hint: None,
            cached_email: None,
            cached_plan: None,
            use_default_auth: false,
        }
    }
}

/// Multi-account rate-limit failover settings.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FailoverSettings {
    pub mode: FailoverMode,
    /// When every profile of the current provider is rate-limited, fail over to the next healthy
    /// profile from another provider.
    pub cross_provider: bool,
    /// Fallback cooldown duration (minutes) when the agent output does not specify a reset time.
    pub default_cooldown_mins: u32,
}

impl Default for FailoverSettings {
    fn default() -> Self {
        Self {
            mode: FailoverMode::Auto,
            cross_provider: true,
            default_cooldown_mins: 30,
        }
    }
}

/// A paired smartphone/tablet authorised to control this desktop ADE via the Mobile Companion.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PairedDevice {
    pub id: String,
    pub name: String,
    /// SHA-256 hex digest of the device's bearer token (the raw token is never stored in plain text).
    pub token_hash: String,
    pub ip: String,
    pub paired_at: i64,
    pub last_seen: i64,
}

/// Default hosted Cloudflare Workers + Durable Objects relay for zero-setup remote access.
pub const DEFAULT_COMPANION_RELAY_URL: &str = "https://ternarycode-relay.m-ilhamnadhif121.workers.dev";

/// Embedded local HTTP/SSE companion server settings for Phone Pairing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CompanionSettings {
    pub enabled: bool,
    pub port: u16,
    /// Enable zero-setup remote access via Cloudflare Workers + Durable Objects Relay.
    #[serde(default)]
    pub relay_enabled: bool,
    /// Optional custom Cloudflare Relay base URL (defaults to `DEFAULT_COMPANION_RELAY_URL`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub relay_url: String,
    /// Persistent random host slug (`tc...`) for `/r/<relay_host_id>`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub relay_host_id: String,
    /// Private host secret authenticating Desktop's outbound WebSocket to the relay.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub relay_secret: String,
    /// Optional external tunnel URL override (e.g. Tailscale Funnel / ngrok / custom domain) used
    /// in the QR code instead of the built-in Cloudflare relay or LAN IP.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tunnel_url: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub devices: Vec<PairedDevice>,
}

impl CompanionSettings {
    pub fn effective_relay_url(&self) -> &str {
        let trimmed = self.relay_url.trim().trim_end_matches('/');
        if trimmed.is_empty() {
            DEFAULT_COMPANION_RELAY_URL
        } else {
            trimmed
        }
    }

    /// Whether remote relay access is actually active (requires the companion server to be on).
    pub fn relay_active(&self) -> bool {
        self.enabled && self.relay_enabled
    }

    /// Enforces the parent–child invariant: remote access cannot remain on when the companion
    /// server is off. Returns `true` if `relay_enabled` was cleared.
    pub fn normalize(&mut self) -> bool {
        if !self.enabled && self.relay_enabled {
            self.relay_enabled = false;
            return true;
        }
        false
    }
}

impl Default for CompanionSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            port: 7890,
            relay_enabled: false,
            relay_url: String::new(),
            relay_host_id: String::new(),
            relay_secret: String::new(),
            tunnel_url: String::new(),
            devices: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Workspace {
    #[serde(default)]
    pub worker_usage: WorkerUsage,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub worker_history: WorkerHistory,
    pub version: u32,
    pub projects: Vec<ProjectSave>,
    pub active: Option<ProjectId>,
    pub view: View,
    /// Columns of the Grid view (0 = automatic).
    pub grid_columns: u32,
    /// The Grid shows only projects where something runs or waits (written for older
    /// versions; `grid_filter` says it now).
    pub grid_active_only: bool,
    /// Which projects the Grid shows. Files written before it existed have only
    /// `grid_active_only`.
    pub grid_filter: Option<GridFilter>,
    pub next_id: u64,
    /// The sidebar's groups folded away ("active", "idle").
    pub sidebar_folded: Vec<String>,
    /// Whether the user explicitly reordered projects with Move Up/Down (otherwise projects stay
    /// sorted alphabetically by name on load and whenever a project is added or renamed).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub custom_order: bool,
}

/// Which projects the Grid shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GridFilter {
    #[default]
    All,
    /// Where something runs or waits.
    Active,
    /// Only what waits for the user (the attention queue).
    Waiting,
}

impl Workspace {
    /// The Grid's filter, from the field older versions wrote when it is missing.
    pub fn filter(&self) -> GridFilter {
        self.grid_filter.unwrap_or(if self.grid_active_only { GridFilter::Active } else { GridFilter::All })
    }
}

/// The shape of the terminal cursor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CursorShape {
    #[default]
    Block,
    Beam,
    Underline,
}

/// Metadata only. Provider storage remains authoritative for the transcript.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RecentChat {
    pub agent: AgentKind,
    pub id: String,
    pub profile_id: Option<String>,
    pub title: String,
    pub updated: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjectSave {
    pub id: ProjectId,
    pub name: String,
    pub path: PathBuf,
    /// Index into the project colour palette.
    pub color: u8,
    /// Preset started by "New agent" in this project.
    pub preset: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent_chats: Vec<RecentChat>,
    pub tabs: Vec<TabSave>,
    pub active_tab: usize,
    pub panes: Vec<PaneSave>,
    /// Share of the area the editor takes beside the panes (0 = default).
    pub editor_width: f32,
    /// The project this one is a worktree of: it is listed under it.
    pub parent: Option<ProjectId>,
    /// A worktree TernaryCode made for an agent run: its branch and where that started.
    pub worktree: Option<WorktreeSave>,
    /// What a new worktree of this project gets (files git ignores, a command).
    pub worktree_setup: Option<WorktreeSetup>,
    /// SHA-256 hex digest of a `.ternarycode.toml` `[worktree].setup` command explicitly trusted by the user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trusted_worktree_setup_hash: Option<String>,
    /// Its worktrees are folded away in the sidebar.
    pub folded: bool,
    /// Run Agent last chose to work in a new worktree here.
    pub new_worktree: bool,
    /// Sites (hosts) its agents may open in its browser without asking, besides the ones every
    /// project's agents may (Settings).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub browser_sites: Vec<String>,
    /// Its Browser panel (its pages are in `panes`, in the panel's order).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub browser_panel: Option<PanelSave>,
    /// What its commit button does, when not the default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ship: Option<ShipPrefs>,
    /// Whether nested agent session history is expanded under this project in the sidebar tree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sessions_expanded: Option<bool>,
    /// Preferred agent profile id for this project (e.g. `claude1`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_profile: Option<String>,
    /// The browser profile its pages use (a [`WebProfile::id`], or [`WEB_DEFAULT`]); none: the
    /// Global one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_profile: Option<String>,
    /// Last view mode chosen for agent tabs in this project (`terminal` or `chat`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_pane_mode: Option<PaneMode>,
}

/// What a project's commit button does (its ▾ menu), and whether its pull requests start as
/// drafts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShipPrefs {
    pub action: ShipAction,
    pub draft: bool,
}

/// How far the commit button goes. On the branch a pull request would go into (main), it
/// pushes there instead of opening one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ShipAction {
    Commit,
    CommitPush,
    #[default]
    PullRequest,
}

/// A project's Browser panel: shown or not, its width, the page in front.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PanelSave {
    pub open: bool,
    /// Share of the area beside the sidebar it takes (0 = default).
    pub width: f32,
    pub front: Option<PaneId>,
}

/// A worktree made for an agent run (Run Agent → New worktree).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorktreeSave {
    /// Its own branch (`tc/generics`).
    pub branch: String,
    /// The branch it started from, which its work is reviewed against and merged into.
    pub base: String,
    /// The commit it started at (a branch still there is not "merged" before it has commits).
    pub start: String,
}

/// What a new worktree of a project gets: files git ignores (they are not in a new worktree)
/// copied from the project, and a command run in it before the agent starts.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorktreeSetup {
    pub copy: Vec<String>,
    pub run: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TabSave {
    pub layout: SavedLayout,
    pub focused: PaneId,
    #[serde(default)]
    pub title: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SavedDir {
    /// Side by side.
    Horizontal,
    /// Stacked.
    Vertical,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SavedLayout {
    Pane(PaneId),
    Split {
        dir: SavedDir,
        ratio: f32,
        a: Box<SavedLayout>,
        b: Box<SavedLayout>,
    },
}

impl SavedLayout {
    pub fn panes(&self) -> Vec<PaneId> {
        match self {
            SavedLayout::Pane(p) => vec![*p],
            SavedLayout::Split { a, b, .. } => {
                let mut v = a.panes();
                v.extend(b.panes());
                v
            }
        }
    }
}

/// Ownership is independent of the optional, versioned worker checkpoint.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkerLink {
    pub parent: PaneId,
    pub provider: AgentKind,
    pub model: Option<String>,
    pub effort: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaneSave {
    pub id: PaneId,
    /// Short first-prompt title of a native conversation, independent of manual renames.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_title: Option<String>,
    /// A context copy, never an ownership or authorization link.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<BranchOrigin>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worker: Option<WorkerLink>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_job: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// The shell's directory when last seen.
    pub cwd: Option<PathBuf>,
    pub title: Option<String>,
    /// The agent that was running when the workspace was saved, and the preset that started it.
    pub agent: Option<AgentKind>,
    pub preset: Option<String>,
    /// A page of the project's Browser panel: its address (older versions: a browser pane in a
    /// tab).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browser: Option<String>,
    /// The agent pane a page belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browser_owner: Option<PaneId>,
    /// Active multi-account profile id bound to this pane (e.g. `claude1`, `chatgpt2`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// Presentation mode for an agent pane (`terminal` PTY vs structured `chat` UI).
    #[serde(default, skip_serializing_if = "PaneMode::is_terminal")]
    pub mode: PaneMode,
    /// An explicit PTY selection. Older saves lacked this distinction for legacy AI tabs.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keep_terminal: bool,
    /// Lightweight metadata for a hybrid Chat pane (transcript lives in CLI session files on disk).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<ChatPaneSave>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchOrigin {
    /// A closed source stays disconnected, even if the pane ID is reused.
    pub source: Option<PaneId>,
}

impl PaneSave {
    pub fn chat_session(&self) -> Option<(AgentKind, &str)> {
        if self.mode != PaneMode::Chat { return None; }
        let chat = self.chat.as_ref()?;
        Some((chat.agent.or(self.agent)?, chat.session_id.as_deref().or(self.session_id.as_deref())?))
    }
}

/// Whether an agent pane currently presents its native PTY terminal or structured Chat UI.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaneMode {
    #[default]
    Terminal,
    Chat,
}

impl PaneMode {
    pub fn is_terminal(&self) -> bool {
        matches!(self, PaneMode::Terminal)
    }
}

/// Minimal persisted state for a hybrid Chat pane so workspace saves stay tiny and fast.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChatPaneSave {
    /// Pending input and display metadata. Older workspaces only stored draft text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<serde_json::Value>,
    /// Bounded local events that provider transcripts cannot replay.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeline: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub draft: String,
    /// Redacted, bounded context waiting for the first message on a branch or handoff.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_context: Option<(AgentKind, String, String)>,
    pub agent: Option<AgentKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    System,
    Light,
    #[default]
    Dark,
}

/// Curated UI surface palette preset (pairs cleanly with Dark or Light mode).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiTheme {
    /// Default Slate (dark) / Warm Paper (light).
    #[default]
    Default,
    /// Deeper true-black / OLED dark & crisp cool-stone light.
    Obsidian,
    /// Deep indigo night & misty daylight.
    TokyoNight,
    /// Warm pastel Mocha (dark) & Latte (light).
    Catppuccin,
    /// Arctic cool blue-slate & snow frost.
    Nord,
    /// Muted dusk rose-slate & warm dawn.
    RosePine,
}

impl UiTheme {
    pub const ALL: [UiTheme; 6] = [
        UiTheme::Default,
        UiTheme::Obsidian,
        UiTheme::TokyoNight,
        UiTheme::Catppuccin,
        UiTheme::Nord,
        UiTheme::RosePine,
    ];

    pub fn label(self) -> &'static str {
        match self {
            UiTheme::Default => "Default",
            UiTheme::Obsidian => "Obsidian",
            UiTheme::TokyoNight => "Tokyo Night",
            UiTheme::Catppuccin => "Catppuccin",
            UiTheme::Nord => "Nord",
            UiTheme::RosePine => "Rose Pine",
        }
    }

    /// Matching built-in terminal colour scheme name for dark or light mode.
    pub fn terminal_scheme(self, dark: bool) -> &'static str {
        match (self, dark) {
            (UiTheme::Default | UiTheme::Obsidian, true) => "TernaryCode Dark",
            (UiTheme::Default | UiTheme::Obsidian, false) => "TernaryCode Light",
            (UiTheme::TokyoNight, true) => "Tokyo Night",
            (UiTheme::TokyoNight, false) => "Tokyo Night Light",
            (UiTheme::Catppuccin, true) => "Catppuccin Mocha",
            (UiTheme::Catppuccin, false) => "Catppuccin Latte",
            (UiTheme::Nord, true) => "Nord",
            (UiTheme::Nord, false) => "Nord Light",
            (UiTheme::RosePine, true) => "Rose Pine",
            (UiTheme::RosePine, false) => "Rose Pine Dawn",
        }
    }
}

/// Curated UI accent colour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccentColor {
    #[default]
    Cobalt,
    Emerald,
    Violet,
    Amber,
    Rose,
    Graphite,
}

impl AccentColor {
    pub const ALL: [AccentColor; 6] = [
        AccentColor::Cobalt,
        AccentColor::Emerald,
        AccentColor::Violet,
        AccentColor::Amber,
        AccentColor::Rose,
        AccentColor::Graphite,
    ];

    pub fn label(self) -> &'static str {
        match self {
            AccentColor::Cobalt => "Cobalt",
            AccentColor::Emerald => "Emerald",
            AccentColor::Violet => "Violet",
            AccentColor::Amber => "Amber",
            AccentColor::Rose => "Rose",
            AccentColor::Graphite => "Graphite",
        }
    }
}

/// Window backdrop mode: opaque solid, native OS translucent glass, or custom wallpaper image.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackdropMode {
    #[default]
    Solid,
    /// Native OS window transparency + hardware blur (macOS Vibrancy, Windows 11 Acrylic/Mica, Linux compositor).
    Glass,
    /// User-chosen local image painted behind translucent surfaces (identical on every OS).
    Image,
}

/// Native glass material / blur strength when `BackdropMode::Glass` is active.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GlassStyle {
    /// Soft frosted desktop blur (macOS UnderWindowBackground / Windows 11 Mica).
    #[default]
    Frosted,
    /// Rich HUD / Acrylic translucent glass (macOS HUDWindow / Windows 11 Acrylic).
    Acrylic,
    /// Clean transparent tint without extra OS material frosting.
    Clear,
}

/// Parses `#RRGGBB` or `RRGGBB` into `[r, g, b]`.
pub fn parse_hex_rgb(s: &str) -> Option<[u8; 3]> {
    let hex = s.trim().strip_prefix('#').unwrap_or(s.trim());
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some([r, g, b])
}

fn default_backdrop_opacity() -> f32 {
    0.82
}

fn default_backdrop_blur() -> f32 {
    12.0
}

/// The revision of the UI defaults a settings file was written with (see [`Settings::migrate`]).
pub const UI_REV: u32 = 4;

/// How hooks reach TernaryCode for one agent (PRD section 8).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Integration {
    /// Flags added when a preset starts the agent; no file is changed.
    #[default]
    PerLaunch,
    /// Hooks installed in the agent's own configuration (works when typed by hand too).
    Installed,
    /// Neither: foreground process and OSC only.
    Off,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Notifications {
    pub needs_input: bool,
    pub failed: bool,
    pub done: bool,
    pub command_done: bool,
    pub dock_badge: bool,
}

impl Default for Notifications {
    fn default() -> Self {
        Self {
            needs_input: true,
            failed: true,
            done: true,
            command_done: true,
            dock_badge: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    #[serde(default)]
    pub delegation: DelegationSettings,
    pub theme: ThemeMode,
    /// Curated UI surface palette preset (Slate/Warm Paper, Obsidian, Tokyo Night, Catppuccin, Nord, Rose Pine).
    #[serde(default)]
    pub ui_theme: UiTheme,
    /// Curated accent colour (ignored when `custom_accent` is a valid `#RRGGBB`).
    #[serde(default)]
    pub accent: AccentColor,
    /// Optional custom accent hex override (`#RRGGBB`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_accent: Option<String>,
    /// Window backdrop mode: Solid, native Glass vibrancy, or Custom Image wallpaper.
    #[serde(default)]
    pub backdrop: BackdropMode,
    /// Native glass material style when `backdrop == BackdropMode::Glass`.
    #[serde(default)]
    pub glass_style: GlassStyle,
    /// Surface opacity (`0.55..=0.98`) when `backdrop != BackdropMode::Solid`.
    #[serde(default = "default_backdrop_opacity")]
    pub backdrop_opacity: f32,
    /// Pre-blur radius in pixels (`0.0..=36.0`) for `BackdropMode::Image`.
    #[serde(default = "default_backdrop_blur")]
    pub backdrop_blur: f32,
    /// Local path to the custom wallpaper image when `backdrop == BackdropMode::Image`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backdrop_image: Option<String>,
    pub scheme_dark: String,
    pub scheme_light: String,
    pub font_name: String,
    pub font_path: Option<String>,
    pub font_size: f32,
    /// Point size for native chat messages and the composer.
    pub chat_font_size: f32,
    /// Scrollback lines per pane.
    pub scrollback: usize,
    /// All panes' scrollback together, in MB (oldest trimmed first in panes out of view).
    pub scrollback_budget_mb: usize,
    pub cursor_blink: bool,
    pub option_as_meta: bool,
    pub copy_on_select: bool,
    #[serde(default)]
    pub single_click_paths: bool,
    /// Programs in the panes may put text on the clipboard (OSC 52). Reading it is never
    /// allowed: any program could take what was copied elsewhere.
    #[serde(default = "yes")]
    pub program_copy: bool,
    /// Commands shorter than this never trigger "command finished".
    pub long_command_secs: u64,
    pub notifications: Notifications,
    /// User presets and edits of the built-in ones, by id.
    pub presets: Vec<Preset>,
    pub integrations: BTreeMap<String, Integration>,
    /// Agents (by slug) Run Agent starts without their permission prompts (Claude Code's
    /// `--dangerously-skip-permissions`, …), as last chosen there.
    pub skip_permissions: Vec<String>,
    /// Shell integration (OSC 133) injected into zsh, bash and fish.
    pub shell_integration: bool,
    /// Look for a new version on GitHub at launch and every few hours.
    pub check_updates: bool,
    /// A version the user chose not to be told about again.
    #[serde(default)]
    pub skipped_version: Option<String>,
    /// When the last check answered (Unix seconds).
    #[serde(default)]
    pub last_update_check: Option<i64>,
    pub window: Option<[f32; 4]>,
    pub sidebar_width: f32,
    /// Font size (pt) of project rows and controls in the left sidebar.
    #[serde(default = "default_sidebar_font_size")]
    pub sidebar_font_size: f32,
    #[serde(default)]
    pub compact_sessions: bool,
    pub sidebar_hidden: bool,
    /// Height of the Files section of the sidebar.
    pub files_height: f32,
    /// Width (px) of the file-tree column inside the Files / Code Editor panel.
    #[serde(default = "default_files_width")]
    pub files_width: f32,
    pub files_hidden: bool,
    /// UI defaults revision; a file without it was written before revision 1.
    #[serde(default)]
    pub ui_rev: u32,
    /// The editor's language features (language servers: definitions, rename, completion…).
    #[serde(default = "yes")]
    pub lsp: bool,
    /// A language server starts only when a file it serves is edited or a language feature is
    /// asked for (definition, references, rename…), not when a file is only opened to be read.
    #[serde(default = "yes")]
    pub lsp_on_demand: bool,
    /// Per language root and server name: executable then arguments, never a shell command.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub language_commands: BTreeMap<String, BTreeMap<String, Vec<String>>>,
    #[serde(default = "yes")]
    pub code_lens: bool,
    #[serde(default = "yes")]
    pub inlay_hints: bool,
    #[serde(default)]
    pub minimap: bool,
    /// Completion pops up while typing (else only with ⌃Space).
    #[serde(default = "yes")]
    pub auto_complete: bool,
    /// Format a file with its language server when saving it.
    #[serde(default)]
    pub format_on_save: bool,
    /// The shape of the terminal cursor.
    #[serde(default)]
    pub cursor_shape: CursorShape,
    /// Where new worktrees go and what their branches are called.
    #[serde(default)]
    pub worktrees: WorktreeSettings,
    /// Unused since Slate (the sidebar keeps the order the user chose). Kept so older settings
    /// files still read.
    #[serde(default)]
    pub group_active: bool,
    /// Handle browser requests from programs running in shells. UI links always stay in the app.
    #[serde(default = "yes")]
    pub browser_here: bool,
    /// Minutes a browser pane out of view and unused keeps its page before letting it go.
    #[serde(default = "ten")]
    pub browser_sleep_minutes: u32,
    /// Agents in TernaryCode panes may use their project's browser (its tools).
    #[serde(default = "yes")]
    pub browser_agents: bool,
    /// An agent's page shows the project's Browser panel (else only the Browser button says so).
    #[serde(default = "yes")]
    pub browser_agent_beside: bool,
    /// Pages in Grid tiles keep the layout they have in Focus, zoomed out (else they fit the tile).
    #[serde(default = "yes")]
    pub browser_grid_zoom: bool,
    /// Agents ask the user before opening a site not on the lists (else they open any site).
    #[serde(default)]
    pub browser_agent_ask: bool,
    /// Sites any agent may open without asking, when it asks (`*.local`: that domain and its
    /// subdomains).
    #[serde(default = "agent_sites")]
    pub browser_agent_sites: Vec<String>,
    /// Agents may run their own JavaScript in pages (`browser_evaluate`).
    #[serde(default)]
    pub browser_agent_js: bool,
    /// Multi-account agent profiles (e.g. `claude1`, `claude2`, `chatgpt1`, `agy1`, `agy2`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub profiles: Vec<AgentProfile>,
    /// Profile IDs of Antigravity (`agy`) accounts whose credentials are stored in TernaryCode's
    /// OS keyring vault (`com.ternarycode.agy-accounts`). Only the active profile resides in `agy`'s
    /// live Keychain slot (`gemini`/`antigravity`); others remain in vault until manually switched.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agy_saved_profiles: Vec<String>,
    /// Profile ID of the currently active Antigravity account in `agy`'s live OS keyring slot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agy_active_account: Option<String>,
    /// Rate-limit failover policy (auto-resume vs manual recovery banner).
    #[serde(default)]
    pub failover: FailoverSettings,
    /// Where the secondary terminal/logs drawer docks (`bottom` or `right`).
    #[serde(default)]
    pub drawer_dock: DrawerDock,
    /// Whether the secondary drawer is open.
    #[serde(default = "yes")]
    pub drawer_open: bool,
    /// Fraction of the workspace allocated to the secondary drawer (`0.18..=0.70`, default `0.36`
    /// so the Code Editor keeps >= 60% of the primary viewport by default).
    #[serde(default = "default_drawer_size")]
    pub drawer_size: f32,
    /// Unused since Slate (terminals are the stage; Files opens in the right panel). Kept so
    /// older settings files still read.
    #[serde(default)]
    pub editor_first: bool,
    /// Phone pairing and mobile companion server settings.
    #[serde(default)]
    pub companion: CompanionSettings,
    /// Browser profiles besides Default: logins, cookies and site data of their own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub web_profiles: Vec<WebProfile>,
    /// The Global browser profile, which every project uses unless it picks its own (a
    /// [`WebProfile::id`]; none: Default).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_profile: Option<String>,
    /// The name the user gave the Default profile (none: "Default").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_default_name: Option<String>,
    /// Deleted profiles whose data is not gone from disk yet (the engine still held it): tried
    /// again, at the latest when the app starts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub web_profiles_doomed: Vec<String>,
    /// User-saved reusable prompt templates surfaced in the Command Palette (`⌘K`) and Settings.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prompts: Vec<PromptTemplate>,
}

/// A reusable prompt template for sending structured tasks to AI agents.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PromptTemplate {
    pub id: String,
    pub title: String,
    pub body: String,
    pub category: String,
}

/// Built-in high-signal engineering prompt templates shipped with TernaryCode.
pub fn builtin_prompts() -> Vec<PromptTemplate> {
    vec![
        PromptTemplate {
            id: "builtin-review-diff".into(),
            title: "Review uncommitted changes".into(),
            category: "Review".into(),
            body: "Review my current uncommitted git changes (`git diff` and untracked files). Identify bugs, regressions, edge cases, security issues, and missing tests. Be concise and cite exact files and line numbers.".into(),
        },
        PromptTemplate {
            id: "builtin-write-tests".into(),
            title: "Write unit tests".into(),
            category: "Tests".into(),
            body: "Write focused, deterministic unit tests for the recent changes in this repository. Cover both happy paths and edge cases/regressions, then run the test suite and verify everything passes.".into(),
        },
        PromptTemplate {
            id: "builtin-root-cause".into(),
            title: "Find & fix root cause".into(),
            category: "Debug".into(),
            body: "Investigate the failing test or bug in this repository. Reproduce it first, trace the true root cause instead of patching symptoms, implement a clean fix, add a regression test, and verify all checks pass.".into(),
        },
        PromptTemplate {
            id: "builtin-explain-arch".into(),
            title: "Explain architecture".into(),
            category: "Understand".into(),
            body: "Summarize the architecture of this codebase: key modules, data flow, state ownership, and important invariants to respect before making changes.".into(),
        },
        PromptTemplate {
            id: "builtin-refactor".into(),
            title: "Refactor for clarity".into(),
            category: "Refactor".into(),
            body: "Refactor the recently touched code for clarity and maintainability without changing observable behavior. Eliminate duplication, tighten error handling, and verify all existing tests still pass.".into(),
        },
    ]
}

/// A browser profile: logins, cookies, site permissions and storage of its own, which the
/// projects that use it share (Default is the store pages used before profiles existed, and is
/// not one of these).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebProfile {
    /// 32 hex digits, never all zeros: the store's identifier on macOS (a UUID), its WebView2
    /// profile's name on Windows (`tc<id>`), its folder on Linux.
    pub id: String,
    pub name: String,
    /// Index into the profile colours.
    #[serde(default)]
    pub color: u8,
}

/// A project's choice of browser profile that means Default even when Global is another one
/// (no choice at all means Global).
pub const WEB_DEFAULT: &str = "default";

impl WebProfile {
    /// Whether `id` is a profile's identifier as made by [`WebProfile::new_id`]: 32 hex digits,
    /// not all zeros (anything else is never handed to an engine).
    pub fn valid_id(id: &str) -> bool {
        id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()) && id.bytes().any(|b| b != b'0')
    }

    /// A new identifier from 16 random bytes (a version 4 UUID, so never all zeros).
    pub fn new_id(mut bytes: [u8; 16]) -> String {
        bytes[6] = (bytes[6] & 0x0f) | 0x40;
        bytes[8] = (bytes[8] & 0x3f) | 0x80;
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// The identifier as the 16 bytes of a UUID (none when it is not a valid one).
    pub fn uuid(id: &str) -> Option<[u8; 16]> {
        if !Self::valid_id(id) {
            return None;
        }
        let mut out = [0u8; 16];
        for (i, b) in out.iter_mut().enumerate() {
            *b = u8::from_str_radix(&id[i * 2..i * 2 + 2], 16).ok()?;
        }
        Some(out)
    }
}

/// The browser profile a project's pages use: its own choice (`chosen`: a profile's id, or
/// [`WEB_DEFAULT`]), else the Global one; a choice of a profile that is gone counts as none.
/// `None`: Default.
pub fn web_profile_of<'a>(chosen: Option<&str>, global: Option<&str>, profiles: &'a [WebProfile]) -> Option<&'a WebProfile> {
    // Some(None): Default chosen; None: no (known) choice.
    let pick = |c: Option<&str>| -> Option<Option<&'a WebProfile>> {
        let c = c?;
        if c == WEB_DEFAULT {
            return Some(None);
        }
        profiles.iter().find(|p| p.id == c && WebProfile::valid_id(&p.id)).map(Some)
    };
    pick(chosen).or_else(|| pick(global)).flatten()
}

/// The sites agents open without asking unless the user changes the list: this machine's.
pub fn agent_sites() -> Vec<String> {
    vec!["localhost".into(), "127.0.0.1".into(), "*.local".into()]
}

/// Where Run Agent puts a new worktree.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorktreePlace {
    /// Beside the repository: `‹repo›.worktrees/‹name›`.
    #[default]
    Beside,
    /// In TernaryCode's data folder.
    DataFolder,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorktreeSettings {
    pub place: WorktreePlace,
    /// What a worktree's branch name starts with (`tc/`).
    pub prefix: String,
    /// When a worktree's branch is merged, offer to remove the worktree.
    pub offer_remove: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkerUsage {
    pub day: String,
    pub tokens: u64,
    pub usd: f64,
    pub unpriced_tokens: u64,
}

/// Local calendar day → provider totals. No repository, account or conversation data.
pub type WorkerHistory = BTreeMap<String, BTreeMap<AgentKind, WorkerMetrics>>;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkerMetrics {
    pub tokens: u64,
    pub usd: f64,
    pub unpriced: u64,
    pub passed: u64,
    pub failed: u64,
}

impl WorkerMetrics {
    pub fn add(&mut self, other: &Self) {
        self.tokens = self.tokens.saturating_add(other.tokens);
        self.usd += other.usd;
        self.unpriced = self.unpriced.saturating_add(other.unpriced);
        self.passed = self.passed.saturating_add(other.passed);
        self.failed = self.failed.saturating_add(other.failed);
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DelegationSettings {
    pub parallel: usize,
    pub daily_tokens: u64,
    pub daily_usd: f64,
    pub usd_per_million: f64,
    pub recover: bool,
    /// Named task lists with a literal {{input}} placeholder. No shell expansion.
    pub templates: BTreeMap<String, Vec<serde_json::Value>>,
}

impl Default for DelegationSettings {
    fn default() -> Self {
        Self { parallel: 4, daily_tokens: 0, daily_usd: 0.0, usd_per_million: 0.0,
            recover: false, templates: BTreeMap::new() }
    }
}

impl Default for WorktreeSettings {
    fn default() -> Self {
        Self { place: WorktreePlace::Beside, prefix: "tc/".into(), offer_remove: true }
    }
}

fn ten() -> u32 {
    10
}

fn default_drawer_size() -> f32 {
    0.36
}

fn yes() -> bool {
    true
}

fn default_sidebar_font_size() -> f32 {
    13.0
}

fn default_files_width() -> f32 {
    230.0
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: ThemeMode::Dark,
            ui_theme: UiTheme::Default,
            accent: AccentColor::Cobalt,
            custom_accent: None,
            backdrop: BackdropMode::Solid,
            glass_style: GlassStyle::Frosted,
            backdrop_opacity: default_backdrop_opacity(),
            backdrop_blur: default_backdrop_blur(),
            backdrop_image: None,
            scheme_dark: String::new(),
            scheme_light: String::new(),
            font_name: String::new(),
            font_path: None,
            font_size: 13.0,
            chat_font_size: Self::DEFAULT_CHAT_FONT_SIZE,
            scrollback: 10_000,
            scrollback_budget_mb: 512,
            cursor_blink: true,
            option_as_meta: true,
            copy_on_select: false,
            single_click_paths: false,
            program_copy: true,
            long_command_secs: 10,
            notifications: Notifications::default(),
            presets: Vec::new(),
            integrations: BTreeMap::new(),
            skip_permissions: Vec::new(),
            shell_integration: true,
            check_updates: true,
            group_active: false,
            browser_here: true,
            browser_sleep_minutes: 10,
            browser_agents: true,
            browser_agent_beside: true,
            browser_agent_ask: false,
            browser_agent_sites: agent_sites(),
            browser_agent_js: false,
            browser_grid_zoom: true,
            skipped_version: None,
            last_update_check: None,
            window: None,
            sidebar_width: 248.0,
            sidebar_font_size: default_sidebar_font_size(),
            compact_sessions: false,
            sidebar_hidden: false,
            files_height: 0.0,
            files_width: default_files_width(),
            files_hidden: false,
            ui_rev: UI_REV,
            lsp: true,
            lsp_on_demand: true,
            language_commands: BTreeMap::new(),
            code_lens: true,
            inlay_hints: true,
            minimap: false,
            auto_complete: true,
            format_on_save: false,
            cursor_shape: CursorShape::Block,
            delegation: DelegationSettings::default(),
            worktrees: WorktreeSettings::default(),
            profiles: Vec::new(),
            agy_saved_profiles: Vec::new(),
            agy_active_account: None,
            failover: FailoverSettings::default(),
            drawer_dock: DrawerDock::Bottom,
            drawer_open: true,
            drawer_size: default_drawer_size(),
            editor_first: false,
            companion: CompanionSettings::default(),
            web_profiles: Vec::new(),
            web_profile: None,
            web_default_name: None,
            web_profiles_doomed: Vec::new(),
            prompts: Vec::new(),
        }
    }
}

impl Settings {
    pub const DEFAULT_CHAT_FONT_SIZE: f32 = 14.0;

    pub fn set_chat_font_size(&mut self, size: f32) {
        self.chat_font_size = if size.is_finite() { size.clamp(11.0, 22.0) } else { Self::DEFAULT_CHAT_FONT_SIZE };
    }

    /// Brings values typed into the file by hand into range (a font size of 0 would make the
    /// app unusable before Settings could be opened to fix it). Returns whether one changed.
    pub fn sanitize(&mut self) -> bool {
        let before = self.clone();
        let d = Settings::default();
        let fix = |v: f32, lo: f32, hi: f32, default: f32| if v.is_finite() { v.clamp(lo, hi) } else { default };
        self.font_size = fix(self.font_size, 6.0, 72.0, d.font_size);
        self.set_chat_font_size(self.chat_font_size);
        self.sidebar_width = fix(self.sidebar_width, 160.0, 520.0, d.sidebar_width);
        self.sidebar_font_size = fix(self.sidebar_font_size, 11.0, 18.0, d.sidebar_font_size);
        self.files_height = fix(self.files_height, 0.0, 4000.0, d.files_height);
        self.files_width = fix(self.files_width, 120.0, 680.0, d.files_width);
        self.drawer_size = fix(self.drawer_size, 0.18, 0.70, d.drawer_size);
        self.backdrop_opacity = fix(self.backdrop_opacity, 0.55, 0.98, d.backdrop_opacity);
        self.backdrop_blur = fix(self.backdrop_blur, 0.0, 36.0, d.backdrop_blur);
        if let Some(hex) = &self.custom_accent {
            if let Some([r, g, b]) = parse_hex_rgb(hex) {
                self.custom_accent = Some(format!("#{r:02x}{g:02x}{b:02x}"));
            } else {
                self.custom_accent = None;
            }
        }
        if self.backdrop_image.as_deref().is_some_and(|s| s.trim().is_empty()) {
            self.backdrop_image = None;
        }
        self.scrollback = self.scrollback.clamp(100, 1_000_000);
        self.scrollback_budget_mb = self.scrollback_budget_mb.clamp(16, 16_384);
        self.long_command_secs = self.long_command_secs.clamp(1, 86_400);
        self.failover.default_cooldown_mins = self.failover.default_cooldown_mins.clamp(1, 1440);
        self.companion.port = self.companion.port.clamp(1024, 65535);
        self.companion.normalize();
        // Browser profiles no engine may be handed (an identifier typed by hand), or twice.
        let mut ids = std::collections::HashSet::new();
        self.web_profiles.retain(|p| WebProfile::valid_id(&p.id) && ids.insert(p.id.clone()));
        if self.web_profile.as_ref().is_some_and(|g| !ids.contains(g)) {
            self.web_profile = None;
        }
        self.web_profiles_doomed.retain(|d| WebProfile::valid_id(d) && !ids.contains(d));
        // Claude Code, ChatGPT / Codex, and Antigravity CLI support multiple account profiles.
        // Antigravity accounts share `agy`'s live OS keyring via manual switching (never custom
        // config folders). Legacy Gemini / OpenCode / Custom profiles are dropped cleanly.
        self.profiles.retain(|pr| {
            matches!(pr.agent, AgentKind::Claude | AgentKind::Codex | AgentKind::Antigravity | AgentKind::Devin)
        });
        for pr in &mut self.profiles {
            if matches!(pr.agent, AgentKind::Antigravity | AgentKind::Devin) {
                pr.use_default_auth = true;
                pr.config_dir = None;
            }
        }
        // Sanitize & deduplicate hand-edited profiles so IDs, paths, keys, and env names are valid.
        let mut seen_ids = std::collections::HashSet::new();
        for (idx, pr) in self.profiles.iter_mut().enumerate() {
            let mut id: String = pr
                .id
                .trim()
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                .take(32)
                .collect::<String>()
                .to_ascii_lowercase();
            if !id.chars().any(|c| c.is_ascii_alphanumeric()) {
                id = format!("profile{}", idx + 1);
            }
            if !seen_ids.insert(id.clone()) {
                let mut n = 2u32;
                while !seen_ids.insert(format!("{id}-{n}")) {
                    n += 1;
                }
                id = format!("{id}-{n}");
            }
            pr.id = id;
            if pr.name.trim().is_empty() {
                pr.name = pr.id.clone();
            }
            if pr.config_dir.as_ref().is_some_and(|d| d.as_os_str().is_empty()) {
                pr.config_dir = None;
            }
            if let Some(k) = pr.api_key.as_ref() {
                let t = k.trim();
                if t.is_empty() {
                    pr.api_key = None;
                } else if t.len() != k.len() {
                    pr.api_key = Some(t.to_string());
                }
            }
            if pr.daily_token_budget == Some(0) {
                pr.daily_token_budget = None;
            }
            if pr.limit_5h_tokens == Some(0) {
                pr.limit_5h_tokens = None;
            }
            if pr.limit_weekly_tokens == Some(0) {
                pr.limit_weekly_tokens = None;
            }
            if let Some(hint) = pr.account_hint.as_ref() {
                let t = hint.trim();
                if t.is_empty() {
                    pr.account_hint = None;
                } else if t.len() != hint.len() {
                    pr.account_hint = Some(t.to_string());
                }
            }
            pr.extra_env.retain(|k, _| {
                k.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                    && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            });
        }
        self.profiles.sort_by_key(|p| (p.fallback_order, p.id.clone()));
        *self != before
    }

    /// Brings settings written by an older version to the current UI defaults (and into range,
    /// see [`Settings::sanitize`]). Revision 1 made the dark theme the default: "System" saved
    /// before it was the old default, not a choice. Returns whether anything changed (the file
    /// should be saved).
    pub fn migrate(&mut self) -> bool {
        let fixed = self.sanitize();
        if self.ui_rev >= UI_REV {
            return fixed;
        }
        if self.ui_rev < 1 && self.theme == ThemeMode::System {
            self.theme = ThemeMode::Dark;
        }
        // Revision 2: update checks exist (the setting was saved off before they did).
        if self.ui_rev < 2 {
            self.check_updates = true;
        }
        // Revision 3: the sidebar is 248 wide by default, and the Files section became the
        // Files column of the Code drawer (shown by default).
        if self.ui_rev < 3 {
            if self.sidebar_width == 240.0 {
                self.sidebar_width = 248.0;
            }
            self.files_hidden = false;
        }
        // Revision 4: Antigravity CLI (`agy`) has a single-account profile in Accounts & Usage.
        // Add it once for existing customized profile lists that predate it.
        if self.ui_rev < 4
            && !self.profiles.is_empty()
            && !self.profiles.iter().any(|p| p.agent == AgentKind::Antigravity)
        {
            let next_order = self.profiles.iter().map(|p| p.fallback_order).max().unwrap_or(0).saturating_add(1);
            let mut n = 1usize;
            let id = loop {
                let candidate = format!("agy{n}");
                if !self.profiles.iter().any(|p| p.id == candidate) {
                    break candidate;
                }
                n += 1;
            };
            self.profiles.push(AgentProfile {
                id,
                name: "Antigravity".into(),
                agent: AgentKind::Antigravity,
                fallback_order: next_order,
                enabled: true,
                use_default_auth: true,
                ..Default::default()
            });
        }
        self.ui_rev = UI_REV;
        true
    }

    /// The presets in use: built-ins (with the user's edits) followed by the user's own. A
    /// built-in the user edited that is no longer one (Gemini CLI's) stays, as their own.
    pub fn presets(&self) -> Vec<Preset> {
        let mut out = crate::agent::builtin_presets();
        for p in &self.presets {
            match out.iter_mut().find(|b| b.id == p.id) {
                Some(b) => {
                    *b = Preset {
                        builtin: true,
                        ..p.clone()
                    }
                }
                None => out.push(Preset { builtin: false, ..p.clone() }),
            }
        }
        out
    }

    pub fn integration(&self, agent: AgentKind) -> Integration {
        self.integrations
            .get(agent.slug())
            .copied()
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wp(id: &str, name: &str) -> WebProfile {
        WebProfile { id: id.into(), name: name.into(), color: 0 }
    }

    #[test]
    fn a_project_uses_its_own_browser_profile_else_the_global_one_else_default() {
        let acme = "0123456789abcdef4123456789abcdef";
        let side = "fedcba98765432104edcba9876543210";
        let profiles = vec![wp(acme, "Client Acme"), wp(side, "Side project")];
        let name = |p: Option<&WebProfile>| p.map(|p| p.name.clone());
        // Nothing chosen anywhere: Default.
        assert_eq!(name(web_profile_of(None, None, &profiles)), None);
        // Global only.
        assert_eq!(name(web_profile_of(None, Some(side), &profiles)).as_deref(), Some("Side project"));
        // Its own choice wins over Global.
        assert_eq!(name(web_profile_of(Some(acme), Some(side), &profiles)).as_deref(), Some("Client Acme"));
        // Default chosen on purpose, while Global is another.
        assert_eq!(name(web_profile_of(Some(WEB_DEFAULT), Some(side), &profiles)), None);
        // A choice of a profile that is gone: Global; a Global that is gone: Default.
        let gone = "11111111111141111111111111111111";
        assert_eq!(name(web_profile_of(Some(gone), Some(side), &profiles)).as_deref(), Some("Side project"));
        assert_eq!(name(web_profile_of(Some(gone), Some(gone), &profiles)), None);
        // An identifier no engine may get is never used.
        let bad = vec![wp("00000000000000000000000000000000", "Zero"), wp("../x", "Path")];
        assert_eq!(name(web_profile_of(Some("00000000000000000000000000000000"), None, &bad)), None);
        assert_eq!(name(web_profile_of(Some("../x"), None, &bad)), None);
    }

    #[test]
    fn browser_profile_identifiers_are_uuids_never_zero() {
        let id = WebProfile::new_id([0; 16]);
        assert!(WebProfile::valid_id(&id), "{id}");
        assert_eq!(id.len(), 32);
        let bytes = WebProfile::uuid(&id).unwrap();
        assert!(bytes.iter().any(|b| *b != 0));
        assert_eq!(WebProfile::new_id(bytes), id);
        assert!(!WebProfile::valid_id("00000000000000000000000000000000"));
        assert!(!WebProfile::valid_id("0123456789ABCDEF0123456789ABCDEF"));
        assert!(!WebProfile::valid_id("0123"));
        assert!(!WebProfile::valid_id("0123456789abcdef0123456789abcdeg"));
        assert_eq!(WebProfile::uuid("nope"), None);
    }

    #[test]
    fn browser_profiles_typed_by_hand_are_made_safe() {
        let good = "0123456789abcdef4123456789abcdef";
        let mut s = Settings {
            web_profiles: vec![wp(good, "Acme"), wp(good, "Twice"), wp("../../etc", "Path"), wp("00000000000000000000000000000000", "Zero")],
            web_profile: Some("../../etc".into()),
            web_profiles_doomed: vec!["nope".into(), good.into(), "fedcba98765432104edcba9876543210".into()],
            ..Default::default()
        };
        assert!(s.sanitize());
        assert_eq!(s.web_profiles, vec![wp(good, "Acme")]);
        assert_eq!(s.web_profile, None);
        // A profile still in use is not deleted.
        assert_eq!(s.web_profiles_doomed, vec!["fedcba98765432104edcba9876543210".to_string()]);
    }

    #[test]
    fn settings_and_projects_without_browser_profiles_read_as_before() {
        let s: Settings = serde_json::from_str("{}").unwrap();
        assert!(s.web_profiles.is_empty() && s.web_profile.is_none() && s.web_default_name.is_none() && s.web_profiles_doomed.is_empty());
        // Nothing new is written while nothing is set.
        let out = serde_json::to_string(&Settings::default()).unwrap();
        assert!(!out.contains("web_profile") && !out.contains("web_default_name"), "{out}");
        let p: ProjectSave = serde_json::from_str(r#"{"name": "a"}"#).unwrap();
        assert_eq!(p.web_profile, None);
        assert!(!serde_json::to_string(&p).unwrap().contains("web_profile"));
        // And what is set comes back.
        let s = Settings { web_profiles: vec![wp("0123456789abcdef4123456789abcdef", "Acme")], web_profile: Some("0123456789abcdef4123456789abcdef".into()), ..Default::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.web_profiles, s.web_profiles);
        assert_eq!(back.web_profile, s.web_profile);
    }

    #[test]
    fn empty_and_partial_files_load_with_defaults() {
        let w: Workspace = serde_json::from_str("{}").unwrap();
        assert!(w.projects.is_empty());
        let s: Settings = serde_json::from_str(r#"{"font_size": 15}"#).unwrap();
        assert_eq!(s.font_size, 15.0);
        assert_eq!(s.chat_font_size, 14.0);
        assert_eq!(s.scrollback, 10_000);
        assert!(s.notifications.needs_input);
        assert!(s.program_copy, "programs may copy unless turned off");
    }

    #[test]
    fn chat_font_size_is_independent_and_bounded() {
        let mut s = Settings::default();
        s.set_chat_font_size(13.5);
        let json = serde_json::to_string(&s).unwrap();
        let mut saved: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(saved.chat_font_size, 13.5);
        assert_eq!(saved.font_size, s.font_size);
        for (value, expected) in [(0.0, 11.0), (90.0, 22.0), (f32::NAN, 14.0)] {
            saved.chat_font_size = value;
            assert!(saved.sanitize());
            assert_eq!(saved.chat_font_size, expected);
        }
    }

    #[test]
    fn a_workspace_saved_in_spotlight_opens_in_the_grid() {
        let ws: Workspace = serde_json::from_str(r#"{"version": 1, "view": "spotlight"}"#).unwrap();
        assert_eq!(ws.view, View::Grid);
    }

    #[test]
    fn grid_shows_every_project_unless_active_only_was_chosen() {
        // Workspaces saved before the choice existed (or with an older field) show all.
        let ws: Workspace = serde_json::from_str(r#"{"version": 1, "grid_columns": 2, "grid_all": false}"#).unwrap();
        assert!(!ws.grid_active_only);
        let only = Workspace { grid_active_only: true, ..Default::default() };
        let back: Workspace = serde_json::from_str(&serde_json::to_string(&only).unwrap()).unwrap();
        assert!(back.grid_active_only);
    }

    #[test]
    fn old_settings_move_to_the_dark_default_once() {
        // Written before revision 1: "system" was the default, not a choice.
        let mut s: Settings = serde_json::from_str(r#"{"theme": "system"}"#).unwrap();
        assert_eq!(s.ui_rev, 0);
        assert!(s.migrate());
        assert_eq!(s.theme, ThemeMode::Dark);
        assert_eq!(s.ui_rev, UI_REV);
        assert!(s.check_updates, "update checks start on");
        // Saved off before update checks existed: on once; turned off after: stays off.
        let mut before: Settings = serde_json::from_str(r#"{"check_updates": false, "ui_rev": 1}"#).unwrap();
        assert!(before.migrate() && before.check_updates);
        let mut after: Settings = serde_json::from_str(r#"{"check_updates": false, "ui_rev": 2}"#).unwrap();
        assert!(after.migrate() && !after.check_updates);
        // Revision 3: the old default sidebar width becomes the new one; a width chosen stays.
        let mut narrow: Settings = serde_json::from_str(r#"{"sidebar_width": 240, "files_hidden": true, "ui_rev": 2}"#).unwrap();
        assert!(narrow.migrate());
        assert_eq!(narrow.sidebar_width, 248.0);
        assert!(!narrow.files_hidden, "the Files column shows in the drawer");
        let mut wide: Settings = serde_json::from_str(r#"{"sidebar_width": 300, "ui_rev": 2}"#).unwrap();
        assert!(wide.migrate());
        assert_eq!(wide.sidebar_width, 300.0);
        // Revision 4: adds the single Antigravity profile once for existing customized profiles.
        let mut rev3: Settings = serde_json::from_str(
            r#"{"check_updates": false, "ui_rev": 3, "profiles": [{"id": "claude1", "name": "Claude 1", "agent": "claude", "fallback_order": 1, "enabled": true, "use_default_auth": true}]}"#,
        )
        .unwrap();
        assert!(rev3.migrate() && !rev3.check_updates);
        assert_eq!(rev3.ui_rev, UI_REV);
        assert!(rev3.profiles.iter().any(|p| p.agent == AgentKind::Antigravity));
        let mut now: Settings = serde_json::from_str(&format!(r#"{{"check_updates": false, "ui_rev": {UI_REV}}}"#)).unwrap();
        assert!(!now.migrate() && !now.check_updates);
        // A light theme chosen before is kept.
        let mut light: Settings = serde_json::from_str(r#"{"theme": "light"}"#).unwrap();
        assert!(light.migrate());
        assert_eq!(light.theme, ThemeMode::Light);
        // "System" chosen after the migration stays.
        s.theme = ThemeMode::System;
        let mut back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert!(!back.migrate());
        assert_eq!(back.theme, ThemeMode::System);
        // New installs start dark and need nothing.
        let mut fresh = Settings::default();
        assert_eq!(fresh.theme, ThemeMode::Dark);
        assert!(!fresh.migrate());
    }

    #[test]
    fn appearance_settings_sanitize_bounds_and_custom_hex() {
        let mut s = Settings {
            backdrop_opacity: 0.1,
            backdrop_blur: 999.0,
            custom_accent: Some("  #A1B2C3 ".into()),
            backdrop_image: Some("   ".into()),
            ..Settings::default()
        };
        assert!(s.sanitize());
        assert!((s.backdrop_opacity - 0.55).abs() < 1e-5);
        assert!((s.backdrop_blur - 36.0).abs() < 1e-5);
        assert_eq!(s.custom_accent.as_deref(), Some("#a1b2c3"));
        assert!(s.backdrop_image.is_none());

        s.custom_accent = Some("not-a-hex".into());
        assert!(s.sanitize());
        assert!(s.custom_accent.is_none());
    }

    #[test]
    fn legacy_chat_tabs_round_trip_without_converting_shells() {
        let p: ProjectSave = serde_json::from_str(
            r#"{"id": 1, "name": "api", "path": "/tmp/api", "last_pane_mode": "chat", "panes": [
                {"id": 10, "agent": "claude", "preset": "claude", "mode": "chat",
                 "chat": {"agent": "claude", "model": "opus", "effort": "high", "mode": "plan", "session_id": "0b1c-2d"}},
                {"id": 11, "mode": "terminal"}]}"#,
        )
        .unwrap();
        assert_eq!(p.panes.len(), 2);
        assert_eq!(p.panes[0].chat_session(), Some((AgentKind::Claude, "0b1c-2d")));
        assert_eq!(p.panes[1].chat_session(), None);
        // A pane switched back to its terminal kept its chat's facts: that conversation is not
        // the terminal's any more.
        let back: PaneSave = serde_json::from_str(r#"{"id": 12, "agent": "codex", "mode": "terminal", "chat": {"agent": "claude", "session_id": "0b1c-2d"}}"#).unwrap();
        assert_eq!(back.chat_session(), None);
        assert!(!back.keep_terminal);
        let terminal = PaneSave { keep_terminal: true, ..back };
        let saved = serde_json::to_string(&terminal).unwrap();
        assert!(serde_json::from_str::<PaneSave>(&saved).unwrap().keep_terminal);
        // The chat's agent, else the pane's; without a conversation there is nothing to resume.
        let own: PaneSave = serde_json::from_str(r#"{"id": 13, "agent": "codex", "mode": "chat", "chat": {"session_id": "s1"}}"#).unwrap();
        assert_eq!(own.chat_session(), Some((AgentKind::Codex, "s1")));
        let fresh: PaneSave = serde_json::from_str(r#"{"id": 14, "agent": "codex", "mode": "chat", "chat": {"agent": "codex"}}"#).unwrap();
        assert_eq!(fresh.chat_session(), None);
        let out = serde_json::to_string(&p).unwrap();
        let restored: ProjectSave = serde_json::from_str(&out).unwrap();
        assert_eq!(restored.panes[0].chat, p.panes[0].chat);
        assert_eq!(restored.panes[1].mode, PaneMode::Terminal);
        assert!(restored.panes[0].chat.as_ref().unwrap().draft.is_empty());
    }

    #[test]
    fn workspace_round_trips() {
        let w = Workspace {
            version: WORKSPACE_VERSION,
            projects: vec![ProjectSave {
                id: 1,
                name: "api".into(),
                path: "/tmp/api".into(),
                tabs: vec![TabSave {
                    layout: SavedLayout::Split {
                        dir: SavedDir::Horizontal,
                        ratio: 0.6,
                        a: Box::new(SavedLayout::Pane(10)),
                        b: Box::new(SavedLayout::Pane(11)),
                    },
                    focused: 11,
                    title: None,
                }],
                panes: vec![PaneSave {
                    id: 10,
                    agent: Some(AgentKind::Claude),
                    preset: Some("claude".into()),
                    ..Default::default()
                }],
                ..Default::default()
            }],
            active: Some(1),
            ..Default::default()
        };
        let json = serde_json::to_string(&w).unwrap();
        let back: Workspace = serde_json::from_str(&json).unwrap();
        assert_eq!(back, w);
        assert_eq!(back.projects[0].tabs[0].layout.panes(), [10, 11]);
    }

    #[test]
    fn worktrees_load_from_older_files_and_round_trip() {
        // Written before worktrees: none, and the defaults.
        let p: ProjectSave = serde_json::from_str(r#"{"id": 3, "name": "api", "path": "/tmp/api"}"#).unwrap();
        assert!(p.parent.is_none() && p.worktree.is_none() && !p.folded && !p.new_worktree);
        let s: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(s.worktrees.prefix, "tc/");
        assert_eq!(s.worktrees.place, WorktreePlace::Beside);
        assert!(s.worktrees.offer_remove);
        let wt = ProjectSave {
            id: 4,
            name: "generics".into(),
            path: "/tmp/api.worktrees/generics".into(),
            parent: Some(3),
            worktree: Some(WorktreeSave { branch: "tc/generics".into(), base: "main".into(), start: "abc".into() }),
            worktree_setup: Some(WorktreeSetup { copy: vec![".env".into()], run: "npm install".into() }),
            ..Default::default()
        };
        let back: ProjectSave = serde_json::from_str(&serde_json::to_string(&wt).unwrap()).unwrap();
        assert_eq!(back, wt);
    }

    #[test]
    fn preset_edits_override_builtins() {
        let mut s = Settings::default();
        let mut claude = crate::agent::builtin_presets().remove(0);
        claude.command = "claude --model opus".into();
        claude.builtin = false;
        s.presets.push(claude);
        s.presets.push(Preset {
            id: "aider".into(),
            name: "Aider".into(),
            agent: Some(AgentKind::Custom),
            command: "aider".into(),
            resume: None,
            env: Default::default(),
            builtin: false,
        });
        let all = s.presets();
        assert_eq!(all.len(), crate::agent::builtin_presets().len() + 1);
        assert_eq!(all[0].command, "claude --model opus");
        assert!(all[0].builtin);
        assert_eq!(all.last().unwrap().id, "aider");
        // An edited built-in that is no longer one (Gemini CLI's, saved before Antigravity CLI
        // replaced it): the user's own now, so it can be deleted.
        s.presets.push(Preset {
            id: "gemini".into(),
            name: "Gemini CLI".into(),
            agent: Some(AgentKind::Gemini),
            command: "gemini --model pro".into(),
            resume: Some("gemini --resume latest".into()),
            env: Default::default(),
            builtin: true,
        });
        let all = s.presets();
        assert_eq!(all.len(), crate::agent::builtin_presets().len() + 2);
        assert!(all.iter().any(|p| p.id == "antigravity" && p.command == "agy" && p.builtin));
        assert!(all.iter().any(|p| p.id == "gemini" && !p.builtin));
    }

    #[test]
    fn ade_redesign_settings_and_profiles_round_trip() {
        let mut s = Settings::default();
        assert!(!s.editor_first);
        assert!(s.drawer_open);
        assert_eq!(s.drawer_dock, DrawerDock::Bottom);
        assert_eq!(s.failover.mode, FailoverMode::Auto);
        s.drawer_dock = DrawerDock::Right;
        s.drawer_size = 0.99;
        s.companion.port = 80;
        s.profiles.push(AgentProfile {
            id: "claude2".into(),
            name: "Claude Secondary".into(),
            agent: AgentKind::Claude,
            config_dir: Some("/tmp/tc-claude2".into()),
            api_key: Some("sk-ant-test".into()),
            extra_env: Default::default(),
            enabled: true,
            fallback_order: 2,
            daily_token_budget: Some(2_000_000),
            limit_5h_tokens: Some(500_000),
            limit_weekly_tokens: Some(10_000_000),
            account_hint: Some("work@example.com".into()),
            use_default_auth: false,
            ..Default::default()
        });
        s.failover.mode = FailoverMode::Manual;
        s.companion.enabled = true;
        s.companion.devices.push(PairedDevice {
            id: "dev-1".into(),
            name: "iPhone 16 Pro".into(),
            token_hash: "deadbeef".into(),
            ip: "192.168.1.42".into(),
            paired_at: 1_700_000_000,
            last_seen: 1_700_000_120,
        });
        s.sanitize();
        assert!(s.drawer_size <= 0.70);
        assert!(s.companion.port >= 1024);
        let json = serde_json::to_string(&s).unwrap();
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(back, s);
        // Views serialize cleanly and fall back gracefully on unknown strings.
        for v in [View::Focus, View::Grid, View::Inbox, View::Automations, View::Profiles, View::Monitor, View::Pairing] {
            let enc = serde_json::to_string(&v).unwrap();
            let dec: View = serde_json::from_str(&enc).unwrap();
            assert_eq!(dec, v);
        }
        // Claude, Codex, and Antigravity support multiple accounts (Antigravity profiles always
        // normalize to default-auth with no custom config_dir); legacy Gemini profiles are dropped.
        let mut legacy = Settings::default();
        legacy.profiles.push(AgentProfile {
            id: "agy1".into(),
            name: "Antigravity".into(),
            agent: AgentKind::Antigravity,
            config_dir: Some(PathBuf::from("/tmp/custom-agy")),
            fallback_order: 1,
            enabled: true,
            use_default_auth: false,
            ..Default::default()
        });
        legacy.profiles.push(AgentProfile {
            id: "agy2".into(),
            name: "Antigravity 2".into(),
            agent: AgentKind::Antigravity,
            fallback_order: 2,
            enabled: true,
            use_default_auth: false,
            ..Default::default()
        });
        legacy.profiles.push(AgentProfile {
            id: "gem1".into(),
            name: "Gemini 1".into(),
            agent: AgentKind::Gemini,
            fallback_order: 3,
            enabled: true,
            use_default_auth: true,
            ..Default::default()
        });
        legacy.profiles.push(AgentProfile {
            id: "chatgpt1".into(),
            name: "ChatGPT 1".into(),
            agent: AgentKind::Codex,
            fallback_order: 4,
            enabled: true,
            use_default_auth: true,
            ..Default::default()
        });
        assert!(legacy.sanitize());
        assert_eq!(legacy.profiles.len(), 3);
        assert_eq!(legacy.profiles[0].id, "agy1");
        assert_eq!(legacy.profiles[0].agent, AgentKind::Antigravity);
        assert!(legacy.profiles[0].use_default_auth);
        assert_eq!(legacy.profiles[0].config_dir, None);
        assert_eq!(legacy.profiles[1].id, "agy2");
        assert_eq!(legacy.profiles[1].agent, AgentKind::Antigravity);
        assert!(legacy.profiles[1].use_default_auth);
        assert_eq!(legacy.profiles[1].config_dir, None);
        assert_eq!(legacy.profiles[2].id, "chatgpt1");
        assert_eq!(legacy.profiles[2].agent, AgentKind::Codex);
    }

    #[test]
    fn companion_relay_requires_companion_server() {
        let mut stale = Settings::default();
        stale.companion.enabled = false;
        stale.companion.relay_enabled = true;
        assert!(!stale.companion.relay_active());
        assert!(stale.sanitize());
        assert!(!stale.companion.enabled);
        assert!(!stale.companion.relay_enabled);
        assert!(!stale.companion.normalize());

        let mut active = Settings::default();
        active.companion.enabled = true;
        active.companion.relay_enabled = true;
        assert!(active.companion.relay_active());
        assert!(!active.companion.normalize());
        assert!(active.companion.relay_enabled);
    }
}
