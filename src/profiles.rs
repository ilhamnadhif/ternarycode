//! Multi-account agent profiles (`claude1`, `claude2`, `chatgpt1`, `agy1`, …), real usage
//! telemetry, rate-limit detection, failover chain selection, and project-nested session history.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use tc_core::agent::AgentKind;
use tc_core::model::{AgentProfile, FailoverSettings};
use tc_core::status::Status;
use tc_core::{PaneId, ProjectId};

/// Real-time execution state of a configured agent account profile.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProfileState {
    #[default]
    Idle,
    Running,
    RateLimited,
    Cooldown,
    Error,
}

impl ProfileState {
    pub fn slug(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Running => "running",
            Self::RateLimited => "rate_limited",
            Self::Cooldown => "cooldown",
            Self::Error => "error",
        }
    }
}

/// Async connection & auth health check state for one profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnectionTest {
    Testing(u64),
    Ok(String),
    Err(String),
}

/// Local authentication readiness for an account profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthStatus {
    ApiKey,
    SignedIn,
    NotSignedIn,
    Unknown,
}

/// Live runtime telemetry for one profile (not persisted; rebuilt from panes & session files).
#[derive(Clone, Debug, Default)]
pub struct ProfileRuntime {
    pub state: ProfileState,
    pub tokens_in: u64,
    pub tokens_out: u64,
    /// Multi-window usage, server-reported 5h / weekly quotas, plan tier, and sign-in status.
    pub usage: tc_agent::sessions::ProfileUsageReport,
    /// Plan tier observed passively from a live CLI banner when the provider does not write its
    /// tier to disk (e.g. Antigravity CLI `Google AI Pro` / `Google AI Ultra`).
    pub live_plan_type: Option<String>,
    pub reset_at: Option<Instant>,
    pub reset_reason: Option<String>,
    /// Unix epoch seconds when `ProfileState::RateLimited` was entered (so fresher post-limit
    /// quota reports or relogin events can automatically clear stale cooldowns).
    pub rate_limited_at_unix: Option<i64>,
    pub last_error: Option<String>,
    pub active_panes: Vec<(PaneId, ProjectId)>,
    pub connection: Option<ConnectionTest>,
    pub usage_updated: Option<Instant>,
    pub quota_check_failed: bool,
}

impl ProfileRuntime {
    /// Keep evidence of a limit for failover, but never present an old
    /// provider reading as the current balance.
    pub fn fresh_quota(&self, unix: i64) -> bool {
        if self.quota_check_failed { return false; }
        match self.usage.quota_fetched_at_unix {
            Some(at) => (0..=90).contains(&unix.saturating_sub(at)),
            // A local token budget needs no server timestamp.
            None => self.usage.window_5h.used_percent.is_none()
                && self.usage.window_weekly.used_percent.is_none() && self.usage.quota_groups.is_empty(),
        }
    }

    /// Starting a CLI or refreshing its quota does not confirm that billing has recovered.
    pub fn workspace_out_of_credits(&self) -> bool {
        self.reset_reason.as_deref() == Some(tc_agent::protocol::CODEX_WORKSPACE_CREDITS)
    }

    /// Effective runtime state at `now`: automatically treats an expired `RateLimited` or
    /// `Cooldown` (`reset_at <= now`) as `Idle` so badges, counts, and meters never lag behind
    /// `is_healthy(now)`.
    pub fn effective_state(&self, now: Instant) -> ProfileState {
        match self.state {
            ProfileState::RateLimited | ProfileState::Cooldown
                if self.reset_at.is_some_and(|t| now >= t) =>
            {
                ProfileState::Idle
            }
            other => other,
        }
    }

    /// True if server-reported quota for this profile is currently 100% depleted (and its reset
    /// timestamp has not already passed). For multi-group providers (e.g. Antigravity), only
    /// reports exhausted when every model group is depleted.
    pub fn is_quota_exhausted(&self, _prof: &AgentProfile, now_unix: i64) -> bool {
        if !self.usage.quota_groups.is_empty() {
            let mut any_group = false;
            for grp in &self.usage.quota_groups {
                if grp.buckets.is_empty() {
                    continue;
                }
                any_group = true;
                let group_depleted = grp.buckets.iter().any(|b| {
                    let expired = b.resets_at_unix.is_some_and(|ts| ts <= now_unix);
                    !expired && b.remaining_fraction <= 0.0
                });
                if !group_depleted {
                    return false;
                }
            }
            return any_group;
        }
        let w5_expired = self.usage.window_5h.resets_at_unix.is_some_and(|ts| ts <= now_unix);
        if !w5_expired && self.usage.window_5h.used_percent.is_some_and(|u| u >= 100.0) {
            return true;
        }
        let wk_expired = self.usage.window_weekly.resets_at_unix.is_some_and(|ts| ts <= now_unix);
        !wk_expired && self.usage.window_weekly.used_percent.is_some_and(|u| u >= 100.0)
    }

    /// A live provider report can arrive without a corresponding CLI error.
    /// Cached reports, local token budgets and rounded percentages are display-only.
    pub(crate) fn quota_hit(&self, prof: &AgentProfile, unix: i64) -> Option<RateLimitHit> {
        if self.usage.quota_fetched_at_unix.is_none() || !self.fresh_quota(unix)
            || self.auth_status(prof) == AuthStatus::NotSignedIn
            || !self.is_quota_exhausted(prof, unix)
        {
            return None;
        }
        let mut reset = None;
        if self.usage.quota_groups.is_empty() {
            for window in [&self.usage.window_5h, &self.usage.window_weekly] {
                if window.used_percent.is_some_and(|pct| pct >= 100.0)
                    && let Some(at) = window.resets_at_unix.filter(|&at| at > unix)
                {
                    reset = reset.max(Some(at));
                }
            }
        } else {
            // A group becomes usable when all of its exhausted windows reset.
            // The account becomes usable as soon as one such group recovers.
            for group in self.usage.quota_groups.iter().filter(|g| !g.buckets.is_empty()) {
                let at = group.buckets.iter().filter(|b| b.remaining_fraction <= 0.0)
                    .filter_map(|b| b.resets_at_unix).filter(|&t| t > unix).max()?;
                reset = Some(reset.map_or(at, |prev| prev.min(at)));
            }
        }
        let seconds = reset?.saturating_sub(unix);
        if seconds > 32 * 86400 { return None; }
        Some(RateLimitHit {
            reason: crate::i18n::t("Provider reported 100% usage").into(),
            pattern: "quota exhausted",
            retry_after: Some(Duration::from_secs(seconds as u64)),
        })
    }

    /// Percentage of the 5-hour rolling window already USED (`0.0..=100.0`).
    /// Prefers server-reported quota (e.g. Codex `rate_limits.primary`), else computes from
    /// `limit_5h_tokens` (or legacy `daily_token_budget`).
    pub fn quota_5h_used_pct(&self, prof: &AgentProfile) -> Option<f32> {
        if let Some(used) = self.usage.window_5h.used_percent {
            if self.usage.window_5h.resets_at_unix.is_some_and(|ts| ts <= now_unix_secs()) {
                return None;
            }
            return Some(used.clamp(0.0, 100.0));
        }
        self.usage_updated?;
        let budget = prof.limit_5h_tokens.or(prof.daily_token_budget).filter(|&b| b > 0)?;
        let used = self.usage.window_5h.tokens.total();
        Some(((used as f64 / budget as f64) * 100.0).clamp(0.0, 100.0) as f32)
    }

    /// Percentage of the weekly (7-day) window already USED (`0.0..=100.0`).
    /// Prefers server-reported quota (e.g. Codex `rate_limits.secondary`), else computes from
    /// `limit_weekly_tokens`.
    pub fn quota_weekly_used_pct(&self, prof: &AgentProfile) -> Option<f32> {
        if let Some(used) = self.usage.window_weekly.used_percent {
            if self.usage.window_weekly.resets_at_unix.is_some_and(|ts| ts <= now_unix_secs()) {
                return None;
            }
            return Some(used.clamp(0.0, 100.0));
        }
        self.usage_updated?;
        let budget = prof.limit_weekly_tokens.filter(|&b| b > 0)?;
        let used = self.usage.window_weekly.tokens.total();
        Some(((used as f64 / budget as f64) * 100.0).clamp(0.0, 100.0) as f32)
    }

    /// A retry cooldown may be unrelated to this window. Show it separately.
    pub fn window_5h_reset_secs(&self, now_unix: i64) -> Option<u64> {
        let target = self.usage.window_5h.resets_at_unix?;
        let rem = target.saturating_sub(now_unix);
        (rem > 0).then_some(rem as u64)
    }

    /// Seconds remaining until the weekly (or monthly) window resets.
    pub fn window_weekly_reset_secs(&self, now_unix: i64) -> Option<u64> {
        let target = self.usage.window_weekly.resets_at_unix?;
        let rem = target.saturating_sub(now_unix);
        (rem > 0).then_some(rem as u64)
    }

    /// Best known plan tier badge (`usage.plan_type` from disk or `live_plan_type` from CLI banner).
    pub fn effective_plan(&self) -> Option<&str> {
        self.usage
            .plan_type
            .as_deref()
            .filter(|s| !s.is_empty())
            .or_else(|| self.live_plan_type.as_deref().filter(|s| !s.is_empty()))
    }

    /// Whether this profile actually has a short (e.g. 5h) quota window to display.
    /// (Plans like ChatGPT Free only have a single 30d window and no 5h quota.)
    pub fn has_window_5h(&self, prof: &AgentProfile) -> bool {
        self.quota_5h_used_pct(prof).is_some()
            || self.usage.window_5h.tokens.total() > 0
            || self.usage.window_5h.turns > 0
            || self.usage.window_5h.resets_at_unix.is_some_and(|r| r > now_unix_secs())
    }

    /// Whether this profile actually has a long (Weekly / 30d) quota window to display.
    pub fn has_window_weekly(&self, prof: &AgentProfile) -> bool {
        self.quota_weekly_used_pct(prof).is_some()
            || self.usage.window_weekly.tokens.total() > 0
            || self.usage.window_weekly.turns > 0
            || self.usage.window_weekly.resets_at_unix.is_some_and(|r| r > now_unix_secs())
    }

