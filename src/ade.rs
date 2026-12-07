//! Runtime orchestration for the redesigned ADE:
//! - Multi-account agent profile resolution & isolated environment injection
//! - Automatic & manual rate-limit failover + state-preserving session resume
//! - Real token usage telemetry & project-nested session history indexing
//! - Focus / Zen Mode & secondary drawer state management
//! - Embedded Mobile Companion server lifecycle, live snapshot publishing, and remote command dispatch

use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

static AGY_QUOTA_CACHE: OnceLock<Mutex<Option<(Instant, tc_agent::sessions::AgyQuotaSnapshot)>>> =
    OnceLock::new();

/// Stores a fresh `agy usage --json` snapshot so background scans immediately reuse it.
pub(crate) fn update_agy_quota_cache(snap: tc_agent::sessions::AgyQuotaSnapshot) {
    let lock = AGY_QUOTA_CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(mut g) = lock.lock() {
        *g = Some((Instant::now(), snap));
    }
}

/// Clears the `agy usage` TTL cache so the next scan fetches live quota immediately.
pub(crate) fn invalidate_agy_quota_cache() {
    let lock = AGY_QUOTA_CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(mut g) = lock.lock() {
        *g = None;
    }
}

use eframe::egui;
use tc_agent::integrate;
use tc_core::agent::{AgentKind, Preset};
use tc_core::model::{AgentProfile, DrawerDock, FailoverMode, Integration, View};
use tc_core::status::Status;
use tc_core::{PaneId, ProjectId};

use crate::actions::{Action, Launch};
use crate::app::{App, AppMsg, ToastKind};
use crate::companion::{
    CompanionAlert, CompanionCmd, CompanionHandle, CompanionPane, CompanionProfile,
    CompanionProject, CompanionRateLimit, CompanionSession, CompanionSnapshot, CompanionWorktree,
    QuickRemoteAction,
};
use crate::i18n::{t, tf};
use crate::paths;
use crate::profiles::{
    self, AgentLogEntry, ConnectionTest, LogLevel, ProfileState, ProjectSessionItem,
    RateLimitBanner, RateLimitHit,
};


/// Editable form draft in the Profiles & Accounts management view.
#[derive(Clone, Debug)]
pub struct ProfileDraft {
    /// Original profile ID when editing an existing profile (`None` when creating a new one).
    pub editing_id: Option<String>,
    pub id: String,
    pub name: String,
    pub account_hint: String,
    pub agent: AgentKind,
    pub config_dir: String,
    pub api_key: String,
    pub reveal_key: bool,
    pub extra_env_text: String,
    pub limit_5h_text: String,
    pub limit_weekly_text: String,
    pub budget_text: String,
    pub use_default_auth: bool,
    pub enabled: bool,
}

impl ProfileDraft {
    pub fn suggest_id_and_name(agent: AgentKind, existing: &[AgentProfile]) -> (String, String) {
        let prefix = match agent {
            AgentKind::Claude => "claude",
            AgentKind::Codex => "chatgpt",
            AgentKind::Gemini => "gemini",
            AgentKind::OpenCode => "opencode",
            AgentKind::Antigravity => "agy",
            AgentKind::Custom => "agent",
        };
        let label = match agent {
            AgentKind::Claude => "Claude",
            AgentKind::Codex => "ChatGPT / Codex",
            AgentKind::Antigravity => "Antigravity",
            _ => agent.label(),
        };
        let mut idx = 1u32;
        while existing.iter().any(|p| p.id.eq_ignore_ascii_case(&format!("{prefix}{idx}"))) {
            idx += 1;
        }
        (format!("{prefix}{idx}"), format!("{label} {idx}"))
    }

    pub fn new_for(agent: AgentKind, existing: &[AgentProfile]) -> Self {
        let agent = if profiles::supports_profile(agent) { agent } else { AgentKind::Claude };
        let (id, name) = Self::suggest_id_and_name(agent, existing);
        let single = !profiles::supports_multi_profile(agent);
        Self {
            editing_id: None,
            name,
            id,
            account_hint: String::new(),
            agent,
            config_dir: String::new(),
            api_key: String::new(),
            reveal_key: false,
            extra_env_text: String::new(),
            limit_5h_text: String::new(),
            limit_weekly_text: String::new(),
            budget_text: String::new(),
            use_default_auth: single,
            enabled: true,
        }
    }

    pub fn from_profile(p: &AgentProfile) -> Self {
        let extra_env_text = p
            .extra_env
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("\n");
        Self {
            editing_id: Some(p.id.clone()),
            id: p.id.clone(),
            name: p.name.clone(),
            account_hint: p.account_hint.clone().unwrap_or_default(),
            agent: p.agent,
            config_dir: p.config_dir.as_ref().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default(),
            api_key: p.api_key.clone().unwrap_or_default(),
            reveal_key: false,
            extra_env_text,
            limit_5h_text: p.limit_5h_tokens.map(|b| b.to_string()).unwrap_or_default(),
            limit_weekly_text: p.limit_weekly_tokens.map(|b| b.to_string()).unwrap_or_default(),
            budget_text: p.daily_token_budget.map(|b| b.to_string()).unwrap_or_default(),
            use_default_auth: p.use_default_auth,
            enabled: p.enabled,
        }
    }

    pub fn into_profile(self, fallback_order: u32) -> AgentProfile {
        let id = profiles::sanitize_id(self.id.trim());
        let name = if self.name.trim().is_empty() { id.clone() } else { self.name.trim().to_string() };
        let account_hint = {
            let trimmed = self.account_hint.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        };
        let mut extra_env = BTreeMap::new();
        for line in self.extra_env_text.lines() {
            if let Some((k, v)) = line.split_once('=') {
                let k = k.trim();
                let valid_key = !k.is_empty()
                    && !k.as_bytes()[0].is_ascii_digit()
                    && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
                if valid_key {
                    extra_env.insert(k.to_string(), v.trim().to_string());
                }
            }
        }
        let single = !profiles::supports_multi_profile(self.agent);
        let config_dir = if single {
            None
        } else {
            let trimmed = self.config_dir.trim();
            (!trimmed.is_empty()).then(|| paths::expand_tilde(trimmed))
        };
        let api_key = {
            let trimmed = self.api_key.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        };
        let parse_cap = |s: &str| {
            let clean = s.trim().to_ascii_lowercase().replace([',', '_', ' '], "");
            if let Some(m) = clean.strip_suffix('m') {
                m.parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite() && *v > 0.0)
                    .map(|v| (v * 1_000_000.0).round() as u64)
                    .filter(|&v| v > 0)
            } else if let Some(k) = clean.strip_suffix('k') {
                k.parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite() && *v > 0.0)
                    .map(|v| (v * 1_000.0).round() as u64)
                    .filter(|&v| v > 0)
            } else {
                clean.parse::<u64>().ok().filter(|&v| v > 0)
            }
        };
        let limit_5h_tokens = parse_cap(&self.limit_5h_text);
        let limit_weekly_tokens = parse_cap(&self.limit_weekly_text);
        let daily_token_budget = parse_cap(&self.budget_text);
        AgentProfile {
            id,
            name,
            agent: self.agent,
            config_dir,
            api_key,
            extra_env,
            fallback_order,
            enabled: self.enabled,
            daily_token_budget,
            limit_5h_tokens,
            limit_weekly_tokens,
            account_hint,
            use_default_auth: single || self.use_default_auth,
        }
    }
}

impl App {
    /// Configured agent account profiles, falling back to starter defaults (`claude1`, `chatgpt1`,
    /// `agy1`) until customized. Claude & Codex allow multiple accounts; Antigravity allows 1.
    pub fn effective_profiles(&self) -> Vec<AgentProfile> {
        let mut seen_agy = false;
        let mut list: Vec<AgentProfile> = self
            .settings
            .profiles
            .iter()
            .filter(|p| match p.agent {
                AgentKind::Claude | AgentKind::Codex => true,
                AgentKind::Antigravity => {
                    if seen_agy {
                        false
                    } else {
                        seen_agy = true;
                        true
                    }
                }
                _ => false,
            })
            .cloned()
            .collect();
        if list.is_empty() {
            list = profiles::default_profiles();
        }
        list.sort_by(|a, b| a.fallback_order.cmp(&b.fallback_order).then_with(|| a.id.cmp(&b.id)));
        list
    }

    /// Materializes default profiles into `settings.profiles` before mutating.
    pub fn ensure_mutable_profiles(&mut self) {
        let mut seen_agy = false;
        self.settings.profiles.retain(|p| match p.agent {
            AgentKind::Claude | AgentKind::Codex => true,
            AgentKind::Antigravity => {
                if seen_agy {
                    false
                } else {
                    seen_agy = true;
                    true
                }
            }
            _ => false,
        });
        if self.settings.profiles.is_empty() {
            self.settings.profiles = profiles::default_profiles();
        }
    }

    pub fn profile_by_id(&self, id: &str) -> Option<AgentProfile> {
        self.effective_profiles().into_iter().find(|p| p.id == id)
    }

    /// Resolves the canonical active profile ID for `pane` running `agent`: uses `pane.active_profile`
    /// when valid for `agent`, otherwise falls back to the enabled default-auth profile for `agent`
    /// (never misattributing a manual `~/.claude` shell to an isolated profile like `claude2`).
    pub fn resolved_pane_profile_id(
        &self,
        pane: &crate::pane::Pane,
        agent: AgentKind,
        profiles: &[AgentProfile],
    ) -> Option<String> {
        if !profiles::supports_profile(agent) {
            return None;
        }
        if let Some(id) = pane.active_profile.as_deref()
            && profiles.iter().any(|p| p.id == id && p.agent == agent)
        {
            return Some(id.to_string());
        }
        profiles
            .iter()
            .find(|p| p.agent == agent && p.enabled && p.use_default_auth && !profiles::has_custom_config_dir(p))
            .or_else(|| profiles.iter().find(|p| p.agent == agent && p.enabled))
            .map(|p| p.id.clone())
    }

    /// Picks the highest-priority enabled healthy profile for `agent` (or first enabled profile).
    pub fn preferred_profile_for(&self, agent: AgentKind, project: Option<ProjectId>) -> Option<AgentProfile> {
        if !profiles::supports_profile(agent) {
            return None;
        }
        let now = Instant::now();
        let all = self.effective_profiles();
        if let Some(pid) = project
            && let Some(pref) = self.project(pid).and_then(|p| p.active_profile.as_deref())
            && let Some(prof) = all.iter().find(|p| p.id == pref && p.agent == agent && p.enabled)
            && self.profiles_rt.get(&prof.id).is_none_or(|rt| rt.is_ready(prof, now))
        {
            return Some(prof.clone());
        }
        all.iter()
            .find(|p| p.agent == agent && p.enabled && self.profiles_rt.get(&p.id).is_none_or(|rt| rt.is_ready(p, now)))
            .or_else(|| all.iter().find(|p| p.agent == agent && p.enabled))
            .cloned()
    }

    /// Returns a preset for `agent`, synthesizing a default command preset when none is configured
    /// (for example Antigravity CLI or Custom accounts).
    pub fn preset_for_agent(&self, agent: AgentKind) -> Preset {
        self.presets()
            .into_iter()
            .find(|p| p.agent == Some(agent))
            .unwrap_or_else(|| Preset {
                id: agent.slug().into(),
                name: agent.label().into(),
                agent: Some(agent),
                command: profiles::default_command(agent).into(),
                resume: None,
                env: BTreeMap::new(),
                builtin: false,
            })
    }

