//! Runtime orchestration for the redesigned ADE:
//! - Multi-account agent profile resolution & isolated environment injection
//! - Automatic & manual rate-limit failover + state-preserving session resume
//! - Real token usage telemetry & project-nested session history indexing
//! - Focus / Zen Mode & secondary drawer state management
//! - Embedded Mobile Companion server lifecycle, live snapshot publishing, and remote command dispatch

use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

static AGY_QUOTA_CACHE_GEN: AtomicU64 = AtomicU64::new(1);
static AGY_LAST_POLL: Mutex<Option<Instant>> = Mutex::new(None);

/// Current Antigravity quota request generation (bumped on every account switch / forced refresh).
pub(crate) fn agy_quota_cache_gen() -> u64 {
    AGY_QUOTA_CACHE_GEN.load(Ordering::SeqCst)
}

/// Throttle CLI launches. Quota values live only on the active profile.
pub(crate) fn recently_polled_agy(max_age: Duration) -> bool {
    AGY_LAST_POLL.lock().is_ok_and(|at| at.is_some_and(|t| t.elapsed() < max_age))
}

pub(crate) fn mark_agy_polled(at: Instant) {
    if let Ok(mut last) = AGY_LAST_POLL.lock() {
        *last = Some(at);
    }
}

/// Ignore in-flight reads after a device login change or forced refresh.
pub(crate) fn invalidate_agy_quota_cache() {
    AGY_QUOTA_CACHE_GEN.fetch_add(1, Ordering::SeqCst);
    if let Ok(mut last) = AGY_LAST_POLL.lock() {
        *last = None;
    }
}

use eframe::egui;
use tc_agent::integrate;
use tc_core::agent::{AgentKind, Preset};
use tc_core::model::{AgentProfile, FailoverMode, Integration, View};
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


/// Tracks an interactive `agy acp --login` flow started for `profile_id` so TernaryCode keeps
/// the profile clearly in `Not signed in` state during browser OAuth, auto-saves the token to OS
/// keyring vault upon completion, refreshes live email/quota immediately, and reconnects open Chats.
#[derive(Clone, Debug)]
pub struct AgyLoginPending {
    pub profile_id: String,
    pub pane_id: Option<(PaneId, u64)>,
    pub started_at: std::time::SystemTime,
    pub saw_program: bool,
    pub finalizing: bool,
    pub exit_finalize_started: bool,
    pub probe_attempts: u8,
    pub probe_stopped: bool,
}

impl AgyLoginPending {
    pub(crate) fn probe_backoff(&self) -> Duration {
        match self.probe_attempts {
            0 => Duration::from_millis(600),
            1 => Duration::from_millis(1000),
            _ => Duration::from_millis(2000),
        }
    }

    pub(crate) fn on_probe_not_ready(&mut self) {
        self.finalizing = false;
        self.probe_attempts = self.probe_attempts.saturating_add(1);
        if self.probe_attempts >= 6 {
            self.probe_stopped = true;
        }
    }

    /// Returns `true` when terminal exit already finalized and pending state should clear;
    /// otherwise stops background log probing so Keychain failures never loop.
    pub(crate) fn on_vault_failed(&mut self) -> bool {
        self.finalizing = false;
        self.probe_stopped = true;
        self.exit_finalize_started
    }
}

/// Editable form draft in the Profiles & Accounts management view.
#[derive(Clone, Debug)]
pub struct ProfileDraft {
    /// Original profile ID when editing an existing profile (`None` when creating a new one).
    pub editing_id: Option<String>,
    pub id: String,
    pub name: String,
    pub account_hint: String,
    pub cached_email: Option<String>,
    pub cached_plan: Option<String>,
    pub agent: AgentKind,
    pub config_dir: String,
    pub api_key: String,
    pub reveal_key: bool,
    pub protect_key: bool,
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
            AgentKind::Devin => "devin",
            AgentKind::Copilot => "copilot",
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
        let has_any_for_agent = existing.iter().any(|p| p.agent == agent);
        let use_default_auth = !profiles::supports_multi_profile(agent) || !has_any_for_agent;
        Self {
            editing_id: None,
            name,
            id,
            account_hint: String::new(),
            cached_email: None,
            cached_plan: None,
            agent,
            config_dir: String::new(),
            api_key: String::new(),
            reveal_key: false,
            protect_key: true,
            extra_env_text: String::new(),
            limit_5h_text: String::new(),
            limit_weekly_text: String::new(),
            budget_text: String::new(),
            use_default_auth,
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
            cached_email: p.cached_email.clone(),
            cached_plan: p.cached_plan.clone(),
            agent: p.agent,
            config_dir: p.config_dir.as_ref().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default(),
            api_key: p.api_key.clone().unwrap_or_default(),
            protect_key: p.api_key.as_deref().is_none_or(crate::profile_secrets::protected),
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
            cached_email: self.cached_email,
            cached_plan: self.cached_plan,
            use_default_auth: single || self.use_default_auth,
        }
    }
}

impl App {
    /// Configured agent account profiles, falling back to starter defaults (`claude1`, `chatgpt1`,
    /// `agy1`) until customized. Claude & Codex use isolated config folders; Antigravity supports
    /// multiple accounts via manual OS keyring switching.
    pub fn effective_profiles(&self) -> Vec<AgentProfile> {
        let mut list: Vec<AgentProfile> = self
            .settings
            .profiles
            .iter()
            .filter(|p| profiles::supports_profile(p.agent))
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
        // Fix the original implicit login before edits, reordering or disabling accounts.
        if self.settings.agy_active_account.is_none() {
            self.settings.agy_active_account = self.active_agy_profile_id();
        }
        self.settings
            .profiles
            .retain(|p| profiles::supports_profile(p.agent));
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
        let device = (agent == AgentKind::Antigravity).then(|| self.active_agy_profile_id()).flatten();
        profiles::session_profile(agent, pane.active_profile.as_deref(), device.as_deref(), profiles)
            .map(|pr| pr.id.clone())
    }