    /// Short label for the primary short window (`"5h"` by default, or provider-reported hours).
    pub fn window_5h_label(&self) -> String {
        match self.usage.window_5h.window_minutes {
            Some(m) if m > 0 && m != 300 => {
                if m % 60 == 0 { format!("{}h", m / 60) } else { format!("{m}m") }
            }
            _ => "5h".into(),
        }
    }

    /// Short label for the secondary long window (`"Weekly"` by default, or `"30d"` if monthly).
    pub fn window_weekly_label(&self) -> String {
        match self.usage.window_weekly.window_minutes {
            Some(m) if m >= 40_000 => "30d".into(),
            Some(m) if m > 0 && m != 10_080 && m % 1440 == 0 => format!("{}d", m / 1440),
            _ => "Weekly".into(),
        }
    }

    /// Whether credentials are ready for this profile (API key or isolated OAuth sign-in).
    pub fn auth_status(&self, prof: &AgentProfile) -> AuthStatus {
        if prof.api_key.as_deref().is_some_and(|k| !k.trim().is_empty()) {
            return AuthStatus::ApiKey;
        }
        match self.usage.signed_in {
            Some(true) => AuthStatus::SignedIn,
            Some(false) => AuthStatus::NotSignedIn,
            None => AuthStatus::Unknown,
        }
    }

    /// Remaining quota percentage if a budget or server quota is known.
    pub fn quota_remaining_pct(&self, prof: &AgentProfile) -> Option<f32> {
        let used = match (self.quota_5h_used_pct(prof), self.quota_weekly_used_pct(prof)) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
        used.map(|u| (100.0 - u).clamp(0.0, 100.0))
    }

    /// Seconds remaining until rate-limit / cooldown reset, if any.
    pub fn reset_remaining_secs(&self, now: Instant) -> Option<u64> {
        let d = self.reset_at?.checked_duration_since(now)?;
        let secs = d.as_secs() + u64::from(d.subsec_nanos() > 0);
        (secs > 0).then_some(secs)
    }

    pub fn is_healthy(&self, now: Instant) -> bool {
        match self.effective_state(now) {
            ProfileState::RateLimited | ProfileState::Cooldown | ProfileState::Error => false,
            ProfileState::Idle | ProfileState::Running => true,
        }
    }

    /// Whether this profile is healthy, signed in (not [`AuthStatus::NotSignedIn`]), and has
    /// remaining server quota (not 100% exhausted).
    pub fn is_ready(&self, prof: &AgentProfile, now: Instant) -> bool {
        self.is_healthy(now)
            && self.auth_status(prof) != AuthStatus::NotSignedIn
            && (prof.agent != AgentKind::Devin || self.auth_status(prof) != AuthStatus::Unknown)
            && !self.is_quota_exhausted(prof, now_unix_secs())
    }
}

/// Inline recovery / failover banner shown inside a pane when an account hits its rate limit.
#[derive(Clone, Debug)]
pub struct RateLimitBanner {
    pub from_profile: String,
    pub agent: AgentKind,
    pub reason: String,
    pub reset_at: Instant,
    pub session_id: Option<String>,
    /// A local cooldown is not a reset time promised by the provider.
    pub estimated_reset: bool,
    /// Destination requested by auto-switch. Launch confirmation is tracked separately.
    pub auto_switched_to: Option<String>,
    /// A failed transfer must wait for a manual retry, not retry on every UI tick.
    pub transfer_blocked: bool,
    /// Timestamp when the banner was created (for auto-dismissing auto-switched notices).
    pub created_at: Instant,
}

/// One structured entry in the Agent Logs drawer & Monitor event feed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogLevel {
    Info,
    Warn,
    Err,
    Failover,
    Tool,
}

#[derive(Clone, Debug)]
pub struct AgentLogEntry {
    pub at: chrono::DateTime<chrono::Local>,
    pub project: Option<ProjectId>,
    pub pane: Option<PaneId>,
    pub profile: Option<String>,
    pub level: LogLevel,
    pub message: String,
}

/// One session row rendered directly inside an expanded project node in the sidebar tree.
#[derive(Clone, Debug)]
pub struct ProjectSessionItem {
    pub id: String,
    pub title: String,
    pub agent: AgentKind,
    pub profile_id: Option<String>,
    pub status: Status,
    pub updated: SystemTime,
    pub branch: Option<String>,
    pub live_pane: Option<PaneId>,
}

/// Whether `agent` has an account profile in Accounts & Usage (usage tracking, monitor popover,
/// auth status, and failover participation).
pub fn supports_profile(agent: AgentKind) -> bool {
    matches!(agent, AgentKind::Claude | AgentKind::Codex | AgentKind::Antigravity | AgentKind::Devin)
}

/// Whether `agent` supports multiple isolated account folders (separate sign-in directories).
/// Claude Code (`CLAUDE_CONFIG_DIR`) and ChatGPT / Codex (`CODEX_HOME` + file-backed auth)
/// isolate accounts per directory; Antigravity CLI (`agy`) keeps one active login in the OS
/// keyring and switches manually via TernaryCode's OS keyring vault.
pub fn supports_multi_profile(agent: AgentKind) -> bool {
    matches!(agent, AgentKind::Claude | AgentKind::Codex)
}

/// Built-in default starter profiles when the user has not customized `settings.profiles` yet.
/// Each default profile uses the provider's standard auth folder so existing logins work instantly.
pub fn default_profiles() -> Vec<AgentProfile> {
    vec![
        AgentProfile {
            id: "claude1".into(),
            name: "Claude 1".into(),
            agent: AgentKind::Claude,
            fallback_order: 1,
            enabled: true,
            use_default_auth: true,
            ..Default::default()
        },
        AgentProfile {
            id: "chatgpt1".into(),
            name: "ChatGPT / Codex 1".into(),
            agent: AgentKind::Codex,
            fallback_order: 2,
            enabled: true,
            use_default_auth: true,
            ..Default::default()
        },
        AgentProfile {
            id: "agy1".into(),
            name: "Antigravity".into(),
            agent: AgentKind::Antigravity,
            fallback_order: 3,
            enabled: true,
            use_default_auth: true,
            ..Default::default()
        },
        AgentProfile {
            id: "devin1".into(),
            name: "Devin".into(),
            agent: AgentKind::Devin,
            fallback_order: 4,
            enabled: true,
            use_default_auth: true,
            ..Default::default()
        },
    ]
}

/// Passively extracts Antigravity CLI's displayed plan tier from its terminal header
/// (e.g. `user@gmail.com (Google AI Pro)` → `"AI Pro"`, `(Google AI Ultra)` → `"AI Ultra"`).
pub fn detect_agy_plan(screen: &str) -> Option<String> {
    for line in screen.lines() {
        let t = line.trim();
        let Some(open) = t.rfind('(') else { continue };
        let Some(close) = t[open..].find(')') else { continue };
        if !t[..open].contains('@') {
            continue;
        }
        let inner = t[open + 1..open + close].trim();
        let lower = inner.to_ascii_lowercase();
        let label = if lower.contains("ai ultra") || lower == "ultra" {
            Some("AI Ultra")
        } else if lower.contains("ai pro") || lower.contains("ai premium") || lower == "pro" {
            Some("AI Pro")
        } else if lower.contains("enterprise") {
            Some("Enterprise")
        } else if lower.contains("code assist") {
            Some("Code Assist")
        } else if lower.contains("free") {
            Some("Free")
        } else {
            None
        };
        if let Some(l) = label {
            return Some(l.to_string());
        }
    }
    None
}

/// Where the agent keeps its conversations for `profile` (the agents' own folders without one,
/// or for an account on the default sign-in): what `tc_agent::sessions` lists and reads.
pub fn session_roots(profile: Option<&AgentProfile>, home: &Path, data_dir: &Path) -> tc_agent::sessions::Roots {
    if let Some(p) = profile.filter(|p| !p.use_default_auth || has_custom_config_dir(p)) {
        let dir = resolved_config_dir(p, home, data_dir);
        return tc_agent::sessions::Roots { devin: None, claude: dir.clone(), codex: dir.clone(), gemini: dir.clone(), antigravity: dir };
    }
    match std::env::var_os("TERNARYCODE_AGENT_HOME").filter(|_| cfg!(debug_assertions)) {
        Some(h) => tc_agent::sessions::Roots::under(Path::new(&h)),
        None => tc_agent::sessions::Roots::from_env(home),
    }
}

fn env_root(p: &AgentProfile) -> Option<&Path> {
    let key = match p.agent {
        AgentKind::Claude => "CLAUDE_CONFIG_DIR",
        AgentKind::Codex => "CODEX_HOME",
        _ => return None,
    };
    p.extra_env.get(key).map(Path::new).filter(|d| d.is_absolute())
}

pub fn has_custom_config_dir(profile: &AgentProfile) -> bool {
    env_root(profile).is_some() || profile.config_dir.as_ref().is_some_and(|d| !d.as_os_str().is_empty())
}

/// A pane's launch profile is not the same thing as the current device login. An
/// unbound, manually started CLI must never inherit an arbitrary isolated account.
pub fn session_profile<'a>(
    agent: AgentKind,
    bound: Option<&str>,
    device_login: Option<&str>,
    profiles: &'a [AgentProfile],
) -> Option<&'a AgentProfile> {
    if !supports_profile(agent) {
        return None;
    }
    if let Some(id) = bound
        && let Some(pr) = profiles.iter().find(|p| p.id == id && p.agent == agent)
    {
        return Some(pr);
    }
    if agent == AgentKind::Antigravity {
        return profiles.iter().find(|p| p.agent == agent && Some(p.id.as_str()) == device_login);
    }
    let mut defaults = profiles.iter().filter(|p| p.agent == agent && p.enabled && p.use_default_auth
        && !has_custom_config_dir(p) && p.api_key.is_none() && p.extra_env.is_empty());
    let candidate = defaults.next()?;
    defaults.next().is_none().then_some(candidate)
}