    /// Builds a shell launch command for `preset` combining hooks, permissions flag, preset env,
    /// and isolated account profile env (`CLAUDE_CONFIG_DIR`, `CODEX_HOME`, `AGY_DATA_DIR`, API keys).
    pub fn launch_command_for_profile(&self, preset: &Preset, command: &str, profile: Option<&AgentProfile>) -> String {
        self.launch_command_for_profile_ex(preset, command, profile, true)
    }

    /// Like [`Self::launch_command_for_profile`], optionally skipping the global `skip_permissions`
    /// injection (used by Live Session automations which honor their own per-automation `auto_approve` toggle).
    pub fn launch_command_for_profile_ex(
        &self,
        preset: &Preset,
        command: &str,
        profile: Option<&AgentProfile>,
        apply_global_skip: bool,
    ) -> String {
        let integration = preset
            .agent
            .filter(|_| self.per_launch)
            .map(|a| self.settings.integration(a))
            .unwrap_or(Integration::Off);
        let mut command = command.trim().to_string();
        if apply_global_skip
            && let Some(flag) = preset.agent.filter(|a| self.skips_permissions(*a)).and_then(tc_agent::sessions::skip_permissions_flag)
            && !command.split_whitespace().any(|w| w == flag)
        {
            command = integrate::insert_flag(&command, flag);
        }
        let command = integrate::launch_command_with(&command, preset.agent, integration, self.codex_hooks, self.codex_own_notify);
        let mut env = preset.env.clone();
        let mut unset = Vec::new();
        if let Some(profile) = profile {
            let penv = profiles::profile_env(profile, &paths::home_dir(), paths::data_dir());
            env.extend(penv);
            unset = profiles::profile_unset_env(profile);
            unset.retain(|k| !env.contains_key(*k));
        }
        integrate::with_env_and_unset(&command, &env, &unset)
    }

    /// Appends one structured entry to the Agent Logs drawer & Monitor event feed.
    pub fn push_agent_log(
        &mut self,
        level: LogLevel,
        project: Option<ProjectId>,
        pane: Option<PaneId>,
        profile: Option<String>,
        message: impl Into<String>,
    ) {
        if self.agent_logs.len() >= 300 {
            self.agent_logs.pop_front();
        }
        self.agent_logs.push_back(AgentLogEntry {
            at: chrono::Local::now(),
            project,
            pane,
            profile,
            level,
            message: message.into(),
        });
    }

    /// Ensures the project's editor exists (hidden: Files opens it in the right panel).
    pub fn ensure_editor_for_project(&mut self, id: ProjectId, saved_width: f32) {
        let visible = false;
        let width = if saved_width > 0.0 { saved_width.clamp(0.45, 0.85) } else { 0.64 };
        self.editors.entry(id).or_insert_with(|| crate::editor::Editor {
            visible,
            width,
            ..Default::default()
        });
    }

    /// Leaves Zen: the sidebar, the project bar and the panel come back as they were.
    pub fn exit_zen_mode(&mut self) {
        self.zen_mode = false;
    }

    /// Enters or exits one-keystroke Focus / Zen Mode without mutating persisted settings.
    pub fn toggle_zen_mode(&mut self) {
        if self.zen_mode {
            self.exit_zen_mode();
            return;
        }
        if self.projects.is_empty() {
            return;
        }
        // Zen: only the terminals (the panel stays as it was, out of view).
        self.zen_mode = true;
        self.drawer_maximized = false;
        self.monitor_popover = false;
        self.attention_open = false;
        self.show_focus();
        self.release_page_keyboard();
        self.focus_request = self.current_pane();
    }