    /// Picks the highest-priority enabled healthy profile for `agent` (or first enabled profile).
    pub fn preferred_profile_for(&self, agent: AgentKind, project: Option<ProjectId>) -> Option<AgentProfile> {
        if !profiles::supports_profile(agent) {
            return None;
        }
        if agent == AgentKind::Antigravity {
            let active = self.active_agy_profile_id()?;
            return self.effective_profiles().into_iter().find(|p| p.id == active && p.enabled);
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
        let active_agy_id = self.active_agy_profile_id();
        for pane in self.panes.values_mut() {
            if !pane.is_live() {
                continue;
            }
            let Some(agent) = pane.tracker.agent.filter(|a| profiles::supports_profile(*a)) else {
                continue;
            };
            if let Some(pr) = profiles::session_profile(agent, pane.active_profile.as_deref(), active_agy_id.as_deref(), &profiles) {
                if pane.active_profile.is_none() {
                    pane.active_profile = Some(pr.id.clone());
                }
                active_by_profile.entry(pr.id.clone()).or_default().push((pane.id, pane.project, pane.tracker.status));
            }
        }

        let mut next_wake: Option<Duration> = None;
        let mut wake_at = |d: Duration| {
            next_wake = Some(next_wake.map_or(d, |w| w.min(d)));
        };
        let companion_active = self.companion.as_ref().is_some_and(|c| c.has_active_clients());
        let timer_visible = matches!(self.view, View::Profiles | View::Monitor)
            || self.monitor_popover
            || matches!(self.dialog, Some(crate::app::Dialog::Settings(crate::ui::settings::SettingsPage::Accounts)))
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
        let mut usage_activity = false;
        let need_agy_plan = active_agy_id
            .as_deref()
            .is_some_and(|id| self.profiles_rt.get(id).is_none_or(|rt| rt.effective_plan().is_none()));
        for pane in self.panes.values_mut() {
            let in_any_agent = pane.alive()
                && (pane.tracker.agent.is_some() || pane.preset.is_some())
                && !matches!(pane.tracker.fg, tc_core::status::Foreground::Shell | tc_core::status::Foreground::Gone);
            if !in_any_agent {
                continue;
            }
            let supports_prof = pane.tracker.agent.is_some_and(profiles::supports_profile) || self.team.link(pane.id).is_some();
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
            usage_activity |= supports_prof && pane.last_output > prev_check;
            if need_agy_plan
                && agy_plan.is_none()
                && pane.tracker.agent == Some(AgentKind::Antigravity)
                && pane.active_profile == active_agy_id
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
            let need_limit = supports_prof && !pane.has_pending_command() && !ignore_limit && pane.output_seq != pane.last_limit_scan_seq;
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
            && let Some(active_id) = self.active_agy_profile_id()
        {
            self.profiles_rt.entry(active_id.clone()).or_default().live_plan_type = Some(plan.clone());
            if let Some(slot) = self.settings.profiles.iter_mut().find(|p| p.id == active_id)
                && slot.cached_plan.as_deref() != Some(plan.as_str())
            {
                slot.cached_plan = Some(plan);
                self.settings_changed();
            }
        }
        for (pane_id, hit) in detected {
            self.handle_rate_limit(ctx, pane_id, hit);
        }
        self.check_account_limit(ctx, &profiles, now);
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
        // Schedule the repaint too: a quiet PTY otherwise never wakes the app for the next scan.
        // A CLI without lifecycle hooks stays Unknown for the whole turn.
        let any_agent_open = !active_by_profile.is_empty();
        let any_profile_limited = self
            .profiles_rt
            .values()
            .any(|rt| matches!(rt.state, ProfileState::RateLimited | ProfileState::Cooldown));
        let focus = self.target_pane();
        if usage_activity || self.usage_focus != focus {
            self.usage_focus = focus;
            self.request_usage_refresh(now);
        }
        let interval = usage_interval(timer_visible, any_agent_open || any_profile_limited, self.usage_scan_pending);
        if !cfg!(windows) || self.window_focused {
            self.poll_codex_usage(&profiles, timer_visible, now);
        }
        let due = self.usage_scan_at.map_or(Duration::ZERO, |at| interval.saturating_sub(now.saturating_duration_since(at)));
        if !self.usage_scan_running && !due.is_zero() {
            wake_at(due);
        }
        if let Some(pending) = self.agy_login_pending.as_ref()
            && !pending.finalizing
            && !pending.probe_stopped
        {
            let backoff = pending.probe_backoff();
            let should_probe = self
                .agy_login_probe_at
                .is_none_or(|t| now.duration_since(t) >= backoff);
            if should_probe {
                self.agy_login_probe_at = Some(now);
                self.probe_agy_login_log(ctx);
            }
            wake_at(backoff);
        }
        if !self.usage_scan_running && due.is_zero() {
            self.usage_scan_at = Some(now);
            self.usage_scan_running = true;
            self.usage_scan_pending = false;
            let scan_gen = self.usage_scan_gen;
            let agy_switched_at = self.agy_switched_at;
            let home = paths::home_dir();
            let data = paths::data_dir().to_path_buf();
            let tx = self.app_tx.clone();
            struct UsageScanTarget {
                id: String,
                agent: AgentKind,
                root: std::path::PathBuf,
            }
            let agy_unauth = active_agy_id
                .as_deref()
                .is_some_and(|id| self.agy_unauthenticated.contains(id));
            // Third-party CLI shims may open a console of their own even if
            // their parent uses CREATE_NO_WINDOW. Keep reading local quotas
            // and running failover while another Windows app has focus.
            let poll_cli = !cfg!(windows) || self.window_focused;
            let trigger_agy_live = poll_cli && active_agy_id.is_some()
                && !agy_unauth
                && !self.agy_vault_busy
                && self.agy_login_pending.is_none()
                && !self.agy_quota_refreshing
                && self.agy_quota_retry_at.is_none_or(|t| now >= t)
                && !recently_polled_agy(Duration::from_secs(if timer_visible
                    || active_agy_id.as_ref().is_some_and(|id| active_by_profile.contains_key(id))
                { 15 } else { 45 }));
            if trigger_agy_live {
                self.refresh_agy_usage_now(ctx);
            }
            let scan_list: Vec<UsageScanTarget> = profiles
                .iter()
                // Devin exposes login state, not per-turn usage. Avoid a CLI process every 4s.
                .filter(|p| p.agent != AgentKind::Devin || poll_cli && self.profiles_rt.get(&p.id)
                    .and_then(|rt| rt.usage_updated).is_none_or(|at| now.saturating_duration_since(at) >= Duration::from_secs(60)))
                // Only scan the currently active Antigravity profile against the live OS keyring;
                // inactive Antigravity profiles have no independently queryable device login.
                .filter(|p| {
                    p.agent != AgentKind::Antigravity
                        || active_agy_id.as_deref() == Some(p.id.as_str())
                })
                .map(|p| UsageScanTarget {
                    id: p.id.clone(),
                    agent: p.agent,
                    root: profiles::resolved_config_dir(p, &home, &data),
                })
                .collect();
            let ctx_bg = ctx.clone();
            self.rt.spawn_blocking(move || {
                // Deduplicate identical `(agent, canonical_root)` folders inside the background thread.
                let mut cache: std::collections::HashMap<(AgentKind, std::path::PathBuf), tc_agent::sessions::ProfileUsageReport> =
                    std::collections::HashMap::new();
                let mut results = Vec::with_capacity(scan_list.len());
                for item in scan_list {
                    let UsageScanTarget { id, agent, root } = item;
                    let key = (agent, paths::canonical(&root));
                    let usage = cache
                        .entry(key)
                        .or_insert_with(|| {
                            let mut rep = tc_agent::sessions::profile_usage(agent, &root);
                            if agent == AgentKind::Devin && !cfg!(test)
                                && !(cfg!(debug_assertions) && std::env::var_os("TERNARYCODE_AGENT_HOME").is_some())
                            {
                                rep.signed_in = match tc_agent::sessions::devin_executable(&home) {
                                    Some(bin) => tc_agent::sessions::devin_signed_in(&bin, &home),
                                    None => Some(false),
                                };
                            }
                            if agent == AgentKind::Antigravity && rep.signed_in != Some(false) {
                                // After a manual keyring switch, only accept cli.log email written
                                // AFTER the switch so the outgoing account's log never bleeds in.
                                if let Some(since) = agy_switched_at {
                                    rep.account_email = tc_agent::sessions::antigravity_auth_email_since(&root, Some(since));
                                }
                            }
                            rep
                        })
                        .clone();
                    results.push((id, usage));
                }
                let _ = tx.send(AppMsg::ProfileUsages(scan_gen, results));
                ctx_bg.request_repaint();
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
                let editing = self.chats.values().any(|chat| chat.remote_draft.changed(chat));
                let interval = Duration::from_millis(if editing { 120 } else { 350 });
                if elapsed >= interval {
                    self.companion_last_push = now;
                    let snap = self.build_companion_snapshot();
                    if let Some(c) = &self.companion {
                        c.publish(&snap);
                    }
                } else if editing || self.panes.values().any(|p| p.last_output > self.companion_last_push) {
                    wake_at(interval - elapsed);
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
            self.session_lists.retain(|(_, p, _), _| p != &path);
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

            // Scan default roots first (preserving E2E `TERNARYCODE_AGENT_HOME` override).
            let default_roots = match &agent_home_override {
                Some(h) => tc_agent::sessions::Roots::under(Path::new(h)),
                None => tc_agent::sessions::Roots::from_env(&home),
            };
            for agent in AgentKind::ALL.into_iter().filter(|&a| tc_agent::sessions::listable(a)) {
                // A shared Antigravity transcript does not identify a historical login.
                let default_prof = profiles::session_profile(agent, None, None, &profiles).map(|p| p.id.clone());
                for s in tc_agent::sessions::list(agent, &project_path, &default_roots, 100) {
                    items.push(history_item(s, agent, default_prof.clone()));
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
                    devin: None,
                    claude: dir.clone(),
                    codex: dir.clone(),
                    gemini: dir.clone(),
                    antigravity: dir,
                };
                for s in tc_agent::sessions::list(prof.agent, &project_path, &roots, 100) {
                    items.push(history_item(s, prof.agent, Some(prof.id.clone())));
                }
            }

            latest_sessions(&mut items);
            let _ = tx.send(AppMsg::ProjectSessions(project_id, items));
            ctx.request_repaint();
        });
    }

    /// Keep a project-local resume pointer even if the provider's index is delayed
    /// or only contains sessions from a different login.
    pub(crate) fn remember_closed_session(&mut self, id: PaneId) {
        let (Some(pane), Some(chat)) = (self.panes.get(&id), self.chats.get(&id)) else { return };
        if self.team.read_only(id) || !chat.capabilities.supports_resume || !chat.has_turns { return; }
        let Some(sid) = chat.session_id.as_ref().filter(|s| tc_agent::sessions::valid_session_id(s)) else { return };
        let project = pane.project;
        let title = pane.title.as_deref().or_else(|| pane.conversation_name())
            .or_else(|| chat.items.iter().find_map(|item| match item {
                tc_chat::ChatItem::User { text, .. } => text.lines().next(),
                _ => None,
            })).unwrap_or(chat.agent.label());
        let entry = tc_core::model::RecentChat {
            agent: chat.agent, id: sid.clone(), profile_id: pane.active_profile.clone(),
            title: profiles::redact_secrets(title, &self.known_profile_secrets()).chars().take(120).collect(),
            updated: profiles::now_unix_secs().max(0) as u64,
        };
        let Some(pr) = self.project_mut(project) else { return };
        pr.recent_chats.retain(|s| s.agent != entry.agent || s.id != entry.id);
        pr.recent_chats.insert(0, entry);
        pr.recent_chats.truncate(200);
        self.invalidate_project_session_cache(project);
        self.request_project_sessions_refresh(project, Duration::ZERO);
        self.mark_dirty();
    }

    /// Merged live panes + historical disk sessions for `project_id`, newest / live first.
    pub fn merged_project_sessions(&self, project_id: ProjectId) -> Vec<ProjectSessionItem> {
        let mut out: Vec<ProjectSessionItem> = Vec::new();
        let mut live_ids: HashSet<(AgentKind, String)> = self.chats.iter().filter_map(|(&id, c)| {
            self.team.read_only(id).then_some((c.agent, c.session_id.clone()?))
        }).collect();
        for chat in self.chats.values().filter(|c| c.agent == AgentKind::Codex) {
            live_ids.extend(chat.subagents.keys().map(|id| (AgentKind::Codex, id.clone())));
        }
        let profiles = self.effective_profiles();
        if let Some(proj) = self.project(project_id) {
            let branch = proj.git.as_ref().map(|g| g.branch.clone());
            for pane_id in proj.panes() {
                let Some(pane) = self.panes.get(&pane_id) else { continue };
                if !pane.is_live() {
                    continue;
                }
                let chat = self.chats.get(&pane_id);
                let Some(agent) = chat.map(|c| c.agent).or(pane.tracker.agent) else { continue };
                let sid = chat.and_then(|c| c.session_id.clone()).or_else(|| pane.agent_session.clone())
                    .unwrap_or_else(|| format!("pane-{pane_id}"));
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
        let mut history = self.project_sessions.get(&project_id).cloned().unwrap_or_default();
        if let Some(project) = self.project(project_id) {
            history.extend(project.recent_chats.iter().filter_map(|s| {
                if !tc_agent::sessions::valid_session_id(&s.id) { return None; }
                Some(ProjectSessionItem {
                    id: s.id.clone(), agent: s.agent, title: s.title.clone(), profile_id: s.profile_id.clone(),
                    updated: SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(s.updated))?,
                    live_pane: None, branch: None, status: Status::Idle,
                })
            }));
        }
        latest_sessions(&mut history);
        out.extend(history.into_iter().filter(|item| !live_ids.contains(&(item.agent, item.id.clone()))));
        out
    }

    /// Collects secret values from configured profiles for redaction before writing handoff files
    /// or streaming pane tails to Mobile Companions.
    pub(crate) fn known_profile_secrets(&self) -> Vec<String> {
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

    /// A Codex limit menu can obscure the terminal banner. Check the exact
    /// failed turn also for background workers, never just their shared quota.
    pub(crate) fn check_interrupted_codex(&mut self, ctx: &egui::Context, accounts: &[AgentProfile], now: Instant) {
        let unix = profiles::now_unix_secs();
        let mut failures = Vec::new();
        for pane in self.panes.values() {
            if pane.tracker.agent != Some(AgentKind::Codex) || !pane.alive() || pane.has_pending_command()
                || pane.rate_limit.is_some() || pane.rate_limit_dismissed || pane.limit_wait_new_turn
                || pane.limit_ignore_until.is_some_and(|until| until > now)
            {
                continue;
            }
            let Some(started) = pane.agent_started_at else { continue };
            let Some(id) = self.resolved_pane_profile_id(pane, AgentKind::Codex, accounts) else { continue };
            let Some(profile) = accounts.iter().find(|p| p.enabled && p.id == id) else { continue };
            let Some(hit) = self.profiles_rt.get(&id).and_then(|rt| rt.quota_hit(profile, unix)) else { continue };
            let Ok(target) = self.model_target(self.preset_for_agent(AgentKind::Codex), Some(pane.project), Some(&id)) else { continue };
            let root = target.config_roots().codex;
            let session = pane.agent_session.clone();
            #[cfg(target_os = "macos")]
            let session = session.or_else(|| {
                let pid = pane.agent_foreground_group(AgentKind::Codex)?;
                tc_agent::sessions::live_codex_session(pid, &root, &pane.cwd)
            });
            let Some(sid) = session else { continue };
            let since = started.max(pane.last_prompt.unwrap_or(started));
            let age = now.saturating_duration_since(since).as_secs().min(90) as i64;
            if let Some(at) = tc_agent::sessions::codex_interrupted_at(&root, &sid)
                && (0..=age).contains(&unix.saturating_sub(at))
            {
                failures.push((pane.id, sid, hit));
            }
        }
        for (id, sid, hit) in failures {
            if let Some(pane) = self.panes.get_mut(&id) { pane.agent_session = Some(sid); }
            self.handle_rate_limit(ctx, id, hit);
        }
    }

    /// Quota is account-wide. Only the foreground tab may infer a pause from
    /// usage alone. Other tabs keep running until their own CLI reports a limit.
    fn check_account_limit(&mut self, ctx: &egui::Context, profiles: &[AgentProfile], now: Instant) {
        if self.settings.failover.mode != FailoverMode::Auto { return; }
        let Some(id) = self.target_pane() else { return };
        let Some(pane) = self.panes.get(&id) else { return };
        // A structured turn can fail before another login becomes available
        // or while the user is still in manual mode. Never infer interruption
        // from account-wide usage or replay a newer turn in that same pane.
        if pane.mode == tc_core::model::PaneMode::Chat {
            let Some(banner) = &pane.rate_limit else { return };
            let Some(chat) = self.chats.get(&id) else { return };
            if pane.rate_limit_dismissed || banner.transfer_blocked || banner.auto_switched_to.is_some()
                || banner.reset_at <= now || pane.last_prompt.is_some_and(|t| t > banner.created_at)
                || chat.turn_state != tc_chat::TurnState::Idle || chat.agent != banner.agent
                || chat.session_id != banner.session_id || chat.pending_approval.is_some() || chat.pending_question.is_some()
                || self.resolved_pane_profile_id(pane, chat.agent, profiles).as_deref() != Some(&banner.from_profile)
            {
                return;
            }
            if let Some(next) = self.failover_target(id, profiles, &banner.from_profile, chat.agent, now) {
                self.auto_resume(ctx, id, &next, now);
            }
            return;
        }
        let Some(agent) = pane.tracker.agent.filter(|a| profiles::supports_profile(*a)) else { return };
        if !pane.alive() || pane.has_pending_command() || pane.draft_blocks_switch(agent) || pane.rate_limit_dismissed
            || pane.limit_ignore_until.is_some_and(|at| at > now)
            || !matches!(pane.tracker.fg, tc_core::status::Foreground::Program { .. })
            || pane.tracker.status == Status::Running
        {
            return;
        }
        let Some(current) = pane.active_profile.as_deref() else { return };
        let Some(profile) = profiles.iter().find(|p| p.id == current && p.agent == agent && p.enabled) else { return };
        if let Some(banner) = &pane.rate_limit {
            // A manual pause may already be visible when Auto is enabled, or
            // another account may have since become available.
            if !banner.transfer_blocked && banner.auto_switched_to.is_none() && banner.from_profile == current
                && banner.reset_at > now
                && (agent != AgentKind::Devin || pane.agent_foreground_group(agent).is_some())
                && let Some(next) = self.failover_target(id, profiles, current, agent, now)
            {
                self.auto_resume(ctx, id, &next, now);
            }
            return;
        }
        if pane.tracker.status == Status::NeedsInput || self.team.link(id).is_some() { return; }
        let Some(hit) = self.profiles_rt.get(current).and_then(|rt| rt.quota_hit(profile, profiles::now_unix_secs())) else { return };
        let (screen, cols) = pane.screen_and_cols();
        if crate::agent_prompt::parse(Some(agent), &screen, cols).is_some()
            || crate::agent_prompt::activity(Some(agent), &screen).working { return; }
        self.handle_rate_limit(ctx, id, hit);
    }

    fn live_automation(&self, id: PaneId) -> Option<&crate::automations::Automation> {
        self.active_automation_runs.values().find(|run| run.live_pane == Some(id))
            .and_then(|run| run.live.as_ref()).map(|live| &live.auto)
    }

    fn failover_target(&self, id: PaneId, profiles: &[AgentProfile], current: &str, agent: AgentKind, now: Instant) -> Option<String> {
        if self.pane_mode(id) != tc_core::model::PaneMode::Chat { return None; }
        let automation = self.live_automation(id);
        if automation.is_some_and(|a| a.profile_id.is_some()) { return None; }
        let same_provider = automation.is_some_and(|a| a.model.is_some())
            || self.chats.get(&id).is_some_and(|c| c.compact_requested);
        let device = self.active_agy_profile_id();
        let source = profiles.iter().find(|p| p.id == current && p.agent == agent)?;
        let candidates = profiles.iter().filter(|p| {
            !profiles::same_login(source, p)
                && tc_chat::supported(p.agent)
                && (!same_provider || p.agent == agent)
                && (p.agent != AgentKind::Antigravity || (!self.agy_vault_busy && self.agy_login_pending.is_none()
                && device.as_deref() == Some(p.id.as_str())))
                && self.profiles_rt.get(&p.id).is_some_and(|rt| matches!(self.effective_profile_auth(p, rt),
                    profiles::AuthStatus::SignedIn | profiles::AuthStatus::ApiKey))
        });
        profiles::pick_failover_profile(candidates, &self.profiles_rt, current, agent, &self.settings.failover, now)
            .map(|pr| pr.id.clone())
    }

    fn auto_resume(&mut self, ctx: &egui::Context, id: PaneId, next: &str, now: Instant) {
        self.switch_pane_profile_and_resume(ctx, id, next, true);
        if let Some(pane) = self.panes.get_mut(&id) && let Some(banner) = pane.rate_limit.as_mut() {
            if pane.mode == tc_core::model::PaneMode::Chat && banner.auto_switched_to.as_deref() == Some(next) {
                banner.created_at = now;
                return;
            }
            if let Some(target) = pane.switch_launch.as_ref().filter(|s| s.profile == next) {
                if target.agent == banner.agent { banner.session_id.clone_from(&target.resume); }
                banner.auto_switched_to = Some(next.to_owned());
                banner.created_at = now;
            } else {
                banner.transfer_blocked = true;
                pane.tracker.apply(tc_core::status::Event::RateLimited {
                    message: Some(banner.reason.clone()),
                }, now);
            }
        }
    }

    /// Handles a newly detected rate-limit pause on `pane_id`.
    pub fn handle_rate_limit(&mut self, ctx: &egui::Context, pane_id: PaneId, hit: RateLimitHit) {
        self.team.limit(pane_id, hit.retry_after);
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

        let next = (self.settings.failover.mode == FailoverMode::Auto
            && self.panes.get(&pane_id).is_some_and(|p| !p.draft_blocks_switch(agent) && !p.has_pending_command()))
            .then(|| self.failover_target(pane_id, &profiles, &from_profile, agent, now)).flatten();
        if let Some(pane) = self.panes.get_mut(&pane_id) {
            pane.rate_limit_dismissed = false;
            pane.rate_limit = Some(RateLimitBanner {
                from_profile: from_profile.clone(),
                agent,
                reason: hit.reason.clone(),
                estimated_reset: hit.retry_after.is_none(),
                reset_at,
                created_at: now,
                session_id,
                auto_switched_to: None,
                transfer_blocked: false,
            });
            if let Some(next) = next {
                self.auto_resume(ctx, pane_id, &next, now);
                return;
            }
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
            if self.team.link(pane_id).is_some() && let Some(pane) = self.panes.get(&pane_id) {
                let text = tf("{} hit its usage limit ({} / {}).", &[&pane.name(), agent.label(), &from_profile]);
                self.toast_with(ToastKind::Warn, text, Some((t("Show").into(), Action::FocusPane(pane_id))));
            } else {
                self.toast_with(
                    ToastKind::Warn,
                    tf("{} hit its usage limit. Choose another account to resume.", &[&from_profile]),
                    Some((t("Accounts").into(), Action::OpenProfiles)),
                );
            }
        }
        self.push_companion_now();
    }

    /// A driver that exits before Ready never accepted the resumed session.
    /// Reopen the source copy without importing the failed destination's files
    /// or submitting another turn. A fresh generation ignores late events.
    pub(crate) fn restore_failed_chat_resume(&mut self, id: PaneId) -> bool {
        let Some(chat) = self.chats.get_mut(&id) else { return false };
        let Some(source) = chat.resume_source.take() else { return false };
        let Some(pane) = self.panes.get_mut(&id) else { return false };
        let Some(target) = pane.active_profile.clone() else { return false };
        if chat.driver_ready || source == target { return false; }
        let agent = chat.agent;
        let project = pane.project;
        let message = tf("Could not start {}. Returned to {} without resending the task.", &[&target, &source]);
        chat.stop_driver();
        chat.turn_state = tc_chat::TurnState::Idle;
        chat.push_system(message.clone(), true);
        pane.active_profile = Some(source.clone());
        if let Some(banner) = &mut pane.rate_limit {
            banner.transfer_blocked = true;
            banner.auto_switched_to = None;
        }
        pane.tracker.apply(tc_core::status::Event::RateLimited { message: Some(message.clone()) }, Instant::now());
        if self.team.link(id).is_some() {
            self.team.switching(id, &source, agent);
        } else if let Some(proj) = self.project_mut(project)
            && proj.active_profile.as_deref() == Some(&target)
        {
            proj.active_profile = Some(source.clone());
        }
        self.sync_chat_pane_sdk_for_profile(id, agent, &source);
        self.ensure_chat_driver_silent(id);
        self.push_agent_log(LogLevel::Err, Some(project), Some(id), Some(target), message.clone());
        self.toast_err(message);
        self.mark_dirty();
        self.push_companion_now();
        true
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
        if !auto && self.team.read_only(pane_id) { return; }
        let Some(target) = self.profile_by_id(target_profile_id).filter(|p| p.enabled) else {
            self.toast_err(tf("Profile {} not found or disabled.", &[target_profile_id]));
            return;
        };
        self.switch_chat_login(ctx, pane_id, target.agent, Some(&target), auto);
    }

    pub(crate) fn chat_provider_profile(&self, pane: PaneId, agent: AgentKind) -> Option<AgentProfile> {
        let project = self.panes.get(&pane)?.project;
        let chat = self.chats.get(&pane)?;
        let source = chat.pending_handoff.as_ref().filter(|h| h.manual_switch && h.from_agent == agent);
        if profiles::supports_multi_profile(agent)
            && let Some(id) = source.map(|h| &h.from_profile).or_else(|| chat.provider_choices.get(&agent).map(|(id, _)| id))
            && let Some(pr) = self.profile_by_id(id).filter(|p| p.enabled && p.agent == agent)
            && self.profiles_rt.get(id).is_none_or(|rt| rt.is_ready(&pr, Instant::now()))
        {
            return Some(pr);
        }
        self.preferred_profile_for(agent, Some(project))
    }

    /// OpenCode and Copilot use their CLI login. They have no account directory
    /// to migrate or profile catalog to seed, but share the same chat handoff.
    pub(crate) fn switch_cli_chat(&mut self, ctx: &egui::Context, pane_id: PaneId, agent: AgentKind) {
        if !profiles::supports_profile(agent) {
            self.switch_chat_login(ctx, pane_id, agent, None, false);
        }
    }

    fn switch_chat_login(
        &mut self, ctx: &egui::Context, pane_id: PaneId, agent: AgentKind,
        profile: Option<&AgentProfile>, auto: bool,
    ) {
        let profile_id = profile.map(|pr| pr.id.clone());
        let login = profile_id.as_deref().unwrap_or_else(|| agent.slug());
        if agent == AgentKind::Antigravity && !self.agy_launch_ready(Some(login)) {
            return;
        }
        // Never type commands into a shell or interrupt a user-started process.
        if self.pane_mode(pane_id) != tc_core::model::PaneMode::Chat {
            if !auto { self.toast(t("Open this conversation in Chat to switch accounts.").into()); }
            return;
        }
        if !tc_chat::supported(agent) && (!tc_chat::interactive(agent) || profile.is_some() || auto || self.team.link(pane_id).is_some()) {
            self.toast_err(t("This provider has no native chat driver.").into());
            return;
        }
        if !auto && self.chats.get(&pane_id).is_some_and(|c| c.turn_state.is_busy()
            && c.turn_state != tc_chat::TurnState::Connecting) {
            self.toast(t("Stop or wait for the current turn before switching accounts").into());
            return;
        }
        let profiles = self.effective_profiles();
        let Some((project_id, pane_cwd, from_profile_id, from_agent, mut session_id)) =
            self.panes.get(&pane_id).map(|p| {
                let cwd = if !p.cwd.as_os_str().is_empty() {
                    p.cwd.clone()
                } else {
                    self.project(p.project).map(|pr| pr.path.clone()).unwrap_or_default()
                };
                let from_agent = self.chats.get(&pane_id).map(|c| c.agent).or(p.tracker.agent).or(p.last_agent).unwrap_or(agent);
                let from_id = self
                    .resolved_pane_profile_id(p, from_agent, &profiles)
                    .unwrap_or_else(|| from_agent.slug().to_string());
                let sid = self
                    .chats
                    .get(&pane_id)
                    .and_then(|c| c.session_id.clone())
                    .or_else(|| p.agent_session.clone())
                    .or_else(|| p.rate_limit.as_ref().filter(|b| b.agent == from_agent && b.from_profile == from_id)
                        .and_then(|b| b.session_id.clone()));
                (
                    p.project,
                    cwd,
                    from_id,
                    from_agent,
                    sid,
                )
            })
        else {
            return;
        };

        let data = paths::data_dir();
        let preset = self.preset_for_agent(agent);
        let same_agent = from_agent == agent;
        if same_agent {
            let Some(target) = profile else { return };
            let home = paths::home_dir();
            let codex_root = |profile: &AgentProfile| {
                self.model_target(preset.clone(), Some(project_id), Some(&profile.id)).ok()
                    .map(|t| t.config_roots().codex)
                    .unwrap_or_else(|| profiles::resolved_config_dir(profile, &home, data))
            };
            let to_root = if agent == AgentKind::Codex { codex_root(target) }
                else { profiles::resolved_config_dir(target, &home, data) };
            let source = profiles.iter().find(|p| p.id == from_profile_id && p.agent == from_agent);
            let roots = profiles::session_roots(source, &home, data);
            let from_root = match from_agent {
                AgentKind::Claude => roots.claude,
                AgentKind::Codex => source.map(codex_root).unwrap_or(roots.codex),
                AgentKind::Antigravity => roots.antigravity,
                AgentKind::Gemini => roots.gemini,
                _ => source.map(|p| profiles::resolved_config_dir(p, &home, data)).unwrap_or_else(|| to_root.clone()),
            };
            let has_turn = self.chats.get(&pane_id).is_some_and(|c| c.has_turns);
            if !has_turn && self.chats.get(&pane_id).is_some_and(|c|
                (c.items.is_empty() || c.pending_handoff.is_some()) && !c.needs_rehydrate)
            {
                // Some providers allocate a provisional ID before the first turn.
                session_id = None;
            }
            if let Some(sid) = &session_id {
                if !tc_agent::sessions::copy_session_between_roots(agent, &pane_cwd, &from_root, &to_root, sid) {
                    self.toast_err(t("Switch paused. Session history is missing, locked or has conflicting changes. The original tab is still active.").into());
                    return;
                }
            } else if has_turn {
                self.toast_err(t("Switch paused. Could not identify this session yet. Retry after the agent saves it.").into());
                return;
            }
        }

        // Pure Chat UI panes switch accounts in-place by stopping the current structured driver,
        // migrating the session file across isolated roots when same-provider, and reconnecting.
        let keep_sid = same_agent && session_id.is_some();
        let retry_compact = auto && self.chats.get(&pane_id).is_some_and(|c| c.compact_requested);
        if retry_compact && !keep_sid { return; }
        let now = Instant::now();
        if let Some(pane) = self.panes.get_mut(&pane_id) {
            pane.active_profile = profile_id.clone();
            pane.preset = Some(preset.id.clone());
            pane.last_agent = Some(agent);
            pane.tracker.agent = Some(agent);
            if auto {
                if let Some(banner) = &mut pane.rate_limit {
                    banner.auto_switched_to = profile_id.clone();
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
        if self.team.link(pane_id).is_some() {
            self.team.switching(pane_id, login, agent);
        } else if let Some(proj) = self.project_mut(project_id) {
            proj.active_profile = profile_id.clone();
            proj.preset = Some(preset.id.clone());
        }
        let mut auto_handoff_resume = false;
        if same_agent {
            self.sync_chat_pane_sdk_for_profile(pane_id, agent, login);
            if let Some(chat) = self.chats.get_mut(&pane_id) {
                chat.pending_driver_reconnect = false;
                chat.recent_sessions.clear();
                chat.sessions_loading = false;
                chat.stop_driver();
                // Manual selections are reflected in the picker. Only a real
                // failover is part of the conversation.
                if auto && keep_sid {
                    chat.push_system(tf("Usage limit · Auto-switched from {} to {}", &[&from_profile_id, login]), false);
                } else if !keep_sid {
                    chat.session_id = None;
                }
                chat.last_error = None;
            }
        } else {
            let secrets = self.known_profile_secrets();
            self.archive_native_subagents(pane_id);
            let mut carried_items: Vec<tc_chat::ChatItem> = Vec::new();
            let mut carried_next_id = 1u64;
            let mut carried_history: Vec<String> = Vec::new();
            let mut carried_plan: Vec<tc_chat::PlanStep> = Vec::new();
            let mut carried_plan_exp: Option<String> = None;
            let mut pending_handoff: Option<crate::chat::PendingChatHandoff> = None;

            if let Some(old) = self.chats.get_mut(&pane_id) {
                old.stop_driver();
                let has_convo = old.items.iter().any(|it| {
                    matches!(
                        it,
                        tc_chat::ChatItem::User { .. } | tc_chat::ChatItem::Assistant { .. }
                    )
                });
                if has_convo && old.pending_handoff.is_none() {
                    let full_md = crate::chat::build_chat_handoff_transcript(
                        &old.items,
                        &old.plan,
                        24_000,
                    );
                    let inline_md = crate::chat::build_chat_handoff_transcript(
                        &old.items,
                        &old.plan,
                        6_000,
                    );
                    let safe_full = profiles::redact_secrets(&full_md, &secrets);
                    let safe_inline = profiles::redact_secrets(&inline_md, &secrets);
                    pending_handoff = Some(crate::chat::PendingChatHandoff {
                        from_agent,
                        from_profile: from_profile_id.clone(),
                        manual_switch: !auto,
                        source_session: if auto { None } else { session_id },
                        full_context: Some(safe_full),
                        inline_context: safe_inline,
                    });
                }
                carried_items = std::mem::take(&mut old.items);
                for it in &mut carried_items {
                    match it {
                        tc_chat::ChatItem::Assistant { done, .. }
                        | tc_chat::ChatItem::Thinking { done, .. } => *done = true,
                        tc_chat::ChatItem::ToolCall { status, .. }
                            if *status == tc_chat::ToolStatus::Running =>
                        {
                            *status = tc_chat::ToolStatus::Done;
                        }
                        _ => {}
                    }
                }
                carried_next_id = old.next_item_id;
                carried_history = std::mem::take(&mut old.prompt_history);
                carried_plan = std::mem::take(&mut old.plan);
                carried_plan_exp = old.plan_explanation.take();
            }

            let mut fresh = crate::chat::ChatSession::new(agent, None, None);
            fresh.mode = self.default_chat_mode_for(agent);
            if let Some(old) = self.chats.get_mut(&pane_id) {
                if pending_handoff.is_none() {
                    pending_handoff = old.pending_handoff.take();
                }
                fresh.agents = std::mem::take(&mut old.agents);
                fresh.provider_spans = std::mem::take(&mut old.provider_spans);
                if carried_next_id > fresh.provider_spans.last().map_or(1, |&(end, _)| end) {
                    fresh.provider_spans.push((carried_next_id, from_agent));
                }
                fresh.provider_choices = std::mem::take(&mut old.provider_choices);
                if old.model.is_some() {
                    fresh.provider_choices.insert(from_agent, (from_profile_id.clone(), tc_chat::SessionSettings {
                        model: old.model.take(), effort: old.effort.take(), mode: None,
                    }));
                }
                if !auto && let Some((id, choice)) = fresh.provider_choices.get(&agent)
                    && id == login
                {
                    fresh.model.clone_from(&choice.model);
                    fresh.effort.clone_from(&choice.effort);
                }
                fresh.sent_at = std::mem::take(&mut old.sent_at);
                fresh.plan_collapsed = old.plan_collapsed;
                fresh.plan_dismissed = old.plan_dismissed;
                fresh.proposed_plan = old.proposed_plan.take();
                fresh.composer_text = std::mem::take(&mut old.composer_text);
                fresh.attachments = std::mem::take(&mut old.attachments);
                fresh.queued_prompts = std::mem::take(&mut old.queued_prompts);
                fresh.queue_mode = old.queue_mode;
                fresh.queue_edit = old.queue_edit.take();
                fresh.queue_collapsed = old.queue_collapsed;
                fresh.driver_gen = old.driver_gen;
            }
            fresh.items = carried_items;
            fresh.next_item_id = fresh.next_item_id.max(carried_next_id);
            fresh.prompt_history = carried_history;
            fresh.plan = carried_plan;
            fresh.plan_explanation = carried_plan_exp;
            // Browsing other providers never creates a turn. Returning to the
            // same login can resume the original conversation without an excerpt.
            if !auto && let Some(h) = &pending_handoff
                && h.manual_switch && h.from_agent == agent && h.from_profile == login
                && let Some(sid) = &h.source_session
            {
                fresh.session_id = Some(sid.clone());
                fresh.has_turns = true;
                fresh.needs_rehydrate = fresh.items.is_empty();
                if let Some(pane) = self.panes.get_mut(&pane_id) {
                    pane.agent_session = Some(sid.clone());
                }
            } else {
                fresh.pending_handoff = pending_handoff;
            }
            if auto && fresh.pending_handoff.is_some() {
                fresh.push_system(tf("Auto-handed over from {} ({}) to {} ({}) — continuing task…",
                    &[from_agent.label(), &from_profile_id, agent.label(), login]), false);
                auto_handoff_resume = true;
            }
            self.chats.insert(pane_id, fresh);
        }
        if same_agent {
            self.ensure_chat_driver_silent(pane_id);
        } else {
            if let Some(id) = &profile_id {
                self.sync_chat_pane_sdk_for_profile(pane_id, agent, id);
            }
            self.ensure_chat_driver(pane_id);
        }
        let submitted = if retry_compact {
            self.submit_compaction(pane_id, true)
        } else if auto && keep_sid {
            self.send_background_chat_turn(pane_id, t(tc_chat::transcript::LIMIT_RETRY_LABEL).into(),
                tc_chat::transcript::LIMIT_RETRY_PROMPT.into())
        } else if auto_handoff_resume {
            let prompt = format!(
                "Continue the interrupted task from {} ({}). Pick up right where the previous agent stopped.",
                from_agent.label(),
                from_profile_id
            );
            self.send_background_chat_turn(
                pane_id,
                format!("Continue task from {}", from_profile_id),
                prompt,
            )
        } else {
            true
        };
        if submitted && auto && (keep_sid || auto_handoff_resume)
            && let Some(chat) = self.chats.get_mut(&pane_id)
        {
            chat.queue_retry_submitted();
        }
        if auto && keep_sid && let Some(chat) = self.chats.get_mut(&pane_id) {
            chat.resume_source = Some(from_profile_id);
            if !submitted && self.restore_failed_chat_resume(pane_id) { return; }
        }
        if auto {
            let msg = if !submitted {
                // The new login is active, but the driver rejected the continuation.
                // Do not retry blindly or replace the user's draft with that prompt.
                let note = tf("Switched to {}, but the task did not resume. Check the connection and selected model before continuing.", &[login]);
                if let Some(chat) = self.chats.get_mut(&pane_id) {
                    chat.push_system(note.clone(), true);
                }
                note
            } else if auto_handoff_resume {
                tf("Auto-handed over to {} ({})", &[agent.label(), login])
            } else {
                tf("Auto-switched to {}", &[login])
            };
            self.push_agent_log(LogLevel::Failover, Some(project_id), Some(pane_id), profile_id, msg.clone());
            if !submitted { self.toast_err(msg); } else { self.toast_ok(msg); }
        }
        self.force_usage_refresh_now(ctx, agent == AgentKind::Antigravity);
        self.mark_dirty();
        self.push_companion_now();
    }

    /// Copy only the explicitly selected project conversation. A live CLI is
    /// handled by the normal switch path, which owns the original terminal.
    pub(crate) fn prepare_codex_resume(&mut self, preset: &Preset, id: &str, source: &str, dest: &str) -> bool {
        let Some(project) = self.active_project() else { return false };
        if self.panes.values().any(|p| p.is_live() && p.agent_session.as_deref() == Some(id)
            && p.tracker.agent.or(p.last_agent) == Some(AgentKind::Codex)) {
            return true;
        }
        let roots = |account| self.model_target(preset.clone(), self.active, Some(account)).map(|t| t.config_roots().codex);
        let (Ok(from), Ok(to)) = (roots(source), roots(dest)) else {
            self.toast_err(t("Check that both Codex accounts are still enabled.").into());
            return false;
        };
        if !tc_agent::sessions::copy_codex_project_session(&project.path, &from, &to, id) {
            self.toast_err(t("Could not copy this session. Check the project, file locks and conflicting changes on the two accounts.").into());
            return false;
        }
        self.invalidate_project_session_cache(project.id);
        true
    }

    /// Both Run Agent and the session list can select an existing thread
    /// while the user is looking at another tab. Reveal it after a successful
    /// transfer only. Automatic failover must never move focus.
    pub(crate) fn reveal_open_session(&mut self, ctx: &egui::Context, id: PaneId, profile: Option<&str>) {
        if self.team.read_only(id) {
            self.focus_pane(id);
            return;
        }
        let Some(pane) = self.panes.get(&id) else { return };
        if pane.tracker.agent.or(pane.last_agent) == Some(AgentKind::Codex)
            && let Some(dest) = profile
            && self.resolved_pane_profile_id(pane, AgentKind::Codex, &self.effective_profiles()).as_deref() != Some(dest)
        {
            self.switch_pane_profile_and_resume(ctx, id, dest, false);
            if self.panes.get(&id).and_then(|p| p.active_profile.as_deref()) != Some(dest) { return; }
        }
        self.ensure_terminals_visible();
        self.focus_pane(id);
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
        // A live thread must switch in its existing tab before changing the
        // project's account, so a failed transfer leaves the source selected.
        if let Some(live) = self
            .panes
            .values()
            .find(|p| p.is_live() && p.project == project && p.tracker.agent == Some(agent) && p.agent_session.as_deref() == Some(session_id.as_str()))
            .map(|p| p.id)
        {
            self.reveal_open_session(ctx, live, profile_id.as_deref());
            return;
        }
        self.active = Some(project);
        self.show_focus();
        self.ensure_terminals_visible();
        if !self.launch_account_available(agent, profile_id.as_deref()) {
            return;
        }
        if let Some(prof_id) = &profile_id
            && let Some(p) = self.project_mut(project)
        {
            p.active_profile = Some(prof_id.clone());
        }
        if tc_chat::interactive(agent) {
            self.create_native_tab(ctx, project, agent, profile_id, Some(session_id));
        } else {
            self.toast_err(t("This saved provider has no native chat driver.").into());
        }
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
                if !self.launch_account_available(kind, profile_id.as_deref()) {
                    return;
                }
                if let Some(prof_id) = &profile_id
                    && let Some(p) = self.project_mut(project)
                {
                    p.active_profile = Some(prof_id.clone());
                }
                let preset = self.preset_for_agent(kind);
                self.run_agent_preset_with_profile(ctx, preset, Launch::New, Some(0), profile_id);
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
        let all: Vec<_> = self.effective_profiles().into_iter()
            .filter(|p| p.agent != AgentKind::Antigravity || self.is_agy_profile_active(&p.id)).collect();
        if let Some(id) = profile_id.as_ref()
            && !all.iter().any(|p| p.id == *id && p.enabled)
        {
            self.toast(tf("Account {} is unavailable. Check Accounts before launching.", &[id]));
            return;
        }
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
        if tc_chat::supported(agent) {
            self.create_native_tab(ctx, project, agent, profile.map(|p| p.id), None);
        } else {
            let preset = self.preset_for_agent(agent);
            self.run_agent_preset_with_profile(ctx, preset, Launch::New, Some(0), profile.map(|p| p.id));
        }
    }

    fn can_open_login_terminal(&self) -> bool {
        self.active.is_some() || !self.projects.is_empty()
    }

    /// Runs an interactive login session inside a terminal pane with `profile_id`'s isolated auth
    /// directory (`CLAUDE_CONFIG_DIR` / `CODEX_HOME`), or via OS keyring backup+clear for Antigravity.
    pub fn login_profile(&mut self, ctx: &egui::Context, profile_id: &str) {
        let Some(profile) = self.profile_by_id(profile_id) else { return };
        if profile.agent == AgentKind::Antigravity {
            self.agy_login_profile(&profile.id);
            return;
        }
        self.open_login_terminal(ctx, &profile);
    }

    fn open_login_terminal(&mut self, ctx: &egui::Context, profile: &AgentProfile) -> Option<PaneId> {
        if self.active.is_none() {
            if let Some(first_id) = self.projects.first().map(|p| p.id) {
                self.active = Some(first_id);
            } else {
                self.toast(t("Add a project first.").into());
                return None;
            }
        }
        self.dialog = None;
        self.monitor_popover = false;
        let env = profiles::profile_env(profile, &paths::home_dir(), paths::data_dir());
        let mut unset = profiles::profile_unset_env(profile);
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
            return Some(pane);
        }
        None
    }

    /// Triggers an async connection & auth health check for `profile_id`.
    pub fn test_profile(&mut self, profile_id: String) {
        let Some(profile) = self.profile_by_id(&profile_id) else { return };
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT_TEST: AtomicU64 = AtomicU64::new(1);
        let request = NEXT_TEST.fetch_add(1, Ordering::Relaxed);
        self.profiles_rt.entry(profile_id.clone()).or_default().connection = Some(ConnectionTest::Testing(request));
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
            let _ = tx.send(AppMsg::ProfileTest(profile_id, request, res));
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
        // A different pane on this account may be waiting for a permission or an answer.
        for pane in self.panes.values_mut() {
            if pane.rate_limit.as_ref().is_some_and(|b| b.from_profile == profile_id && b.auto_switched_to.is_none()) {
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
                    self.notified.insert(pane.id, pane.tracker.ask);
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
                // Closing a switch notification must not erase the source account's
                // cooldown or disable limit detection on the destination.
                if banner.auto_switched_to.is_some() { return; }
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
        if self.usage_scan_running || self.usage_scan_at.is_some_and(|t| now.saturating_duration_since(t) < Duration::from_secs(2)) {
            self.usage_scan_pending = true;
        } else {
            self.usage_scan_at = None;
        }
    }

    /// Forces an immediate real-time usage rescan (invalidating any in-flight scan generation and
    /// launching live Antigravity quota refresh in parallel without blocking on other agents).
    pub fn force_usage_refresh_now(&mut self, ctx: &egui::Context, invalidate_agy: bool) {
        self.usage_scan_gen = self.usage_scan_gen.wrapping_add(1);
        self.codex_poll_at = None;
        for pr in self.effective_profiles().iter().filter(|p| p.agent == AgentKind::Devin) {
            if let Some(rt) = self.profiles_rt.get_mut(&pr.id) {
                rt.usage_updated = None;
            }
        }
        self.usage_scan_at = None;
        if self.usage_scan_running {
            self.usage_scan_pending = true;
        }
        if invalidate_agy {
            self.agy_quota_retry_at = None;
            self.agy_quota_fail_streak = 0;
            self.refresh_agy_usage_now(ctx);
        }
        ctx.request_repaint();
    }

    pub(crate) fn apply_profile_usage_report(
        &mut self,
        id: &str,
        mut report: tc_agent::sessions::ProfileUsageReport,
        now: Instant,
    ) -> ProfileUsageApplyResult {
        let saved = self.is_agy_profile_saved(id);
        let slot = self.settings.profiles.iter_mut().find(|p| p.id == id);
        let rt = self.profiles_rt.entry(id.to_string()).or_default();
        // Concurrent agy processes append to the same logs. An older tab writing another
        // email cannot rename a known vault slot. Explicit sign-in resets this binding.
        if saved && let Some(profile) = slot.as_deref().filter(|p| p.agent == AgentKind::Antigravity)
            && let Some(bound) = profile.cached_email.as_ref().or(rt.usage.account_email.as_ref())
        {
            report.account_email = Some(bound.clone());
        } else if report.signed_in == Some(false) {
            report.account_email = None;
            report.plan_type = None;
        }
        let was_limited = matches!(
            rt.state,
            ProfileState::RateLimited | ProfileState::Cooldown
        );
        let email_changed = match (
            rt.usage.account_email.as_deref(),
            report.account_email.as_deref(),
        ) {
            (Some(old), Some(new)) => !old.eq_ignore_ascii_case(new),
            (None, Some(_)) => rt.usage_updated.is_some(),
            _ => false,
        };
        let auth_changed = rt.usage.signed_in == Some(false)
            && report.signed_in == Some(true);
        let fresh_quota_ok = !rt.workspace_out_of_credits() && report.quota_fetched_at_unix.is_some_and(|t| {
            rt.rate_limited_at_unix.is_some_and(|lim| t > lim)
        }) && (report.window_5h.used_percent.is_some() || report.window_weekly.used_percent.is_some())
            && report.window_5h.used_percent.is_none_or(|u| u < 100.0)
            && report.window_weekly.used_percent.is_none_or(|u| u < 100.0);
        if email_changed || report.signed_in == Some(false) {
            rt.live_plan_type = None;
        }
        rt.tokens_in = report.recent_24h.input;
        rt.tokens_out = report.recent_24h.output;
        rt.usage = report;
        rt.usage_updated = Some(now);
        let mut meta_changed = false;
        if let Some(slot) = slot {
            let signed_out = !saved && rt.usage.signed_in == Some(false);
            let changed = rt.usage.account_email.as_deref().zip(slot.cached_email.as_deref())
                .is_some_and(|(next, prev)| !prev.eq_ignore_ascii_case(next));
            if (signed_out || rt.usage.account_email.is_some()) && slot.cached_email != rt.usage.account_email {
                slot.cached_email.clone_from(&rt.usage.account_email);
                meta_changed = true;
            }
            if (changed || signed_out || rt.usage.plan_type.is_some()) && slot.cached_plan != rt.usage.plan_type {
                slot.cached_plan.clone_from(&rt.usage.plan_type);
                meta_changed = true;
            }
        }
        ProfileUsageApplyResult {
            meta_changed,
            clear_limit: was_limited && (email_changed || auth_changed || fresh_quota_ok),
        }
    }

    /// Launches a dedicated non-blocking `agy usage --json` fetch for the currently active
    /// Antigravity account immediately so switching accounts updates quota without waiting on any
    /// older scan or Claude/Codex file walks.
    pub fn refresh_agy_usage_now(&mut self, ctx: &egui::Context) {
        let Some(profile_id) = self.active_agy_profile_id() else {
            return;
        };
        if self.agy_vault_busy || self.agy_login_pending.is_some() || self.agy_unauthenticated.contains(&profile_id) {
            return;
        }
        #[cfg(debug_assertions)]
        if let Some(home) = std::env::var_os("TERNARYCODE_AGENT_HOME") {
            // Exercise the production message path without running the user's CLI.
            let path = Path::new(&home).join(format!("{}.usage.json", profiles::sanitize_id(&profile_id)));
            if let Ok(raw) = std::fs::read_to_string(path) {
                self.agy_quota_scan_gen = self.agy_quota_scan_gen.wrapping_add(1);
                self.agy_quota_refreshing = true;
                let snapshot = tc_agent::sessions::parse_agy_usage_json(&raw, profiles::now_unix_secs())
                    .ok_or_else(|| "Invalid fixture".to_string());
                let _ = self.app_tx.send(AppMsg::AgyQuotaUpdated {
                    scan_gen: self.agy_quota_scan_gen, cache_gen: agy_quota_cache_gen(), profile_id, email: None, snapshot,
                });
                ctx.request_repaint();
            }
            return;
        }
        let Some(prof) = self.profile_by_id(&profile_id) else {
            return;
        };
        if self.agy_ensure_live_acl_shared(ctx) {
            return;
        }
        invalidate_agy_quota_cache();
        self.agy_quota_scan_gen = self.agy_quota_scan_gen.wrapping_add(1);
        let scan_gen = self.agy_quota_scan_gen;
        let cache_gen = agy_quota_cache_gen();
        self.agy_quota_refreshing = true;
        self.agy_quota_retry_at = None;

        let home = paths::home_dir();
        let data = paths::data_dir().to_path_buf();
        let root = profiles::resolved_config_dir(&prof, &home, &data);
        let agy_switched_at = self.agy_switched_at;
        let agy_program = self
            .settings
            .presets()
            .into_iter()
            .find(|pr| pr.agent == Some(AgentKind::Antigravity))
            .and_then(|pr| tc_core::agent::split_command_line(&pr.command))
            .map(|(prog, _)| prog)
            .unwrap_or_else(|| "agy".to_string());

        let mut penv = self.base_env.clone();
        let mut punset: Vec<String> = Vec::new();
        let extra = profiles::profile_env(&prof, &home, &data);
        for k in profiles::profile_unset_env(&prof) {
            if !extra.contains_key(k) {
                penv.retain(|(ek, _)| ek != k);
                punset.push(k.to_string());
            }
        }
        for (k, v) in extra {
            penv.retain(|(ek, _)| ek != &k);
            penv.push((k, v));
        }
        // The user's own PATH (an app opened from Finder has not got it); `fetch_agy_usage_live`
        // adds the usual install folders to it. Not known yet right after launch: it is then
        // read off the UI thread (reading it runs the user's login shell, which can take seconds).
        let user_path = self.lsp.path_env.clone();

        let tx = self.app_tx.clone();
        let ctx_bg = ctx.clone();
        self.rt.spawn_blocking(move || {
            let user_path = user_path.unwrap_or_else(tc_lsp::servers::user_path);
            penv.retain(|(k, _)| !k.eq_ignore_ascii_case("PATH"));
            penv.push(("PATH".into(), user_path.to_string_lossy().into_owned()));
            let snapshot = tc_agent::sessions::fetch_agy_usage_live(&agy_program, &penv, &punset);
            let email = tc_agent::sessions::antigravity_auth_email_since(&root, agy_switched_at);
            let _ = tx.send(AppMsg::AgyQuotaUpdated {
                scan_gen,
                cache_gen,
                profile_id,
                email,
                snapshot,
            });
            ctx_bg.request_repaint();
        });
        ctx.request_repaint();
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
            CompanionCmd::ChatProviders { request, reply } => {
                if !reply.is_closed() {
                    let result = self.companion_chat_providers(ctx, request);
                    let _ = reply.send(result);
                }
            }
            CompanionCmd::ReadChat { pane, thread, query, reply } => {
                if !self.team.inline(pane)
                    && (!matches!(query, crate::companion::native::Query::QueueImage(..)) || !self.team.read_only(pane))
                    && self.panes.get(&pane).is_some_and(|p| p.is_companion_active() && p.mode == tc_core::model::PaneMode::Chat)
                    && let Some(chat) = self.chats.get(&pane)
                {
                    let page = crate::companion::native::read(chat, &self.known_profile_secrets(), &thread, query);
                    let _ = reply.send(page);
                }
            }
            CompanionCmd::Queue { request, files, reply } => {
                let result = if reply.is_closed() { serde_json::Value::Null } else {
                    self.companion_queue(request, files.clone())
                };
                if result["ok"] != true {
                    for file in files { let _ = std::fs::remove_file(file.path); }
                }
                let _ = reply.send(result);
            }
            CompanionCmd::EditDraft { pane, turn, version, text, operation, files, reply } => {
                let result = if reply.is_closed() { serde_json::Value::Null } else {
                    self.edit_companion_draft(pane, version, text, &operation, files.clone(), turn.as_deref())
                };
                if result.get("draft").is_none() {
                    for file in files { let _ = std::fs::remove_file(file.path); }
                }
                let _ = reply.send(result);
            }
            CompanionCmd::SendInput { pane, text, enter } => {
                if self.team.read_only(pane) { return; }
                if self.pane_mode(pane) == tc_core::model::PaneMode::Chat {
                    if let Some(p) = self.panes.get_mut(&pane) {
                        p.remote_opened = true;
                    }
                    let clean = text.replace("\r\n", "\n");
                    let clean = if enter { clean.trim_end_matches(['\r', '\n']) } else { clean.as_str() };
                    if enter && !clean.trim().is_empty() {
                        // Keep the desktop draft and its local attachments separate. A remote
                        // submission must not take keyboard focus from the desktop user.
                        self.ensure_chat_session(pane);
                        if !self.submit_chat_context(pane, clean)
                            && let Some(chat) = self.chats.get_mut(&pane)
                        {
                            // The HTTP request was already accepted. Keep the message visible.
                            chat.queued_prompts.push_back(crate::chat::QueuedPrompt {
                                text: clean.into(), attachments: vec![],
                            });
                        }
                    } else if !clean.is_empty() {
                        self.send_prompt_to_pane(ctx, pane, clean, false);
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
            CompanionCmd::ChatAction { pane, action, value } => self.companion_chat_action(pane, &action, value),
            CompanionCmd::OpenLink { pane, url } => {
                if let Some(p) = self.panes.get(&pane) {
                    self.open_web_in(p.project, &url, true);
                }
            }
            CompanionCmd::MarkSeen(id) => self.actions.push(crate::actions::Action::MarkSeen(id)),
            CompanionCmd::QuickAction { pane, kind } => {
                if self.team.read_only(pane) { return; }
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
                            } else if self.chats.get(&pane).is_some_and(|c| c.pending_question.is_some()) {
                                self.chat_dismiss_question(pane);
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
                if self.team.read_only(pane) { return; }
                if self.pane_mode(pane) == tc_core::model::PaneMode::Chat {
                    self.companion_answer_chat(pane, &prompt_id, option, text, checked, cancel);
                    self.push_companion_now();
                    return;
                }
                if let Err(e) = self.start_answer(ctx, pane, Some((&prompt_id, form_id.as_deref())), option, text.as_deref(), checked.as_deref(), cancel) {
                    self.push_agent_log(LogLevel::Warn, None, Some(pane), None, format!("Phone answer not sent: {e}"));
                }
                self.push_companion_now();
            }
            CompanionCmd::SwitchProfile { pane, profile_id } => {
                if self.team.read_only(pane) { return; }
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
            CompanionCmd::NewWorktree { project, agent, profile_id, name } => {
                if self.project(project).is_some_and(|p| !p.is_worktree() && p.git.is_some())
                    && self.launch_account_available(agent, profile_id.as_deref())
                {
                    self.create_worktree(project, Some(self.preset_for_agent(agent).id), name, "HEAD".into(),
                        None, profile_id, None, None);
                }
            }
            CompanionCmd::ClosePane { pane } => {
                if self.team.read_only(pane) { return; }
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
    pub fn build_companion_snapshot(&mut self) -> CompanionSnapshot {
        self.refresh_active_projects();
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
                            .filter(|p| p.is_companion_active() && !self.team.inline(p.id))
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
                    active: self.sidebar_active_until.contains_key(&pr.id),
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
            .filter(|p| p.is_companion_active() && !self.team.inline(p.id))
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
                let wrapped = pane_agent.filter(|a| profiles::supports_profile(*a));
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
                    chat: self.chats.get(&p.id).filter(|_| p.mode == tc_core::model::PaneMode::Chat)
                        .map(|chat| {
                            let mut v = crate::companion::native::snapshot(chat, &secrets, !self.team.read_only(p.id));
                            v["repository"] = proj.is_some_and(|pr| pr.git.is_some()).into();
                            v["branch_source"] = (p.branch.is_none() && !self.team.read_only(p.id)).into();
                            let tasks = self.project_tasks(p.id, Some(&secrets));
                            if !tasks.is_empty() {
                                v["agents"] = crate::companion::native::agent_rows(tasks, &secrets);
                            }
                            v
                        }),
                    read_only: self.team.read_only(p.id),
                    parent_pane: self.team.link(p.id).map(|link| link.parent).or_else(|| p.branch.as_ref()?.source),
                    attention: p.tracker.wants_attention() || rate_limit.is_some() || prompt.is_some(),
                    id: p.id,
                    project_id: p.project,
                    parent_project_id: proj.and_then(|x| x.parent),
                    project_name: self.project_label(p.project),
                    label: p.label(),
                    task,
                    branch: proj.and_then(|x| x.git.as_ref()).map(|g| g.branch.clone()),
                    provider: pane_agent.map(|a| a.label().into()),
                    profile: pane_agent.and_then(|a| self.resolved_pane_profile_id(p, a, &profiles_cfg)),
                    supports_profiles,
                    status: status_slug(p.tracker.status).into(),
                    status_label: crate::ui::status::text(p.tracker.status),
                    message: p.tracker.message.as_deref().map(|m| profiles::redact_secrets(m, &secrets)),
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
                        let alone = self.panes.values().filter(|o| agent_of(o) == Some(agent) && o.cwd == p.cwd).count() == 1;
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
            let roots = shown.iter().filter_map(|p| self.project(p.project).map(|pr| (p.id, pr.path.clone()))).collect();
            c.set_history_sources(roots, sources, secrets.clone());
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
                let inactive = prof.agent == AgentKind::Antigravity && !self.is_agy_profile_active(&prof.id);
                let saved = inactive && self.is_agy_profile_saved(&prof.id);
                let auth = self.effective_profile_auth(prof, &rt);
                let available = !inactive && matches!(auth, profiles::AuthStatus::SignedIn | profiles::AuthStatus::ApiKey);
                let active_session = rt.active_panes.first().map(|(_, pid)| self.project_label(*pid));
                let reset_unix_5h = rt.usage.window_5h.resets_at_unix.filter(|&r| r > now_unix);
                let reset_unix_wk = rt.usage.window_weekly.resets_at_unix.filter(|&r| r > now_unix);
                let show_quota = auth != profiles::AuthStatus::NotSignedIn && !inactive && rt.fresh_quota(now_unix);
                let window_5h = (show_quota && rt.has_window_5h(prof)).then(|| crate::companion::CompanionWindowQuota {
                    label: rt.window_5h_label(),
                    used_pct: rt.quota_5h_used_pct(prof),
                    tokens: if inactive { 0 } else { rt.usage.window_5h.tokens.total() },
                    resets_at_unix: reset_unix_5h,
                });
                let window_weekly = (show_quota && rt.has_window_weekly(prof)).then(|| crate::companion::CompanionWindowQuota {
                    label: rt.window_weekly_label(),
                    used_pct: rt.quota_weekly_used_pct(prof),
                    tokens: if inactive { 0 } else { rt.usage.window_weekly.tokens.total() },
                    resets_at_unix: reset_unix_wk,
                });
                let eff_state = match rt.effective_state(now) {
                    ProfileState::Idle if show_quota && rt.is_quota_exhausted(prof, now_unix) => ProfileState::RateLimited,
                    other => other,
                };
                CompanionProfile {
                    models: self.chat_catalog_for_profile(prof.agent, &prof.id).map(|c| c.models).unwrap_or_default(),
                    id: prof.id.clone(),
                    name: prof.name.clone(),
                    provider: prof.agent.label().into(),
                    account_hint: self.profile_display_identity(prof, &rt),
                    plan_type: self.profile_display_plan(prof, &rt),
                    signed_in: (auth != profiles::AuthStatus::Unknown && !saved).then_some(available),
                    state: if saved { "saved" } else { eff_state.slug() }.into(),
                    enabled: prof.enabled,
                    tokens_in: if inactive { 0 } else { rt.tokens_in },
                    tokens_out: if inactive { 0 } else { rt.tokens_out },
                    quota_pct: show_quota.then(|| rt.quota_remaining_pct(prof)).flatten(),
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
                message: profiles::redact_secrets(&e.message, &secrets),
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
        self.provider_windows.clear();
        for p in self.effective_profiles() {
            if !p.enabled || (p.agent == AgentKind::Antigravity && !self.is_agy_profile_active(&p.id)) {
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
                let windows = self.provider_windows.entry(p.agent).or_default();
                if rt.has_window_5h(&p) {
                    let n = rt.usage.window_5h.tokens.total();
                    windows.0 = windows.0.saturating_add(n);
                    total_5h = total_5h.saturating_add(n);
                }
                if rt.has_window_weekly(&p) {
                    let n = rt.usage.window_weekly.tokens.total();
                    windows.1 = windows.1.saturating_add(n);
                    total_weekly = total_weekly.saturating_add(n);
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

    /// Status counts for the provider selected in Settings → Accounts.
    pub fn telemetry_summary(&self, provider: Option<AgentKind>) -> (usize, usize) {
        let now = Instant::now();
        let now_unix = profiles::now_unix_secs();
        let profiles = self.effective_profiles();
        let mut running = 0usize;
        let mut limited = 0usize;
        for p in &profiles {
            if !p.enabled || provider.is_some_and(|a| p.agent != a) {
                continue;
            }
            if let Some(rt) = self.profiles_rt.get(&p.id) {
                match rt.effective_state(now) {
                    ProfileState::Running => running += 1,
                    ProfileState::RateLimited | ProfileState::Cooldown => limited += 1,
                    ProfileState::Idle if rt.is_quota_exhausted(p, now_unix) => limited += 1,
                    ProfileState::Idle | ProfileState::Error => {}
                }
            }
        }
        // Also count live running agent panes even if not mapped to a custom profile.
        let active_panes = self
            .panes
            .values()
            .filter(|p| p.is_live() && matches!(p.tracker.status, Status::Running | Status::NeedsInput)
                && p.tracker.agent.is_some_and(|a| provider.is_none_or(|selected| a == selected)))
            .count();
        (running.max(active_panes), limited)
    }

    /// Canonical ID of the Antigravity profile currently holding `agy`'s live OS keyring login.
    /// Scans `settings.profiles` directly without cloning/sorting the full profile list per frame.
    pub fn active_agy_profile_id(&self) -> Option<String> {
        let configured = &self.settings.profiles;
        let has_any_supported = configured
            .iter()
            .any(|p| profiles::supports_profile(p.agent));
        if !has_any_supported {
            return Some("agy1".to_string());
        }
        if let Some(active) = self.settings.agy_active_account.as_deref()
            && configured
                .iter()
                .any(|p| p.agent == AgentKind::Antigravity && p.id == active)
        {
            return Some(active.to_string());
        }
        let pick = |only_enabled: bool| -> Option<&str> {
            configured
                .iter()
                .filter(|p| p.agent == AgentKind::Antigravity && (!only_enabled || p.enabled))
                .min_by(|a, b| a.fallback_order.cmp(&b.fallback_order).then_with(|| a.id.cmp(&b.id)))
                .map(|p| p.id.as_str())
        };
        pick(true).or_else(|| pick(false)).map(str::to_string)
    }

    /// True if `id` is the Antigravity profile currently active in `agy`'s live OS keyring.
    pub fn is_agy_profile_active(&self, id: &str) -> bool {
        self.active_agy_profile_id().as_deref() == Some(id)
    }

    /// An explicit selection must never fall back to a different account.
    pub(crate) fn launch_account_available(&mut self, agent: AgentKind, requested: Option<&str>) -> bool {
        if let Some(id) = requested
            && !self.profile_by_id(id).is_some_and(|p| p.enabled && p.agent == agent)
        {
            self.toast(tf("Account {} is unavailable. Check Accounts before launching.", &[id]));
            return false;
        }
        agent != AgentKind::Antigravity || self.agy_launch_ready(requested)
    }

    pub(crate) fn agy_launch_ready(&mut self, requested: Option<&str>) -> bool {
        if self.agy_vault_busy || self.agy_login_pending.is_some() {
            self.toast(t("Wait for the Antigravity login change to finish.").into());
            return false;
        }
        if let Some(id) = requested && !self.is_agy_profile_active(id) {
            self.toast(tf("Select {} as the Antigravity device login in Accounts before resuming.", &[id]));
            return false;
        }
        true
    }

    /// True if `id` has a saved credential snapshot in TernaryCode's OS keyring vault.
    pub fn is_agy_profile_saved(&self, id: &str) -> bool {
        self.settings.agy_saved_profiles.iter().any(|s| s == id)
    }

    /// Effective auth status for `prof`: inactive Antigravity profiles reflect whether their
    /// snapshot is saved in the OS keyring vault instead of reading the active account's status.
    pub fn effective_profile_auth(
        &self,
        prof: &AgentProfile,
        rt: &profiles::ProfileRuntime,
    ) -> profiles::AuthStatus {
        if prof.agent == AgentKind::Antigravity && !self.is_agy_profile_active(&prof.id) {
            if self.is_agy_profile_saved(&prof.id) {
                profiles::AuthStatus::SignedIn
            } else {
                profiles::AuthStatus::NotSignedIn
            }
        } else {
            rt.auth_status(prof)
        }
    }

    /// Best human-readable identity string (detected email + optional custom note) so users can
    /// always tell which email each profile's quota belongs to.
    pub fn profile_display_identity(
        &self,
        prof: &AgentProfile,
        rt: &profiles::ProfileRuntime,
    ) -> Option<String> {
        let email = rt
            .usage
            .account_email
            .as_deref()
            .or(prof.cached_email.as_deref())
            .filter(|_| self.effective_profile_auth(prof, rt) != profiles::AuthStatus::NotSignedIn)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let hint = prof
            .account_hint
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        match (email, hint) {
            (Some(e), Some(h)) if !e.eq_ignore_ascii_case(h) => Some(format!("{e} · {h}")),
            (Some(e), _) => Some(e.to_string()),
            (None, Some(h)) => Some(h.to_string()),
            (None, None) => {
                let n = prof.name.trim();
                (!n.is_empty() && !n.eq_ignore_ascii_case(&prof.id)).then(|| n.to_string())
            }
        }
    }

    /// Best subscription plan tier badge (`ULTRA`, `AI PRO`, `FREE`, ...) falling back to persisted
    /// metadata so inactive vault accounts still show their plan across restarts.
    pub fn profile_display_plan(
        &self,
        prof: &AgentProfile,
        rt: &profiles::ProfileRuntime,
    ) -> Option<String> {
        if self.effective_profile_auth(prof, rt) == profiles::AuthStatus::NotSignedIn {
            return None;
        }
        rt.effective_plan()
            .map(str::to_string)
            .or_else(|| prof.cached_plan.clone())
    }

    /// Concise contextual error / rate-limit detail for a profile card so `Error` or `Limited`
    /// pills explain why without requiring the user to hunt through panes.
    pub fn profile_status_detail(
        &self,
        rt: &profiles::ProfileRuntime,
        now: Instant,
    ) -> Option<String> {
        let eff = rt.effective_state(now);
        match eff {
            ProfileState::Error => {
                if let Some(profiles::ConnectionTest::Err(e)) = &rt.connection {
                    return Some(e.clone());
                }
                for (pane_id, pid) in &rt.active_panes {
                    if let Some(pane) = self.panes.get(pane_id)
                        && matches!(pane.tracker.status, Status::Failed(_))
                    {
                        let msg = self
                            .chats
                            .get(pane_id)
                            .and_then(|c| c.last_error.as_deref())
                            .or(pane.tracker.message.as_deref())
                            .map(str::trim)
                            .filter(|s| !s.is_empty());
                        let proj = self.project_label(*pid);
                        return Some(match msg {
                            Some(m) => format!("{proj}: {m}"),
                            None => format!("Last turn failed in {proj}"),
                        });
                    }
                }
                rt.reset_reason.clone()
            }
            ProfileState::RateLimited | ProfileState::Cooldown => {
                let reason = rt.reset_reason.as_deref().map(str::trim).filter(|s| !s.is_empty());
                let rem = rt.reset_remaining_secs(now).map(profiles::format_countdown);
                match (reason, rem) {
                    (Some(r), Some(c)) => Some(tf("Retry in {} · {}", &[&c, r])),
                    (Some(r), None) => Some(r.to_string()),
                    (None, Some(c)) => Some(tf("Retry in {}", &[&c])),
                    (None, None) => None,
                }
            }
            _ => None,
        }
    }

    /// Number of open live Antigravity Chat panes (for restart hint after manual account switch).
    pub fn open_agy_chat_count(&self) -> usize {
        self.panes
            .values()
            .filter(|p| {
                p.mode == tc_core::model::PaneMode::Chat
                    && self.chats.get(&p.id).is_some_and(|c| c.agent == AgentKind::Antigravity)
            })
            .count()
    }

    /// Snapshots the currently active `agy` OS keyring login into vault slot `profile_id`.
    pub fn agy_save_profile_snapshot(&mut self, profile_id: String) {
        if self.agy_vault_busy {
            self.toast(crate::i18n::t("An Antigravity keyring operation is already in progress.").into());
            return;
        }
        let is_update = self.is_agy_profile_saved(&profile_id);
        self.agy_vault_busy = true;
        let tx = self.app_tx.clone();
        let ctx = self.ctx.clone();
        self.rt.spawn_blocking(move || {
            let store = crate::agy_vault::default_store();
            let outcome = match crate::agy_vault::save_current_account(store.as_ref(), &profile_id) {
                Ok(()) => crate::agy_vault::AgyVaultOutcome::Saved {
                    id: profile_id,
                    is_update,
                },
                Err(err) => crate::agy_vault::AgyVaultOutcome::Failed(err),
            };
            let _ = tx.send(AppMsg::AgyVault(outcome));
            ctx.request_repaint();
        });
    }

    /// Manually switches `agy`'s live OS keyring credential to saved Antigravity profile `target_id`.
    /// Automatically backs up the outgoing active Antigravity profile first so rotated OAuth
    /// refresh tokens are preserved cleanly.
    pub fn agy_switch_account(&mut self, target_id: String) {
        if self.agy_vault_busy || self.agy_login_pending.is_some() {
            self.toast(crate::i18n::t("An Antigravity keyring operation is already in progress.").into());
            return;
        }
        if !self
            .effective_profiles()
            .iter()
            .any(|p| p.agent == AgentKind::Antigravity && p.enabled && p.id == target_id)
        {
            return;
        }
        let current_active = self.active_agy_profile_id();
        if current_active.as_deref() == Some(target_id.as_str()) {
            return;
        }
        self.agy_vault_busy = true;
        let tx = self.app_tx.clone();
        let ctx = self.ctx.clone();
        self.rt.spawn_blocking(move || {
            let store = crate::agy_vault::default_store();
            let outcome = match crate::agy_vault::switch_to_account(
                store.as_ref(),
                &target_id,
                current_active.as_deref(),
            ) {
                Ok(backed_up_id) => crate::agy_vault::AgyVaultOutcome::Switched {
                    id: target_id,
                    backed_up_id,
                },
                Err(err) => crate::agy_vault::AgyVaultOutcome::Failed(err),
            };
            let _ = tx.send(AppMsg::AgyVault(outcome));
            ctx.request_repaint();
        });
    }

    /// Backs up the currently active Antigravity login (if different from `target_id`), clears
    /// live `agy` OS keyring credentials, activates `target_id`, and opens an `agy` login tab.
    pub fn agy_login_profile(&mut self, target_id: &str) {
        if self.agy_vault_busy || self.agy_login_pending.is_some() {
            self.toast(crate::i18n::t("An Antigravity keyring operation is already in progress.").into());
            return;
        }
        if !self.can_open_login_terminal() {
            self.toast(t("Add a project first.").into());
            return;
        }
        let target = target_id.to_string();
        let current_active = self.active_agy_profile_id();
        self.agy_vault_busy = true;
        let tx = self.app_tx.clone();
        let ctx = self.ctx.clone();
        self.rt.spawn_blocking(move || {
            let store = crate::agy_vault::default_store();
            let outcome = match crate::agy_vault::prepare_login_for_profile(
                store.as_ref(),
                current_active.as_deref(),
                &target,
            ) {
                Ok(backed_up_id) => crate::agy_vault::AgyVaultOutcome::PreparedProfileLogin {
                    target_id: target,
                    backed_up_id,
                },
                Err(err) => crate::agy_vault::AgyVaultOutcome::Failed(err),
            };
            let _ = tx.send(AppMsg::AgyVault(outcome));
            ctx.request_repaint();
        });
    }

    fn probe_agy_login_log(&self, ctx: &egui::Context) {
        let Some(pending) = self.agy_login_pending.as_ref() else {
            return;
        };
        let Some(prof) = self.profile_by_id(&pending.profile_id) else {
            return;
        };
        let root = profiles::resolved_config_dir(&prof, &paths::home_dir(), paths::data_dir());
        let profile_id = pending.profile_id.clone();
        let started_at = pending.started_at;
        let tx = self.app_tx.clone();
        let ctx_bg = ctx.clone();
        self.rt.spawn_blocking(move || {
            if tc_agent::sessions::antigravity_auth_email_since(&root, Some(started_at)).is_some() {
                let _ = tx.send(AppMsg::AgyLoginEmailDetected { profile_id });
                ctx_bg.request_repaint();
            }
        });
    }

    /// Checks OS keyring after interactive `agy acp --login` completes (or when its pane closes/logs)
    /// and automatically saves the credential to vault, refreshes quota, and reconnects Chats.
    pub fn finalize_agy_profile_login(
        &mut self,
        ctx: &egui::Context,
        profile_id: &str,
        warn_incomplete: bool,
    ) {
        if self.agy_vault_busy {
            if let Some(p) = self.agy_login_pending.as_mut()
                && p.profile_id == profile_id
            {
                p.finalizing = false;
                p.exit_finalize_started = false;
            }
            return;
        }
        let target = profile_id.to_string();
        self.agy_vault_busy = true;
        let tx = self.app_tx.clone();
        let ctx_bg = ctx.clone();
        self.rt.spawn_blocking(move || {
            let store = crate::agy_vault::default_store();
            let outcome = match crate::agy_vault::save_live_login_if_present(store.as_ref(), &target) {
                Ok(true) => crate::agy_vault::AgyVaultOutcome::LoginCompleted { id: target },
                Ok(false) => {
                    if warn_incomplete {
                        crate::agy_vault::AgyVaultOutcome::LoginIncomplete { id: target }
                    } else {
                        // Log flushed moments before Keychain write; allow subsequent probe/exit retry.
                        crate::agy_vault::AgyVaultOutcome::LoginProbeNotReady { id: target }
                    }
                }
                Err(err) => crate::agy_vault::AgyVaultOutcome::Failed(err),
            };
            let _ = tx.send(AppMsg::AgyVault(outcome));
            ctx_bg.request_repaint();
        });
    }

    /// Removes a deleted Antigravity profile's saved snapshot from TernaryCode's OS keyring vault
    /// without touching the currently active live `agy` login.
    pub fn agy_delete_vault_entry(&mut self, id: String) {
        self.agy_vault_busy = true;
        let tx = self.app_tx.clone();
        let ctx = self.ctx.clone();
        self.rt.spawn_blocking(move || {
            let store = crate::agy_vault::default_store();
            let outcome = match crate::agy_vault::delete_saved_account(store.as_ref(), &id) {
                Ok(()) => crate::agy_vault::AgyVaultOutcome::Deleted { id },
                Err(err) => crate::agy_vault::AgyVaultOutcome::Failed(err),
            };
            let _ = tx.send(AppMsg::AgyVault(outcome));
            ctx.request_repaint();
        });
    }

    /// Moves a saved Antigravity vault entry when its profile ID is renamed.
    pub fn agy_rename_vault_entry(&mut self, old_id: String, updated: AgentProfile) {
        let new_id = updated.id.clone();
        self.pending_agy_rename = Some(updated);
        if !self.is_agy_profile_saved(&old_id) {
            self.handle_agy_vault_outcome(&self.ctx.clone(), crate::agy_vault::AgyVaultOutcome::Renamed { old_id, new_id });
            return;
        }
        self.agy_vault_busy = true;
        let tx = self.app_tx.clone();
        let ctx = self.ctx.clone();
        self.rt.spawn_blocking(move || {
            let store = crate::agy_vault::default_store();
            let outcome = match crate::agy_vault::rename_saved_account(store.as_ref(), &old_id, &new_id) {
                Ok(()) => crate::agy_vault::AgyVaultOutcome::Renamed { old_id, new_id },
                Err(err) => crate::agy_vault::AgyVaultOutcome::Failed(err),
            };
            let _ = tx.send(AppMsg::AgyVault(outcome));
            ctx.request_repaint();
        });
    }

    /// Migrates a legacy macOS `gemini / antigravity` Keychain entry lacking `apple-tool:` in a
    /// single serialized step before multiple `agy` child processes fan out and hit Keychain prompts.
    /// Returns `true` when Antigravity child launches must defer until migration finishes.
    pub fn agy_ensure_live_acl_shared(&mut self, ctx: &egui::Context) -> bool {
        if self.agy_login_pending.is_some() || self.agy_live_acl_migration_attempted {
            return false;
        }
        if !crate::agy_vault::live_agy_needs_macos_acl_migration() {
            self.agy_live_acl_migration_attempted = true;
            return false;
        }
        if self.agy_vault_busy {
            return true;
        }
        self.agy_live_acl_migration_attempted = true;
        self.agy_vault_busy = true;
        let tx = self.app_tx.clone();
        let ctx_bg = ctx.clone();
        self.rt.spawn_blocking(move || {
            let store = crate::agy_vault::default_store();
            let outcome = match crate::agy_vault::migrate_live_agy_acl(store.as_ref()) {
                Ok(migrated) => crate::agy_vault::AgyVaultOutcome::LiveAclMigrated { migrated },
                Err(err) => crate::agy_vault::AgyVaultOutcome::Failed(err),
            };
            let _ = tx.send(AppMsg::AgyVault(outcome));
            ctx_bg.request_repaint();
        });
        true
    }

    /// Starts any Antigravity chat drivers whose spawn was deferred while a vault operation or
    /// one-time macOS Keychain ACL migration was in flight.
    fn resume_deferred_agy_chats(&mut self) {
        if self.agy_vault_busy || self.agy_login_pending.is_some() {
            return;
        }
        let deferred: Vec<(PaneId, bool)> = self
            .chats
            .iter()
            .filter(|(_, c)| {
                c.agent == AgentKind::Antigravity
                    && c.driver.is_none()
                    && c.pending_driver_reconnect
            })
            .map(|(&pid, c)| (pid, c.turn_state == tc_chat::TurnState::Connecting))
            .collect();
        for (pane_id, set_connecting) in deferred {
            if let Some(chat) = self.chats.get_mut(&pane_id) {
                chat.pending_driver_reconnect = false;
            }
            if set_connecting {
                self.ensure_chat_driver(pane_id);
            } else {
                self.ensure_chat_driver_silent(pane_id);
            }
        }
    }

    /// Restores the active Antigravity profile's live OS keyring slot from TernaryCode's vault if
    /// `gemini / antigravity` is missing or corrupted (attempted at most once per active profile).
    pub fn agy_repair_active_from_vault(&mut self) {
        if self.agy_vault_busy || self.agy_login_pending.is_some() {
            return;
        }
        let Some(active_id) = self.active_agy_profile_id() else {
            return;
        };
        if !self.is_agy_profile_saved(&active_id)
            || self.agy_unauthenticated.contains(&active_id)
            || self.agy_repair_attempted_for.as_deref() == Some(active_id.as_str())
        {
            return;
        }
        self.agy_repair_attempted_for = Some(active_id.clone());
        self.agy_vault_busy = true;
        let tx = self.app_tx.clone();
        let ctx = self.ctx.clone();
        self.rt.spawn_blocking(move || {
            let store = crate::agy_vault::default_store();
            let outcome = match crate::agy_vault::repair_live_or_migrate_acl(
                store.as_ref(),
                &active_id,
            ) {
                Ok(true) => crate::agy_vault::AgyVaultOutcome::Repaired { id: active_id },
                Ok(false) => crate::agy_vault::AgyVaultOutcome::RepairNotNeeded { id: active_id },
                Err(err) => crate::agy_vault::AgyVaultOutcome::Failed(err),
            };
            let _ = tx.send(AppMsg::AgyVault(outcome));
            ctx.request_repaint();
        });
    }

    /// Silently reconnects open Antigravity Chat drivers under the active OS keyring account while
    /// updating SDK model catalogs in place immediately and keeping `TurnState::Idle` (no session
    /// restart UI). Busy panes finish their active turn cleanly and reconnect right after `TurnCompleted`.
    fn reconnect_agy_chats_seamlessly(&mut self, target_profile_id: &str, already_connected: Option<PaneId>) -> (usize, usize) {
        let agy_panes: Vec<(PaneId, bool)> = self
            .panes
            .values()
            .filter_map(|p| {
                if already_connected == Some(p.id) || p.mode != tc_core::model::PaneMode::Chat {
                    return None;
                }
                let chat = self.chats.get(&p.id)?;
                if chat.agent != AgentKind::Antigravity {
                    return None;
                }
                Some((p.id, chat.turn_state.is_busy()))
            })
            .collect();
        let mut reconnected = 0usize;
        let mut deferred_busy = 0usize;
        for (pane_id, busy) in agy_panes {
            if busy {
                if let Some(chat) = self.chats.get_mut(&pane_id) {
                    chat.pending_driver_reconnect = true;
                    chat.sdk_syncing = true;
                }
                deferred_busy += 1;
                continue;
            }
            if let Some(pane) = self.panes.get_mut(&pane_id) {
                pane.active_profile = Some(target_profile_id.to_owned());
            }
            self.sync_chat_pane_sdk_for_profile(pane_id, AgentKind::Antigravity, target_profile_id);
            if let Some(chat) = self.chats.get_mut(&pane_id) {
                chat.pending_driver_reconnect = false;
                chat.stop_driver();
                chat.last_error = None;
            }
            self.ensure_chat_driver_silent(pane_id);
            reconnected += 1;
        }
        (reconnected, deferred_busy)
    }

    /// Manually reconnects open Antigravity Chat drivers under the active OS keyring account while
    /// preserving each pane's existing conversation session and history.
    pub fn agy_restart_idle_chats(&mut self) {
        let active_id = self.active_agy_profile_id().unwrap_or_else(|| "agy1".to_string());
        let (reconnected, deferred_busy) = self.reconnect_agy_chats_seamlessly(&active_id, None);
        if reconnected > 0 && deferred_busy > 0 {
            self.toast_ok(format!(
                "Reconnected {reconnected} Antigravity chat(s) on the same session ({deferred_busy} busy turn(s) will reconnect when done)."
            ));
        } else if reconnected > 0 {
            self.toast_ok(format!(
                "Reconnected {reconnected} Antigravity chat(s) on the active account (session preserved)."
            ));
        } else if deferred_busy > 0 {
            self.toast(format!(
                "{deferred_busy} busy Antigravity chat(s) will reconnect automatically when their turn finishes."
            ));
        } else {
            self.toast("No open Antigravity chats to reconnect.".into());
        }
    }

    /// Applies the outcome of a background manual Antigravity keyring vault operation.
    pub fn handle_agy_vault_outcome(
        &mut self,
        ctx: &egui::Context,
        outcome: crate::agy_vault::AgyVaultOutcome,
    ) {
        self.agy_vault_busy = false;
        match outcome {
            crate::agy_vault::AgyVaultOutcome::Saved { id, is_update } => {
                if !self.settings.agy_saved_profiles.iter().any(|s| s == &id) {
                    self.settings.agy_saved_profiles.push(id.clone());
                }
                self.agy_unauthenticated.remove(&id);
                self.agy_login_pending = None;
                self.agy_repair_attempted_for = None;
                self.agy_live_acl_migration_attempted = false;
                self.settings.agy_active_account = Some(id.clone());
                self.settings_changed();
                self.force_usage_refresh_now(ctx, true);
                let msg = if is_update {
                    format!("Refreshed OS keyring snapshot for {id}.")
                } else {
                    format!("Saved {id} to OS keyring vault.")
                };
                self.toast_ok(msg);
            }
            crate::agy_vault::AgyVaultOutcome::Switched { id, backed_up_id } => {
                if let Some(bid) = backed_up_id
                    && !self.settings.agy_saved_profiles.iter().any(|s| s == &bid)
                {
                    self.settings.agy_saved_profiles.push(bid);
                }
                if !self.settings.agy_saved_profiles.iter().any(|s| s == &id) {
                    self.settings.agy_saved_profiles.push(id.clone());
                }
                self.agy_unauthenticated.remove(&id);
                self.agy_login_pending = None;
                self.agy_repair_attempted_for = None;
                self.agy_live_acl_migration_attempted = false;
                self.settings.agy_active_account = Some(id.clone());
                self.settings_changed();
                // The device login changed. Running CLIs can retain the login they started with.
                self.agy_switched_at = Some(SystemTime::now());
                invalidate_agy_quota_cache();
                self.force_usage_refresh_now(ctx, true);
                let mut connected = None;
                if let Some((handoff_pane, generation, session, handoff_id)) = self.pending_agy_pane_handoff.take()
                    && handoff_id == id
                    && self.panes.get(&handoff_pane).is_some_and(|p| p.is_live() && p.generation == generation
                        && p.agent_session == session && p.tracker.agent.is_some() && !p.has_pending_command())
                {
                    let is_busy = self
                        .chats
                        .get(&handoff_pane)
                        .is_some_and(|c| c.turn_state.is_busy());
                    if !is_busy {
                        self.switch_pane_profile_and_resume(ctx, handoff_pane, &handoff_id, false);
                        // The switch already launched a new ACP driver. Restarting it
                        // here would interrupt session/load and invalidate its events.
                        if self.chats.get(&handoff_pane).is_some_and(|c| c.driver.is_some()
                            && c.agent == AgentKind::Antigravity && c.driver_profile_id.as_ref() == Some(&id))
                        {
                            connected = Some(handoff_pane);
                        }
                    }
                }
                self.reconnect_agy_chats_seamlessly(&id, connected);
                self.toast_ok(tf("Antigravity device login: {}. Refreshing quota…", &[&id]));
            }
            crate::agy_vault::AgyVaultOutcome::PreparedProfileLogin {
                target_id,
                backed_up_id,
            } => {
                if let Some(bid) = backed_up_id.as_ref()
                    && !self.settings.agy_saved_profiles.iter().any(|s| s == bid)
                {
                    self.settings.agy_saved_profiles.push(bid.clone());
                }
                let started_at = std::time::SystemTime::now()
                    .checked_sub(Duration::from_secs(1))
                    .unwrap_or_else(std::time::SystemTime::now);
                self.agy_unauthenticated.insert(target_id.clone());
                self.agy_repair_attempted_for = None;
                self.agy_live_acl_migration_attempted = false;
                self.settings.agy_active_account = Some(target_id.clone());
                if let Some(slot) = self.settings.profiles.iter_mut().find(|p| p.id == target_id) {
                    slot.cached_email = None;
                    slot.cached_plan = None;
                }
                self.settings_changed();
                invalidate_agy_quota_cache();
                self.agy_switched_at = Some(started_at);
                self.usage_scan_gen = self.usage_scan_gen.wrapping_add(1);
                self.agy_quota_scan_gen = self.agy_quota_scan_gen.wrapping_add(1);
                self.agy_quota_refreshing = false;
                self.agy_quota_retry_at = None;
                self.agy_quota_fail_streak = 0;
                self.pending_agy_pane_handoff = None;
                self.delete_profile_sdk_cache(AgentKind::Antigravity, &target_id);
                if let Some(rt) = self.profiles_rt.get_mut(&target_id) {
                    rt.usage = tc_agent::sessions::ProfileUsageReport { signed_in: Some(false), ..Default::default() };
                    rt.live_plan_type = None;
                    rt.tokens_in = 0;
                    rt.tokens_out = 0;
                }
                let pane_id = self
                    .profile_by_id(&target_id)
                    .and_then(|prof| self.open_login_terminal(ctx, &prof))
                    .and_then(|pid| self.panes.get(&pid).map(|p| (pid, p.generation)));
                if pane_id.is_none() { return; }
                self.agy_login_pending = Some(AgyLoginPending {
                    profile_id: target_id.clone(),
                    pane_id,
                    started_at,
                    saw_program: false,
                    finalizing: false,
                    exit_finalize_started: false,
                    probe_attempts: 0,
                    probe_stopped: false,
                });
                self.agy_login_probe_at = None;
                let msg = match backed_up_id {
                    Some(prev) => format!(
                        "Saved {prev} to OS keyring vault. Complete sign-in for {target_id} in the new tab."
                    ),
                    None => format!("Complete sign-in for {target_id} in the new tab."),
                };
                self.toast_ok(msg);
            }
            crate::agy_vault::AgyVaultOutcome::LoginCompleted { id } => {
                if !self.settings.agy_saved_profiles.iter().any(|s| s == &id) {
                    self.settings.agy_saved_profiles.push(id.clone());
                }
                self.agy_unauthenticated.remove(&id);
                self.agy_login_pending = None;
                self.agy_repair_attempted_for = None;
                self.agy_live_acl_migration_attempted = false;
                self.settings.agy_active_account = Some(id.clone());
                self.settings_changed();
                if let Some(rt) = self.profiles_rt.get_mut(&id) {
                    rt.usage.signed_in = Some(true);
                }
                self.force_usage_refresh_now(ctx, true);
                let _ = self.reconnect_agy_chats_seamlessly(&id, None);
                self.toast_ok(format!("Signed in to {id} and saved to OS keyring vault."));
            }
            crate::agy_vault::AgyVaultOutcome::LoginIncomplete { id } => {
                self.agy_unauthenticated.insert(id.clone());
                if let Some(p) = self.agy_login_pending.as_ref()
                    && p.profile_id == id
                {
                    self.agy_login_pending = None;
                }
                if let Some(rt) = self.profiles_rt.get_mut(&id) {
                    rt.usage.signed_in = Some(false);
                }
                self.toast(format!("Sign-in for {id} did not finish. Click Sign in to try again."));
            }
            crate::agy_vault::AgyVaultOutcome::LoginProbeNotReady { id } => {
                if let Some(p) = self.agy_login_pending.as_mut()
                    && p.profile_id == id
                {
                    p.on_probe_not_ready();
                    if p.pane_id.is_none_or(|(pid, _)| !self.panes.contains_key(&pid)) {
                        p.finalizing = true;
                        p.exit_finalize_started = true;
                        self.finalize_agy_profile_login(ctx, &id, true);
                    }
                }
            }
            crate::agy_vault::AgyVaultOutcome::Repaired { id } => {
                self.agy_unauthenticated.remove(&id);
                self.agy_live_acl_migration_attempted = false;
                self.force_usage_refresh_now(ctx, true);
                let _ = self.reconnect_agy_chats_seamlessly(&id, None);
                self.toast_ok(format!("Restored {id} credential into OS keyring."));
            }
            crate::agy_vault::AgyVaultOutcome::LiveAclMigrated { migrated } => {
                self.resume_deferred_agy_chats();
                if migrated || !recently_polled_agy(Duration::from_secs(45)) {
                    self.force_usage_refresh_now(ctx, true);
                }
            }
            crate::agy_vault::AgyVaultOutcome::Deleted { id } => {
                self.settings.agy_saved_profiles.retain(|s| s != &id);
                self.agy_unauthenticated.remove(&id);
                if self.settings.agy_active_account.as_deref() == Some(&id) {
                    self.settings.agy_active_account = None;
                    self.agy_switched_at = None;
                    invalidate_agy_quota_cache();
                }
                self.finish_profile_delete(&id);
            }
            crate::agy_vault::AgyVaultOutcome::Renamed { old_id, new_id } => {
                if let Some(updated) = self.pending_agy_rename.take().filter(|p| p.id == new_id)
                    && let Some(slot) = self.settings.profiles.iter_mut().find(|p| p.id == old_id)
                {
                    *slot = updated;
                    if self.settings.agy_active_account.as_deref() == Some(&old_id) {
                        self.settings.agy_active_account = Some(new_id.clone());
                    }
                    if self.agy_unauthenticated.remove(&old_id) {
                        self.agy_unauthenticated.insert(new_id.clone());
                    }
                    for id in &mut self.settings.agy_saved_profiles {
                        if *id == old_id { id.clone_from(&new_id); }
                    }
                    self.rename_profile_refs(&old_id, &new_id);
                    self.finish_profile_save(ctx);
                }
            }
            crate::agy_vault::AgyVaultOutcome::RepairNotNeeded { .. } => {}
            crate::agy_vault::AgyVaultOutcome::Failed(err) => {
                self.pending_agy_rename = None;
                self.pending_agy_pane_handoff = None;
                if let Some(p) = self.agy_login_pending.as_mut()
                    && (p.on_vault_failed() || p.pane_id.is_none_or(|(pid, _)| !self.panes.contains_key(&pid)))
                {
                    self.agy_login_pending = None;
                }
                self.resume_deferred_agy_chats();
                self.toast_err(err);
            }
        }
    }
}

/// Non-secret cached SDK model/effort/mode catalog per account profile (`<agent>:<profile_id>`)
/// so switching accounts (e.g. Pro <-> Free) updates selectable models in 0ms without delay.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ProfileSdkCatalog {
    pub models: Vec<tc_chat::ModelOption>,
    pub efforts: Vec<String>,
    pub modes: Vec<tc_chat::ModeOption>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
}

impl App {
    fn profile_sdk_cache_path() -> std::path::PathBuf {
        paths::data_dir().join("profile_sdk_cache.json")
    }

    pub(crate) fn profile_sdk_cache_key(agent: AgentKind, profile_id: &str) -> String {
        format!("{}:{}", agent.slug(), profile_id)
    }

    pub fn load_profile_sdk_cache(&mut self) {
        let map: BTreeMap<String, ProfileSdkCatalog> =
            tc_core::persist::load_json(&Self::profile_sdk_cache_path());
        if !map.is_empty() {
            self.profile_sdk_cache = map.into_iter().collect();
        }
    }

    fn save_profile_sdk_cache_disk(&self) {
        let ordered: BTreeMap<String, ProfileSdkCatalog> = self
            .profile_sdk_cache
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let _ = tc_core::persist::save_json(&Self::profile_sdk_cache_path(), &ordered);
    }

    pub(crate) fn delete_profile_sdk_cache(&mut self, agent: AgentKind, profile_id: &str) {
        let key = Self::profile_sdk_cache_key(agent, profile_id);
        if self.profile_sdk_cache.remove(&key).is_some() {
            self.save_profile_sdk_cache_disk();
        }
    }

    pub(crate) fn rename_profile_sdk_cache(&mut self, agent: AgentKind, old_id: &str, new_id: &str) {
        let old_key = Self::profile_sdk_cache_key(agent, old_id);
        let new_key = Self::profile_sdk_cache_key(agent, new_id);
        if let Some(v) = self.profile_sdk_cache.remove(&old_key) {
            self.profile_sdk_cache.insert(new_key, v);
            self.save_profile_sdk_cache_disk();
        }
    }

    pub(crate) fn record_chat_pane_sdk_catalog(&mut self, pane_id: PaneId) {
        let Some((
            agent,
            models,
            efforts,
            modes,
            model,
            driver_ready,
            pending_reconnect,
            sdk_syncing,
            driver_profile_id,
        )) = self.chats.get(&pane_id).map(|c| {
            (
                c.agent,
                c.models.clone(),
                c.efforts.clone(),
                c.modes.clone(),
                c.model.clone(),
                c.driver_ready,
                c.pending_driver_reconnect,
                c.sdk_syncing,
                c.driver_profile_id.clone(),
            )
        }) else {
            return;
        };
        // Never cache synthetic `"default"` placeholder rows as an account's real SDK catalog.
        if !models.iter().any(|m| !m.id.eq_ignore_ascii_case("default")) {
            return;
        }
        let profiles = self.effective_profiles();
        let prof_id = self
            .panes
            .get(&pane_id)
            .and_then(|pn| self.resolved_pane_profile_id(pn, agent, &profiles))
            .or_else(|| (agent == AgentKind::Antigravity).then(|| self.active_agy_profile_id()).flatten());
        let Some(prof_id) = prof_id else {
            return;
        };
        // Never overwrite the newly active account's cache with an outgoing or unready driver's catalog.
        if !should_record_sdk_catalog(
            driver_ready,
            pending_reconnect,
            sdk_syncing,
            driver_profile_id.as_deref(),
            &prof_id,
        ) {
            return;
        }
        let key = Self::profile_sdk_cache_key(agent, &prof_id);
        let selected_valid = model
            .as_deref()
            .and_then(|m| {
                models
                    .iter()
                    .find(|opt| opt.id.eq_ignore_ascii_case(m))
                    .map(|opt| opt.id.clone())
                    .or_else(|| tc_chat::resolve_model_id(&models, m))
            })
            .or_else(|| {
                self.profile_sdk_cache
                    .get(&key)
                    .and_then(|prev| prev.default_model.as_deref())
                    .and_then(|m| tc_chat::resolve_model_id(&models, m))
            })
            .or_else(|| models.first().map(|m| m.id.clone()));
        let next = ProfileSdkCatalog {
            models,
            efforts,
            modes,
            default_model: selected_valid,
        };
        if self.profile_sdk_cache.get(&key) != Some(&next) {
            self.profile_sdk_cache.insert(key, next.clone());
            self.save_profile_sdk_cache_disk();
        }
        // Keep any other open Chat pane bound to the same `(agent, prof_id)` that is still
        // showing placeholders or awaiting driver completion in sync immediately.
        let sibling_panes: Vec<PaneId> = self
            .chats
            .iter()
            .filter_map(|(&other_id, c)| {
                if other_id == pane_id
                    || c.agent != agent
                    || c.driver_ready
                    || (!c.sdk_syncing && c.models.iter().any(|m| !m.id.eq_ignore_ascii_case("default")))
                {
                    return None;
                }
                let resolved = if agent == AgentKind::Antigravity {
                    self.active_agy_profile_id()
                } else {
                    self.panes
                        .get(&other_id)
                        .and_then(|pn| self.resolved_pane_profile_id(pn, agent, &profiles))
                };
                (resolved.as_deref() == Some(prof_id.as_str())).then_some(other_id)
            })
            .collect();
        for other_id in sibling_panes {
            if let Some(other) = self.chats.get_mut(&other_id) {
                other.apply_profile_sdk_catalog(&next);
            }
        }
    }

    /// Derives an Antigravity account's model catalog from its live/cached quota groups and any
    /// known Antigravity `ProfileSdkCatalog` entries when the target account hasn't opened Chat yet.
    pub(crate) fn synthesize_agy_catalog_from_quota(&self, profile_id: &str) -> Option<ProfileSdkCatalog> {
        let rt = self.profiles_rt.get(profile_id)?;
        synthesize_agy_catalog_from_groups(&rt.usage.quota_groups, &self.profile_sdk_cache)
    }

    /// Reconciles `profile_sdk_cache["antigravity:{profile_id}"]` against `profile_id`'s
    /// latest `quota_groups` so a previously-poisoned or downgraded tier cache self-heals cleanly.
    pub(crate) fn reconcile_agy_catalog_with_quota(&mut self, profile_id: &str) -> bool {
        let Some(groups) = self.profiles_rt.get(profile_id).map(|rt| rt.usage.quota_groups.clone()) else {
            return false;
        };
        if groups.is_empty() {
            return false;
        }
        let key = Self::profile_sdk_cache_key(AgentKind::Antigravity, profile_id);
        let next = if let Some(existing) = self.profile_sdk_cache.get(&key) {
            prune_catalog_models_by_groups(existing, &groups)
        } else {
            synthesize_agy_catalog_from_groups(&groups, &self.profile_sdk_cache)
        };
        let Some(next) = next else {
            return false;
        };
        if self.profile_sdk_cache.get(&key) != Some(&next) {
            self.profile_sdk_cache.insert(key, next);
            self.save_profile_sdk_cache_disk();
            return true;
        }
        false
    }

    pub(crate) fn chat_catalog_for_profile(&self, agent: AgentKind, profile_id: &str) -> Option<ProfileSdkCatalog> {
        let key = Self::profile_sdk_cache_key(agent, profile_id);
        self
            .profile_sdk_cache
            .get(&key)
            .cloned()
            .map(|cat| {
                if agent == AgentKind::Antigravity
                    && let Some(groups) = self.profiles_rt.get(profile_id).map(|rt| &rt.usage.quota_groups)
                    && let Some(pruned) = prune_catalog_models_by_groups(&cat, groups)
                {
                    return pruned;
                }
                cat
            })
            .or_else(|| {
                (agent == AgentKind::Antigravity)
                    .then(|| self.synthesize_agy_catalog_from_quota(profile_id))
                    .flatten()
            })
    }

    pub(crate) fn sync_chat_pane_sdk_for_profile(
        &mut self,
        pane_id: PaneId,
        agent: AgentKind,
        profile_id: &str,
    ) {
        let cached = self.chat_catalog_for_profile(agent, profile_id);
        let Some(chat) = self.chats.get_mut(&pane_id) else {
            return;
        };
        if let Some(ref catalog) = cached {
            chat.apply_profile_sdk_catalog(catalog);
        } else {
            chat.reset_models_for_uncached_account_switch();
        }
    }
}

fn history_item(s: tc_agent::sessions::Session, agent: AgentKind, profile_id: Option<String>) -> ProjectSessionItem {
    ProjectSessionItem {
        id: s.id, title: s.title, agent, profile_id, status: Status::Idle,
        updated: s.updated, branch: s.branch, live_pane: None,
    }
}

fn latest_sessions(items: &mut Vec<ProjectSessionItem>) {
    // After a handoff both roots contain the conversation. Resume the newest copy,
    // not necessarily the first one encountered under the default login.
    items.sort_by_key(|s| std::cmp::Reverse(s.updated));
    let mut seen = HashSet::new();
    items.retain(|s| seen.insert((s.agent, s.id.clone())));
    items.truncate(500);
}

#[cfg(test)]
fn empty_codex_welcome(screen: &str) -> bool {
    let Some((_, body)) = screen.rsplit_once("OpenAI Codex (v") else { return false };
    let mut prompts = body.lines().map(str::trim).filter(|l| l.starts_with('›'));
    prompts.next().is_some_and(|l| l == "›" || l == "› Ask Codex to do anything")
        && prompts.next().is_none()
        && !body.lines().any(|l| l.trim_start().starts_with(['•', '■']))
        && !crate::agent_prompt::activity(Some(AgentKind::Codex), body).working
}

fn usage_interval(visible: bool, working: bool, pending: bool) -> Duration {
    Duration::from_secs(if pending { 2 } else if visible { 4 } else if working { 8 } else { 60 })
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

pub(crate) struct ProfileUsageApplyResult {
    pub meta_changed: bool,
    pub clear_limit: bool,
}

fn should_record_sdk_catalog(
    driver_ready: bool,
    pending_reconnect: bool,
    sdk_syncing: bool,
    driver_profile_id: Option<&str>,
    active_profile_id: &str,
) -> bool {
    driver_ready
        && !pending_reconnect
        && !sdk_syncing
        && driver_profile_id == Some(active_profile_id)
}

pub(crate) fn catalog_has_disallowed_models(
    models: &[tc_chat::ModelOption],
    groups: &[tc_agent::sessions::QuotaGroup],
) -> bool {
    let allowed_names = extract_allowed_model_names(groups);
    if allowed_names.is_empty() {
        return false;
    }
    models
        .iter()
        .filter(|m| !m.id.eq_ignore_ascii_case("default"))
        .any(|m| !quota_allows_model(&allowed_names, m))
}

fn extract_allowed_model_names(groups: &[tc_agent::sessions::QuotaGroup]) -> Vec<String> {
    let mut allowed_names: Vec<String> = Vec::new();
    for g in groups {
        let Some(desc) = g.description.as_deref() else {
            continue;
        };
        let list_part = desc.split_once(':').map(|(_, rhs)| rhs).unwrap_or(desc);
        for raw in list_part.split(',') {
            let norm = raw.trim().to_ascii_lowercase();
            if !norm.is_empty() && !allowed_names.contains(&norm) {
                allowed_names.push(norm);
            }
        }
    }
    allowed_names
}

fn quota_allows_model(allowed_names: &[String], m: &tc_chat::ModelOption) -> bool {
    let lbl = m.label.trim().to_ascii_lowercase();
    let id = m.id.trim().to_ascii_lowercase();
    if allowed_names.iter().any(|a| *a == lbl || *a == id) {
        return true;
    }
    // `agy usage --json` reports base Gemini/3P models (`Gemini 4 Neon`, ...) and omits
    // `Orchestrator (<tier>)` labels, so match Orchestrator entries against their tier name.
    if let Some(tier) = lbl
        .strip_prefix("orchestrator (")
        .and_then(|rest| rest.strip_suffix(')'))
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
        return allowed_names
            .iter()
            .any(|a| a == tier || a.ends_with(&format!(" {tier}")));
    }
    false
}

fn prune_catalog_models_by_groups(
    catalog: &ProfileSdkCatalog,
    groups: &[tc_agent::sessions::QuotaGroup],
) -> Option<ProfileSdkCatalog> {
    let allowed_names = extract_allowed_model_names(groups);
    if allowed_names.is_empty() {
        return None;
    }
    let matched: Vec<tc_chat::ModelOption> = catalog
        .models
        .iter()
        .filter(|m| quota_allows_model(&allowed_names, m))
        .cloned()
        .collect();
    if matched.is_empty() {
        return None;
    }
    let default_model = catalog
        .default_model
        .as_deref()
        .and_then(|d| tc_chat::resolve_model_id(&matched, d))
        .or_else(|| matched.first().map(|m| m.id.clone()));
    Some(ProfileSdkCatalog {
        models: matched,
        efforts: catalog.efforts.clone(),
        modes: catalog.modes.clone(),
        default_model,
    })
}

fn synthesize_agy_catalog_from_groups(
    groups: &[tc_agent::sessions::QuotaGroup],
    cache: &std::collections::HashMap<String, ProfileSdkCatalog>,
) -> Option<ProfileSdkCatalog> {
    let allowed_names = extract_allowed_model_names(groups);
    if allowed_names.is_empty() {
        return None;
    }
    let mut known_models: Vec<tc_chat::ModelOption> = Vec::new();
    let mut known_efforts: Vec<String> = Vec::new();
    let mut known_modes: Vec<tc_chat::ModeOption> = Vec::new();
    for (k, cat) in cache {
        if !k.starts_with("antigravity:") {
            continue;
        }
        for m in &cat.models {
            if !known_models.iter().any(|x| x.id == m.id) {
                known_models.push(m.clone());
            }
        }
        if known_efforts.is_empty() && !cat.efforts.is_empty() {
            known_efforts = cat.efforts.clone();
        }
        if known_modes.is_empty() && !cat.modes.is_empty() {
            known_modes = cat.modes.clone();
        }
    }
    let matched: Vec<tc_chat::ModelOption> = known_models
        .into_iter()
        .filter(|m| quota_allows_model(&allowed_names, m))
        .collect();
    if matched.is_empty() {
        return None;
    }
    let default_model = matched.first().map(|m| m.id.clone());
    Some(ProfileSdkCatalog {
        models: matched,
        efforts: known_efforts,
        modes: known_modes,
        default_model,
    })
}

#[cfg(test)]
mod status_slug_tests {
    use super::*;

    #[test]
    fn codex_startup_confirmations_are_not_conversation_turns() {
        let screen = "OpenAI Codex (v0.179.0)\npermissions: YOLO mode\n⚠ Heads up, you have less than 5% of your 5h limit left.\n› Ask Codex to do anything";
        assert!(empty_codex_welcome(screen));
        assert!(!empty_codex_welcome("› Ask Codex to do anything"));
        assert!(!empty_codex_welcome(&screen.replace("› Ask", "› previous task\n› Ask")));
        assert!(!empty_codex_welcome(&screen.replace("› Ask", "• Working\n› Ask")));
        assert!(!empty_codex_welcome(&screen.replace("› Ask", "› draft Ask")));
    }

    #[test]
    fn history_uses_newest_handoff_root_without_merging_other_providers() {
        let entry = |agent, account: &str, age| history_item(tc_agent::sessions::Session {
            id: "same-id".into(), title: "session".into(), updated: SystemTime::now() - Duration::from_secs(age), branch: None,
        }, agent, Some(account.to_string()));
        let mut items = vec![
            entry(AgentKind::Codex, "default", 100), entry(AgentKind::Claude, "claude", 80),
            entry(AgentKind::Codex, "work", 10),
        ];
        latest_sessions(&mut items);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].profile_id.as_deref(), Some("work"));
        assert_eq!(items[1].agent, AgentKind::Claude);
    }

    #[test]
    fn unknown_agent_status_maps_to_calm_active_not_running() {
        assert_eq!(status_slug(Status::Unknown), "active");
        assert_eq!(status_slug(Status::Running), "running");
        assert_eq!(status_slug(Status::Idle), "idle");
        assert_eq!(status_slug(Status::NeedsInput), "needs_input");
    }

    #[test]
    fn new_profile_draft_isolates_additional_multi_profile_accounts() {
        let existing = vec![AgentProfile {
            id: "claude1".into(),
            name: "Claude 1".into(),
            agent: AgentKind::Claude,
            config_dir: Some(std::path::PathBuf::from("/tmp/c1")),
            api_key: None,
            extra_env: BTreeMap::new(),
            fallback_order: 1,
            enabled: true,
            daily_token_budget: None,
            limit_5h_tokens: None,
            limit_weekly_tokens: None,
            account_hint: None,
            cached_email: None,
            cached_plan: None,
            use_default_auth: false,
        }];
        let draft = ProfileDraft::new_for(AgentKind::Claude, &existing);
        assert!(!draft.use_default_auth, "second account must not fall back to default auth dir");
        let prof = draft.into_profile(2);
        let unset = profiles::profile_unset_env(&prof);
        assert!(unset.contains(&"CLAUDE_CODE_OAUTH_TOKEN"));
        assert!(unset.contains(&"ANTHROPIC_API_KEY"));
    }

    #[test]
    fn synthesize_agy_catalog_filters_models_strictly_by_account_quota_groups() {
        let mut cache = std::collections::HashMap::new();
        cache.insert(
            "antigravity:agy1".into(),
            ProfileSdkCatalog {
                models: vec![
                    tc_chat::ModelOption {
                        id: "gemini-4-neon".into(),
                        label: "Gemini 4 Neon".into(),
                        tag: None,
                        efforts: vec!["low".into(), "high".into()],
                    },
                    tc_chat::ModelOption {
                        id: "gemini-4-hydrogen".into(),
                        label: "Gemini 4 Hydrogen".into(),
                        tag: None,
                        efforts: vec!["low".into(), "high".into()],
                    },
                    tc_chat::ModelOption {
                        id: "claude-opus-5-5".into(),
                        label: "Claude Opus 5.5".into(),
                        tag: None,
                        efforts: vec![],
                    },
                ],
                efforts: vec!["low".into(), "high".into()],
                modes: tc_chat::fallback_modes(AgentKind::Antigravity),
                default_model: Some("gemini-4-neon".into()),
            },
        );
        let free_groups = vec![tc_agent::sessions::QuotaGroup {
            name: "Gemini Models".into(),
            description: Some("Models within this group: Gemini 4 Hydrogen".into()),
            buckets: vec![],
        }];
        let synthesized = synthesize_agy_catalog_from_groups(&free_groups, &cache).unwrap();
        assert_eq!(synthesized.models.len(), 1);
        assert_eq!(synthesized.models[0].id, "gemini-4-hydrogen");
        assert_eq!(synthesized.default_model.as_deref(), Some("gemini-4-hydrogen"));
    }

    #[test]
    fn sdk_catalog_record_guard_blocks_stale_and_cross_account_writes() {
        assert!(should_record_sdk_catalog(true, false, false, Some("agy5"), "agy5"));
        assert!(!should_record_sdk_catalog(true, false, false, Some("agy1"), "agy5"));
        assert!(!should_record_sdk_catalog(true, true, false, Some("agy5"), "agy5"));
        assert!(!should_record_sdk_catalog(true, false, true, Some("agy5"), "agy5"));
        assert!(!should_record_sdk_catalog(false, false, false, Some("agy5"), "agy5"));
        assert!(!should_record_sdk_catalog(true, false, false, None, "agy5"));
    }

    #[test]
    fn poisoned_agy_cache_prunes_stale_pro_and_orchestrator_models_while_preserving_pro() {
        let mk_model = |id: &str, label: &str| tc_chat::ModelOption {
            id: id.into(),
            label: label.into(),
            tag: None,
            efforts: vec![],
        };
        let pro_catalog = ProfileSdkCatalog {
            models: vec![
                mk_model("gemini-4-neon", "Gemini 4 Neon"),
                mk_model("gemini-4-carbon", "Gemini 4 Carbon"),
                mk_model("gemini-4-hydrogen", "Gemini 4 Hydrogen"),
                mk_model("orchestrator-neon", "Orchestrator (Neon)"),
                mk_model("claude-opus-5-5", "Claude Opus 5.5"),
            ],
            efforts: vec!["low".into(), "high".into(), "xhigh".into()],
            modes: tc_chat::fallback_modes(AgentKind::Antigravity),
            default_model: Some("gemini-4-neon".into()),
        };

        let free_groups = vec![tc_agent::sessions::QuotaGroup {
            name: "Gemini Models".into(),
            description: Some("Models within this group: Gemini 4 Hydrogen".into()),
            buckets: vec![],
        }];
        let pruned_free = prune_catalog_models_by_groups(&pro_catalog, &free_groups).unwrap();
        let free_ids: Vec<&str> = pruned_free.models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(free_ids, vec!["gemini-4-hydrogen"]);
        assert_eq!(pruned_free.default_model.as_deref(), Some("gemini-4-hydrogen"));

        // On Pro, Orchestrator (Neon) stays allowed when Gemini 4 Neon is present.
        let pro_groups = vec![
            tc_agent::sessions::QuotaGroup {
                name: "Gemini Models".into(),
                description: Some("Models within this group: Gemini 4 Neon, Gemini 4 Carbon, Gemini 4 Hydrogen".into()),
                buckets: vec![],
            },
            tc_agent::sessions::QuotaGroup {
                name: "Claude and GPT models".into(),
                description: Some("Models within this group: Claude Opus 5.5".into()),
                buckets: vec![],
            },
        ];
        let pruned_pro = prune_catalog_models_by_groups(&pro_catalog, &pro_groups).unwrap();
        let pro_ids: Vec<&str> = pruned_pro.models.iter().map(|m| m.id.as_str()).collect();
        assert!(pro_ids.contains(&"gemini-4-neon"));
        assert!(pro_ids.contains(&"orchestrator-neon"));
        assert!(pro_ids.contains(&"claude-opus-5-5"));
        assert_eq!(pruned_pro.default_model.as_deref(), Some("gemini-4-neon"));
    }

    #[test]
    fn agy_login_pending_stops_probing_on_failure_and_caps_not_ready_retries() {
        let mut p = AgyLoginPending {
            profile_id: "agy5".into(),
            pane_id: None,
            started_at: std::time::SystemTime::now(),
            saw_program: true,
            finalizing: true,
            exit_finalize_started: false,
            probe_attempts: 0,
            probe_stopped: false,
        };
        assert_eq!(p.probe_backoff(), Duration::from_millis(600));
        for _ in 0..5 {
            p.on_probe_not_ready();
            assert!(!p.finalizing);
            assert!(!p.probe_stopped);
        }
        assert_eq!(p.probe_backoff(), Duration::from_millis(2000));
        p.on_probe_not_ready();
        assert!(p.probe_stopped, "6th consecutive LoginProbeNotReady must stop background probe loop");

        // Vault error while terminal is still open stops background probing without clearing exit finalize.
        let mut open_err = AgyLoginPending {
            profile_id: "agy5".into(),
            pane_id: None,
            started_at: std::time::SystemTime::now(),
            saw_program: false,
            finalizing: true,
            exit_finalize_started: false,
            probe_attempts: 0,
            probe_stopped: false,
        };
        assert!(!open_err.on_vault_failed());
        assert!(!open_err.finalizing);
        assert!(open_err.probe_stopped);

        // Vault error after terminal exited signals clearing pending state completely.
        open_err.exit_finalize_started = true;
        open_err.finalizing = true;
        assert!(open_err.on_vault_failed());
    }
}