/// Resolves the config/auth root folder for `profile`.
/// - Explicit non-empty `profile.config_dir` wins.
/// - `use_default_auth` maps to `~/.claude`, `~/.codex`, `~/.gemini/antigravity-cli` (honoring standard env vars).
/// - Otherwise isolates cleanly into `<data_dir>/profiles/<sanitized_id>`.
pub fn resolved_config_dir(profile: &AgentProfile, home: &Path, data_dir: &Path) -> PathBuf {
    if let Some(dir) = env_root(profile) { return dir.into(); }
    if let Some(dir) = &profile.config_dir
        && !dir.as_os_str().is_empty()
    {
        return dir.clone();
    }
    if profile.use_default_auth {
        #[cfg(debug_assertions)]
        if let Some(home) = std::env::var_os("TERNARYCODE_AGENT_HOME") {
            let home = PathBuf::from(home);
            let roots = tc_agent::sessions::Roots::under(&home);
            return match profile.agent {
                AgentKind::Claude => roots.claude,
                AgentKind::Codex => roots.codex,
                AgentKind::Gemini => roots.gemini,
                AgentKind::Antigravity => roots.antigravity,
                other => home.join(".config").join(other.slug()),
            };
        }
        let env_path = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
        return match profile.agent {
            AgentKind::Claude => env_path("CLAUDE_CONFIG_DIR").unwrap_or_else(|| home.join(".claude")),
            AgentKind::Codex => env_path("CODEX_HOME").unwrap_or_else(|| home.join(".codex")),
            AgentKind::Gemini => env_path("GEMINI_CONFIG_DIR")
                .or_else(|| env_path("GEMINI_CLI_HOME").map(|h| h.join(".gemini")))
                .unwrap_or_else(|| home.join(".gemini")),
            AgentKind::OpenCode => home.join(".config").join("opencode"),
            AgentKind::Devin => tc_agent::integrate::devin_config_dir(home),
            AgentKind::Antigravity => env_path("AGY_DATA_DIR")
                .unwrap_or_else(|| home.join(".gemini").join("antigravity-cli")),
            AgentKind::Copilot => home.join(".copilot"),
            AgentKind::Custom => data_dir.join("profiles").join(sanitize_id(&profile.id)),
        };
    }
    data_dir.join("profiles").join(sanitize_id(&profile.id))
}

pub fn sanitize_id(id: &str) -> String {
    let s: String = id
        .trim()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c.to_ascii_lowercase() } else { '_' })
        .take(32)
        .collect();
    if s.chars().any(|c| c.is_ascii_alphanumeric()) { s } else { "profile".into() }
}

/// Environment variables injected when launching an agent under `profile` so credentials, auth
/// tokens, and session state stay strictly isolated per account.
pub fn profile_env(profile: &AgentProfile, home: &Path, data_dir: &Path) -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    let dir = resolved_config_dir(profile, home, data_dir);
    let dir_s = dir.to_string_lossy().into_owned();
    if !profile.use_default_auth || has_custom_config_dir(profile) {
        let _ = tc_core::persist::ensure_private_dir(&dir);
        match profile.agent {
            AgentKind::Claude => {
                env.insert("CLAUDE_CONFIG_DIR".into(), dir_s);
            }
            AgentKind::Codex => {
                // Force file-backed auth inside isolated CODEX_HOME so multiple ChatGPT Plus/Pro
                // accounts (`chatgpt1`, `chatgpt2`, `chatgpt3`) never collide in the OS keychain.
                let cfg_path = dir.join("config.toml");
                if !cfg_path.exists() {
                    let _ = std::fs::write(&cfg_path, "cli_auth_credentials_store = \"file\"\n");
                }
                env.insert("CODEX_HOME".into(), dir_s);
            }
            AgentKind::Antigravity => {
                env.insert("AGY_DATA_DIR".into(), dir_s);
            }
            AgentKind::Gemini => {
                env.insert("GEMINI_CLI_HOME".into(), dir_s.clone());
                env.insert("GEMINI_CONFIG_DIR".into(), dir_s);
            }
            AgentKind::OpenCode => {
                let cfg = dir.join("config");
                let dat = dir.join("data");
                let _ = tc_core::persist::ensure_private_dir(&cfg);
                let _ = tc_core::persist::ensure_private_dir(&dat);
                env.insert("XDG_CONFIG_HOME".into(), cfg.to_string_lossy().into_owned());
                env.insert("XDG_DATA_HOME".into(), dat.to_string_lossy().into_owned());
            }
            AgentKind::Copilot | AgentKind::Devin | AgentKind::Custom => {
                env.insert("TC_PROFILE_DIR".into(), dir_s);
            }
        }
    } else {
        // Default profile: preserve any app-level provider config dir env var so spawned agents
        // and `resolved_config_dir` / `session_roots` always read and write the exact same path.
        let preserve = |env: &mut BTreeMap<String, String>, key: &str| {
            if let Ok(val) = std::env::var(key)
                && !val.trim().is_empty()
            {
                env.insert(key.into(), val);
            }
        };
        match profile.agent {
            AgentKind::Claude => preserve(&mut env, "CLAUDE_CONFIG_DIR"),
            AgentKind::Codex => preserve(&mut env, "CODEX_HOME"),
            AgentKind::Antigravity => preserve(&mut env, "AGY_DATA_DIR"),
            AgentKind::Gemini => {
                preserve(&mut env, "GEMINI_CLI_HOME");
                preserve(&mut env, "GEMINI_CONFIG_DIR");
            }
            _ => {}
        }
    }
    if let Some(key) = profile.api_key.as_deref().map(str::trim).filter(|k| !k.is_empty()) {
        // Only the native driver can resolve protected keys. Keep references
        // out of PTY command strings, tool probes and process environments.
        let key = if crate::profile_secrets::protected(key) { "" } else { key };
        match profile.agent {
            AgentKind::Claude => {
                env.insert("ANTHROPIC_API_KEY".into(), key.into());
            }
            AgentKind::Codex => {
                env.insert("OPENAI_API_KEY".into(), key.into());
            }
            AgentKind::Gemini | AgentKind::Antigravity => {
                env.insert("GEMINI_API_KEY".into(), key.into());
            }
            AgentKind::Devin => {
                env.insert("DEVIN_API_KEY".into(), key.into());
            }
            AgentKind::Copilot => { env.insert("COPILOT_GITHUB_TOKEN".into(), key.into()); }
            AgentKind::OpenCode | AgentKind::Custom => {
                env.insert("TC_API_KEY".into(), key.into());
            }
        }
    }
    for (k, v) in &profile.extra_env {
        if !k.trim().is_empty() {
            env.insert(k.trim().to_string(), v.clone());
        }
    }
    env.insert("TC_AGENT_PROFILE".into(), profile.id.clone());
    env
}

/// Provider auth/API-key env variables that must be cleared when switching to `profile` if not
/// explicitly set by `profile_env` (prevents env leakage across profile switches, especially on
/// PowerShell where `$env:KEY=...` persists for the shell lifetime).
pub fn profile_unset_env(profile: &AgentProfile) -> Vec<&'static str> {
    let mut unset = Vec::new();
    let uses_default = profile.use_default_auth && !has_custom_config_dir(profile);
    let has_key = profile.api_key.as_deref().is_some_and(|k| !k.trim().is_empty());
    match profile.agent {
        AgentKind::Devin => {
            if !has_key && !uses_default {
                unset.push("DEVIN_API_KEY");
            }
        }
        AgentKind::Claude => {
            if uses_default {
                unset.push("CLAUDE_CONFIG_DIR");
            }
            if !has_key {
                unset.push("ANTHROPIC_API_KEY");
                unset.push("ANTHROPIC_AUTH_TOKEN");
                unset.push("CLAUDE_CODE_OAUTH_TOKEN");
            }
        }
        AgentKind::Codex => {
            if uses_default {
                unset.push("CODEX_HOME");
            }
            if !has_key {
                unset.push("OPENAI_API_KEY");
                unset.push("CODEX_API_KEY");
            }
        }
        AgentKind::Antigravity => {
            if uses_default {
                unset.push("AGY_DATA_DIR");
            }
            if !has_key {
                unset.push("GEMINI_API_KEY");
                unset.push("GOOGLE_API_KEY");
            }
        }
        AgentKind::Gemini => {
            if uses_default {
                unset.push("GEMINI_CLI_HOME");
                unset.push("GEMINI_CONFIG_DIR");
            }
            if !has_key {
                unset.push("GEMINI_API_KEY");
                unset.push("GOOGLE_API_KEY");
            }
        }
        AgentKind::OpenCode => {
            if !has_key {
                unset.push("TC_API_KEY");
            }
        }
        AgentKind::Copilot => {}
        AgentKind::Custom => {
            if !has_key {
                unset.push("TC_API_KEY");
            }
        }
    }
    unset
}