    /// Periodic ADE background tick: updates profile states, expires cooldowns, scans agent panes
    /// for rate limits, refreshes real token telemetry & project-nested session history, and
    /// publishes updates to connected Mobile Companions.
    pub fn ade_tick(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        let profiles = self.effective_profiles();

        // 1. Recompute active panes per profile & expire finished rate-limit cooldowns across ALL entries.
        let mut active_by_profile: BTreeMap<String, Vec<(PaneId, ProjectId, Status)>> = BTreeMap::new();
        for pane in self.panes.values() {
            if !pane.is_live() {
                continue;
            }
            let Some(agent) = pane.tracker.agent.filter(|a| profiles::supports_profile(*a)) else {
                continue;
            };
            if let Some(prof_id) = self.resolved_pane_profile_id(pane, agent, &profiles) {
                active_by_profile.entry(prof_id).or_default().push((pane.id, pane.project, pane.tracker.status));
            }
        }

        let mut next_wake: Option<Duration> = None;
        let mut wake_at = |d: Duration| {
            next_wake = Some(next_wake.map_or(d, |w| w.min(d)));
        };
        let companion_active = self.companion.as_ref().is_some_and(|c| c.has_active_clients());
        let timer_visible = matches!(self.view, View::Profiles | View::Monitor)
            || self.monitor_popover
            || companion_active;

        for rt in self.profiles_rt.values_mut() {
            if let Some(reset_at) = rt.reset_at {
                if now >= reset_at {
                    rt.reset_at = None;
                    rt.reset_reason = None;
                    if matches!(rt.state, ProfileState::RateLimited | ProfileState::Cooldown) {
                        rt.state = ProfileState::Idle;
                    }
                } else {
                    let rem = reset_at.saturating_duration_since(now);
                    wake_at(if timer_visible { rem.min(Duration::from_secs(1)) } else { rem });
                }
            }
        }

        for prof in &profiles {
            let rt = self.profiles_rt.entry(prof.id.clone()).or_default();
            let panes = active_by_profile.get(&prof.id);
            rt.active_panes = panes.map(|v| v.iter().map(|(a, b, _)| (*a, *b)).collect()).unwrap_or_default();
            if !matches!(rt.state, ProfileState::RateLimited | ProfileState::Cooldown) {
                // Only truly working / waiting-for-input panes mark an account "In use".
                // Open idle agents without start hooks (`Status::Unknown`, e.g. idle Codex)
                // stay `Ready`, consistent with idle Claude Code and Antigravity panes.
                let running = panes.is_some_and(|v| v.iter().any(|(_, _, s)| matches!(s, Status::Running | Status::NeedsInput)));
                let failed = panes.is_some_and(|v| v.iter().any(|(_, _, s)| matches!(s, Status::Failed(_))));
                rt.state = if running {
                    ProfileState::Running
                } else if failed {
                    ProfileState::Error
                } else {
                    ProfileState::Idle
                };
            }
        }

        // Expire old pane rate-limit banners (auto-switched info banners dismiss after 12s; manual banners expire on reset).
        for pane in self.panes.values_mut() {
            if let Some(banner) = &pane.rate_limit {
                if banner.auto_switched_to.is_some() {
                    let age = now.duration_since(banner.created_at);
                    if age >= Duration::from_secs(12) {
                        pane.rate_limit = None;
                    } else {
                        wake_at(Duration::from_secs(12) - age);
                    }
                } else if now >= banner.reset_at {
                    if let Some(expired) = pane.rate_limit.take() {
                        pane.remember_dismissed_limit(expired.reason);
                        pane.snapshot_historical_limits();
                        pane.limit_wait_new_turn = true;
                    }
                } else {
                    // Visible banners schedule their own 1s countdown repaints in `focus.rs`;
                    // here we only need to wake when the banner expires.
                    wake_at(banner.reset_at.saturating_duration_since(now));
                }
            }
        }

        // 2. Scan live agent panes for rate-limit output, passive plan-tier detection (e.g.
        // Antigravity CLI's Google AI Pro/Ultra banner), and interactive trust dialogs (e.g.
        // Claude Code's "Do you trust the files in this folder?" before hooks load).
        let mut detected: Vec<(PaneId, RateLimitHit)> = Vec::new();
        let mut trust_detected: Vec<(PaneId, &'static str)> = Vec::new();
        let mut agy_plan: Option<String> = None;
        let need_agy_plan = profiles
            .iter()
            .find(|p| p.agent == AgentKind::Antigravity)
            .is_some_and(|p| self.profiles_rt.get(&p.id).is_none_or(|rt| rt.effective_plan().is_none()));
        for pane in self.panes.values_mut() {
            let in_any_agent = pane.alive()
                && (pane.tracker.agent.is_some() || pane.preset.is_some())
                && !matches!(pane.tracker.fg, tc_core::status::Foreground::Shell | tc_core::status::Foreground::Gone);
            if !in_any_agent {
                continue;
            }
            let supports_prof = pane.tracker.agent.is_some_and(profiles::supports_profile);
            let elapsed = now.duration_since(pane.last_limit_check);
            if elapsed < Duration::from_millis(1200) {
                if pane.last_output > pane.last_limit_check {
                    wake_at(Duration::from_millis(1200) - elapsed);
                }
                continue;
            }
            let prev_check = pane.last_limit_check;
            pane.last_limit_check = now;
            let had_new_output = pane.last_output > prev_check || pane.output_seq != pane.last_limit_scan_seq;
            if need_agy_plan
                && agy_plan.is_none()
                && pane.tracker.agent == Some(AgentKind::Antigravity)
                && had_new_output
            {
                let wide_tail = pane.screen_tail(60);
                agy_plan = profiles::detect_agy_plan(&wide_tail);
            }
            let ignore_limit = if supports_prof {
                if let Some(until) = pane.limit_ignore_until {
                    if now < until {
                        wake_at(until.saturating_duration_since(now));
                        true
                    } else {
                        pane.limit_ignore_until = None;
                        false
                    }
                } else {
                    false
                }
            } else {
                true
            };
            let need_limit = supports_prof && !ignore_limit && pane.output_seq != pane.last_limit_scan_seq;
            let check_trust = (!pane.tracker.hooks_active || pane.tracker.agent == Some(AgentKind::Codex))
                && (had_new_output || pane.last_trust_sig.is_some());
            if !need_limit && !check_trust {
                continue;
            }
            let tail = pane.screen_tail(24);
            if need_limit {
                pane.last_limit_scan_seq = pane.output_seq;
                if pane.limit_wait_new_turn {
                    // Resumed/replaying/dismissed session: absorb any historical rate-limit
                    // text as baseline without firing a notice until a new turn runs.
                    pane.snapshot_historical_limits_from(&tail);
                } else if let Some(hit) = profiles::detect_rate_limit(&tail) {
                    let current_count = profiles::count_rate_limit_lines(&tail);
                    let norm = crate::pane::normalize_limit_sig(&hit.reason);
                    if !pane.is_limit_suppressed(&hit, current_count)
                        && pane.last_limit_sig.as_deref() != Some(norm.as_str())
                    {
                        pane.last_limit_sig = Some(norm);
                        detected.push((pane.id, hit));
                    }
                } else {
                    pane.last_limit_sig = None;
                    // Only drop historical suppression once the old rate-limit text has
                    // completely left the entire 24-line tail (never wipe it just because a
                    // resize or spinner briefly pushed it past the bottom 10 lines).
                    if pane.rate_limit.is_none()
                        && profiles::collect_rate_limit_lines(&tail).is_empty()
                    {
                        pane.pre_turn_limit_count = 0;
                        pane.dismissed_limit_sigs.clear();
                        pane.dismissed_limit_patterns.clear();
                    }
                }
            }
            if check_trust {
                let auto_trusting = self
                    .active_automation_runs
                    .values()
                    .any(|r| r.live_pane == Some(pane.id) && r.auto_approve);
                if !auto_trusting
                    && let Some(msg) = profiles::detect_trust_prompt(&tail)
                {
                    if pane.last_trust_sig.as_deref() != Some(msg) {
                        pane.last_trust_sig = Some(msg.into());
                        trust_detected.push((pane.id, msg));
                    }
                } else {
                    pane.last_trust_sig = None;
                }
            }
        }
        if let Some(plan) = agy_plan
            && let Some(p) = profiles.iter().find(|p| p.agent == AgentKind::Antigravity)
        {
            self.profiles_rt.entry(p.id.clone()).or_default().live_plan_type = Some(plan);
        }
        for (pane_id, hit) in detected {
            self.handle_rate_limit(ctx, pane_id, hit);
        }
        let mut any_trust = false;
        for (pane_id, msg) in trust_detected {
            if let Some(pane) = self.panes.get_mut(&pane_id)
                && pane.tracker.apply(tc_core::status::Event::Notify { message: Some(msg.into()) }, now)
            {
                any_trust = true;
            }
        }
        if any_trust {
            self.push_companion_now();
        }

        // 3. Background real token usage scan across every profile's config dir (bounded to 1 in-flight).
        // Adaptive cadence: 12s while agents are actively running or usage views/mobile are open,
        // relaxing to 60s while completely idle (plus instant event-driven refresh on turn finish
        // and popover open, backed by per-file mtime caching for sub-millisecond incremental scans).
        let any_agent_busy = self.panes.values().any(|p| {
            p.is_live()
                && p.tracker.agent.is_some()
                && matches!(p.tracker.status, Status::Running | Status::NeedsInput)
        });
        let any_profile_limited = self
            .profiles_rt
            .values()
            .any(|rt| matches!(rt.state, ProfileState::RateLimited | ProfileState::Cooldown));
        let usage_interval = if any_agent_busy
            || any_profile_limited
            || self.monitor_popover
            || matches!(self.view, View::Profiles | View::Monitor)
            || companion_active
        {
            Duration::from_secs(12)
        } else {
            Duration::from_secs(60)
        };
        if !self.usage_scan_running && self.usage_scan_at.is_none_or(|t| now.duration_since(t) >= usage_interval) {
            self.usage_scan_at = Some(now);
            self.usage_scan_running = true;
            let home = paths::home_dir();
            let data = paths::data_dir().to_path_buf();
            let tx = self.app_tx.clone();
            let ctx = ctx.clone();
            let presets = self.settings.presets();
            let agy_program = presets
                .iter()
                .find(|pr| pr.agent == Some(AgentKind::Antigravity))
                .and_then(|pr| tc_chat::split_command_line(&pr.command))
                .map(|(prog, _)| prog)
                .unwrap_or_else(|| "agy".to_string());
            let base_env: Vec<(String, String)> = self.base_env.clone();
            let lsp_path = self.lsp.path_env.clone();
            struct UsageScanTarget {
                id: String,
                agent: AgentKind,
                root: std::path::PathBuf,
                env: Vec<(String, String)>,
                unset: Vec<String>,
            }
            let scan_list: Vec<UsageScanTarget> = profiles
                .iter()
                .map(|p| {
                    let mut penv = base_env.clone();
                    let mut punset: Vec<String> = Vec::new();
                    if p.agent == AgentKind::Antigravity {
                        let extra = profiles::profile_env(p, &home, &data);
                        for k in profiles::profile_unset_env(p) {
                            if !extra.contains_key(k) {
                                penv.retain(|(ek, _)| ek != k);
                                punset.push(k.to_string());
                            }
                        }
                        for (k, v) in extra {
                            penv.retain(|(ek, _)| ek != &k);
                            penv.push((k, v));
                        }
                    }
                    UsageScanTarget {
                        id: p.id.clone(),
                        agent: p.agent,
                        root: profiles::resolved_config_dir(p, &home, &data),
                        env: penv,
                        unset: punset,
                    }
                })
                .collect();
            self.rt.spawn_blocking(move || {
                // Ensure `agy usage --json` sees the user's login-shell PATH even when TernaryCode
                // was launched from Finder/Dock before `lsp.path_env` settled.
                let has_agy = scan_list.iter().any(|it| it.agent == AgentKind::Antigravity);
                let agy_path: Option<String> = if has_agy {
                    let caller = lsp_path
                        .as_deref()
                        .map(|p| p.to_string_lossy().into_owned())
                        .or_else(|| {
                            Some(tc_lsp::servers::user_path().to_string_lossy().into_owned())
                        });
                    Some(tc_chat::merge_user_path(caller.as_deref()))
                } else {
                    None
                };
                // Deduplicate identical `(agent, canonical_root)` folders inside the background thread.
                let mut cache: std::collections::HashMap<(AgentKind, std::path::PathBuf), tc_agent::sessions::ProfileUsageReport> =
                    std::collections::HashMap::new();
                let mut results = Vec::with_capacity(scan_list.len());
                for item in scan_list {
                    let UsageScanTarget { id, agent, root, mut env, unset: punset } = item;
                    if agent == AgentKind::Antigravity
                        && let Some(ref p) = agy_path
                    {
                        env.retain(|(k, _)| !k.eq_ignore_ascii_case("PATH"));
                        env.push(("PATH".into(), p.clone()));
                    }
                    let penv = env;
                    let key = (agent, paths::canonical(&root));
                    let usage = cache
                        .entry(key)
                        .or_insert_with(|| {
                            let mut rep = tc_agent::sessions::profile_usage(agent, &root);
                            if agent == AgentKind::Antigravity && rep.signed_in != Some(false) {
                                let lock = AGY_QUOTA_CACHE.get_or_init(|| Mutex::new(None));
                                let cached = lock.lock().ok().and_then(|g| g.clone());
                                let fresh_snap = match cached {
                                    Some((at, snap)) if at.elapsed() < Duration::from_secs(45) => Some(snap),
                                    prev => match tc_agent::sessions::fetch_agy_usage_live(&agy_program, &penv, &punset) {
                                        Ok(snap) => {
                                            if let Ok(mut g) = lock.lock() {
                                                *g = Some((Instant::now(), snap.clone()));
                                            }
                                            Some(snap)
                                        }
                                        Err(_) => prev
                                            .filter(|(at, _)| at.elapsed() < Duration::from_secs(600))
                                            .map(|(_, s)| s),
                                    },
                                };
                                if let Some(snap) = fresh_snap {
                                    tc_agent::sessions::apply_agy_quota(&mut rep, &snap);
                                }
                            }
                            rep
                        })
                        .clone();
                    results.push((id, usage));
                }
                let _ = tx.send(AppMsg::ProfileUsages(results));
                ctx.request_repaint();
            });
        }

        // 4. Refresh per-project agent session history off-thread so sessions created inside or
        // outside TernaryCode (external terminals, `agy`, `claude`, `codex`, `gemini`) stay synced:
        // active project every 15 s (immediate on first tick), expanded projects every 45 s.
        if self.sessions_running.len() < 3 {
            let active_id = self.active;
            let slots = 3usize.saturating_sub(self.sessions_running.len());
            let mut to_scan: Vec<(ProjectId, std::path::PathBuf)> = Vec::new();
            if let Some(aid) = active_id
                && !self.sessions_running.contains(&aid)
                && self.sessions_scan_at.get(&aid).is_none_or(|t| now.duration_since(*t) >= Duration::from_secs(15))
                && let Some(p) = self.project(aid)
            {
                to_scan.push((aid, p.path.clone()));
            }
            if to_scan.len() < slots {
                let remaining = slots - to_scan.len();
                to_scan.extend(
                    self.projects
                        .iter()
                        .filter(|p| {
                            Some(p.id) != active_id
                                && !p.is_worktree()
                                && p.sessions_expanded
                                && !self.sessions_running.contains(&p.id)
                        })
                        .filter(|p| self.sessions_scan_at.get(&p.id).is_none_or(|t| now.duration_since(*t) >= Duration::from_secs(45)))
                        .take(remaining)
                        .map(|p| (p.id, p.path.clone())),
                );
            }
            for (pid, path) in to_scan {
                self.refresh_project_sessions(pid, path);
            }
        }

        // 5. Publish live snapshot to connected Mobile Companion clients (throttled ~350 ms).
        // When no mobile client is connected, skip JSON serialization completely (0% idle CPU)
        // and mark dirty so the next connecting phone gets an immediate on-demand sync.
        if let Some(c) = &self.companion {
            if c.has_active_clients() {
                let elapsed = now.duration_since(self.companion_last_push);
                if elapsed >= Duration::from_millis(350) {
                    self.companion_last_push = now;
                    let snap = self.build_companion_snapshot();
                    if let Some(c) = &self.companion {
                        c.publish(&snap);
                    }
                } else if self.panes.values().any(|p| p.last_output > self.companion_last_push) {
                    wake_at(Duration::from_millis(350) - elapsed);
                }
            } else {
                c.mark_dirty();
            }
        }

        if let Some(d) = next_wake {
            ctx.request_repaint_after(d);
        }
    }

    /// Drops cached Run Agent session listings for `project_id`'s path so reopening Run Agent
    /// immediately reflects newly created or renamed sessions.
    pub fn invalidate_project_session_cache(&mut self, project_id: ProjectId) {
        if let Some(path) = self.project(project_id).map(|p| p.path.clone()) {
            self.session_lists.retain(|(_, p), _| p != &path);
        }
    }

    /// Triggers an off-thread `refresh_project_sessions` for `project_id` if no scan is in flight
    /// and the previous scan is older than `min_age`.
    pub fn request_project_sessions_refresh(&mut self, project_id: ProjectId, min_age: Duration) {
        if self.sessions_running.contains(&project_id) {
            return;
        }
        let stale = self
            .sessions_scan_at
            .get(&project_id)
            .is_none_or(|t| t.elapsed() >= min_age);
        if stale && let Some(path) = self.project(project_id).map(|p| p.path.clone()) {
            self.refresh_project_sessions(project_id, path);
        }
    }

    /// Scans historical sessions for `project` across both default roots and every configured
    /// profile's isolated auth/config folder so Command Palette, Companion, and project views
    /// stay synced with disk sessions isolated per project path.
    pub fn refresh_project_sessions(&mut self, project_id: ProjectId, project_path: std::path::PathBuf) {
        if !self.sessions_running.insert(project_id) {
            return;
        }
        self.sessions_scan_at.insert(project_id, Instant::now());
        let profiles = self.effective_profiles();
        let home = paths::home_dir();
        let data = paths::data_dir().to_path_buf();
        let tx = self.app_tx.clone();
        let ctx = self.ctx.clone();
        let agent_home_override = std::env::var_os("TERNARYCODE_AGENT_HOME").filter(|_| cfg!(debug_assertions));

        self.rt.spawn_blocking(move || {
            let mut items: Vec<ProjectSessionItem> = Vec::new();
            let mut seen: HashSet<(AgentKind, String)> = HashSet::new();

            // Scan default roots first (preserving E2E `TERNARYCODE_AGENT_HOME` override).
            let default_roots = match &agent_home_override {
                Some(h) => tc_agent::sessions::Roots::under(Path::new(h)),
                None => tc_agent::sessions::Roots::from_env(&home),
            };
            for agent in [AgentKind::Claude, AgentKind::Codex, AgentKind::Antigravity, AgentKind::Gemini] {
                let default_prof = if profiles::supports_profile(agent) {
                    profiles
                        .iter()
                        .find(|p| p.agent == agent && p.use_default_auth && !profiles::has_custom_config_dir(p))
                        .map(|p| p.id.clone())
                } else {
                    None
                };
                for s in tc_agent::sessions::list(agent, &project_path, &default_roots, 8) {
                    if seen.insert((agent, s.id.clone())) {
                        items.push(ProjectSessionItem {
                            id: s.id,
                            title: s.title,
                            agent,
                            profile_id: default_prof.clone(),
                            status: Status::Idle,
                            updated: s.updated,
                            branch: s.branch,
                            live_pane: None,
                        });
                    }
                }
            }

            // Scan every isolated multi-account profile config folder.
            for prof in &profiles {
                if prof.use_default_auth && !profiles::has_custom_config_dir(prof) {
                    continue;
                }
                if !profiles::supports_multi_profile(prof.agent) || !tc_agent::sessions::listable(prof.agent) {
                    continue;
                }
                let dir = profiles::resolved_config_dir(prof, &home, &data);
                let roots = tc_agent::sessions::Roots {
                    claude: dir.clone(),
                    codex: dir.clone(),
                    gemini: dir.clone(),
                    antigravity: dir,
                };
                for s in tc_agent::sessions::list(prof.agent, &project_path, &roots, 8) {
                    if seen.insert((prof.agent, s.id.clone())) {
                        items.push(ProjectSessionItem {
                            id: s.id,
                            title: s.title,
                            agent: prof.agent,
                            profile_id: Some(prof.id.clone()),
                            status: Status::Idle,
                            updated: s.updated,
                            branch: s.branch,
                            live_pane: None,
                        });
                    }
                }
            }

            items.sort_by_key(|s| std::cmp::Reverse(s.updated));
            items.truncate(20);
            let _ = tx.send(AppMsg::ProjectSessions(project_id, items));
            ctx.request_repaint();
        });
    }

    /// Count of sessions (live agent panes + cached disk sessions) for a collapsed project row.
    pub fn project_sessions_count(&self, proj: &crate::project::Project) -> usize {
        let panes = proj.panes();
        let mut live_count = 0usize;
        for &pane_id in &panes {
            if let Some(pane) = self.panes.get(&pane_id)
                && pane.is_live()
                && pane.tracker.agent.is_some()
            {
                live_count += 1;
            }
        }
        let disk_count = self.project_sessions.get(&proj.id).map_or(0, |disk| {
            disk.iter()
                .filter(|item| {
                    !panes.iter().any(|pid| {
                        self.panes.get(pid).is_some_and(|p| {
                            p.is_live()
                                && p.tracker.agent == Some(item.agent)
                                && p.agent_session.as_deref() == Some(item.id.as_str())
                        })
                    })
                })
                .count()
        });
        live_count + disk_count
    }

    /// Merged live panes + historical disk sessions for `project_id`, newest / live first.
    pub fn merged_project_sessions(&self, project_id: ProjectId) -> Vec<ProjectSessionItem> {
        let mut out: Vec<ProjectSessionItem> = Vec::new();
        let mut live_ids: HashSet<(AgentKind, String)> = HashSet::new();
        let profiles = self.effective_profiles();
        if let Some(proj) = self.project(project_id) {
            let branch = proj.git.as_ref().map(|g| g.branch.clone());
            for pane_id in proj.panes() {
                let Some(pane) = self.panes.get(&pane_id) else { continue };
                if !pane.is_live() {
                    continue;
                }
                let Some(agent) = pane.tracker.agent else { continue };
                let sid = pane.agent_session.clone().unwrap_or_else(|| format!("pane-{pane_id}"));
                live_ids.insert((agent, sid.clone()));
                let title = pane
                    .title
                    .clone()
                    .or_else(|| pane.conversation_name().map(str::to_string))
                    .or_else(|| pane.program_title.clone())
                    .unwrap_or_else(|| pane.label());
                out.push(ProjectSessionItem {
                    id: sid,
                    title,
                    agent,
                    profile_id: profiles::supports_profile(agent)
                        .then(|| self.resolved_pane_profile_id(pane, agent, &profiles))
                        .flatten(),
                    status: pane.tracker.status,
                    updated: SystemTime::now(),
                    branch: branch.clone(),
                    live_pane: Some(pane_id),
                });
            }
        }
        if let Some(disk) = self.project_sessions.get(&project_id) {
            for item in disk {
                if !live_ids.contains(&(item.agent, item.id.clone())) {
                    out.push(item.clone());
                }
            }
        }
        out
    }

    /// Collects secret values from configured profiles for redaction before writing handoff files
    /// or streaming pane tails to Mobile Companions.
    fn known_profile_secrets(&self) -> Vec<String> {
        let mut secrets = Vec::new();
        for p in self.effective_profiles() {
            if let Some(k) = p.api_key.filter(|k| k.len() >= 8) {
                secrets.push(k);
            }
            for (k, v) in p.extra_env {
                let ku = k.to_ascii_uppercase();
                if v.len() >= 8
                    && (ku.contains("KEY") || ku.contains("TOKEN") || ku.contains("SECRET") || ku.contains("PASS") || ku.contains("AUTH"))
                {
                    secrets.push(v);
                }
            }
        }
        secrets
    }

    /// Handles a newly detected rate-limit pause on `pane_id`.
    pub fn handle_rate_limit(&mut self, ctx: &egui::Context, pane_id: PaneId, hit: RateLimitHit) {
        let now = Instant::now();
        let profiles = self.effective_profiles();
        let Some((project_id, agent, from_profile, session_id)) = self.panes.get(&pane_id).and_then(|p| {
            let agent = p.tracker.agent.or(p.last_agent)?;
            if !profiles::supports_profile(agent) {
                return None;
            }
            let prof = self.resolved_pane_profile_id(p, agent, &profiles)?;
            Some((p.project, agent, prof, p.agent_session.clone()))
        }) else {
            return;
        };

        let cooldown = hit
            .retry_after
            .unwrap_or_else(|| Duration::from_secs(u64::from(self.settings.failover.default_cooldown_mins) * 60));
        let reset_at = now + cooldown;

        let rt = self.profiles_rt.entry(from_profile.clone()).or_default();
        rt.state = ProfileState::RateLimited;
        rt.reset_at = Some(reset_at);
        rt.reset_reason = Some(hit.reason.clone());
        rt.rate_limited_at_unix = Some(profiles::now_unix_secs());

        self.push_agent_log(
            LogLevel::Warn,
            Some(project_id),
            Some(pane_id),
            Some(from_profile.clone()),
            format!("Rate limit detected on {from_profile}: {}", hit.reason),
        );

        if self.settings.failover.mode == FailoverMode::Auto
            && let Some(next) = profiles::pick_failover_profile(
                &profiles,
                &self.profiles_rt,
                &from_profile,
                agent,
                &self.settings.failover,
                now,
            )
        {
            let next_id = next.id.clone();
            if let Some(pane) = self.panes.get_mut(&pane_id) {
                pane.rate_limit = Some(RateLimitBanner {
                    from_profile: from_profile.clone(),
                    agent,
                    reason: hit.reason.clone(),
                    reset_at,
                    created_at: now,
                    session_id,
                    auto_switched_to: Some(next_id.clone()),
                });
            }
            self.switch_pane_profile_and_resume(ctx, pane_id, &next_id, true);
            return;
        }

        // Manual Resume mode (or no healthy fallback profile left): pause cleanly with inline banner
        // and force NeedsInput even when hooks are active so desktop & mobile alerts fire.
        if let Some(pane) = self.panes.get_mut(&pane_id) {
            pane.rate_limit_dismissed = false;
            pane.rate_limit = Some(RateLimitBanner {
                from_profile: from_profile.clone(),
                agent,
                reason: hit.reason.clone(),
                reset_at,
                created_at: now,
                session_id,
                auto_switched_to: None,
            });
            let _ = pane.tracker.apply(
                tc_core::status::Event::RateLimited {
                    message: Some(format!("{from_profile} hit usage limit")),
                },
                now,
            );
        }
        // Only show a floating toast when the pane is not already in front of the user (avoid
        // stacking a pushy toast over the inline banner they already see).
        if self.command_pane() != Some(pane_id) {
            self.toast_with(
                ToastKind::Warn,
                tf("{} hit its usage limit. Choose another account to resume.", &[&from_profile]),
                Some((t("Accounts").into(), Action::OpenProfiles)),
            );
        }
        self.push_companion_now();
    }

    /// Switches `pane_id` to `target_profile_id`, copies session history or writes a context
    /// handoff file, interrupts any stalled run, and resumes execution from the stopping point.
    pub fn switch_pane_profile_and_resume(
        &mut self,
        ctx: &egui::Context,
        pane_id: PaneId,
        target_profile_id: &str,
        auto: bool,
    ) {
        let Some(target) = self.profile_by_id(target_profile_id).filter(|p| p.enabled) else {
            self.toast_err(tf("Profile {} not found or disabled.", &[target_profile_id]));
            return;
        };
        let is_chat = self.pane_mode(pane_id) == tc_core::model::PaneMode::Chat;
        if !is_chat {
            self.wake(ctx, pane_id);
        }
        let profiles = self.effective_profiles();
        let Some((project_id, pane_cwd, from_profile_id, from_agent, session_id, task, tail, running)) =
            self.panes.get(&pane_id).map(|p| {
                let cwd = if !p.cwd.as_os_str().is_empty() {
                    p.cwd.clone()
                } else {
                    self.project(p.project).map(|pr| pr.path.clone()).unwrap_or_default()
                };
                let from_agent = p.tracker.agent.or(p.last_agent).unwrap_or(target.agent);
                let from_id = self
                    .resolved_pane_profile_id(p, from_agent, &profiles)
                    .unwrap_or_else(|| from_agent.slug().to_string());
                let sid = self
                    .chats
                    .get(&pane_id)
                    .and_then(|c| c.session_id.clone())
                    .or_else(|| p.agent_session.clone())
                    .or_else(|| p.rate_limit.as_ref().and_then(|b| b.session_id.clone()));
                (
                    p.project,
                    cwd,
                    from_id,
                    from_agent,
                    sid,
                    p.task.clone(),
                    p.screen_tail(50),
                    !matches!(p.tracker.fg, tc_core::status::Foreground::Shell),
                )
            })
        else {
            return;
        };

        let home = paths::home_dir();
        let data = paths::data_dir();
        let to_root = profiles::resolved_config_dir(&target, &home, data);

        // If switching between two accounts of the same provider (e.g. claude1 -> claude2), copy
        // the session file across isolated config roots so native `--resume <id>` keeps full history.
        let mut copied_session = false;
        if let Some(sid) = session_id.as_deref()
            && from_agent == target.agent
        {
            let from_root = self
                .profile_by_id(&from_profile_id)
                .map(|p| profiles::resolved_config_dir(&p, &home, data))
                .unwrap_or_else(|| {
                    let default_roots = tc_agent::sessions::Roots::from_env(&home);
                    match from_agent {
                        AgentKind::Claude => default_roots.claude,
                        AgentKind::Codex => default_roots.codex,
                        AgentKind::Antigravity => default_roots.antigravity,
                        AgentKind::Gemini => default_roots.gemini,
                        _ => to_root.clone(),
                    }
                });
            copied_session = tc_agent::sessions::copy_session_between_roots(
                target.agent,
                &pane_cwd,
                &from_root,
                &to_root,
                sid,
            );
        }

        let preset = self.preset_for_agent(target.agent);

        // Pure Chat UI panes switch accounts in-place by stopping the current structured driver,
        // migrating the session file across isolated roots when same-provider, and reconnecting.
        if is_chat {
            let same_agent = from_agent == target.agent;
            let keep_sid = same_agent && copied_session;
            let now = Instant::now();
            if let Some(pane) = self.panes.get_mut(&pane_id) {
                pane.active_profile = Some(target.id.clone());
                pane.preset = Some(preset.id.clone());
                pane.last_agent = Some(target.agent);
                pane.tracker.agent = Some(target.agent);
                if auto {
                    if let Some(banner) = &mut pane.rate_limit {
                        banner.auto_switched_to = Some(target.id.clone());
                    }
                } else {
                    pane.rate_limit = None;
                }
                pane.rate_limit_dismissed = false;
                pane.limit_ignore_until = Some(now + Duration::from_secs(6));
                if !keep_sid {
                    pane.agent_session = None;
                }
            }
            if let Some(proj) = self.project_mut(project_id) {
                proj.active_profile = Some(target.id.clone());
            }
            if same_agent {
                if let Some(chat) = self.chats.get_mut(&pane_id) {
                    chat.stop_driver();
                    if !keep_sid {
                        chat.session_id = None;
                    }
                    chat.last_error = None;
                    chat.push_system(
                        if keep_sid {
                            format!("Switched account to {} (session preserved)", target.id)
                        } else {
                            format!("Switched account to {}", target.id)
                        },
                        false,
                    );
                }
            } else {
                if let Some(old) = self.chats.get_mut(&pane_id) {
                    old.stop_driver();
                }
                let mut fresh = crate::chat::ChatSession::new(target.agent, None, None);
                fresh.push_system(
                    format!("Switched to {} ({})", target.agent.label(), target.id),
                    false,
                );
                self.chats.insert(pane_id, fresh);
            }
            self.ensure_chat_driver(pane_id);
            let msg = if auto {
                format!("Auto-switched to {}", target.id)
            } else {
                format!("Switched account to {}", target.id)
            };
            self.push_agent_log(
                LogLevel::Failover,
                Some(project_id),
                Some(pane_id),
                Some(target.id.clone()),
                msg.clone(),
            );
            self.toast_ok(msg);
            self.mark_dirty();
            self.push_companion_now();
            return;
        }

        let native_resume = session_id
            .as_deref()
            .filter(|_| from_agent == target.agent && copied_session)
            .and_then(|sid| tc_agent::sessions::resume_command(target.agent, &preset.command, sid));

        // Write a redacted handoff summary only when native same-provider resume is unavailable.
        let base_cmd = if let Some(rc) = native_resume {
            rc
        } else {
            let secrets = self.known_profile_secrets();
            let safe_tail = profiles::redact_secrets(&tail, &secrets);
            let safe_task = task.as_deref().map(|s| profiles::redact_secrets(s, &secrets));
            if let Some(handoff) = profiles::write_handoff_context(data, pane_id, &from_profile_id, safe_task.as_deref(), &safe_tail) {
                let prompt = format!(
                    "Continue the interrupted task from {} (handoff context saved at {})",
                    from_profile_id,
                    handoff.display()
                );
                #[cfg(windows)]
                let q = crate::platform::shell_quote(&prompt);
                #[cfg(not(windows))]
                let q = integrate::shell_quote(&prompt);
                match target.agent {
                    AgentKind::Claude | AgentKind::Codex | AgentKind::Gemini => format!("{} {q}", preset.command.trim()),
                    AgentKind::Antigravity => format!("{} -i {q}", preset.command.trim()),
                    _ => preset.command.clone(),
                }
            } else {
                preset.command.clone()
            }
        };

        let typed = self.launch_command_for_profile(&preset, &base_cmd, Some(&target));

        let now = Instant::now();
        if let Some(pane) = self.panes.get_mut(&pane_id) {
            if running {
                // Cleanly interrupt the paused/rate-limited CLI so the shell takes the failover launch.
                pane.input(vec![0x03, 0x03, b'\r']);
                pane.last_output = now;
            }
            pane.active_profile = Some(target.id.clone());
            pane.preset = Some(preset.id.clone());
            pane.rate_limit_dismissed = false;
            // Snapshot stale 429 output currently on screen and hold scanning for 6s so replayed
            // or pre-switch limit text never cascades onto the newly switched account.
            pane.snapshot_historical_limits();
            pane.limit_ignore_until = Some(now + Duration::from_secs(6));
            if copied_session {
                pane.limit_wait_new_turn = true;
            } else {
                pane.agent_session = None;
                pane.last_agent = Some(target.agent);
                pane.turn_started_output_seq = pane.output_seq;
                pane.limit_wait_new_turn = false;
            }
            if !auto {
                pane.rate_limit = None;
            }
            if pane.tracker.status == Status::NeedsInput {
                pane.tracker.dismiss_notice(now);
            }
            pane.type_command(typed);
        }
        if let Some(proj) = self.project_mut(project_id) {
            proj.active_profile = Some(target.id.clone());
        }

        let msg = if auto {
            tf("{} hit limit → auto-resumed on {}", &[&from_profile_id, &target.id])
        } else {
            tf("Switched to {} and resumed session.", &[&target.id])
        };
        self.push_agent_log(
            LogLevel::Failover,
            Some(project_id),
            Some(pane_id),
            Some(target.id.clone()),
            msg.clone(),
        );
        if auto {
            self.toast_with(ToastKind::Ok, msg, Some((t("Show").into(), Action::FocusPane(pane_id))));
        } else {
            self.toast_with(ToastKind::Ok, msg, None);
            self.ensure_terminals_visible();
            self.focus_pane(pane_id);
        }
        self.push_companion_now();
    }

    /// Resumes a session directly from the project-nested sidebar tree (or Mobile Companion) in
    /// one click without a pre-launch modal.
    pub fn resume_project_session(
        &mut self,
        ctx: &egui::Context,
        project: ProjectId,
        agent: AgentKind,
        session_id: String,
        profile_id: Option<String>,
    ) {
        if self.project(project).is_none() || session_id.starts_with("pane-") {
            return;
        }
        // Focus live pane immediately if already open.
        if let Some(live) = self
            .panes
            .values()
            .find(|p| p.is_live() && p.project == project && p.tracker.agent == Some(agent) && p.agent_session.as_deref() == Some(session_id.as_str()))
            .map(|p| p.id)
        {
            self.ensure_terminals_visible();
            self.focus_pane(live);
            return;
        }
        self.active = Some(project);
        self.show_focus();
        self.ensure_terminals_visible();
        let valid_profile_id = if profiles::supports_profile(agent) {
            profile_id
                .as_deref()
                .and_then(|id| self.profile_by_id(id))
                .filter(|p| p.enabled && p.agent == agent)
                .map(|p| p.id)
        } else {
            None
        };
        if let Some(prof_id) = &valid_profile_id
            && let Some(p) = self.project_mut(project)
        {
            p.active_profile = Some(prof_id.clone());
        }
        let preset = self.preset_for_agent(agent);
        // A conversation opens in a tab of its own, a new session in the sidebar: never in a
        // shell in use (one whose agent quit included). Only a shell nobody used yet is taken.
        let place = if self.fresh_command_pane().is_some() { 0 } else { 3 };
        // Run Agent keeps offering the place the user picked there.
        let picked = self.last_agent_place;
        self.run_agent_preset_with_profile(ctx, preset, Launch::Session(session_id), Some(place), valid_profile_id);
        self.last_agent_place = picked;
    }

    /// Spawns a new agent (or plain terminal when `agent` is `None`) inside `project` from Mobile Companion.
    pub fn spawn_project_agent(
        &mut self,
        ctx: &egui::Context,
        project: ProjectId,
        agent: Option<AgentKind>,
        profile_id: Option<String>,
    ) {
        if self.project(project).is_none() {
            return;
        }
        self.active = Some(project);
        self.show_focus();
        self.ensure_terminals_visible();
        match agent {
            None => {
                let pane = if let Some(fresh) = self.fresh_command_pane() {
                    self.wake(ctx, fresh);
                    Some(fresh)
                } else {
                    self.new_tab(ctx)
                };
                if let Some(pane) = pane {
                    if let Some(p) = self.panes.get_mut(&pane) {
                        p.remote_opened = true;
                    }
                    self.focus_pane(pane);
                }
            }
            Some(kind) => {
                let valid_profile_id = if profiles::supports_profile(kind) {
                    profile_id
                        .as_deref()
                        .and_then(|id| self.profile_by_id(id))
                        .filter(|p| p.enabled && p.agent == kind)
                        .map(|p| p.id)
                } else {
                    None
                };
                if let Some(prof_id) = &valid_profile_id
                    && let Some(p) = self.project_mut(project)
                {
                    p.active_profile = Some(prof_id.clone());
                }
                let preset = self.preset_for_agent(kind);
                self.run_agent_preset_with_profile(ctx, preset, Launch::New, Some(0), valid_profile_id);
            }
        }
        self.push_companion_now();
    }

    /// Starts a new session directly inside `project` with an optional chosen profile.
    pub fn new_project_session(&mut self, ctx: &egui::Context, project: ProjectId, profile_id: Option<String>) {
        if self.project(project).is_none() {
            return;
        }
        self.active = Some(project);
        self.show_focus();
        self.ensure_terminals_visible();
        let now = Instant::now();
        let all = self.effective_profiles();
        let proj_pref = self.project(project).and_then(|p| p.active_profile.clone());
        let profile = profile_id
            .as_deref()
            .and_then(|id| all.iter().find(|p| p.id == id && p.enabled))
            .or_else(|| {
                proj_pref.as_deref().and_then(|id| {
                    all.iter().find(|p| {
                        p.id == id && p.enabled && self.profiles_rt.get(&p.id).is_none_or(|rt| rt.is_ready(p, now))
                    })
                })
            })
            .or_else(|| {
                all.iter().find(|p| p.enabled && self.profiles_rt.get(&p.id).is_none_or(|rt| rt.is_ready(p, now)))
            })
            .or_else(|| all.iter().find(|p| p.enabled))
            .cloned();
        let agent = profile.as_ref().map(|p| p.agent).unwrap_or(AgentKind::Claude);
        let preset = self.preset_for_agent(agent);
        self.run_agent_preset_with_profile(ctx, preset, Launch::New, Some(0), profile.map(|p| p.id));
    }

    /// Runs an interactive login session inside a terminal pane with `profile_id`'s isolated auth
    /// directory (`CLAUDE_CONFIG_DIR` / `CODEX_HOME` / `AGY_DATA_DIR`).
    pub fn login_profile(&mut self, ctx: &egui::Context, profile_id: &str) {
        let Some(profile) = self.profile_by_id(profile_id) else { return };
        if self.active.is_none() {
            self.toast(t("Add a project first.").into());
            return;
        }
        self.dialog = None;
        self.monitor_popover = false;
        let env = profiles::profile_env(&profile, &paths::home_dir(), paths::data_dir());
        let mut unset = profiles::profile_unset_env(&profile);
        unset.retain(|k| !env.contains_key(*k));
        let cmd = integrate::with_env_and_unset(profiles::login_command(profile.agent), &env, &unset);
        self.show_focus();
        self.ensure_terminals_visible();
        if let Some(pane) = self.new_tab(ctx) {
            if let Some(p) = self.panes.get_mut(&pane) {
                p.active_profile = Some(profile.id.clone());
                p.title = Some(format!("Auth · {}", profile.id));
                p.type_command(cmd);
            }
            self.focus_pane(pane);
        }
    }

    /// Triggers an async connection & auth health check for `profile_id`.
    pub fn test_profile(&mut self, profile_id: String) {
        let Some(profile) = self.profile_by_id(&profile_id) else { return };
        self.profiles_rt.entry(profile_id.clone()).or_default().connection = Some(ConnectionTest::Testing);
        let home = paths::home_dir();
        let data = paths::data_dir().to_path_buf();
        #[cfg(windows)]
        let path_env = crate::cli::pane_path();
        #[cfg(not(windows))]
        let path_env = self.lsp.path_env.clone();
        let tx = self.app_tx.clone();
        let ctx = self.ctx.clone();
        self.rt.spawn_blocking(move || {
            let res = profiles::test_profile_connection(&profile, &home, &data, path_env.as_ref());
            let _ = tx.send(AppMsg::ProfileTest(profile_id, res));
            ctx.request_repaint();
        });
    }

    /// Starts or stops the embedded Mobile Companion server based on `settings.companion.enabled`.
    pub fn sync_companion_server(&mut self) {
        if self.settings.companion.enabled {
            let relay_cfg = if self.settings.companion.relay_enabled {
                let mut mutated = false;
                if self.settings.companion.relay_host_id.trim().is_empty() {
                    self.settings.companion.relay_host_id = crate::companion::random_relay_id();
                    mutated = true;
                }
                if self.settings.companion.relay_secret.trim().is_empty() {
                    self.settings.companion.relay_secret = crate::companion::random_relay_secret();
                    mutated = true;
                }
                if mutated {
                    self.settings_changed();
                }
                Some(crate::companion::RelayConfig {
                    relay_url: self.settings.companion.effective_relay_url().to_string(),
                    host_id: self.settings.companion.relay_host_id.clone(),
                    secret: self.settings.companion.relay_secret.clone(),
                })
            } else {
                None
            };
            if self
                .companion
                .as_ref()
                .is_some_and(|c| c.port != self.settings.companion.port || c.relay_config() != relay_cfg.as_ref())
            {
                self.companion = None;
            }
            if self.companion.is_none() {
                match CompanionHandle::start(
                    self.rt.handle(),
                    self.settings.companion.port,
                    &self.settings.companion.devices,
                    relay_cfg,
                    self.app_tx.clone(),
                    self.ctx.clone(),
                ) {
                    Ok(handle) => {
                        self.companion = Some(handle);
                        self.push_companion_now();
                    }
                    Err(e) => {
                        self.settings.companion.enabled = false;
                        self.settings.companion.relay_enabled = false;
                        self.settings_changed();
                        self.toast_err(e);
                    }
                }
            } else if let Some(c) = &self.companion {
                c.sync_devices(&self.settings.companion.devices);
            }
        } else {
            self.companion = None;
            if self.settings.companion.normalize() {
                self.settings_changed();
            }
        }
    }

    /// Clears a profile's rate-limit / cooldown state and all associated pane banners (e.g. after
    /// logging into a different account, finishing a real turn on the profile, receiving a fresh
    /// sub-100% quota report, or manual reset). Remembers old error signatures and holds scanning
    /// briefly so stale scrollback never re-triggers the cleared limit.
    pub fn clear_profile_rate_limit(&mut self, profile_id: &str, now: Instant) {
        if let Some(rt) = self.profiles_rt.get_mut(profile_id) {
            rt.reset_at = None;
            rt.reset_reason = None;
            rt.rate_limited_at_unix = None;
            if matches!(rt.state, ProfileState::RateLimited | ProfileState::Cooldown) {
                rt.state = ProfileState::Idle;
            }
        }
        let profiles = self.effective_profiles();
        let pane_ids: Vec<PaneId> = self.panes.keys().copied().collect();
        for pid in pane_ids {
            let matches_prof = self.panes.get(&pid).is_some_and(|p| {
                p.rate_limit.as_ref().is_some_and(|b| b.from_profile == profile_id)
                    || p.active_profile.as_deref() == Some(profile_id)
                    || p.tracker
                        .agent
                        .or(p.last_agent)
                        .and_then(|a| self.resolved_pane_profile_id(p, a, &profiles))
                        .as_deref()
                        == Some(profile_id)
            });
            if matches_prof && let Some(pane) = self.panes.get_mut(&pid) {
                if let Some(banner) = pane.rate_limit.take() {
                    pane.remember_dismissed_limit(banner.reason);
                }
                if let Some(sig) = pane.last_limit_sig.clone() {
                    pane.remember_dismissed_limit(sig);
                }
                pane.snapshot_historical_limits();
                pane.limit_wait_new_turn = true;
                pane.rate_limit_dismissed = false;
                pane.limit_ignore_until = Some(now + Duration::from_secs(6));
                if pane.tracker.status == Status::NeedsInput {
                    pane.tracker.dismiss_notice(now);
                    self.notified.insert(pid, pane.tracker.ask);
                }
            }
        }
        self.push_companion_now();
    }

    /// Dismisses the active rate-limit notice on `pane_id`. If no other pane is still paused on the
    /// same profile, also clears the profile's rate-limit cooldown so fallback buttons and mobile
    /// badges stop nagging after the user has dismissed or relogged in.
    pub fn dismiss_pane_rate_limit(&mut self, pane_id: PaneId, now: Instant) {
        let profiles = self.effective_profiles();
        let resolved_prof = self.panes.get(&pane_id).and_then(|p| {
            p.rate_limit
                .as_ref()
                .map(|b| b.from_profile.clone())
                .or_else(|| p.active_profile.clone())
                .or_else(|| {
                    p.tracker
                        .agent
                        .or(p.last_agent)
                        .and_then(|a| self.resolved_pane_profile_id(p, a, &profiles))
                })
        });
        if let Some(p) = self.panes.get_mut(&pane_id) {
            if let Some(banner) = p.rate_limit.take() {
                p.remember_dismissed_limit(banner.reason);
            }
            if let Some(sig) = p.last_limit_sig.clone() {
                p.remember_dismissed_limit(sig);
            }
            p.snapshot_historical_limits();
            p.limit_wait_new_turn = true;
            p.rate_limit_dismissed = true;
            p.limit_ignore_until = Some(now + Duration::from_secs(6));
            p.tracker.dismiss_notice(now);
            self.notified.insert(pane_id, p.tracker.ask);
        }
        if let Some(prof_id) = resolved_prof {
            let other_limited = self.panes.iter().any(|(&id, p)| {
                id != pane_id
                    && p.rate_limit
                        .as_ref()
                        .is_some_and(|b| b.auto_switched_to.is_none() && b.from_profile == prof_id)
            });
            if !other_limited && let Some(rt) = self.profiles_rt.get_mut(&prof_id) {
                rt.reset_at = None;
                rt.reset_reason = None;
                rt.rate_limited_at_unix = None;
                if matches!(rt.state, ProfileState::RateLimited | ProfileState::Cooldown) {
                    rt.state = ProfileState::Idle;
                }
            }
        }
        self.push_companion_now();
    }

    /// Triggers an immediate off-thread usage scan (debounced to >= 2s) after an agent finishes
    /// a turn or when the user opens the Accounts & usage popover.
    pub fn request_usage_refresh(&mut self, now: Instant) {
        if self.usage_scan_at.is_none_or(|t| now.duration_since(t) >= Duration::from_secs(2)) {
            self.usage_scan_at = None;
        }
    }

    pub fn push_companion_now(&mut self) {
        if let Some(c) = &self.companion {
            if c.has_active_clients() {
                let snap = self.build_companion_snapshot();
                if let Some(c) = &self.companion {
                    c.publish(&snap);
                }
                self.companion_last_push = Instant::now();
            } else {
                c.mark_dirty();
            }
        }
    }

    /// Handles a remote command sent from a paired smartphone via the Mobile Companion API.
    pub fn handle_companion_cmd(&mut self, ctx: &egui::Context, cmd: CompanionCmd) {
        match cmd {
            CompanionCmd::SendInput { pane, text, enter } => {
                if self.pane_mode(pane) == tc_core::model::PaneMode::Chat {
                    if let Some(p) = self.panes.get_mut(&pane) {
                        p.remote_opened = true;
                    }
                    let clean = text.replace("\r\n", "\n");
                    let clean = if enter { clean.trim_end_matches(['\r', '\n']) } else { clean.as_str() };
                    if !clean.is_empty() {
                        self.send_prompt_to_pane(ctx, pane, clean, enter);
                    }
                    self.push_companion_now();
                    return;
                }
                self.wake(ctx, pane);
                if let Some(p) = self.panes.get_mut(&pane) {
                    p.remote_opened = true;
                    let normalized = text.replace("\r\n", "\n");
                    let clean = if enter && !normalized.is_empty() {
                        normalized.trim_end_matches(['\r', '\n'])
                    } else {
                        normalized.as_str()
                    };
                    if enter && !clean.is_empty() {
                        // Write text and Enter in separate PTY writes separated by a brief pause so
                        // modern TUI paste-burst detectors (Codex CLI, Claude Code, OpenCode, etc.)
                        // treat `\r` as Submit instead of inserting a pasted newline.
                        p.input(clean.as_bytes().to_vec());
                        let tx = self.app_tx.clone();
                        let repaint = ctx.clone();
                        self.rt.spawn(async move {
                            tokio::time::sleep(Duration::from_millis(220)).await;
                            let _ = tx.send(AppMsg::Companion(CompanionCmd::SendInput {
                                pane,
                                text: String::new(),
                                enter: true,
                            }));
                            repaint.request_repaint();
                        });
                    } else {
                        let mut bytes = clean.as_bytes().to_vec();
                        if enter {
                            bytes.push(b'\r');
                            p.entered(Instant::now());
                        }
                        if !bytes.is_empty() {
                            p.input(bytes);
                        }
                    }
                }
                self.push_companion_now();
            }
            CompanionCmd::QuickAction { pane, kind } => {
                if kind == QuickRemoteAction::DismissLimit {
                    self.dismiss_pane_rate_limit(pane, Instant::now());
                    return;
                }
                if self.pane_mode(pane) == tc_core::model::PaneMode::Chat {
                    match kind {
                        QuickRemoteAction::Approve => {
                            if let Some(app) = self.chats.get(&pane).and_then(|c| c.pending_approval.clone()) {
                                let opt_id = app
                                    .options
                                    .iter()
                                    .find(|o| o.decision == tc_chat::ApprovalDecision::AllowOnce)
                                    .map(|o| o.id.clone());
                                self.chat_resolve_approval(pane, app.request_id, tc_chat::ApprovalDecision::AllowOnce, opt_id);
                            }
                        }
                        QuickRemoteAction::Reject => {
                            if let Some(app) = self.chats.get(&pane).and_then(|c| c.pending_approval.clone()) {
                                let opt_id = app
                                    .options
                                    .iter()
                                    .find(|o| o.decision == tc_chat::ApprovalDecision::Deny)
                                    .map(|o| o.id.clone());
                                self.chat_resolve_approval(pane, app.request_id, tc_chat::ApprovalDecision::Deny, opt_id);
                            } else if let Some(c) = self.chats.get_mut(&pane)
                                && c.pending_question.is_some()
                            {
                                c.pending_question = None;
                                c.turn_state = tc_chat::TurnState::Idle;
                            }
                        }
                        QuickRemoteAction::Interrupt => {
                            self.chat_stop(pane);
                        }
                        QuickRemoteAction::DismissLimit => unreachable!(),
                    }
                    self.push_companion_now();
                    return;
                }
                // Approve and Reject on a question the screen shows pick its Yes or No line:
                // Enter takes whichever line the cursor is on (Claude Code's trust question
                // starts on "No, exit").
                if matches!(kind, QuickRemoteAction::Approve | QuickRemoteAction::Reject)
                    && let Some(q) = self.pane_prompt(pane)
                {
                    let option = if kind == QuickRemoteAction::Approve {
                        crate::agent_prompt::approve_option(&q)
                    } else {
                        crate::agent_prompt::reject_option(&q)
                    };
                    let cancel = option.is_none() && kind == QuickRemoteAction::Reject;
                    if (option.is_some() || cancel) && self.start_answer(ctx, pane, None, option, None, None, cancel).is_ok() {
                        self.push_companion_now();
                        return;
                    }
                }
                self.wake(ctx, pane);
                if let Some(p) = self.panes.get_mut(&pane) {
                    let now = Instant::now();
                    match kind {
                        QuickRemoteAction::Approve => {
                            p.entered(now);
                            p.input(b"\r".to_vec());
                        }
                        QuickRemoteAction::Reject => {
                            p.input(vec![0x1b]);
                        }
                        QuickRemoteAction::Interrupt => {
                            p.input(vec![0x03]);
                        }
                        QuickRemoteAction::DismissLimit => unreachable!(),
                    }
                }
                self.push_companion_now();
            }
            CompanionCmd::Answer { pane, prompt_id, form_id, option, text, checked, cancel } => {
                if self.pane_mode(pane) == tc_core::model::PaneMode::Chat {
                    if let Some(app) = self.chats.get(&pane).and_then(|c| c.pending_approval.clone()) {
                        let has_session = app.options.iter().any(|o| o.decision == tc_chat::ApprovalDecision::AllowSession);
                        let decision = if cancel {
                            tc_chat::ApprovalDecision::Deny
                        } else if option == Some(0) {
                            tc_chat::ApprovalDecision::AllowOnce
                        } else if option == Some(1) && has_session {
                            tc_chat::ApprovalDecision::AllowSession
                        } else {
                            tc_chat::ApprovalDecision::Deny
                        };
                        let opt_id = app.options.iter().find(|o| o.decision == decision).map(|o| o.id.clone());
                        self.chat_resolve_approval(pane, app.request_id, decision, opt_id);
                    } else if self.chats.get(&pane).is_some_and(|c| c.pending_question.is_some()) {
                        if cancel {
                            if let Some(c) = self.chats.get_mut(&pane) {
                                c.pending_question = None;
                                c.turn_state = tc_chat::TurnState::Idle;
                            }
                        } else {
                            let answer_text = text.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).or_else(|| {
                                let c = self.chats.get(&pane)?;
                                let q = c.pending_question.as_ref()?;
                                let step = c.question_draft.active_step.min(q.questions.len().saturating_sub(1));
                                let qi = q.questions.get(step).or_else(|| q.questions.first())?;
                                if let Some(ch) = checked.as_ref().filter(|v| !v.is_empty()) {
                                    let labels: Vec<&str> = ch.iter().filter_map(|&ix| qi.options.get(ix).map(|o| o.label.as_str())).collect();
                                    (!labels.is_empty()).then(|| labels.join(", "))
                                } else {
                                    option.and_then(|ix| qi.options.get(ix).map(|o| o.label.clone()))
                                }
                            });
                            if let Some(ans) = answer_text {
                                if let Some(c) = self.chats.get_mut(&pane) {
                                    c.pending_question = None;
                                    c.turn_state = tc_chat::TurnState::Idle;
                                }
                                self.chat_send_prompt(pane, ans);
                            }
                        }
                    }
                    self.push_companion_now();
                    return;
                }
                if let Err(e) = self.start_answer(ctx, pane, Some((&prompt_id, form_id.as_deref())), option, text.as_deref(), checked.as_deref(), cancel) {
                    self.push_agent_log(LogLevel::Warn, None, Some(pane), None, format!("Phone answer not sent: {e}"));
                }
                self.push_companion_now();
            }
            CompanionCmd::SwitchProfile { pane, profile_id } => {
                self.switch_pane_profile_and_resume(ctx, pane, &profile_id, false);
                self.push_companion_now();
            }
            CompanionCmd::ResumeSession { project, agent, session_id, profile_id } => {
                self.resume_project_session(ctx, project, agent, session_id, profile_id);
                self.push_companion_now();
            }
            CompanionCmd::SpawnAgent { project, agent, profile_id } => {
                self.spawn_project_agent(ctx, project, agent, profile_id);
            }
            CompanionCmd::ClosePane { pane } => {
                self.close_pane(ctx, pane);
                self.push_companion_now();
            }
            CompanionCmd::RefreshSessions { project } => {
                let targets: Vec<(ProjectId, std::path::PathBuf)> = self
                    .projects
                    .iter()
                    .filter(|p| p.id == project || p.parent == Some(project))
                    .map(|p| (p.id, p.path.clone()))
                    .collect();
                for (pid, path) in targets {
                    self.refresh_project_sessions(pid, path);
                }
            }
            CompanionCmd::SyncSnapshot => {
                if self.companion.is_some() {
                    let snap = self.build_companion_snapshot();
                    if let Some(c) = &self.companion {
                        c.publish(&snap);
                    }
                    self.companion_last_push = Instant::now();
                }
            }
            CompanionCmd::DevicePaired(dev) => {
                let name = dev.name.clone();
                self.settings.companion.devices.push(dev);
                self.settings_changed();
                if let Some(c) = &self.companion {
                    c.sync_devices(&self.settings.companion.devices);
                }
                self.toast_ok(tf("Paired mobile device: {}", &[&name]));
            }
            CompanionCmd::DeviceSeen { id, ip, at } => {
                let mut changed = false;
                if let Some(dev) = self.settings.companion.devices.iter_mut().find(|d| d.id == id) {
                    if dev.ip != ip || at.saturating_sub(dev.last_seen) >= 60 {
                        changed = true;
                    }
                    dev.ip = ip;
                    dev.last_seen = at;
                }
                if changed {
                    self.settings_changed();
                }
            }
        }
    }

    /// Builds a JSON-serializable snapshot of workspace projects, sessions, live streaming output,
    /// profile telemetry, and alerts for the Mobile Companion.
    pub fn build_companion_snapshot(&self) -> CompanionSnapshot {
        let now = Instant::now();
        let profiles_cfg = self.effective_profiles();
        let secrets = self.known_profile_secrets();
        let map_sessions = |pid: ProjectId| -> Vec<CompanionSession> {
            self.merged_project_sessions(pid)
                .into_iter()
                .take(15)
                .map(|s| CompanionSession {
                    id: s.id,
                    title: s.title,
                    agent: s.agent.slug().into(),
                    profile: s.profile_id,
                    status: status_slug(s.status).into(),
                    age: if s.live_pane.is_some() {
                        "live".into()
                    } else {
                        crate::ui::dialogs::ago(s.updated)
                    },
                    live_pane: s.live_pane,
                })
                .collect()
        };
        let projects: Vec<CompanionProject> = self
            .projects
            .iter()
            .filter(|p| !p.is_worktree())
            .map(|pr| {
                let worktrees: Vec<CompanionWorktree> = self
                    .projects
                    .iter()
                    .filter(|w| w.parent == Some(pr.id))
                    .map(|w| {
                        let wt_status = w
                            .panes()
                            .into_iter()
                            .filter_map(|pid| self.panes.get(&pid))
                            .filter(|p| p.is_companion_active())
                            .map(|p| p.tracker.status)
                            .min_by_key(|s| match s {
                                Status::NeedsInput => 0,
                                Status::Failed(_) => 1,
                                Status::Running => 2,
                                Status::Done | Status::CommandDone => 3,
                                Status::Unknown => 4,
                                Status::Idle | Status::Ended => 5,
                            })
                            .map_or("idle", status_slug)
                            .to_string();
                        CompanionWorktree {
                            id: w.id,
                            name: w.name.clone(),
                            branch: w.git.as_ref().map(|g| g.branch.clone()).unwrap_or_default(),
                            merged: w.git.as_ref().is_some_and(|g| g.merged),
                            status: wt_status,
                            sessions: map_sessions(w.id),
                        }
                    })
                    .collect();
                CompanionProject {
                    id: pr.id,
                    name: pr.name.clone(),
                    branch: pr.git.as_ref().map(|g| g.branch.clone()),
                    sessions: map_sessions(pr.id),
                    worktrees,
                }
            })
            .collect();

        let now_unix = profiles::now_unix_secs();
        let mut panes: Vec<CompanionPane> = self
            .panes
            .values()
            .filter(|p| p.is_companion_active())
            .map(|p| {
                let proj = self.project(p.project);
                let rate_limit = p
                    .rate_limit
                    .as_ref()
                    .filter(|b| b.auto_switched_to.is_none() && b.reset_at > now)
                    .map(|b| {
                        let rem = b.reset_at.saturating_duration_since(now);
                        let secs = rem.as_secs() + u64::from(rem.subsec_nanos() > 0);
                        CompanionRateLimit {
                            from_profile: b.from_profile.clone(),
                            reason: b.reason.clone(),
                            resets_at_unix: now_unix.saturating_add(secs as i64),
                        }
                    });
                let pane_agent = p
                    .tracker
                    .agent
                    .or(p.last_agent)
                    .or_else(|| p.preset.as_deref().and_then(AgentKind::from_slug));
                let supports_profiles = pane_agent.is_some_and(profiles::supports_profile);
                // The agents the phone wraps: what they ask and what they are doing.
                let wrapped = pane_agent.filter(|a| matches!(a, AgentKind::Claude | AgentKind::Codex | AgentKind::Antigravity));
                let (output, prompt, activity) = if p.mode == tc_core::model::PaneMode::Chat {
                    let tail = self.chat_preview_lines(p.id, 45).join("\n");
                    let output = profiles::redact_secrets(&tail, &secrets);
                    let (prompt, activity) = self.chat_companion_prompt_and_activity(p.id, &secrets);
                    (output, prompt, activity)
                } else if wrapped.is_some() || p.tracker.status == Status::NeedsInput {
                    let (screen, cols) = p.screen_and_cols();
                    let tail_slice = tail_n_lines(&screen, 45);
                    let output = profiles::redact_secrets(tail_slice, &secrets);
                    let prompt = crate::agent_prompt::parse(wrapped, &screen, cols).map(|mut q| {
                        q.title = profiles::redact_secrets(&q.title, &secrets);
                        q.detail = q.detail.map(|d| profiles::redact_secrets(&d, &secrets));
                        q.notes = q.notes.into_iter().map(|n| profiles::redact_secrets(&n, &secrets)).collect();
                        q
                    });
                    let activity = wrapped.map(|a| crate::agent_prompt::activity(Some(a), &screen));
                    (output, prompt, activity)
                } else {
                    (profiles::redact_secrets(&p.screen_tail(45), &secrets), None, None)
                };
                // What the pane is called (as in the sidebar): the conversation's name, which
                // does not follow each prompt.
                let task = p
                    .title
                    .clone()
                    .or_else(|| p.conversation_name().map(str::to_string))
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                CompanionPane {
                    id: p.id,
                    project_id: p.project,
                    parent_project_id: proj.and_then(|x| x.parent),
                    project_name: self.project_label(p.project),
                    label: p.label(),
                    task,
                    branch: proj.and_then(|x| x.git.as_ref()).map(|g| g.branch.clone()),
                    provider: pane_agent.map(|a| a.label().into()),
                    profile: supports_profiles.then(|| p.active_profile.clone()).flatten(),
                    supports_profiles,
                    status: status_slug(p.tracker.status).into(),
                    status_label: crate::ui::status::text(p.tracker.status),
                    message: p.tracker.message.clone(),
                    output,
                    rate_limit,
                    remote_opened: p.remote_opened,
                    agent: wrapped.map(|a| a.slug().to_string()),
                    prompt,
                    activity,
                }
            })
            .collect();
        // The phone reads these panes' earlier output (`/history`) straight from their terminals,
        // or for Claude Code and Codex (full-screen: no scrollback) from their conversation files.
        if let Some(c) = &self.companion {
            let home = paths::home_dir();
            let data = paths::data_dir().to_path_buf();
            let shown: Vec<&crate::pane::Pane> = panes.iter().filter_map(|cp| self.panes.get(&cp.id)).collect();
            let agent_of = |p: &crate::pane::Pane| p.tracker.agent.filter(|a| matches!(a, AgentKind::Claude | AgentKind::Codex));
            let sources = shown
                .iter()
                .map(|p| {
                    let transcript = agent_of(p).map(|agent| {
                        let profile = p.active_profile.as_deref().and_then(|id| profiles_cfg.iter().find(|x| x.id == id && x.agent == agent));
                        // Without the id a hook tells, the conversation written to last in the
                        // folder: only when no other pane runs this agent there.
                        let alone = shown.iter().filter(|o| agent_of(o) == Some(agent) && o.cwd == p.cwd).count() == 1;
                        crate::companion::TranscriptRef {
                            agent,
                            session: p.agent_session.clone().filter(|s| tc_agent::sessions::valid_session_id(s)),
                            cwd: p.cwd.clone(),
                            roots: profiles::session_roots(profile, &home, &data),
                            since: p.agent_started_at.filter(|_| alone).and_then(|t| std::time::SystemTime::now().checked_sub(t.elapsed())),
                        }
                    });
                    (p.id, crate::companion::HistorySource { term: p.shared.clone(), transcript })
                })
                .collect();
            c.set_history_sources(sources, secrets.clone());
        }
        panes.sort_by_key(|p| {
            (
                p.rate_limit.is_none(),
                p.status != "needs_input",
                p.status != "running",
                p.status != "failed",
                p.status != "active",
                p.provider.is_none(),
                p.id,
            )
        });

        let profiles: Vec<CompanionProfile> = profiles_cfg
            .iter()
            .map(|prof| {
                let rt = self.profiles_rt.get(&prof.id).cloned().unwrap_or_default();
                let active_session = rt.active_panes.first().map(|(_, pid)| self.project_label(*pid));
                let reset_unix_5h = rt
                    .usage
                    .window_5h
                    .resets_at_unix
                    .filter(|&r| r > now_unix)
                    .or_else(|| rt.reset_remaining_secs(now).map(|s| now_unix.saturating_add(s as i64)));
                let reset_unix_wk = rt.usage.window_weekly.resets_at_unix.filter(|&r| r > now_unix);
                let window_5h = rt.has_window_5h(prof).then(|| crate::companion::CompanionWindowQuota {
                    label: rt.window_5h_label(),
                    used_pct: rt.quota_5h_used_pct(prof),
                    tokens: rt.usage.window_5h.tokens.total(),
                    resets_at_unix: reset_unix_5h,
                });
                let window_weekly = rt.has_window_weekly(prof).then(|| crate::companion::CompanionWindowQuota {
                    label: rt.window_weekly_label(),
                    used_pct: rt.quota_weekly_used_pct(prof),
                    tokens: rt.usage.window_weekly.tokens.total(),
                    resets_at_unix: reset_unix_wk,
                });
                let eff_state = match rt.effective_state(now) {
                    ProfileState::Idle if rt.is_quota_exhausted(prof, now_unix) => ProfileState::RateLimited,
                    other => other,
                };
                CompanionProfile {
                    id: prof.id.clone(),
                    name: prof.name.clone(),
                    provider: prof.agent.label().into(),
                    account_hint: prof.account_hint.clone().or_else(|| rt.usage.account_email.clone()),
                    plan_type: rt.effective_plan().map(str::to_string),
                    signed_in: if prof.api_key.as_deref().is_some_and(|k| !k.trim().is_empty()) {
                        Some(true)
                    } else {
                        rt.usage.signed_in
                    },
                    state: eff_state.slug().into(),
                    enabled: prof.enabled,
                    tokens_in: rt.tokens_in,
                    tokens_out: rt.tokens_out,
                    quota_pct: rt.quota_remaining_pct(prof),
                    resets_at_unix: rt.reset_remaining_secs(now).map(|s| now_unix.saturating_add(s as i64)),
                    window_5h,
                    window_weekly,
                    active_session,
                }
            })
            .collect();

        let alerts: Vec<CompanionAlert> = self
            .agent_logs
            .iter()
            .rev()
            .take(30)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .map(|e| CompanionAlert {
                time: e.at.format("%H:%M:%S").to_string(),
                level: match e.level {
                    LogLevel::Info => "info",
                    LogLevel::Tool => "tool",
                    LogLevel::Warn => "warn",
                    LogLevel::Err => "error",
                    LogLevel::Failover => "failover",
                }
                .into(),
                profile: e.profile.clone(),
                message: e.message.clone(),
            })
            .collect();

        CompanionSnapshot {
            host_os: if cfg!(target_os = "macos") { "Mac" } else { "computer" }.into(),
            failover_mode: match self.settings.failover.mode {
                FailoverMode::Auto => "auto".into(),
                FailoverMode::Manual => "manual".into(),
            },
            cross_provider: self.settings.failover.cross_provider,
            projects,
            panes,
            profiles,
            alerts,
        }
    }