/// Redacts plaintext API keys, bearer tokens, and configured profile secrets from terminal text
/// before persisting handoff files or streaming output over Mobile Companion HTTP/SSE.
pub fn redact_secrets(text: &str, known_secrets: &[String]) -> String {
    let mut out = text.to_string();
    for secret in known_secrets {
        let s = secret.trim();
        if s.len() >= 8 && out.contains(s) {
            out = out.replace(s, "[REDACTED]");
        }
    }
    let mut scrubbed = Vec::new();
    for line in out.lines() {
        let mut s = line.to_string();
        for key_prefix in [
            "ANTHROPIC_API_KEY=",
            "OPENAI_API_KEY=",
            "GEMINI_API_KEY=",
            "TC_API_KEY=",
            "API_KEY=",
            "SECRET_KEY=",
            "ACCESS_TOKEN=",
            "AUTH_TOKEN=",
            "CLAUDE_CODE_OAUTH_TOKEN=",
            "TERNARYCODE_TOKEN=",
            "GITHUB_TOKEN=",
            "PASSWORD=",
        ] {
            let mut search_from = 0;
            while let Some(rel) = s[search_from..].find(key_prefix) {
                let start = search_from + rel + key_prefix.len();
                let end = if s[start..].starts_with('\'') {
                    s[start + 1..].find('\'').map(|i| start + 1 + i + 1).unwrap_or(s.len())
                } else if s[start..].starts_with('"') {
                    s[start + 1..].find('"').map(|i| start + 1 + i + 1).unwrap_or(s.len())
                } else {
                    s[start..].find(|c: char| c.is_whitespace() || c == ';').map(|i| start + i).unwrap_or(s.len())
                };
                s.replace_range(start..end, "'[REDACTED]'");
                search_from = start + "'[REDACTED]'".len();
            }
        }
        for auth_prefix in ["Bearer ", "bearer ", "BEARER "] {
            let mut search_from = 0;
            while let Some(rel) = s[search_from..].find(auth_prefix) {
                let start = search_from + rel + auth_prefix.len();
                let end = s[start..]
                    .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '=' | '+' | '/')))
                    .map(|i| start + i)
                    .unwrap_or(s.len());
                if end - start >= 12 {
                    s.replace_range(start..end, "[REDACTED]");
                    search_from = start + "[REDACTED]".len();
                } else {
                    search_from = end.max(start);
                }
            }
        }
        for tok_prefix in ["sk-ant-", "sk-proj-", "AIza", "ghp_", "gho_", "github_pat_"] {
            let mut search_from = 0;
            while let Some(rel) = s[search_from..].find(tok_prefix) {
                let start = search_from + rel;
                let end = s[start..]
                    .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
                    .map(|i| start + i)
                    .unwrap_or(s.len());
                if end - start >= tok_prefix.len() + 6 {
                    s.replace_range(start..end, "[REDACTED]");
                    search_from = start + "[REDACTED]".len();
                } else {
                    search_from = end;
                }
            }
        }
        scrubbed.push(s);
    }
    scrubbed.join("\n")
}

/// Interactive login command for signing into an isolated profile inside a terminal pane.
pub fn login_command(agent: AgentKind) -> &'static str {
    match agent {
        AgentKind::Claude => "claude auth login",
        AgentKind::Codex => "codex login",
        AgentKind::Gemini => "gemini",
        AgentKind::OpenCode => "opencode auth login",
        AgentKind::Devin => "devin auth login",
        AgentKind::Copilot => "copilot login",
        AgentKind::Antigravity => "agy acp --login",
        AgentKind::Custom => "echo 'Configure credentials for this custom profile'",
    }
}

/// Default CLI command for an agent provider.
pub fn default_command(agent: AgentKind) -> &'static str {
    match agent {
        AgentKind::Claude => "claude",
        AgentKind::Codex => "codex",
        AgentKind::Gemini => "gemini",
        AgentKind::OpenCode => "opencode",
        AgentKind::Devin => "devin",
        AgentKind::Copilot => "copilot",
        AgentKind::Antigravity => "agy",
        AgentKind::Custom => "",
    }
}

/// Detected rate-limit event parsed from agent terminal output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RateLimitHit {
    pub reason: String,
    /// Canonical lowercase pattern key that triggered this hit (stable even when terminal
    /// width resizing changes where the error line wraps).
    pub pattern: &'static str,
    pub retry_after: Option<Duration>,
}

const WORKSPACE_CREDITS_PATTERN: &str = "your workspace is out of credits";

/// Canonical rate-limit / quota-exhaustion phrases matched across Claude Code, Codex / ChatGPT,
/// and Antigravity CLI terminal output.
const RATE_LIMIT_PATTERNS: &[&str] = &[
    "you've hit your limit",
    "you have hit your limit",
    "hit your usage limit",
    "hit your limit",
    "usage limit reached",
    "usage_limit_reached",
    "claude usage limit",
    "rate limit exceeded",
    "rate limit reached",
    "rate_limit_error",
    "rate_limit_exceeded",
    "rate_limit_reached",
    "429 too many requests",
    "status 429",
    "http 429",
    "error 429",
    "error: 429",
    "quota exceeded",
    "individual quota reached",
    "insufficient_quota",
    "resource_exhausted",
    "exceeded your current quota",
    "spending cap reached",
    "hit your spending cap",
    "credit balance is too low",
    WORKSPACE_CREDITS_PATTERN,
    "overloaded_error",
    "limit reached · resets",
    "limit reached. resets",
];

/// Returns true if a terminal line clearly looks like source code, diff output, markdown prose,
/// or test logs rather than a genuine CLI rate-limit error banner.
fn looks_like_code_or_test(trimmed: &str) -> bool {
    let numbered_list = trimmed
        .bytes()
        .take_while(|b| b.is_ascii_digit())
        .count()
        .checked_sub(1)
        .is_some_and(|last| {
            trimmed.as_bytes().get(last + 1) == Some(&b'.')
                && trimmed.as_bytes().get(last + 2) == Some(&b' ')
        });
    trimmed.starts_with("+//")
        || trimmed.starts_with("-//")
        || trimmed.starts_with("//")
        || trimmed.starts_with("+ ")
        || trimmed.starts_with("- ")
        || trimmed.starts_with("* ")
        || trimmed.starts_with("• ")
        || trimmed.starts_with("> ")
        || trimmed.starts_with('#')
        || trimmed.starts_with("| ")
        || trimmed.starts_with('"')
        || trimmed.starts_with('\'')
        || trimmed.starts_with("test ")
        || trimmed.starts_with("assert")
        || numbered_list
        || trimmed.contains(" | ")
        || trimmed.contains("fn ")
        || trimmed.contains("let ")
        || trimmed.contains("pub fn ")
        || trimmed.contains("detect_rate_limit")
}

/// Allowed lowercase tokens that can precede a rate-limit pattern on a genuine CLI error banner
/// (e.g. `"API Error: 429 ..."`, `"Error: Your credit balance is too low"`, `"[12:00:00] Error:"`).
/// Conversational prose sentences explaining rate limits (in any language) fail this check.
fn is_error_prefix_token(raw: &str) -> bool {
    let tok = raw.trim_matches(|c: char| matches!(c, ':' | '-' | '—' | '–' | '·' | '[' | ']' | '(' | ')' | ',' | '.' | '!'));
    if tok.is_empty() {
        return true;
    }
    // Timestamps (`12:25:47`), HTTP status codes (`429`, `529`), or error codes (`e429`).
    if tok.bytes().all(|b| b.is_ascii_digit() || b == b':') {
        return true;
    }
    matches!(
        tok,
        "error"
            | "err"
            | "api"
            | "fatal"
            | "warn"
            | "warning"
            | "notice"
            | "failed"
            | "request"
            | "call"
            | "turn"
            | "http"
            | "https"
            | "status"
            | "code"
            | "response"
            | "claude"
            | "anthropic"
            | "codex"
            | "devin"
            | "chatgpt"
            | "openai"
            | "gemini"
            | "antigravity"
            | "agy"
            | "google"
            | "model"
            | "account"
            | "provider"
            | "limit"
            | "you"
            | "you've"
            | "you’ve"
            | "you're"
            | "your"
            | "have"
            | "has"
            | "we"
    )
}

fn match_rate_limit_pattern(trimmed: &str) -> Option<&'static str> {
    let cleaned = trimmed
        .trim_start_matches(|c: char| {
            c.is_whitespace()
                || matches!(c, '│' | '┃' | '■' | '▪' | '●' | '✕' | '✗' | '×' | '✖' | '⚠' | '▲' | '⎿' | '!' | '›' | '❯')
        })
        .trim_end_matches(['│', '┃'])
        .trim();
    if cleaned.is_empty() || looks_like_code_or_test(cleaned) {
        return None;
    }
    if trimmed.starts_with(['›', '❯']) { return None; }
    let lower = cleaned.to_ascii_lowercase();
    let (pattern, pos) = RATE_LIMIT_PATTERNS
        .iter()
        .copied()
        .filter_map(|p| lower.find(p).map(|pos| (p, pos)))
        .min_by_key(|(_, pos)| *pos)?;

    // A pasted banner in the Codex composer is user input. Require a complete
    // billing message, so a discussion of credits does not interrupt the session.
    if pattern == WORKSPACE_CREDITS_PATTERN {
        let suffix = &lower[pos + pattern.len()..];
        if !(suffix.is_empty() || suffix.starts_with(['.', '!', '"'])) {
            return None;
        }
    }

    // Structured JSON API error payloads (e.g. `API Error: 429 {"type":"error","error":{"type":"rate_limit_error"...}}`).
    let is_json_error = lower.contains('{')
        && (lower.contains("\"error\"")
            || lower.contains("\"rate_limit")
            || lower.contains("\"overloaded_error\"")
            || lower.contains("\"insufficient_quota\"")
            || lower.contains("\"resource_exhausted\""));
    if is_json_error {
        return Some(pattern);
    }

    let prefix = &lower[..pos];
    if prefix.trim() == "error running remote compact task:" {
        return Some(pattern);
    }
    // Reject mentions wrapped inside quotes or backticks (e.g. `` `HTTP 429` ``, `"usage limit reached"`).
    if prefix.chars().next_back().is_some_and(|c| matches!(c, '`' | '"' | '\'' | '“' | '‘')) {
        return None;
    }
    // Reject parenthetical explanations like `(hanya mendeteksi error Usage Limit Reached / 429 ...)`.
    if prefix.matches('(').count() > prefix.matches(')').count() {
        return None;
    }
    let tokens: Vec<&str> = prefix.split_whitespace().collect();
    if tokens.len() > 5 || !tokens.iter().all(|t| is_error_prefix_token(t)) {
        return None;
    }
    Some(pattern)
}

/// Read physical rows newest first. A narrow Codex pane may wrap the billing error
/// itself. Use the same row and pattern for detection, counting and replay suppression.
fn limit_rows(tail: &str) -> impl Iterator<Item = &str> {
    let mut following = "";
    tail.lines().rev().map(str::trim).map(move |row| {
        let next = std::mem::replace(&mut following, row);
        if let Some(start) = row.strip_prefix('■') {
            let start = start.trim();
            let message = tc_agent::protocol::CODEX_WORKSPACE_CREDITS;
            if !start.is_empty() && start.len() < message.len()
                && let Some(rest) = message.strip_prefix(start)
                && next.starts_with(rest.trim_start())
            {
                return message;
            }
        }
        row
    })
}