    /// Recomputes and caches deduplicated token/window totals across enabled profiles off-frame
    /// (zero per-frame `fs::canonicalize` syscalls during UI rendering).
    pub fn recompute_usage_totals(&mut self) {
        let home = paths::home_dir();
        let data = paths::data_dir();
        let mut seen_roots: HashSet<(AgentKind, std::path::PathBuf)> = HashSet::new();
        let mut total_in = 0u64;
        let mut total_out = 0u64;
        let mut total_5h = 0u64;
        let mut total_weekly = 0u64;
        for p in self.effective_profiles() {
            if !p.enabled {
                continue;
            }
            let dir = profiles::resolved_config_dir(&p, &home, data);
            let canon = paths::canonical(&dir);
            if !seen_roots.insert((p.agent, canon)) {
                continue;
            }
            if let Some(rt) = self.profiles_rt.get(&p.id) {
                total_in = total_in.saturating_add(rt.tokens_in);
                total_out = total_out.saturating_add(rt.tokens_out);
                if rt.has_window_5h(&p) {
                    total_5h = total_5h.saturating_add(rt.usage.window_5h.tokens.total());
                }
                if rt.has_window_weekly(&p) {
                    total_weekly = total_weekly.saturating_add(rt.usage.window_weekly.tokens.total());
                }
            }
        }
        self.cached_usage_totals = (total_in, total_out, total_5h, total_weekly);
    }

    /// Cached deduplicated 24h input/output tokens across enabled profiles (O(1), zero syscalls).
    pub fn deduped_token_totals(&self) -> (u64, u64) {
        (self.cached_usage_totals.0, self.cached_usage_totals.1)
    }

    /// Cached deduplicated (5-hour, weekly/long) token totals across enabled profiles (O(1)).
    pub fn deduped_window_totals(&self) -> (u64, u64) {
        (self.cached_usage_totals.2, self.cached_usage_totals.3)
    }

    /// Picks the best next healthy pre-registered account to one-click switch to from `pane_id`
    /// (prefers signed-in accounts of the same provider first, e.g. `chatgpt1` -> `chatgpt2`).
    pub fn next_switch_profile(&self, pane_id: PaneId) -> Option<AgentProfile> {
        let now = Instant::now();
        let pane = self.panes.get(&pane_id)?;
        let agent = pane.tracker.agent.or(pane.last_agent)?;
        if !profiles::supports_profile(agent) {
            return None;
        }
        let profiles = self.effective_profiles();
        let active_id = self.resolved_pane_profile_id(pane, agent, &profiles)?;
        let mut candidates: Vec<&AgentProfile> = profiles
            .iter()
            .filter(|p| p.enabled && p.id != active_id)
            .filter(|p| self.settings.failover.cross_provider || p.agent == agent)
            .filter(|p| self.profiles_rt.get(&p.id).is_none_or(|rt| rt.is_ready(p, now)))
            .collect();
        candidates.sort_by_key(|p| {
            let rt = self.profiles_rt.get(&p.id);
            let used_5h = rt.and_then(|r| r.quota_5h_used_pct(p)).unwrap_or(0.0);
            let used_wk = rt.and_then(|r| r.quota_weekly_used_pct(p)).unwrap_or(0.0);
            let peak = used_5h.max(used_wk).round() as u32;
            (p.agent != agent, peak >= 95, p.fallback_order, p.id.as_str())
        });
        candidates.into_iter().next().cloned()
    }