/// Counts how many non-code lines in the recent scan window (last 10 rows) contain
/// a rate-limit error pattern. Used to distinguish stale historical errors already visible
/// before a turn started from a genuinely new rate-limit message appended during the turn.
pub fn count_rate_limit_lines(tail: &str) -> usize {
    limit_rows(tail)
        .filter(|l| !l.is_empty())
        .take(10)
        .filter(|l| !looks_like_code_or_test(l) && match_rate_limit_pattern(l).is_some())
        .count()
}

/// Returns `(pattern, reason)` for every rate-limit line visible anywhere in `tail`, so a pane
/// can snapshot pre-existing historical lines on resume / account switch / turn start.
pub fn collect_rate_limit_lines(tail: &str) -> Vec<(&'static str, String)> {
    limit_rows(tail)
        .filter(|l| !l.is_empty() && !looks_like_code_or_test(l))
        .filter_map(|trimmed| {
            let pattern = match_rate_limit_pattern(trimmed)?;
            Some((pattern, trimmed.chars().take(120).collect()))
        })
        .collect()
}

/// Scans recent agent terminal lines for genuine rate-limit / usage-limit pauses across Claude
/// Code, Codex / ChatGPT, and Antigravity CLI, supporting 2-line wrapped error messages while skipping
/// source code, diffs, tests, and conversational prose false positives.
pub fn detect_rate_limit(tail: &str) -> Option<RateLimitHit> {
    let lines: Vec<&str> = limit_rows(tail)
        .filter(|l| !l.is_empty())
        .take(10)
        .filter(|l| !looks_like_code_or_test(l))
        .collect();
    for (idx, trimmed) in lines.iter().enumerate() {
        if let Some(pattern) = match_rate_limit_pattern(trimmed) {
            if pattern == WORKSPACE_CREDITS_PATTERN {
                // No reset time is promised. In particular, ignore unrelated timers in the footer.
                return Some(RateLimitHit {
                    reason: tc_agent::protocol::CODEX_WORKSPACE_CREDITS.into(),
                    pattern,
                    retry_after: None,
                });
            }
            let lower = trimmed.to_ascii_lowercase();
            // Check both the matched line and the following line (idx - 1 in reversed order) in
            // case the reset timer wrapped across a narrow terminal width.
            let combined = if idx > 0 {
                format!("{lower} {}", lines[idx - 1].to_ascii_lowercase())
            } else {
                lower
            };
            let retry_after = parse_retry_duration(&combined);
            let reason: String = trimmed.chars().take(120).collect();
            return Some(RateLimitHit { reason, pattern, retry_after });
        }
    }
    None
}

/// Detects an active interactive workspace/folder trust dialog (e.g. Claude Code's
/// "Do you trust the files in this folder?" / "Quick safety check: Is this a project you created
/// or one you trust?", Codex CLI trust prompt, or Gemini CLI trust dialog) in the bottom visible
/// terminal lines. Returns a concise UI message when an unanswered trust prompt is on screen.
pub fn detect_trust_prompt(tail: &str) -> Option<&'static str> {
    let lines: Vec<String> = tail
        .lines()
        .rev()
        .take(24)
        .map(|l| {
            let trimmed = l.trim();
            // Unwrap outer Unicode box borders (`│ ... │` / `┃ ... ┃`) used by Ink/Ratatui dialogs.
            let inner = trimmed
                .strip_prefix('│')
                .or_else(|| trimmed.strip_prefix('┃'))
                .map(|s| s.trim_end_matches(['│', '┃']).trim())
                .unwrap_or(trimmed);
            inner.to_string()
        })
        .filter(|l| !l.is_empty() && !looks_like_code_or_test(l))
        .collect();
    if lines.is_empty() {
        return None;
    }
    let joined = lines.iter().rev().cloned().collect::<Vec<_>>().join("\n").to_ascii_lowercase();
    let has_trust_question = joined.contains("trust the files in this folder")
        || joined.contains("trust this folder")
        || joined.contains("trust this workspace")
        || joined.contains("trust this directory")
        || joined.contains("trust this project")
        || (joined.contains("quick safety check") && joined.contains("trust"))
        || (joined.contains("do you trust")
            && (joined.contains("folder")
                || joined.contains("directory")
                || joined.contains("project")
                || joined.contains("hooks")));
    if !has_trust_question {
        return None;
    }
    let has_action_cue = joined.contains("yes, i trust")
        || joined.contains("yes, proceed")
        || joined.contains("no, exit")
        || joined.contains("enter to confirm")
        || joined.contains("esc to cancel")
        || joined.contains('❯')
        || joined.contains("› 1.")
        || joined.contains("[y/n]")
        || joined.contains("(y/n)");
    has_action_cue.then_some("Trust this folder?")
}

/// Parses human durations after reset/retry clauses like `"resets in 1h 25m"`, `"try again in 45 seconds"`,
/// `"retry after 12 min"`, or wall-clock times like `"resets 5pm"` / `"resets at 14:30"`.
pub fn parse_retry_duration(lower: &str) -> Option<Duration> {
    // Isolate the clause after reset/retry keywords so error codes like `429 Some...` or
    // `5 hour limit · resets in 12m` are never misparsed as cooldown durations.
    let slice = [
        "resets in ",
        "reset in ",
        "try again at ",
        "try again in ",
        "retry in ",
        "retry after ",
        "wait ",
        "resets at ",
        "resets ",
        "after ",
    ]
    .iter()
    .filter_map(|kw| lower.rfind(kw).map(|pos| &lower[pos + kw.len()..]))
    .next()
    .unwrap_or(lower);

    let is_unit_end = |s: &str, len: usize| s.as_bytes().get(len).is_none_or(|b| !b.is_ascii_alphabetic());
    let mut total_secs = 0u64;
    let bytes = slice.as_bytes();
    let mut i = 0;
    let mut found = false;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            let Ok(num) = slice[start..i].parse::<u64>() else { continue };
            let rest = slice[i..].trim_start();
            let unit_hours = ["hours", "hour", "hrs", "hr", "h"].iter().find(|u| rest.starts_with(*u) && is_unit_end(rest, u.len()));
            let unit_mins = ["minutes", "minute", "mins", "min", "m"].iter().find(|u| rest.starts_with(*u) && is_unit_end(rest, u.len()));
            let unit_secs = ["seconds", "second", "secs", "sec", "s"].iter().find(|u| rest.starts_with(*u) && is_unit_end(rest, u.len()));
            if let Some(u) = unit_hours {
                total_secs = total_secs.saturating_add(num.saturating_mul(3600));
                i = slice.len() - rest.len() + u.len();
                found = true;
            } else if let Some(u) = unit_mins {
                total_secs = total_secs.saturating_add(num.saturating_mul(60));
                i = slice.len() - rest.len() + u.len();
                found = true;
            } else if let Some(u) = unit_secs {
                total_secs = total_secs.saturating_add(num);
                i = slice.len() - rest.len() + u.len();
                found = true;
            }
        } else {
            i += 1;
        }
    }
    if found && total_secs > 0 && total_secs <= 86_400 {
        return Some(Duration::from_secs(total_secs));
    }
    parse_wall_clock_reset(slice)
}

/// Parses wall-clock reset times like `"5pm"`, `"5:00 pm"`, `"3:30am"`, or `"14:00"` into a relative duration.
fn parse_wall_clock_reset(slice: &str) -> Option<Duration> {
    use chrono::Timelike;
    let mut words = slice.split_whitespace();
    let token = words.next()?.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != ':');
    let next_word = words
        .next()
        .map(|w| w.trim_matches(|c: char| !c.is_ascii_alphabetic()).to_ascii_lowercase());
    let (time_part, ampm) = if let Some(t) = token.strip_suffix("am") {
        (t, Some(false))
    } else if let Some(t) = token.strip_suffix("pm") {
        (t, Some(true))
    } else if next_word.as_deref() == Some("am") {
        (token, Some(false))
    } else if next_word.as_deref() == Some("pm") {
        (token, Some(true))
    } else {
        (token, None)
    };
    let (h_str, m_str) = match time_part.split_once(':') {
        Some((h, m)) => (h, m),
        None if ampm.is_some() => (time_part, "0"),
        None => return None,
    };
    let mut hour: u32 = h_str.parse().ok()?;
    let min: u32 = m_str.parse().ok()?;
    if min >= 60 {
        return None;
    }
    match ampm {
        Some(false) => {
            if hour == 0 || hour > 12 { return None; }
            if hour == 12 { hour = 0; }
        }
        Some(true) => {
            if hour == 0 || hour > 12 { return None; }
            if hour < 12 { hour += 12; }
        }
        None => {
            if hour >= 24 { return None; }
        }
    }
    let now = chrono::Local::now();
    let now_secs = now.num_seconds_from_midnight();
    let target_secs = hour * 3600 + min * 60;
    let diff = if target_secs > now_secs {
        target_secs - now_secs
    } else {
        86_400 - now_secs + target_secs
    };
    (diff > 0 && diff <= 86_400).then(|| Duration::from_secs(u64::from(diff)))
}

/// Picks the next healthy enabled profile in fallback priority order when `current_id` hits its
/// limit. Prefers profiles of the same `AgentKind` first, then falls back across providers if
/// `policy.cross_provider` is enabled.
pub fn pick_failover_profile<'a>(
    profiles: impl IntoIterator<Item = &'a AgentProfile>,
    runtime: &std::collections::HashMap<String, ProfileRuntime>,
    current_id: &str,
    current_agent: AgentKind,
    policy: &FailoverSettings,
    now: Instant,
) -> Option<&'a AgentProfile> {
    profiles.into_iter()
        .filter(|p| p.enabled && p.id != current_id && supports_profile(p.agent))
        .filter(|p| if p.agent == current_agent { supports_multi_profile(current_agent) } else { policy.cross_provider })
        .filter(|p| runtime.get(&p.id).is_none_or(|rt| rt.is_ready(p, now)))
        .min_by_key(|p| (p.agent != current_agent, p.fallback_order, p.id.as_str()))
}