    /// Convenience summary metrics for the top-bar Usage & Status telemetry pill.
    pub fn telemetry_summary(&self) -> (usize, usize, usize, u64) {
        let now = Instant::now();
        let now_unix = profiles::now_unix_secs();
        let profiles = self.effective_profiles();
        let mut running = 0usize;
        let mut limited = 0usize;
        let mut errors = 0usize;
        for p in &profiles {
            if !p.enabled {
                continue;
            }
            if let Some(rt) = self.profiles_rt.get(&p.id) {
                match rt.effective_state(now) {
                    ProfileState::Running => running += 1,
                    ProfileState::RateLimited | ProfileState::Cooldown => limited += 1,
                    ProfileState::Error => errors += 1,
                    ProfileState::Idle if rt.is_quota_exhausted(p, now_unix) => limited += 1,
                    ProfileState::Idle => {}
                }
            }
        }
        // Also count live running agent panes even if not mapped to a custom profile.
        let active_panes = self
            .panes
            .values()
            .filter(|p| p.is_live() && matches!(p.tracker.status, Status::Running | Status::NeedsInput) && p.tracker.agent.is_some())
            .count();
        let (win_5h, _) = self.deduped_window_totals();
        let (tin, tout) = self.deduped_token_totals();
        let tokens = if win_5h > 0 { win_5h } else { tin.saturating_add(tout) };
        (running.max(active_panes), limited, errors, tokens)
    }

    pub fn is_dock_right(&self) -> bool {
        self.settings.drawer_dock == DrawerDock::Right
    }
}

/// Returns a zero-allocation slice covering at most the last `max` lines of `s`.
fn tail_n_lines(s: &str, max: usize) -> &str {
    if max == 0 || s.is_empty() {
        return "";
    }
    let mut lines = 0usize;
    for (idx, b) in s.bytes().enumerate().rev() {
        if b == b'\n' {
            lines += 1;
            if lines == max {
                return &s[idx + 1..];
            }
        }
    }
    s
}

fn status_slug(s: Status) -> &'static str {
    match s {
        Status::Idle => "idle",
        Status::Running => "running",
        Status::NeedsInput => "needs_input",
        Status::Failed(_) => "failed",
        Status::Done => "done",
        Status::CommandDone => "done",
        // Matches desktop: an open agent with no hook telemetry is calm "Active", never spinning "Running".
        Status::Unknown => "active",
        Status::Ended => "idle",
    }
}

/// Helper to check whether `View` is one of the ADE management views (Profiles / Monitor / Pairing).
pub fn is_management_view(v: View) -> bool {
    matches!(v, View::Profiles | View::Monitor | View::Pairing)
}

#[cfg(test)]
mod status_slug_tests {
    use super::*;

    #[test]
    fn unknown_agent_status_maps_to_calm_active_not_running() {
        assert_eq!(status_slug(Status::Unknown), "active");
        assert_eq!(status_slug(Status::Running), "running");
        assert_eq!(status_slug(Status::Idle), "idle");
        assert_eq!(status_slug(Status::NeedsInput), "needs_input");
    }
}