/// Two profile labels can still refer to the same credentials. Never rotate between aliases.
pub fn same_login(a: &AgentProfile, b: &AgentProfile) -> bool {
    if a.agent != b.agent { return false; }
    let key_a = a.api_key.as_deref().unwrap_or_default().trim();
    let key_b = b.api_key.as_deref().unwrap_or_default().trim();
    if !key_a.is_empty() || !key_b.is_empty() {
        return key_a == key_b;
    }
    if a.extra_env != b.extra_env { return false; }
    let root = |p: &AgentProfile| resolved_config_dir(p, &crate::paths::home_dir(), crate::paths::data_dir());
    root(a) == root(b)
}

/// Writes the interrupted task and sanitized recent terminal output for a different provider.
pub fn write_handoff_context(
    data_dir: &Path,
    pane: PaneId,
    from_profile: &str,
    task: Option<&str>,
    tail: &str,
) -> Option<PathBuf> {
    let dir = data_dir.join("handoffs");
    tc_core::persist::ensure_private_dir(&dir).ok()?;
    let path = dir.join(format!("pane-{pane}.md"));
    let mut out = format!("# Failover Context Handoff\n\nPrevious profile: `{from_profile}`\n");
    if let Some(task) = task {
        out.push_str(&format!("Interrupted task: {task}\n"));
    }
    out.push_str("\n## Recent Terminal Output\n```\n");
    for line in tail.lines().rev().take(60).collect::<Vec<_>>().into_iter().rev() {
        out.push_str(line);
        out.push('\n');
    }
    out.push_str("```\n");
    tc_core::persist::write_private(&path, out.as_bytes()).ok()?;
    Some(path)
}

/// A rounded label must not imply a hard limit when the provider still allows requests.
pub fn quota_percent(pct: f32) -> u8 {
    if pct >= 100.0 { 100 } else { (pct.round() as u8).min(99) }
}

/// Writes a structured, secret-redacted Chat conversation handoff markdown file so switching
/// providers mid-conversation (`Codex -> Antigravity`, `Claude -> Codex`, etc.) carries full context.
pub fn write_chat_handoff_context(
    data_dir: &Path,
    pane: PaneId,
    from_agent_label: &str,
    from_profile: &str,
    transcript_md: &str,
) -> Option<PathBuf> {
    let dir = data_dir.join("handoffs");
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(format!("pane-{pane}.md"));
    let out = format!(
        "# Chat Conversation Handoff\n\nPrevious agent: `{from_agent_label}` (`{from_profile}`)\n\n{transcript_md}\n"
    );
    tc_core::persist::write_private(&path, out.as_bytes()).ok()?;
    Some(path)
}

/// Formats a compact human-readable token count (`12.4k`, `1.8M`, `840`).
pub fn format_tokens(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

/// Current Unix epoch seconds (monotonic-safe helper for comparing `resets_at_unix`).
pub fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Formats a reset countdown (`3d 14h`, `4h 12m`, `42m 10s`, `18s`).
pub fn format_countdown(secs: u64) -> String {
    if secs >= 86_400 {
        format!("{}d {}h", secs / 86_400, (secs % 86_400) / 3600)
    } else if secs >= 3600 {
        format!("{}h {:02}m", secs / 3600, (secs % 3600) / 60)
    } else if secs >= 60 {
        format!("{}m {:02}s", secs / 60, secs % 60)
    } else {
        format!("{secs}s")
    }
}

/// Runs a non-blocking readiness check for `profile`: CLI binary presence, isolated config folder
/// state, and credentials / API key status.
pub fn test_profile_connection(
    profile: &AgentProfile,
    home: &Path,
    data_dir: &Path,
    path_env: Option<&std::ffi::OsString>,
) -> Result<String, String> {
    let dir = resolved_config_dir(profile, home, data_dir);
    let has_key = profile.api_key.as_deref().is_some_and(|k| !k.trim().is_empty());
    let has_dir = dir.is_dir();
    let has_files = has_dir
        && std::fs::read_dir(&dir)
            .ok()
            .is_some_and(|mut it| it.next().is_some());
    if profile.agent == AgentKind::Custom {
        return Ok(if has_key {
            "Custom profile ready · API key configured".into()
        } else if has_files {
            "Custom profile ready · isolated config folder present".into()
        } else {
            "Custom profile configured".into()
        });
    }
    let program = default_command(profile.agent);
    let found = match path_env {
        Some(p) => tc_lsp::servers::resolve(program, p),
        None => {
            let full = tc_lsp::servers::user_path();
            tc_lsp::servers::resolve(program, &full)
        }
    };
    let Some(bin) = found else {
        return Err(format!("CLI `{program}` not found on PATH"));
    };
    if has_key {
        Ok(format!("`{program}` ready · API key configured"))
    } else if profile.agent == AgentKind::Devin {
        match tc_agent::sessions::devin_signed_in(&bin, home) {
            Some(true) => Ok("Devin CLI ready: signed in.".into()),
            Some(false) => Err("Devin CLI is not signed in. Click Sign in.".into()),
            None => Err("Could not verify the current sign-in. Check `devin auth status`.".into()),
        }
    } else if tc_agent::sessions::is_signed_in(profile.agent, &dir) == Some(true) {
        Ok(format!("`{program}` ready · auth session found"))
    } else if tc_agent::sessions::is_signed_in(profile.agent, &dir).is_none() && has_files {
        Ok(format!("`{program}` ready · system keyring configured"))
    } else {
        Err(format!("`{program}` found, but this account is not signed in — click Sign in"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_env_isolates_auth_dirs_per_provider() {
        let home = Path::new("/Users/dev");
        let data = Path::new("/Users/dev/.ternarycode");
        let p = AgentProfile {
            id: "claude2".into(),
            name: "Claude Work".into(),
            agent: AgentKind::Claude,
            api_key: Some("sk-ant-test".into()),
            ..Default::default()
        };
        let env = profile_env(&p, home, data);
        assert_eq!(env.get("CLAUDE_CONFIG_DIR").map(PathBuf::from), Some(data.join("profiles").join("claude2")));
        assert_eq!(env.get("ANTHROPIC_API_KEY").map(String::as_str), Some("sk-ant-test"));

        let codex = AgentProfile {
            id: "chatgpt2".into(),
            name: "ChatGPT 2".into(),
            agent: AgentKind::Codex,
            api_key: Some("sk-openai".into()),
            ..Default::default()
        };
        let cenv = profile_env(&codex, home, data);
        assert_eq!(cenv.get("CODEX_HOME").map(PathBuf::from), Some(data.join("profiles").join("chatgpt2")));
        assert_eq!(cenv.get("OPENAI_API_KEY").map(String::as_str), Some("sk-openai"));

        assert!(supports_profile(AgentKind::Claude));
        assert!(supports_profile(AgentKind::Codex));
        let devin = AgentProfile { agent: AgentKind::Devin, id: "devin1".into(), use_default_auth: true, ..Default::default() };
        assert!(supports_profile(devin.agent));
        assert!(!supports_multi_profile(devin.agent));
        assert_eq!(default_command(devin.agent), "devin");
        assert_eq!(profile_env(&devin, home, data), BTreeMap::from([("TC_AGENT_PROFILE".into(), "devin1".into())]));
        assert!(supports_profile(AgentKind::Antigravity));
        assert!(!supports_profile(AgentKind::OpenCode));
        assert!(supports_multi_profile(AgentKind::Claude));
        assert!(supports_multi_profile(AgentKind::Codex));
        assert!(!supports_multi_profile(AgentKind::Antigravity));
        assert!(!supports_multi_profile(AgentKind::OpenCode));
        assert_eq!(detect_agy_plan("m.user@gmail.com (Google AI Pro)\nGemini 4").as_deref(), Some("AI Pro"));
        assert_eq!(detect_agy_plan("m.user@gmail.com (Google AI Ultra)").as_deref(), Some("AI Ultra"));
        assert_eq!(detect_agy_plan("no email (Google AI Pro)"), None);
        assert_eq!(default_command(AgentKind::Antigravity), "agy");
        assert_eq!(login_command(AgentKind::Antigravity), "agy acp --login");
    }

    #[test]
    fn codex_workspace_credits_are_independent_of_usage_windows() {
        let compact = "Error running remote compact task: Your workspace is out of credits. Ask your workspace owner to refill in order to continue.";
        assert_eq!(detect_rate_limit(compact).unwrap().pattern, WORKSPACE_CREDITS_PATTERN);
        assert!(detect_rate_limit(&format!("› {compact}")).is_none());
        assert!(detect_rate_limit("Error running remote compact task: network unavailable").is_none());
        let banner = "■ Your workspace is out of credits. Ask your workspace owner to refill in order to\ncontinue.";
        let screen = format!("{banner}\n\n› Ask Codex to do anything\n\n  ? for shortcuts");
        let hit = detect_rate_limit(&screen).unwrap();
        assert_eq!(hit.pattern, "your workspace is out of credits");
        assert_eq!(hit.retry_after, None);
        let runtime = ProfileRuntime { reset_reason: Some(hit.reason), ..Default::default() };
        assert!(runtime.workspace_out_of_credits());
        for tail in [&screen[..], "■ Your workspace is out\n  of credits.", "■ Your workspace is out of cre\ndits."] {
            assert_eq!(detect_rate_limit(tail).unwrap().pattern, hit.pattern);
            assert_eq!(count_rate_limit_lines(tail), 1);
            assert_eq!(collect_rate_limit_lines(tail)[0].0, hit.pattern);
        }
        assert_eq!(count_rate_limit_lines(&format!("{banner}\n{banner}")), 2);
        for text in [
            "› Your workspace is out of credits.",
            "› ■ Your workspace is out of credits.",
            "• Your workspace is out of credits.",
            "If your workspace is out of credits, contact support.",
            "Your workspace is out of credits is an example message.",
            "Your workspace is out of storage.",
            "out of credits",
        ] {
            assert!(detect_rate_limit(text).is_none(), "{text}");
        }
    }

    #[test]
    fn rate_limit_detector_parses_limits_and_reset_timers() {
        let hit = detect_rate_limit("Working...\nYou've hit your limit · resets in 1h 25m\n").unwrap();
        assert_eq!(hit.retry_after, Some(Duration::from_secs(3600 + 25 * 60)));

        let hit2 = detect_rate_limit("Error: 429 Too Many Requests. Please try again in 45 seconds.").unwrap();
        assert_eq!(hit2.retry_after, Some(Duration::from_secs(45)));

        // Wrapped 2-line error where reset duration is on the next line.
        let hit3 = detect_rate_limit("You've hit your usage limit.\nResets in 2h 10m").unwrap();
        assert_eq!(hit3.retry_after, Some(Duration::from_secs(2 * 3600 + 10 * 60)));

        // The macOS Codex 0.179 banner uses a typographic apostrophe.
        let banner = "You’ve hit your usage limit. Upgrade to Pro or try again at 5:44 PM.";
        let screen = format!("■ {banner}{}› Ask Codex to do anything", "\n".repeat(12));
        assert!(detect_rate_limit(&screen).unwrap().retry_after.is_some());
        assert_eq!(count_rate_limit_lines(&screen), 1);
        assert!(detect_rate_limit(&format!("› {banner}")).is_none());
        assert!(detect_rate_limit("⚠ Heads up, you have less than 5% of your 5h limit left.").is_none());

        // Must NOT parse unrelated numbers like "429" or "2026" as retry durations.
        let hit4 = detect_rate_limit("HTTP 429 Too Many Requests from api.example.com").unwrap();
        assert_eq!(hit4.retry_after, None);

        // Must NOT trigger false positives on source code, git diffs, test logs, or agent prose!
        assert!(detect_rate_limit("Running cargo test --workspace\nok 42 passed").is_none());
        assert!(detect_rate_limit("+ // Error: 429 Too Many Requests\n- let s = \"rate limit exceeded\";").is_none());
        assert!(detect_rate_limit("test profiles::tests::rate_limit_exceeded ... ok").is_none());
        assert!(detect_rate_limit("fn detect_rate_limit() { \"usage limit reached\" }").is_none());
        assert!(detect_rate_limit("gagal), karena endpoint usage Claude sangat ketat dan mudah membalas HTTP 429 selama berjam-jam kalau terlalu sering di-").is_none());
        assert!(detect_rate_limit("kuota Gemini (hanya mendeteksi error Usage Limit Reached / 429 saat turn").is_none());
        assert!(detect_rate_limit("If the API returns HTTP 429 Too Many Requests, back off and retry.").is_none());
        assert!(detect_rate_limit("• Handles `Usage Limit Reached` and \"rate limit exceeded\" cleanly.").is_none());
        assert!(detect_rate_limit("### Handling 429 Too Many Requests").is_none());

        // Real CLI banners (boxed/bulleted/JSON API errors) MUST still match!
        assert!(detect_rate_limit("■ You've hit your usage limit. Upgrade to Plus or try again in 3 hours.").is_some());
        assert!(detect_rate_limit("API Error: 429 {\"type\":\"error\",\"error\":{\"type\":\"rate_limit_error\",\"message\":\"Rate limit exceeded\"}}").is_some());
        assert!(detect_rate_limit("✕ Error: Your credit balance is too low to access the Anthropic API.").is_some());
        assert!(detect_rate_limit("RESOURCE_EXHAUSTED: Quota exceeded for quota metric").is_some());

        // Stale rate-limit line scrolled >10 non-empty lines above active agent work must NOT re-trigger.
        let mut stale = String::from("Individual quota reached. Resets in 3h23m50s.\n");
        for i in 1..=12 {
            stale.push_str(&format!("Explored file_{i}.rs and updated handlers\n"));
        }
        assert!(detect_rate_limit(&stale).is_none());

        // Pattern key stays identical across terminal-width line wraps and counts occurrences cleanly.
        let wide = detect_rate_limit("Individual quota reached. Resets in 3h23m50s.").unwrap();
        let narrow = detect_rate_limit("Individual quota reached. Resets").unwrap();
        assert_eq!(wide.pattern, "individual quota reached");
        assert_eq!(narrow.pattern, wide.pattern);
        assert_eq!(
            count_rate_limit_lines("Individual quota reached. Resets in 3h.\n> retry\nIndividual quota reached. Resets in 4h."),
            2
        );
        assert_eq!(collect_rate_limit_lines(&stale).len(), 1);
    }

    #[test]
    fn trust_prompt_detector_handles_claude_codex_and_ignores_code() {
        let claude_boxed = "\
╭──────────────────────────────────────────────────╮
│ Do you trust the files in this folder?           │
│                                                  │
│ /Users/ilham/Developments/demo                   │
│                                                  │
│ ❯ 1. Yes, proceed                                │
│   2. No, exit                                    │
│                                                  │
│ Enter to confirm · Esc to cancel                 │
╰──────────────────────────────────────────────────╯";
        assert_eq!(detect_trust_prompt(claude_boxed), Some("Trust this folder?"));

        let claude_v2 = "\
Accessing workspace:
/Users/ilham/Developments/demo
Quick safety check: Is this a project you created or one you trust?
❯ 1. Yes, I trust this folder
  2. No, exit
Enter to confirm · Esc to cancel";
        assert_eq!(detect_trust_prompt(claude_v2), Some("Trust this folder?"));

        let codex_trust = "Do you trust this project's hooks?\n› 1. Yes, trust\n  2. No";
        assert_eq!(detect_trust_prompt(codex_trust), Some("Trust this folder?"));

        // Source code / normal agent chatter mentioning trust without interactive prompt cues must NOT match.
        assert!(detect_trust_prompt("// Do you trust this folder?\nlet x = 1;").is_none());
        assert!(detect_trust_prompt("Updated trust settings in config.toml and ran tests.").is_none());
    }

    #[test]
    fn redact_secrets_strips_api_keys_and_tokens() {
        let input = "ANTHROPIC_API_KEY=sk-ant-api03-secretvalue1234567890 Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.payload.sig custom=my-super-secret-val";
        let out = redact_secrets(input, &["my-super-secret-val".into()]);
        assert!(!out.contains("sk-ant-api03-secretvalue1234567890"), "{out}");
        assert!(!out.contains("eyJhbGciOiJIUzI1NiJ9"), "{out}");
        assert!(!out.contains("my-super-secret-val"), "{out}");
        assert!(out.contains("[REDACTED]"), "{out}");
    }

    #[test]
    fn automatic_switch_requires_current_provider_quota_and_an_unexpired_reset() {
        let mut rt = ProfileRuntime::default();
        let prof = AgentProfile { agent: AgentKind::Codex, ..Default::default() };
        rt.usage.window_5h.used_percent = Some(100.0);
        rt.usage.window_5h.resets_at_unix = Some(2000);
        assert!(rt.quota_hit(&prof, 1000).is_none());
        rt.usage.quota_fetched_at_unix = Some(1000);
        assert_eq!(rt.quota_hit(&prof, 1000).unwrap().retry_after, Some(Duration::from_secs(1000)));
        assert!(rt.quota_hit(&prof, 1091).is_none());
        rt.quota_check_failed = true;
        assert!(rt.quota_hit(&prof, 1001).is_none());
        rt.quota_check_failed = false;
        rt.usage.window_5h.used_percent = Some(99.9);
        assert!(rt.quota_hit(&prof, 1000).is_none());
        rt.usage.window_weekly.used_percent = Some(100.0);
        rt.usage.window_weekly.resets_at_unix = Some(1100);
        assert_eq!(rt.quota_hit(&prof, 1000).unwrap().retry_after, Some(Duration::from_secs(100)));
        assert!(rt.quota_hit(&prof, 1100).is_none());
        rt.usage.signed_in = Some(false);
        assert!(rt.quota_hit(&prof, 1000).is_none());
    }

    #[test]
    fn model_groups_must_all_be_blocked_before_switching() {
        use tc_agent::sessions::{QuotaBucket, QuotaGroup};
        let prof = AgentProfile { agent: AgentKind::Antigravity, ..Default::default() };
        let mut rt = ProfileRuntime::default();
        let empty = |at| QuotaBucket { remaining_fraction: 0.0, resets_at_unix: Some(at), ..Default::default() };
        rt.usage.quota_fetched_at_unix = Some(1000);
        rt.usage.quota_groups = vec![
            QuotaGroup { buckets: vec![empty(1200), empty(1300)], ..Default::default() },
            QuotaGroup { buckets: vec![QuotaBucket { remaining_fraction: 0.5, ..empty(1400) }], ..Default::default() },
        ];
        assert!(rt.quota_hit(&prof, 1000).is_none());
        rt.usage.quota_groups[1].buckets[0].remaining_fraction = 0.0;
        assert_eq!(rt.quota_hit(&prof, 1000).unwrap().retry_after, Some(Duration::from_secs(300)));
    }

    #[test]
    fn fallback_matrix_respects_capabilities_policy_and_account_state() {
        let now = Instant::now();
        for from in AgentKind::ALL.into_iter().filter(|a| supports_profile(*a)) {
            for to in AgentKind::ALL {
                let target = AgentProfile { id: "second".into(), agent: to, enabled: true, ..Default::default() };
                let mut rt = ProfileRuntime::default();
                rt.usage.signed_in = Some(true);
                for cross_provider in [false, true] {
                    let policy = FailoverSettings { cross_provider, ..Default::default() };
                    let eligible = |pr: &AgentProfile, runtime: ProfileRuntime| {
                        let states = std::collections::HashMap::from([(pr.id.clone(), runtime)]);
                        pick_failover_profile([pr], &states, "first", from, &policy, now).is_some()
                    };
                    let expected = if from == to { supports_multi_profile(from) } else { supports_profile(to) && cross_provider };
                    assert_eq!(eligible(&target, rt.clone()), expected, "{from:?} to {to:?}, cross={cross_provider}");
                    assert!(!eligible(&AgentProfile { enabled: false, ..target.clone() }, rt.clone()));
                    for state in [ProfileState::RateLimited, ProfileState::Cooldown, ProfileState::Error] {
                        assert!(!eligible(&target, ProfileRuntime { state, ..rt.clone() }));
                    }
                    let mut unavailable = rt.clone();
                    unavailable.usage.signed_in = Some(false);
                    assert!(!eligible(&target, unavailable));
                    let mut exhausted = rt.clone();
                    exhausted.usage.window_weekly.used_percent = Some(100.0);
                    exhausted.usage.window_weekly.resets_at_unix = Some(now_unix_secs() + 600);
                    assert!(!eligible(&target, exhausted));
                }
            }
        }
    }

    #[test]
    fn avoid_duplicate_logins_and_do_not_round_a_nearly_full_window_to_a_limit() {
        assert_eq!(quota_percent(99.99), 99);
        assert_eq!(quota_percent(100.0), 100);
        assert_eq!(quota_percent(71.8), 72);
        let first = AgentProfile { agent: AgentKind::Codex, id: "one".into(), use_default_auth: true, ..Default::default() };
        let mut second = AgentProfile { id: "two".into(), ..first.clone() };
        assert!(same_login(&first, &second));
        second.use_default_auth = false;
        assert!(!same_login(&first, &second));
        second.api_key = Some("fixture".into());
        let duplicate = AgentProfile { api_key: second.api_key.clone(), ..first.clone() };
        assert!(same_login(&duplicate, &second));
        let mut rt = ProfileRuntime::default();
        rt.usage.window_5h.used_percent = Some(99.99);
        rt.usage.window_5h.resets_at_unix = Some(now_unix_secs() + 60);
        assert!(rt.is_ready(&first, Instant::now()));
    }

    #[test]
    fn failover_chain_prefers_same_provider_then_cross_provider() {
        let now = Instant::now();
        let profiles = vec![
            AgentProfile { id: "claude1".into(), agent: AgentKind::Claude, fallback_order: 1, enabled: true, ..Default::default() },
            AgentProfile { id: "claude2".into(), agent: AgentKind::Claude, fallback_order: 2, enabled: true, ..Default::default() },
            AgentProfile { id: "chatgpt1".into(), agent: AgentKind::Codex, fallback_order: 3, enabled: true, ..Default::default() },
        ];
        let mut rt = std::collections::HashMap::new();
        rt.insert("claude1".into(), ProfileRuntime { state: ProfileState::RateLimited, reset_at: Some(now + Duration::from_secs(600)), ..Default::default() });
        let policy = FailoverSettings { cross_provider: true, ..Default::default() };

        // Same provider healthy: claude2 wins.
        let pick = pick_failover_profile(&profiles, &rt, "claude1", AgentKind::Claude, &policy, now).unwrap();
        assert_eq!(pick.id, "claude2");

        // All Claude profiles limited: falls over to chatgpt1.
        rt.insert("claude2".into(), ProfileRuntime { state: ProfileState::RateLimited, reset_at: Some(now + Duration::from_secs(600)), ..Default::default() });
        let pick2 = pick_failover_profile(&profiles, &rt, "claude1", AgentKind::Claude, &policy, now).unwrap();
        assert_eq!(pick2.id, "chatgpt1");

        // Cross-provider disabled: returns None.
        let strict = FailoverSettings { cross_provider: false, ..Default::default() };
        assert!(pick_failover_profile(&profiles, &rt, "claude1", AgentKind::Claude, &strict, now).is_none());
    }

    #[test]
    fn failover_and_readiness_skip_not_signed_in_profiles() {
        let now = Instant::now();
        let claude2 = AgentProfile {
            id: "claude2".into(),
            agent: AgentKind::Claude,
            fallback_order: 2,
            enabled: true,
            ..Default::default()
        };
        let mut claude2_rt = ProfileRuntime::default();
        claude2_rt.usage.signed_in = Some(false);
        assert_eq!(claude2_rt.auth_status(&claude2), AuthStatus::NotSignedIn);
        assert!(claude2_rt.is_healthy(now));
        assert!(!claude2_rt.is_ready(&claude2, now));

        // API-key profiles are ready even if no OAuth file exists.
        let mut with_key = claude2.clone();
        with_key.api_key = Some("sk-ant-test".into());
        assert!(claude2_rt.is_ready(&with_key, now));

        let profiles = vec![
            AgentProfile { id: "claude1".into(), agent: AgentKind::Claude, fallback_order: 1, enabled: true, ..Default::default() },
            claude2,
            AgentProfile { id: "chatgpt1".into(), agent: AgentKind::Codex, fallback_order: 3, enabled: true, ..Default::default() },
        ];
        let mut rt = std::collections::HashMap::new();
        rt.insert(
            "claude1".into(),
            ProfileRuntime {
                state: ProfileState::RateLimited,
                reset_at: Some(now + Duration::from_secs(600)),
                ..Default::default()
            },
        );
        rt.insert("claude2".into(), claude2_rt);

        // Same-provider failover must NOT pick unsigned-in claude2.
        let strict = FailoverSettings { cross_provider: false, ..Default::default() };
        assert!(pick_failover_profile(&profiles, &rt, "claude1", AgentKind::Claude, &strict, now).is_none());

        // Cross-provider failover skips unsigned-in claude2 and picks ready chatgpt1.
        let cross = FailoverSettings { cross_provider: true, ..Default::default() };
        let pick = pick_failover_profile(&profiles, &rt, "claude1", AgentKind::Claude, &cross, now).unwrap();
        assert_eq!(pick.id, "chatgpt1");
    }

    #[test]
    fn session_binding_wins_over_device_login_and_never_guesses_an_isolated_account() {
        let mut profiles = default_profiles();
        profiles.push(AgentProfile { id: "agy2".into(), agent: AgentKind::Antigravity, enabled: true, ..Default::default() });
        profiles.push(AgentProfile { id: "work".into(), agent: AgentKind::Codex, enabled: true, use_default_auth: false, ..Default::default() });
        let pick = |agent, bound| session_profile(agent, bound, Some("agy2"), &profiles).map(|p| p.id.as_str());
        assert_eq!(pick(AgentKind::Antigravity, Some("agy1")), Some("agy1"));
        assert_eq!(pick(AgentKind::Antigravity, None), Some("agy2"));
        assert_eq!(pick(AgentKind::Codex, Some("work")), Some("work"));
        assert_eq!(pick(AgentKind::Codex, Some("agy1")), Some("chatgpt1"));
        assert_eq!(pick(AgentKind::Custom, Some("work")), None);
        profiles.retain(|p| p.id == "work");
        assert!(session_profile(AgentKind::Codex, None, None, &profiles).is_none());
    }

    #[test]
    fn quota_exhaustion_and_expired_cooldown_behavior() {
        let now = Instant::now();
        let future = now_unix_secs() + 3600;
        let past = now_unix_secs() - 60;
        let prof = AgentProfile {
            id: "chatgpt1".into(),
            agent: AgentKind::Codex,
            enabled: true,
            ..Default::default()
        };

        // 100% weekly quota with 10% 5h quota -> exhausted & 0% remaining.
        let mut rt = ProfileRuntime::default();
        rt.usage.window_5h.used_percent = Some(10.0);
        rt.usage.window_5h.resets_at_unix = Some(future);
        rt.usage.window_weekly.used_percent = Some(100.0);
        rt.usage.window_weekly.resets_at_unix = Some(future);
        assert!(rt.is_quota_exhausted(&prof, now_unix_secs()));
        assert!(!rt.is_ready(&prof, now));
        assert_eq!(rt.quota_remaining_pct(&prof), Some(0.0));

        // Once the weekly reset timestamp passes, it is no longer exhausted.
        rt.usage.window_weekly.resets_at_unix = Some(past);
        assert_eq!(rt.quota_weekly_used_pct(&prof), None);
        assert!(!rt.is_quota_exhausted(&prof, now_unix_secs()));
        assert!(rt.is_ready(&prof, now));

        // Expired RateLimited cooldown immediately resolves to Idle.
        let expired = ProfileRuntime {
            state: ProfileState::RateLimited,
            reset_at: Some(now - Duration::from_secs(1)),
            ..Default::default()
        };
        assert_eq!(expired.effective_state(now), ProfileState::Idle);
        assert!(expired.is_ready(&prof, now));
        rt.state = ProfileState::RateLimited;
        assert_eq!(rt.quota_5h_used_pct(&prof), Some(10.0), "a generic limit is not a 100% observation");
    }

    #[test]
    fn antigravity_never_auto_failovers_to_another_antigravity_profile() {
        assert!(!supports_multi_profile(AgentKind::Antigravity));
        let now = Instant::now();
        let profiles = vec![
            AgentProfile {
                id: "agy1".into(),
                agent: AgentKind::Antigravity,
                fallback_order: 1,
                enabled: true,
                use_default_auth: true,
                ..Default::default()
            },
            AgentProfile {
                id: "agy2".into(),
                agent: AgentKind::Antigravity,
                fallback_order: 2,
                enabled: true,
                use_default_auth: true,
                ..Default::default()
            },
            AgentProfile {
                id: "claude1".into(),
                agent: AgentKind::Claude,
                fallback_order: 3,
                enabled: true,
                use_default_auth: true,
                ..Default::default()
            },
        ];
        let rt = std::collections::HashMap::new();
        let strict = FailoverSettings { cross_provider: false, ..Default::default() };
        assert!(
            pick_failover_profile(&profiles, &rt, "agy1", AgentKind::Antigravity, &strict, now).is_none(),
            "agy1 must NEVER auto-failover to agy2"
        );
        let cross = FailoverSettings { cross_provider: true, ..Default::default() };
        let pick = pick_failover_profile(&profiles, &rt, "agy1", AgentKind::Antigravity, &cross, now).unwrap();
        assert_eq!(pick.id, "claude1", "cross-provider failover should skip agy2 and pick claude1");
    }
}
