//! Scheduled and recurring background Automations for TernaryCode.
//!
//! Each automation runs on a local cron/interval/one-shot schedule (or manual `Run now`) in a
//! managed background session off the UI thread — never cluttering the user's main project tabs.
//! Supports isolated Git worktrees (auto-cleaned when clean, preserved for 1-click Review/Focus
//! when changes exist), multi-account rate-limit auto-failover, quiet-when-clean Inbox triage,
//! overlap guards, max-runtime timeouts, and clean cancellation.

use std::collections::BTreeSet;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use chrono::{Datelike, Local, LocalResult, TimeZone, Timelike};
use eframe::egui;
use serde::{Deserialize, Serialize};
use tc_core::agent::AgentKind;
use tc_core::model::{AgentProfile, WorktreeSetup};
use tc_core::ProjectId;

use crate::app::{App, AppMsg, ToastKind};
use crate::i18n::{t, tf};
use crate::paths;
use crate::profiles::{self, LogLevel};

/// Maximum historical runs stored per automation in `automations.json`.
pub const MAX_RUNS_PER_AUTOMATION: usize = 30;
/// Maximum log lines retained per run.
pub const MAX_LOG_LINES_PER_RUN: usize = 400;
/// How an automation is scheduled.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ScheduleKind {
    Interval { every_minutes: u32 },
    Daily { hour: u8, minute: u8 },
    Weekdays { hour: u8, minute: u8 },
    /// `weekday`: 0 = Mon .. 6 = Sun.
    Weekly { weekday: u8, hour: u8, minute: u8 },
    Cron { expr: String },
    Once { at_epoch_secs: i64 },
}

impl Default for ScheduleKind {
    fn default() -> Self {
        Self::Daily { hour: 2, minute: 0 }
    }
}

impl ScheduleKind {
    pub fn weekday_short(weekday: u8) -> &'static str {
        match weekday % 7 {
            0 => "Mon",
            1 => "Tue",
            2 => "Wed",
            3 => "Thu",
            4 => "Fri",
            5 => "Sat",
            _ => "Sun",
        }
    }
    pub fn short_label(&self) -> String {
        match self {
            Self::Interval { every_minutes } => {
                let m = (*every_minutes).max(1);
                if m % 60 == 0 {
                    format!("Every {}h", m / 60)
                } else {
                    format!("Every {m}m")
                }
            }
            Self::Daily { hour, minute } => format!("Daily · {:02}:{:02}", hour % 24, minute % 60),
            Self::Weekdays { hour, minute } => format!("Weekdays · {:02}:{:02}", hour % 24, minute % 60),
            Self::Weekly { weekday, hour, minute } => {
                format!("Weekly {} · {:02}:{:02}", Self::weekday_short(*weekday), hour % 24, minute % 60)
            }
            Self::Cron { expr } => format!("Cron · {}", expr.trim()),
            Self::Once { at_epoch_secs } => format!("Once · {}", format_local_short(*at_epoch_secs)),
        }
    }

    pub fn preview_sentence(&self) -> String {
        let tz = local_tz_label();
        match self {
            Self::Interval { every_minutes } => {
                let m = (*every_minutes).max(1);
                if m % 60 == 0 {
                    let h = m / 60;
                    if h == 1 {
                        format!("Runs every hour ({tz})")
                    } else {
                        format!("Runs every {h} hours ({tz})")
                    }
                } else {
                    format!("Runs every {m} minutes ({tz})")
                }
            }
            Self::Daily { hour, minute } => format!("Runs every day at {:02}:{:02} ({tz})", hour % 24, minute % 60),
            Self::Weekdays { hour, minute } => format!("Runs Mon–Fri at {:02}:{:02} ({tz})", hour % 24, minute % 60),
            Self::Weekly { weekday, hour, minute } => {
                format!("Runs every {} at {:02}:{:02} ({tz})", Self::weekday_short(*weekday), hour % 24, minute % 60)
            }
            Self::Cron { expr } => match CronExpr::parse(expr) {
                Ok(_) => format!("Custom cron `{}` ({tz})", expr.trim()),
                Err(e) => format!("Invalid cron: {e}"),
            },
            Self::Once { at_epoch_secs } => format!("Runs once at {} ({tz}), then pauses", format_local_short(*at_epoch_secs)),
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        match self {
            Self::Interval { every_minutes } if *every_minutes == 0 => Err("Interval must be at least 1 minute.".into()),
            Self::Daily { hour, minute } | Self::Weekdays { hour, minute } | Self::Weekly { hour, minute, .. }
                if *hour > 23 || *minute > 59 =>
            {
                Err("Time must be HH:MM (00:00–23:59).".into())
            }
            Self::Cron { expr } => CronExpr::parse(expr).map(|_| ()),
            _ => Ok(()),
        }
    }

    /// Computes the next Unix epoch seconds strictly after `after_epoch` in the local timezone.
    pub fn next_after(&self, after_epoch: i64) -> Option<i64> {
        match self {
            Self::Interval { every_minutes } => {
                let step = i64::from((*every_minutes).max(1)) * 60;
                let base = (after_epoch / 60) * 60;
                Some(base + step)
            }
            Self::Daily { hour, minute } => {
                CronExpr::parse(&format!("{} {} * * *", minute % 60, hour % 24)).ok()?.next_after(after_epoch)
            }
            Self::Weekdays { hour, minute } => {
                CronExpr::parse(&format!("{} {} * * 1-5", minute % 60, hour % 24)).ok()?.next_after(after_epoch)
            }
            Self::Weekly { weekday, hour, minute } => {
                let dow = (weekday % 7 + 1) % 7;
                CronExpr::parse(&format!("{} {} * * {dow}", minute % 60, hour % 24)).ok()?.next_after(after_epoch)
            }
            Self::Cron { expr } => CronExpr::parse(expr).ok()?.next_after(after_epoch),
            Self::Once { at_epoch_secs } => (*at_epoch_secs > after_epoch).then_some(*at_epoch_secs),
        }
    }
}

/// Standard 5-field cron expression: `min hour dom month dow`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CronExpr {
    minutes: BTreeSet<u32>,
    hours: BTreeSet<u32>,
    doms: BTreeSet<u32>,
    months: BTreeSet<u32>,
    dows: BTreeSet<u32>,
    dom_any: bool,
    dow_any: bool,
}

impl CronExpr {
    pub fn parse(input: &str) -> Result<Self, String> {
        let parts: Vec<&str> = input.split_whitespace().collect();
        if parts.len() != 5 {
            return Err("Expected 5 fields: min hour dom month dow".into());
        }
        let minutes = parse_cron_field(parts[0], 0, 59, false)?;
        let hours = parse_cron_field(parts[1], 0, 23, false)?;
        let dom_any = parts[2].starts_with('*');
        let doms = parse_cron_field(parts[2], 1, 31, false)?;
        let months = parse_cron_field(parts[3], 1, 12, false)?;
        let dow_any = parts[4].starts_with('*');
        let dows = parse_cron_field(parts[4], 0, 7, true)?;
        Ok(Self { minutes, hours, doms, months, dows, dom_any, dow_any })
    }

    pub fn matches_day(&self, month: u32, dom: u32, dow_sun0: u32) -> bool {
        if !self.months.contains(&month) {
            return false;
        }
        if self.dom_any || self.dow_any {
            self.doms.contains(&dom) && self.dows.contains(&dow_sun0)
        } else {
            // Standard Vixie cron: if both dom and dow are restricted, either matching fires.
            self.doms.contains(&dom) || self.dows.contains(&dow_sun0)
        }
    }

    /// Finds the next local timestamp strictly after `after_epoch` (bounded to 4 years).
    pub fn next_after(&self, after_epoch: i64) -> Option<i64> {
        let start_epoch = (after_epoch / 60 + 1) * 60;
        let start = Local.timestamp_opt(start_epoch, 0).single()?;
        let mut year = start.year();
        let max_year = year + 4;
        let mut month = start.month();
        let mut day = start.day();
        let mut hour = start.hour();
        let mut minute = start.minute();

        while year <= max_year {
            if !self.months.contains(&month) {
                month += 1;
                if month > 12 {
                    month = 1;
                    year += 1;
                }
                day = 1;
                hour = 0;
                minute = 0;
                continue;
            }
            let days_in_m = days_in_month(year, month);
            if day > days_in_m {
                month += 1;
                if month > 12 {
                    month = 1;
                    year += 1;
                }
                day = 1;
                hour = 0;
                minute = 0;
                continue;
            }
            let date = chrono::NaiveDate::from_ymd_opt(year, month, day)?;
            let dow_sun0 = date.weekday().num_days_from_sunday();
            if !self.matches_day(month, day, dow_sun0) {
                day += 1;
                hour = 0;
                minute = 0;
                continue;
            }
            let Some(&h) = self.hours.range(hour..).next() else {
                day += 1;
                hour = 0;
                minute = 0;
                continue;
            };
            if h > hour {
                hour = h;
                minute = 0;
            }
            let Some(&m) = self.minutes.range(minute..).next() else {
                hour += 1;
                minute = 0;
                if hour > 23 {
                    day += 1;
                    hour = 0;
                }
                continue;
            };
            if let Some(naive) = date.and_hms_opt(hour, m, 0) {
                let ts = match Local.from_local_datetime(&naive) {
                    LocalResult::Single(dt) => Some(dt.timestamp()),
                    LocalResult::Ambiguous(a, b) => {
                        if a.timestamp() > after_epoch {
                            Some(a.timestamp())
                        } else {
                            Some(b.timestamp())
                        }
                    }
                    // The clock skips this time (daylight saving starts): run when it resumes,
                    // as cron does, instead of skipping the day.
                    LocalResult::None => Local
                        .from_local_datetime(&(naive + chrono::Duration::hours(1)))
                        .earliest()
                        .map(|dt| dt.timestamp()),
                };
                if let Some(ts) = ts
                    && ts > after_epoch
                {
                    return Some(ts);
                }
            }
            minute = m + 1;
            if minute > 59 {
                minute = 0;
                hour += 1;
                if hour > 23 {
                    hour = 0;
                    day += 1;
                }
            }
        }
        None
    }
}

fn days_in_month(year: i32, month: u32) -> u32 {
    let (ny, nm) = if month == 12 { (year + 1, 1) } else { (year, month + 1) };
    let first = chrono::NaiveDate::from_ymd_opt(year, month, 1).unwrap();
    let next = chrono::NaiveDate::from_ymd_opt(ny, nm, 1).unwrap();
    (next - first).num_days() as u32
}

fn parse_cron_field(field: &str, min: u32, max: u32, map_seven_to_zero: bool) -> Result<BTreeSet<u32>, String> {
    let mut set = BTreeSet::new();
    for part in field.split(',') {
        let part = part.trim();
        if part.is_empty() {
            return Err("Empty cron segment".into());
        }
        let (range_part, step) = match part.split_once('/') {
            Some((r, s)) => {
                let st: u32 = s.parse().map_err(|_| format!("Invalid step `{s}`"))?;
                if st == 0 {
                    return Err("Step cannot be 0".into());
                }
                (r, st)
            }
            None => (part, 1),
        };
        let (start, end) = if range_part == "*" {
            (min, if map_seven_to_zero { 6 } else { max })
        } else if let Some((a, b)) = range_part.split_once('-') {
            let a: u32 = a.parse().map_err(|_| format!("Invalid number `{a}`"))?;
            let b: u32 = b.parse().map_err(|_| format!("Invalid number `{b}`"))?;
            if a < min || b > max || a > b {
                return Err(format!("Range `{range_part}` out of bounds {min}–{max}"));
            }
            (a, b)
        } else {
            let v: u32 = range_part.parse().map_err(|_| format!("Invalid number `{range_part}`"))?;
            if v < min || v > max {
                return Err(format!("Value `{v}` out of bounds {min}–{max}"));
            }
            if part.contains('/') {
                (v, if map_seven_to_zero { 6 } else { max })
            } else {
                (v, v)
            }
        };
        let mut cur = start;
        while cur <= end {
            set.insert(if map_seven_to_zero && cur == 7 { 0 } else { cur });
            cur = cur.saturating_add(step);
        }
    }
    if set.is_empty() {
        return Err(format!("No values matched in `{field}`"));
    }
    Ok(set)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionMode {
    /// Live agent runs use the native chat in the project or its isolated worktree.
    /// Shell scripts use a normal terminal tab.
    #[default]
    LiveSession,
    /// Runs headlessly in the background off the UI thread without creating a terminal tab.
    Background,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionMode {
    #[default]
    Fresh,
    Continue,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceMode {
    #[default]
    Worktree,
    ProjectDir,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlapPolicy {
    #[default]
    Skip,
    Queue,
    CancelPrevious,
}

impl OverlapPolicy {
    pub fn label(self) -> &'static str {
        match self {
            Self::Skip => "Skip if running",
            Self::Queue => "Queue next",
            Self::CancelPrevious => "Cancel previous",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MissedPolicy {
    #[default]
    Skip,
    RunOnWake,
}

impl MissedPolicy {
    pub fn label(self) -> &'static str {
        match self {
            Self::Skip => "Skip while asleep",
            Self::RunOnWake => "Run once on wake",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunTrigger {
    #[default]
    Scheduled,
    Manual,
    OnWake,
}

impl RunTrigger {
    pub fn label(self) -> &'static str {
        match self {
            Self::Scheduled => "Scheduled",
            Self::Manual => "Manual",
            Self::OnWake => "On wake",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Running,
    NeedsReview,
    #[default]
    Clean,
    Failed,
    Cancelled,
}

/// One historical or active execution of an automation.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutomationRun {
    pub id: String,
    pub run_number: u32,
    pub trigger: RunTrigger,
    pub status: RunStatus,
    pub started_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<i64>,
    pub duration_secs: u64,
    pub account_used: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    pub workspace_path: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_base_commit: Option<String>,
    pub files_changed: usize,
    pub additions: u32,
    pub deletions: u32,
    pub summary_title: String,
    pub summary_body: String,
    pub log_lines: Vec<String>,
    pub reviewed: bool,
    pub notified_inbox: bool,
    /// Live pane ID when executed in `ExecutionMode::LiveSession` (runtime-only; not persisted).
    #[serde(skip)]
    pub live_pane: Option<tc_core::PaneId>,
}

impl AutomationRun {
    /// Whether this run currently demands the user's attention in Inbox / Automations.
    pub fn unreviewed_alert(&self) -> bool {
        self.notified_inbox
            && !self.reviewed
            && matches!(self.status, RunStatus::NeedsReview | RunStatus::Failed)
    }
}

fn default_true() -> bool {
    true
}

/// Persist only the selected ID and reasoning level, never the catalog or account credentials.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomationModel {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

impl AutomationModel {
    // Definitions can also be loaded from disk. Never interpolate unchecked text in a live PTY.
    fn valid_for(&self, agent: AgentKind) -> bool {
        agent != AgentKind::Custom && crate::model_catalog::valid_id(&self.id)
            && self.effort.as_deref().is_none_or(|e| {
                crate::model_catalog::valid_level(e) && match agent {
                    AgentKind::Claude | AgentKind::Codex => true,
                    AgentKind::OpenCode => self.id.contains('/'),
                    _ => false,
                }
            })
    }

    #[cfg(test)]
    fn command(&self, agent: AgentKind, base: &str) -> String {
        tc_agent::integrate::model_command(agent, base, Some(&self.id), self.effort.as_deref())
    }

    fn configure(&self, cmd: &mut Command, agent: AgentKind) {
        cmd.args(["--model", &self.id]);
        if let Some(level) = &self.effort {
            match agent {
                AgentKind::Claude => { cmd.args(["--effort", level]); }
                AgentKind::Codex => { cmd.args(["-c", &format!("model_reasoning_effort={level}")]); }
                AgentKind::OpenCode => { cmd.args(["--variant", level]); }
                _ => {}
            }
        }
    }
}

/// Saved automation definition + bounded run history.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Automation {
    pub id: String,
    pub name: String,
    pub project_path: PathBuf,
    pub project_name: String,
    pub agent: AgentKind,
    /// `None` = Auto-failover across enabled profiles for `agent`; `Some(id)` = pinned profile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<AutomationModel>,
    pub schedule: ScheduleKind,
    pub prompt: String,
    pub enabled: bool,
    #[serde(default)]
    pub execution_mode: ExecutionMode,
    pub session_mode: SessionMode,
    pub workspace_mode: WorkspaceMode,
    pub quiet_when_clean: bool,
    /// Pass headless auto-approve flag (`--dangerously-skip-permissions`, etc.) so tools are not auto-denied.
    #[serde(default = "default_true")]
    pub auto_approve: bool,
    pub overlap: OverlapPolicy,
    pub timeout_mins: u32,
    pub missed: MissedPolicy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_triggered_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_run_at: Option<i64>,
    pub runs: Vec<AutomationRun>,
}

impl Default for Automation {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            project_path: PathBuf::new(),
            project_name: String::new(),
            agent: AgentKind::Claude,
            profile_id: None,
            model: None,
            schedule: ScheduleKind::default(),
            prompt: String::new(),
            enabled: false,
            execution_mode: ExecutionMode::LiveSession,
            session_mode: SessionMode::Fresh,
            workspace_mode: WorkspaceMode::Worktree,
            quiet_when_clean: true,
            auto_approve: true,
            overlap: OverlapPolicy::Skip,
            timeout_mins: 30,
            missed: MissedPolicy::Skip,
            last_session_id: None,
            last_triggered_at: None,
            next_run_at: None,
            runs: Vec::new(),
        }
    }
}

impl Automation {
    pub fn latest_run(&self) -> Option<&AutomationRun> {
        self.runs.first()
    }

    pub fn is_running(&self) -> bool {
        self.runs.first().is_some_and(|r| r.status == RunStatus::Running)
    }

    pub fn has_unreviewed_alert(&self) -> bool {
        self.runs.iter().any(AutomationRun::unreviewed_alert)
    }

    pub fn status(&self, active_running: bool) -> AutomationStatus {
        if active_running || self.is_running() {
            AutomationStatus::Running
        } else {
            self.display_status()
        }
    }

    pub fn display_status(&self) -> AutomationStatus {
        if self.is_running() {
            AutomationStatus::Running
        } else if self.runs.first().is_some_and(|r| r.status == RunStatus::Failed && !r.reviewed) {
            AutomationStatus::Failed
        } else if self.has_unreviewed_alert() {
            AutomationStatus::NeedsReview
        } else if !self.enabled {
            AutomationStatus::Paused
        } else {
            AutomationStatus::Clean
        }
    }

    pub fn recompute_next(&mut self, now_epoch: i64) {
        if !self.enabled {
            self.next_run_at = None;
        } else {
            self.next_run_at = self.schedule.next_after(now_epoch);
        }
    }

    /// A one-shot whose time has passed is done: it is paused (true when that changed it).
    pub fn pause_if_spent(&mut self) -> bool {
        if self.enabled && self.next_run_at.is_none() && matches!(self.schedule, ScheduleKind::Once { .. }) {
            self.enabled = false;
            return true;
        }
        false
    }

    pub fn next_run_number(&self) -> u32 {
        self.runs.iter().map(|r| r.run_number).max().unwrap_or(0) + 1
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutomationStatus {
    Running,
    NeedsReview,
    Failed,
    Clean,
    Paused,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AutomationsSave {
    pub version: u32,
    pub items: Vec<Automation>,
}

/// Starter template preset shown in Automations → Templates.
#[derive(Clone, Copy, Debug)]
pub struct AutomationTemplate {
    pub name: &'static str,
    pub desc: &'static str,
    pub agent: AgentKind,
    pub cadence_kind: CadenceKind,
    pub time_text: &'static str,
    pub session_mode: SessionMode,
    pub workspace_mode: WorkspaceMode,
    pub quiet_when_clean: bool,
    pub prompt: &'static str,
}

impl AutomationTemplate {
    pub fn cadence_summary(&self) -> String {
        match self.cadence_kind {
            CadenceKind::Interval => format!("Every {}m", self.time_text),
            CadenceKind::Daily => format!("Daily {}", self.time_text),
            CadenceKind::Weekdays => format!("Weekdays {}", self.time_text),
            CadenceKind::Weekly => format!("Weekly {}", self.time_text),
            CadenceKind::Cron => self.time_text.to_string(),
            CadenceKind::Once => format!("Once {}", self.time_text),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CadenceKind {
    Interval,
    #[default]
    Daily,
    Weekdays,
    Weekly,
    Cron,
    Once,
}

pub const STARTER_TEMPLATES: &[AutomationTemplate] = &[
    AutomationTemplate {
        name: "Morning PR & CI Triage",
        desc: "Checks open pull requests, failing CI workflows, and unanswered review comments every weekday morning.",
        agent: AgentKind::Antigravity,
        cadence_kind: CadenceKind::Weekdays,
        time_text: "09:00",
        session_mode: SessionMode::Fresh,
        workspace_mode: WorkspaceMode::ProjectDir,
        quiet_when_clean: true,
        prompt: "Check open pull requests and failed GitHub Actions workflows for this repository. Summarize actionable failures, root causes, and reviewers waiting on a response. Do not edit files; finish quietly if all checks are green.",
    },
    AutomationTemplate {
        name: "Nightly Test & Flaky Fix",
        desc: "Runs the full test and lint suite overnight in an isolated Git worktree and drafts minimal fixes for failures.",
        agent: AgentKind::Claude,
        cadence_kind: CadenceKind::Daily,
        time_text: "02:00",
        session_mode: SessionMode::Fresh,
        workspace_mode: WorkspaceMode::Worktree,
        quiet_when_clean: true,
        prompt: "Run the repository's lint and test suite. If any warning or test fails, diagnose the root cause, fix it minimally in this isolated worktree, re-run verification, and summarize the diff. If everything passes, report clean with no file changes.",
    },
    AutomationTemplate {
        name: "Weekly Dependency & CVE Audit",
        desc: "Audits outdated packages and security advisories every Monday morning in a safe worktree branch.",
        agent: AgentKind::Codex,
        cadence_kind: CadenceKind::Weekly,
        time_text: "08:30",
        session_mode: SessionMode::Fresh,
        workspace_mode: WorkspaceMode::Worktree,
        quiet_when_clean: true,
        prompt: "Audit repository dependencies for known vulnerabilities and security updates. Group findings by severity. Apply safe patch-level security fixes inside this isolated worktree and verify builds and tests pass.",
    },
    AutomationTemplate {
        name: "Staging Error Rate Watch",
        desc: "Stateful recurring check that continues the same session to track error trends and regressions.",
        agent: AgentKind::Claude,
        cadence_kind: CadenceKind::Interval,
        time_text: "240",
        session_mode: SessionMode::Continue,
        workspace_mode: WorkspaceMode::ProjectDir,
        quiet_when_clean: true,
        prompt: "Inspect recent deployment and error logs. Compare against the previous run in this session and report only new anomalies, rising 5xx rates, or regressions.",
    },
    AutomationTemplate {
        name: "Weekly Changelog & Docs Sync",
        desc: "Reviews merged commits from the past 7 days and drafts updated README / changelog entries in a worktree.",
        agent: AgentKind::Claude,
        cadence_kind: CadenceKind::Weekly,
        time_text: "17:00",
        session_mode: SessionMode::Fresh,
        workspace_mode: WorkspaceMode::Worktree,
        quiet_when_clean: false,
        prompt: "Review git commits merged in the last 7 days. Identify user-facing features or CLI changes not yet documented in README / CHANGELOG and draft concise updates in this isolated worktree.",
    },
];

/// Modal form draft for creating or editing an automation.
pub struct AutomationDraft {
    pub editing_id: Option<String>,
    pub nl_mode: bool,
    pub nl_input: String,
    pub name: String,
    pub project_path: PathBuf,
    pub project_name: String,
    pub agent: AgentKind,
    pub profile_id: Option<String>,
    pub picker: crate::model_catalog::Picker,
    pub cadence_kind: CadenceKind,
    /// `HH:MM` for Daily/Weekdays/Weekly, minutes (e.g. `"240"`) for Interval, cron string for
    /// Cron, or minutes-from-now / `HH:MM` for Once.
    pub time_text: String,
    pub weekday: u8,
    pub prompt: String,
    pub execution_mode: ExecutionMode,
    pub session_mode: SessionMode,
    pub workspace_mode: WorkspaceMode,
    pub quiet_when_clean: bool,
    pub auto_approve: bool,
    pub overlap: OverlapPolicy,
    pub timeout_mins: u32,
    pub missed: MissedPolicy,
    pub enabled: bool,
    /// The edited one-shot's time: kept while its `HH:MM` is left as it was (that text alone
    /// would mean the next such time, maybe days earlier).
    pub once_at: Option<i64>,
}

impl AutomationDraft {
    pub fn new_for(project_path: PathBuf, project_name: String) -> Self {
        Self {
            editing_id: None,
            nl_mode: false,
            nl_input: String::new(),
            name: String::new(),
            project_path,
            project_name,
            agent: AgentKind::Claude,
            profile_id: None,
            picker: Default::default(),
            cadence_kind: CadenceKind::Daily,
            time_text: "02:00".into(),
            weekday: 0,
            prompt: String::new(),
            execution_mode: ExecutionMode::LiveSession,
            session_mode: SessionMode::Fresh,
            workspace_mode: WorkspaceMode::Worktree,
            quiet_when_clean: true,
            auto_approve: true,
            overlap: OverlapPolicy::Skip,
            timeout_mins: 30,
            missed: MissedPolicy::Skip,
            enabled: false,
            once_at: None,
        }
    }

    pub fn set_agent(&mut self, agent: AgentKind) {
        if self.agent != agent {
            self.agent = agent;
            self.profile_id = None;
            self.picker = Default::default();
        }
    }

    fn model(&self) -> Option<AutomationModel> {
        Some(AutomationModel { id: self.picker.selected.as_ref()?.id.clone(), effort: self.picker.effort.clone() })
    }

    pub fn apply_template(&mut self, tpl: &AutomationTemplate) {
        self.name = tpl.name.into();
        self.set_agent(tpl.agent);
        self.cadence_kind = tpl.cadence_kind;
        self.time_text = tpl.time_text.into();
        self.execution_mode = if tpl.agent == AgentKind::Custom {
            ExecutionMode::Background
        } else {
            ExecutionMode::LiveSession
        };
        self.session_mode = tpl.session_mode;
        self.workspace_mode = tpl.workspace_mode;
        self.quiet_when_clean = tpl.quiet_when_clean;
        self.prompt = tpl.prompt.into();
        self.nl_mode = false;
    }
    pub fn from_automation(a: &Automation) -> Self {
        let (cadence_kind, time_text, weekday) = match &a.schedule {
            ScheduleKind::Interval { every_minutes } => (CadenceKind::Interval, every_minutes.to_string(), 0),
            ScheduleKind::Daily { hour, minute } => (CadenceKind::Daily, format!("{hour:02}:{minute:02}"), 0),
            ScheduleKind::Weekdays { hour, minute } => (CadenceKind::Weekdays, format!("{hour:02}:{minute:02}"), 0),
            ScheduleKind::Weekly { weekday, hour, minute } => (CadenceKind::Weekly, format!("{hour:02}:{minute:02}"), *weekday),
            ScheduleKind::Cron { expr } => (CadenceKind::Cron, expr.clone(), 0),
            ScheduleKind::Once { at_epoch_secs } => (CadenceKind::Once, format_local_hm(*at_epoch_secs), 0),
        };
        Self {
            editing_id: Some(a.id.clone()),
            nl_mode: false,
            nl_input: String::new(),
            name: a.name.clone(),
            project_path: a.project_path.clone(),
            project_name: a.project_name.clone(),
            agent: a.agent,
            profile_id: a.profile_id.clone(),
            picker: a.model.as_ref().map(|m| crate::model_catalog::Picker::saved(&m.id, m.effort.clone())).unwrap_or_default(),
            cadence_kind,
            time_text,
            weekday,
            prompt: a.prompt.clone(),
            execution_mode: a.execution_mode,
            session_mode: a.session_mode,
            workspace_mode: a.workspace_mode,
            quiet_when_clean: a.quiet_when_clean,
            auto_approve: a.auto_approve,
            overlap: a.overlap,
            timeout_mins: a.timeout_mins,
            missed: a.missed,
            enabled: a.enabled,
            once_at: match a.schedule {
                ScheduleKind::Once { at_epoch_secs } => Some(at_epoch_secs),
                _ => None,
            },
        }
    }

    pub fn build_schedule(&self, now_epoch: i64) -> Result<ScheduleKind, String> {
        let txt = self.time_text.trim();
        match self.cadence_kind {
            CadenceKind::Interval => {
                let mins = parse_interval_minutes(txt)?;
                Ok(ScheduleKind::Interval { every_minutes: mins })
            }
            CadenceKind::Daily => {
                let (h, m) = parse_hm(txt)?;
                Ok(ScheduleKind::Daily { hour: h, minute: m })
            }
            CadenceKind::Weekdays => {
                let (h, m) = parse_hm(txt)?;
                Ok(ScheduleKind::Weekdays { hour: h, minute: m })
            }
            CadenceKind::Weekly => {
                let (h, m) = parse_hm(txt)?;
                Ok(ScheduleKind::Weekly { weekday: self.weekday % 7, hour: h, minute: m })
            }
            CadenceKind::Cron => {
                CronExpr::parse(txt)?.next_after(now_epoch).ok_or_else(|| t("No matching cron date in four years.").to_owned())?;
                Ok(ScheduleKind::Cron { expr: txt.to_string() })
            }
            CadenceKind::Once => {
                if let Some(at) = self.once_at.filter(|at| *at > now_epoch && format_local_hm(*at) == txt) {
                    return Ok(ScheduleKind::Once { at_epoch_secs: at });
                }
                let at = parse_once_epoch(txt, now_epoch)?;
                Ok(ScheduleKind::Once { at_epoch_secs: at })
            }
        }
    }

    /// Populates structured fields from a natural-language description (Antigravity-style prompt builder).
    pub fn apply_natural_language(&mut self) {
        let raw = self.nl_input.trim();
        if raw.is_empty() {
            return;
        }
        let lower = raw.to_ascii_lowercase();
        let previous_agent = self.agent;
        // Agent hint, by whole words ("TypeScript" is not a shell script; "agy" not "agyle").
        let words: Vec<&str> = lower.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect();
        let has = |keys: &[&str]| words.iter().any(|w| keys.contains(w));
        if has(&["claude"]) {
            self.agent = AgentKind::Claude;
        } else if has(&["codex", "chatgpt"]) {
            self.agent = AgentKind::Codex;
        } else if has(&["antigravity", "agy"]) {
            self.agent = AgentKind::Antigravity;
        } else if has(&["opencode"]) {
            self.agent = AgentKind::OpenCode;
        } else if has(&["devin"]) {
            self.agent = AgentKind::Devin;
        } else if has(&["shell", "bash", "zsh", "script", "powershell"]) {
            self.agent = AgentKind::Custom;
        }
        if self.agent != previous_agent {
            self.profile_id = None;
            self.picker = Default::default();
        }
        // Cadence & time
        if let Some(mins) = extract_nl_interval(&lower) {
            self.cadence_kind = CadenceKind::Interval;
            self.time_text = mins.to_string();
        } else if lower.contains("weekday") || lower.contains("mon-fri") || lower.contains("hari kerja") {
            self.cadence_kind = CadenceKind::Weekdays;
            self.time_text = extract_nl_time(&lower).unwrap_or_else(|| "09:00".into());
        } else if let Some(wd) = extract_nl_weekday(&lower) {
            self.cadence_kind = CadenceKind::Weekly;
            self.weekday = wd;
            self.time_text = extract_nl_time(&lower).unwrap_or_else(|| "09:00".into());
        } else if lower.contains("once") || lower.contains("sekali") {
            self.cadence_kind = CadenceKind::Once;
            self.time_text = extract_nl_time(&lower).unwrap_or_else(|| "30m".into());
        } else {
            self.cadence_kind = CadenceKind::Daily;
            let default_t = if lower.contains("night") || lower.contains("malam") { "02:00" } else { "09:00" };
            self.time_text = extract_nl_time(&lower).unwrap_or_else(|| default_t.into());
        }
        // Workspace & session isolation
        let edits = ["fix", "edit", "refactor", "update", "worktree", "commit", "upgrade", "changelog", "perbaiki"]
            .iter()
            .any(|k| lower.contains(k));
        let stateful = ["continue", "previous run", "compare against", "stateful", "lanjutkan sesi"]
            .iter()
            .any(|k| lower.contains(k));
        self.session_mode = if stateful { SessionMode::Continue } else { SessionMode::Fresh };
        // Continuing a conversation needs the same folder every run (a worktree is new each time).
        self.workspace_mode = if edits && !stateful { WorkspaceMode::Worktree } else { WorkspaceMode::ProjectDir };
        self.execution_mode = if !tc_chat::supported(self.agent) || lower.contains("background") || lower.contains("headless") {
            ExecutionMode::Background
        } else {
            ExecutionMode::LiveSession
        };
        // Name
        if self.name.trim().is_empty() {
            let clean: String = raw
                .split_whitespace()
                .take(5)
                .collect::<Vec<_>>()
                .join(" ");
            self.name = clean.chars().take(42).collect();
        }
        // Self-contained prompt
        self.prompt = if self.agent == AgentKind::Custom {
            raw.to_string()
        } else {
            format!("{raw}\n\nKeep changes minimal, verify before finishing, and report quietly if everything is already clean.")
        };
        self.nl_mode = false;
    }
}

fn parse_hm(s: &str) -> Result<(u8, u8), String> {
    let (h, m) = s.split_once(':').ok_or_else(|| "Use HH:MM (e.g. 09:00)".to_string())?;
    let h: u8 = h.trim().parse().map_err(|_| "Invalid hour".to_string())?;
    let m: u8 = m.trim().parse().map_err(|_| "Invalid minute".to_string())?;
    if h > 23 || m > 59 {
        return Err("Time must be 00:00–23:59".into());
    }
    Ok((h, m))
}

fn parse_interval_minutes(s: &str) -> Result<u32, String> {
    let t = s.trim().to_ascii_lowercase();
    if let Some(h) = t.strip_suffix('h') {
        let v: u32 = h.trim().parse().map_err(|_| "Use minutes or hours (e.g. 60 or 4h)".to_string())?;
        return (v > 0).then_some(v.saturating_mul(60)).ok_or_else(|| "Must be > 0".into());
    }
    let digits = t.strip_suffix('m').unwrap_or(&t).trim();
    let v: u32 = digits.parse().map_err(|_| "Use minutes or hours (e.g. 30 or 4h)".to_string())?;
    if v == 0 {
        return Err("Interval must be at least 1 minute".into());
    }
    Ok(v)
}

fn parse_once_epoch(s: &str, now_epoch: i64) -> Result<i64, String> {
    let t = s.trim().to_ascii_lowercase();
    if t.ends_with('m') || t.ends_with('h') {
        let mins = parse_interval_minutes(&t)?;
        return Ok(now_epoch + i64::from(mins) * 60);
    }
    let (h, m) = parse_hm(&t)?;
    CronExpr::parse(&format!("{m} {h} * * *"))?.next_after(now_epoch).ok_or_else(|| "Could not resolve time".into())
}

fn extract_nl_interval(lower: &str) -> Option<u32> {
    let words: Vec<&str> = lower.split_whitespace().collect();
    for (i, w) in words.iter().enumerate() {
        if (*w == "every" || *w == "tiap" || *w == "setiap")
            && let Some(next) = words.get(i + 1)
        {
            if *next == "hour" || *next == "jam" {
                return Some(60);
            }
            if let Some(v) = next.strip_suffix('h').and_then(|s| s.parse::<u32>().ok()).filter(|v| *v > 0) {
                return Some(v.saturating_mul(60));
            }
            if let Some(v) = next.strip_suffix('m').and_then(|s| s.parse::<u32>().ok()).filter(|v| *v > 0) {
                return Some(v);
            }
            if let Ok(v) = next.parse::<u32>()
                && v > 0
                && let Some(unit) = words.get(i + 2)
            {
                if unit.starts_with("hour") || unit.starts_with("jam") {
                    return Some(v.saturating_mul(60));
                }
                if unit.starts_with("min") || unit.starts_with("menit") {
                    return Some(v);
                }
            }
        }
    }
    None
}

fn extract_nl_weekday(lower: &str) -> Option<u8> {
    for (i, keys) in [
        (0u8, &["monday", "senin"][..]),
        (1, &["tuesday", "selasa"]),
        (2, &["wednesday", "rabu"]),
        (3, &["thursday", "kamis"]),
        (4, &["friday", "jumat"]),
        (5, &["saturday", "sabtu"]),
        (6, &["sunday", "minggu"]),
    ] {
        if keys.iter().any(|k| lower.contains(k)) {
            return Some(i);
        }
    }
    lower.contains("weekly").then_some(0)
}

fn extract_nl_time(lower: &str) -> Option<String> {
    for tok in lower.split_whitespace() {
        let clean = tok.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != ':');
        if let Ok((h, m)) = parse_hm(clean) {
            return Some(format!("{h:02}:{m:02}"));
        }
        if let Some(h) = clean.strip_suffix("am").and_then(|s| s.parse::<u8>().ok()).filter(|h| *h >= 1 && *h <= 12) {
            let h24 = if h == 12 { 0 } else { h };
            return Some(format!("{h24:02}:00"));
        }
        if let Some(h) = clean.strip_suffix("pm").and_then(|s| s.parse::<u8>().ok()).filter(|h| *h >= 1 && *h <= 12) {
            let h24 = if h == 12 { 12 } else { h + 12 };
            return Some(format!("{h24:02}:00"));
        }
    }
    None
}

pub fn automation_agent_label(agent: AgentKind) -> &'static str {
    match agent {
        AgentKind::Claude => "Claude Code",
        AgentKind::Codex => "Codex",
        AgentKind::Antigravity => "Antigravity CLI",
        AgentKind::OpenCode => "OpenCode",
        AgentKind::Devin => "Devin CLI",
        AgentKind::Copilot => "GitHub Copilot",
        AgentKind::Custom => "Shell command",
        AgentKind::Gemini => "Gemini CLI",
    }
}

pub fn now_epoch_secs() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

pub fn local_tz_label() -> String {
    Local::now().format("UTC%:z").to_string()
}

pub fn format_local_hm(epoch: i64) -> String {
    Local
        .timestamp_opt(epoch, 0)
        .single()
        .map_or_else(|| "09:00".into(), |dt| dt.format("%H:%M").to_string())
}

pub fn format_local_short(epoch: i64) -> String {
    let Some(dt) = Local.timestamp_opt(epoch, 0).single() else {
        return String::new();
    };
    let today = Local::now().date_naive();
    let d = dt.date_naive();
    if d == today {
        format!("Today {}", dt.format("%H:%M"))
    } else if Some(d) == today.pred_opt() {
        format!("Yesterday {}", dt.format("%H:%M"))
    } else if Some(d) == today.succ_opt() {
        format!("Tomorrow {}", dt.format("%H:%M"))
    } else {
        dt.format("%b %d %H:%M").to_string()
    }
}

pub fn format_countdown(next_epoch: i64, now_epoch: i64) -> String {
    let diff = next_epoch.saturating_sub(now_epoch);
    if diff < 60 {
        "in <1m".into()
    } else if diff < 3600 {
        format!("in {}m", diff / 60)
    } else if diff < 86400 {
        format!("in {}h {}m", diff / 3600, (diff % 3600) / 60)
    } else {
        format!("in {}d", diff / 86400)
    }
}

/// Strips ANSI CSI/OSC escape sequences so streamed CLI output reads cleanly in the run log.
pub fn strip_ansi(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1b {
            if i + 1 < bytes.len() && bytes[i + 1] == b'[' {
                i += 2;
                while i < bytes.len() && !(0x40..=0x7e).contains(&bytes[i]) {
                    i += 1;
                }
                i = (i + 1).min(bytes.len());
                continue;
            }
            if i + 1 < bytes.len() && bytes[i + 1] == b']' {
                i += 2;
                while i < bytes.len() {
                    if bytes[i] == 0x07 {
                        i += 1;
                        break;
                    }
                    if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
                        i += 2;
                        break;
                    }
                    i += 1;
                }
                continue;
            }
            i += 1;
            continue;
        }
        let ch = s[i..].chars().next().unwrap();
        if ch != '\r' {
            out.push(ch);
        }
        i += ch.len_utf8();
    }
    out
}

/// Runtime tracking state for an automation executing in a native conversation or shell tab.
pub struct LiveRunState {
    pub run_number: u32,
    pub auto: Automation,
    pub profile: Option<AgentProfile>,
    pub account_used: String,
    pub secrets: Vec<String>,
    pub cmd_sent: bool,
    pub seen_running: bool,
    pub hook_done: bool,
    pub hook_message: Option<String>,
    pub hook_session: Option<String>,
    pub finishing: bool,
    pub base_snap: Option<tc_git::Snapshot>,
    pub worktree_branch: Option<String>,
    pub worktree_base_commit: Option<String>,
    pub prompt_file: Option<PathBuf>,
    pub last_tail_at: Option<Instant>,
}

/// Handle for an actively executing automation run (either live interactive tab or headless background).
pub struct ActiveAutomationRun {
    pub run_id: String,
    stale: bool,
    pub name: String,
    pub agent: AgentKind,
    pub project_id: Option<ProjectId>,
    /// Virtual pane ID registered with `HookServer` so Built-in Browser MCP works identically in background runs.
    pub mcp_pane: Option<tc_core::PaneId>,
    /// Interactive pane ID when running in `ExecutionMode::LiveSession`.
    pub live_pane: Option<tc_core::PaneId>,
    /// Live-session runtime state (`Some` when `ExecutionMode::LiveSession`, `None` for background).
    pub live: Option<LiveRunState>,
    pub auto_approve: bool,
    pub work_dir: PathBuf,
    pub started: Instant,
    pub timeout: Duration,
    pub cancel: Arc<AtomicBool>,
    /// Set once the run passed its timeout (it is then being stopped, and ends as Failed).
    pub timed_out: Arc<AtomicBool>,
    pub child_pid: Arc<Mutex<Option<u32>>>,
    pub queued: Option<RunTrigger>,
}

impl ActiveAutomationRun {
    pub fn cancel_now(&self) {
        self.cancel.store(true, Ordering::SeqCst);
        #[cfg(unix)]
        if let Some(pid) = *self.child_pid.lock().unwrap_or_else(|p| p.into_inner()) {
            kill_pid(pid, false);
        }
    }
}

/// Messages sent from background automation runner threads to the UI thread.
#[derive(Debug)]
pub enum AutomationMsg {
    Log {
        auto_id: String,
        run_id: String,
        line: String,
    },
    Logs {
        auto_id: String,
        run_id: String,
        lines: Vec<String>,
    },
    WorktreeReady {
        auto_id: String,
        run_id: String,
        path: PathBuf,
        branch: String,
        base_commit: String,
    },
    LiveWorktreeReady {
        auto_id: String,
        run_id: String,
        work_dir: PathBuf,
        /// The repository of the new worktree (`None`: the run works in the project folder).
        repo: Option<PathBuf>,
        branch: Option<String>,
        base_commit: Option<String>,
        base_snap: Option<tc_git::Snapshot>,
        /// The isolated worktree could not be made: the run fails with this.
        error: Option<String>,
    },
    AccountSwitched {
        auto_id: String,
        run_id: String,
        account_used: String,
        limited_profile: String,
        workspace_credits: bool,
        retry_after: Option<Duration>,
    },
    Finished {
        auto_id: String,
        run_id: String,
        outcome: RunOutcome,
    },
}

#[derive(Debug)]
pub struct RunOutcome {
    pub status: RunStatus,
    pub duration_secs: u64,
    pub account_used: String,
    /// The conversation the next run continues (Continue mode).
    pub session_id: Option<String>,
    /// The conversation this run had, whatever the mode (opened again from the run).
    pub run_session: Option<String>,
    pub workspace_path: PathBuf,
    pub worktree_branch: Option<String>,
    pub worktree_base_commit: Option<String>,
    pub files_changed: usize,
    pub additions: u32,
    pub deletions: u32,
    pub summary_title: String,
    pub summary_body: String,
    pub notified_inbox: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AutomationFilter {
    #[default]
    All,
    Active,
    NeedsReview,
    Paused,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AutomationDetailTab {
    #[default]
    Runs,
    Config,
    Templates,
}

#[derive(Clone)]
struct RunSpec {
    auto_id: String,
    run_id: String,
    run_number: u32,
    name: String,
    project_path: PathBuf,
    agent: AgentKind,
    prompt: String,
    session_mode: SessionMode,
    last_session_id: Option<String>,
    workspace_mode: WorkspaceMode,
    worktree_setup: WorktreeSetup,
    quiet_when_clean: bool,
    auto_approve: bool,
    auto_failover: bool,
    model: Option<(String, AutomationModel)>,
    candidates: Vec<Option<AgentProfile>>,
    secrets: Vec<String>,
    path_env: Option<std::ffi::OsString>,
    /// TernaryCode base env (MCP configs, `TC_BROWSER_AGENTS`, `OPENCODE_CONFIG_CONTENT`, preset env).
    extra_env: Vec<(String, String)>,
    /// Hook/MCP socket registration `(sock_path, virtual_pane_id, token)` for Built-in Browser MCP tools.
    hook_env: Option<(String, tc_core::PaneId, String)>,
    /// Optional per-launch MCP flags for Claude (`--mcp-config`, `--settings`) and Codex (`-c ...`).
    claude_mcp: Option<(String, Option<String>)>,
    codex_mcp: Option<(String, Option<String>)>,
    home: PathBuf,
    data_dir: PathBuf,
    worktree_prefix: String,
    cancel: Arc<AtomicBool>,
    timed_out: Arc<AtomicBool>,
    timeout_mins: u32,
    /// Claude Code, Continue mode with no session yet: the id the new conversation gets.
    new_session_id: Option<String>,
    child_pid: Arc<Mutex<Option<u32>>>,
}

fn kill_pid(pid: u32, force: bool) {
    #[cfg(unix)]
    {
        if pid <= 1 || pid > i32::MAX as u32 {
            return;
        }
        let sig = if force { libc::SIGKILL } else { libc::SIGTERM };
        // SAFETY: sending signals to a validated spawned child process group / pid.
        unsafe {
            libc::kill(-(pid as i32), sig);
            libc::kill(pid as i32, sig);
        }
    }
    #[cfg(windows)]
    {
        let _ = force;
        if pid == 0 {
            return;
        }
        // Called by the waiting worker, before reaping the child and releasing its PID.
        let _ = crate::platform::command("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

// A daemon started by a command may inherit stdout/stderr and outlive the command.
// Drain buffered output after exit, but never wait indefinitely for the daemon's EOF.
struct RunPipe<R>(R, Arc<std::sync::OnceLock<Instant>>);

#[cfg(unix)]
impl<R: std::io::Read + std::os::fd::AsRawFd> std::io::Read for RunPipe<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let mut fd = libc::pollfd { fd: self.0.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        while !buf.is_empty() && self.1.get().is_none_or(|deadline| Instant::now() < *deadline) {
            // SAFETY: the descriptor is owned by this reader and poll receives one valid slot.
            match unsafe { libc::poll(&mut fd, 1, 50) } {
                -1 => return Err(std::io::Error::last_os_error()),
                0 => continue,
                _ => return self.0.read(buf),
            }
        }
        Ok(0)
    }
}

#[cfg(windows)]
impl<R: std::io::Read + std::os::windows::io::AsRawHandle> std::io::Read for RunPipe<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        use std::ptr::null_mut;
        use windows_sys::Win32::System::Pipes::PeekNamedPipe;
        while !buf.is_empty() && self.1.get().is_none_or(|deadline| Instant::now() < *deadline) {
            let mut available = 0;
            // SAFETY: we own the pipe and supply only the available-byte output parameter.
            if unsafe { PeekNamedPipe(self.0.as_raw_handle(), null_mut(), 0, null_mut(), &mut available, null_mut()) } == 0 {
                let err = std::io::Error::last_os_error();
                return if err.kind() == std::io::ErrorKind::BrokenPipe { Ok(0) } else { Err(err) };
            }
            if available != 0 {
                return self.0.read(buf);
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        Ok(0)
    }
}

/// Waits for `child` while honoring `cancel`: registers `child.id()`, immediately kills if
/// `cancel` raced `spawn()`, and on Unix escalates to `SIGKILL` after a 400 ms grace period
/// **before** reaping `child` (preventing recycled-PID kills).
fn wait_child_cancellable(
    child: &mut std::process::Child,
    cancel: &AtomicBool,
    child_pid: &Mutex<Option<u32>>,
) -> std::io::Result<std::process::ExitStatus> {
    let pid = child.id();
    *child_pid.lock().unwrap_or_else(|p| p.into_inner()) = Some(pid);
    let mut term_sent_at: Option<Instant> = None;
    let mut kill_sent = false;
    loop {
        // A simultaneous Stop must not signal the PID once try_wait has reaped it.
        {
            let mut active = child_pid.lock().unwrap_or_else(|p| p.into_inner());
            match child.try_wait() {
                Ok(None) => {}
                result => {
                    *active = None;
                    return result.map(Option::unwrap);
                }
            }
        }
        if cancel.load(Ordering::SeqCst) {
            match term_sent_at {
                None => {
                    kill_pid(pid, false);
                    term_sent_at = Some(Instant::now());
                }
                Some(at) if !kill_sent && at.elapsed() >= Duration::from_millis(400) => {
                    kill_pid(pid, true);
                    let _ = child.kill();
                    kill_sent = true;
                }
                _ => {}
            }
        }
        std::thread::sleep(Duration::from_millis(25));
    };
}

/// The isolated worktree made for one run.
struct RunWorktree {
    repo: PathBuf,
    dir: PathBuf,
    branch: String,
    base_commit: String,
}

/// Makes run `run_number` of automation `name` its own Git worktree: the folder
/// `<automation worktrees>/<project>/<name>-r<n>` on a new branch `<prefix>auto-<name>-r<n>`,
/// with `-2`, `-3`… when that name is taken (a deleted automation's kept branch, another
/// automation of the same name). Copies the project's setup files and runs its setup command
/// (stoppable through `child_pid`). `Ok(None)`: the project is not a Git repository.
#[allow(clippy::too_many_arguments)]
fn provision_worktree(
    project_path: &Path,
    name: &str,
    run_number: u32,
    prefix: &str,
    setup: &WorktreeSetup,
    path_env: Option<&std::ffi::OsString>,
    cancel: &AtomicBool,
    child_pid: &Arc<Mutex<Option<u32>>>,
) -> Result<Option<RunWorktree>, String> {
    let Some(repo) = tc_git::repo_root(project_path) else { return Ok(None) };
    let slug = profiles::sanitize_id(name);
    let proj_slug = project_path
        .file_name()
        .map(|n| profiles::sanitize_id(&n.to_string_lossy()))
        .unwrap_or_else(|| "project".into());
    let root = paths::automation_worktrees_dir().join(&proj_slug);
    let taken = tc_git::worktree::branches(&repo);
    let first = format!("{slug}-r{run_number}");
    let (dir, branch) = (1..100)
        .map(|k| if k == 1 { first.clone() } else { format!("{first}-{k}") })
        .map(|suffix| (root.join(&suffix), format!("{}auto-{suffix}", prefix.trim())))
        .find(|(dir, branch)| !dir.exists() && !taken.contains(branch))
        .ok_or_else(|| format!("every worktree name for {first} is taken"))?;
    let base = tc_git::worktree::current_branch(&repo).unwrap_or_else(|| "HEAD".into());
    let _ = std::fs::create_dir_all(&root);
    let base_commit = tc_git::worktree::add(&repo, &dir, &branch, &base)?;
    for rel in &setup.copy {
        if !rel.trim().is_empty() {
            crate::worktree::copy_setup_entry(&repo, &dir, rel)
                .map_err(|e| format!("{}: {e}", dir.join(rel).display()))?;
        }
    }
    if !setup.run.trim().is_empty() && !cancel.load(Ordering::SeqCst) {
        let mut sc = build_command(AgentKind::Custom, setup.run.trim(), SessionArg::Fresh, true, None, None, None, None);
        sc.current_dir(&dir).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        if let Some(p) = path_env {
            sc.env("PATH", p);
        }
        let mut child = sc.spawn().map_err(|e| e.to_string())?;
        let status = wait_child_cancellable(&mut child, cancel, child_pid).map_err(|e| e.to_string())?;
        if !status.success() {
            return Err(format!("{} ({status})", t("Worktree setup failed.")));
        }
    }
    Ok(Some(RunWorktree { repo, dir, branch, base_commit }))
}

/// Removes a run's worktree and its branch that nothing was done in yet (off the UI thread).
fn discard_fresh_worktree(repo: PathBuf, dir: PathBuf, branch: String) {
    std::thread::spawn(move || {
        if tc_git::worktree::remove(&repo, &dir, false).is_ok() {
            let _ = tc_git::worktree::delete_branch(&repo, &branch, false);
        }
    });
}

/// The program to start for the agent CLI `name` and the prompt to give it (see [`prompt_arg`]).
/// Windows: `Command` looks for `name.exe` only, but an agent installed with npm is `name.cmd`;
/// a batch file cannot take a line break in an argument (cmd.exe would cut the command there),
/// so the prompt's lines are joined with spaces for one.
fn agent_program(name: &str, prompt: &str, path_env: Option<&std::ffi::OsString>) -> (std::ffi::OsString, String) {
    let prompt = prompt_arg(prompt);
    #[cfg(windows)]
    {
        let found = path_env
            .cloned()
            .or_else(|| std::env::var_os("PATH"))
            .and_then(|p| tc_lsp::servers::resolve(name, &p));
        if let Some(path) = found {
            let batch = path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"));
            let prompt = if batch { prompt.lines().map(str::trim_end).collect::<Vec<_>>().join(" ") } else { prompt };
            return (path.into_os_string(), prompt);
        }
    }
    let _ = path_env;
    (name.into(), prompt)
}

/// Which conversation a run's agent continues.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SessionArg<'a> {
    /// A new conversation.
    Fresh,
    /// The conversation with this id.
    Resume(&'a str),
    /// The agent's most recent conversation in the folder (`--continue`, `resume --last`).
    Latest,
    /// A new conversation that gets this id (Claude Code `--session-id`), so the next run can
    /// resume it by id: `--continue` with no earlier conversation in the folder is an error.
    New(&'a str),
}

impl<'a> SessionArg<'a> {
    fn of(agent: AgentKind, mode: SessionMode, last: Option<&'a str>, new_id: Option<&'a str>) -> Self {
        if mode == SessionMode::Fresh {
            return Self::Fresh;
        }
        match (last.filter(|s| tc_agent::sessions::valid_session_id(s)), new_id) {
            (Some(id), _) => Self::Resume(id),
            (None, Some(id)) if agent == AgentKind::Claude => Self::New(id),
            _ => Self::Latest,
        }
    }
}

/// A random (v4) UUID, the form Claude Code's `--session-id` takes.
fn new_uuid() -> Option<String> {
    let mut b = crate::companion::random_bytes(16);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    Some(format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..]))
}

/// The session id a headless agent printed (Codex: `session id: …` in its header).
fn printed_session_id(lines: &[String]) -> Option<String> {
    lines.iter().find_map(|l| {
        let t = l.trim();
        let rest = t.get(..11).filter(|h| h.eq_ignore_ascii_case("session id:")).map(|_| t[11..].trim())?;
        tc_agent::sessions::valid_session_id(rest).then(|| rest.to_string())
    })
}

/// The conversation an agent that told no id had in `dir` during a run: the one begun with the
/// run's prompt since the run started (none rather than another, maybe the user's own).
fn conversation_since(agent: AgentKind, dir: &Path, roots: &tc_agent::sessions::Roots, since: SystemTime, prompt: &str) -> Option<String> {
    tc_agent::sessions::begun_with(agent, dir, roots, prompt, since, None)
}

#[allow(clippy::too_many_arguments)]
fn build_command(
    agent: AgentKind,
    prompt: &str,
    session: SessionArg<'_>,
    auto_approve: bool,
    claude_mcp: Option<&(String, Option<String>)>,
    codex_mcp: Option<&(String, Option<String>)>,
    path_env: Option<&std::ffi::OsString>,
    model: Option<&(String, AutomationModel)>,
) -> Command {
    let agent_command = |default: &str| {
        let name = model.map_or(default, |(name, _)| name.as_str());
        let (program, prompt) = agent_program(name, prompt, path_env);
        let mut cmd = crate::platform::command(program);
        if agent == AgentKind::OpenCode { cmd.arg("run"); }
        if let Some((_, selection)) = model { selection.configure(&mut cmd, agent); }
        (cmd, prompt)
    };
    #[allow(unused_mut)]
    let mut cmd = match agent {
        AgentKind::Custom => {
            #[cfg(windows)]
            {
                // `cmd /S /C "…"` runs the text between the outer quotes as it is; `Command::arg`
                // would escape its quotes the C way, which cmd.exe does not read. Its lines run
                // one after another, as in a script.
                use std::os::windows::process::CommandExt as _;
                let line = prompt.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" & ");
                let mut c = crate::platform::command("cmd");
                c.args(["/D", "/S", "/C"]).raw_arg(format!("\"{line}\""));
                c
            }
            #[cfg(not(windows))]
            {
                let mut c = crate::platform::command("/bin/sh");
                c.args(["-c", prompt]);
                c
            }
        }
        AgentKind::Claude => {
            let (mut c, prompt) = agent_command("claude");
            let prompt = prompt.as_str();

            if let Some((mcp, settings)) = claude_mcp {
                c.args(["--mcp-config", mcp]);
                if let Some(s) = settings {
                    c.args(["--settings", s]);
                }
            }
            match session {
                SessionArg::Fresh => {}
                SessionArg::Resume(id) => {
                    c.args(["--resume", id]);
                }
                SessionArg::Latest => {
                    c.arg("--continue");
                }
                SessionArg::New(id) => {
                    c.args(["--session-id", id]);
                }
            }
            if auto_approve {
                c.arg("--dangerously-skip-permissions");
            }
            c.args(["-p", prompt, "--output-format", "text"]);
            c
        }
        AgentKind::Codex => {
            let (mut c, prompt) = agent_command("codex");
            let prompt = prompt.as_str();

            if let Some((mcp, guide)) = codex_mcp {
                c.args(["-c", mcp]);
                if let Some(g) = guide {
                    c.args(["-c", g]);
                }
            }
            c.arg("exec");
            if auto_approve {
                c.arg("--dangerously-bypass-approvals-and-sandbox");
            }
            match session {
                SessionArg::Fresh => {}
                SessionArg::Resume(id) => {
                    c.args(["resume", id]);
                }
                SessionArg::Latest | SessionArg::New(_) => {
                    c.args(["resume", "--last"]);
                }
            }
            c.arg(prompt);
            c
        }
        AgentKind::Antigravity => {
            let (mut c, prompt) = agent_command("agy");
            let prompt = prompt.as_str();

            match session {
                SessionArg::Fresh => {}
                // agy has no `--resume`: a conversation is picked with `--conversation <id>`.
                SessionArg::Resume(id) => {
                    c.args(["--conversation", id]);
                }
                SessionArg::Latest | SessionArg::New(_) => {
                    c.arg("--continue");
                }
            }
            if auto_approve {
                // Works across macOS, Linux, and Windows (avoids `--mode auto` sandbox warning on Windows
                // and prevents headless tool calls from being auto-denied).
                c.arg("--dangerously-skip-permissions");
            }
            c.args(["-p", prompt, "--output-format", "text"]);
            c
        }
        AgentKind::Copilot => {
            let (mut c, prompt) = agent_command("copilot");
            match session {
                SessionArg::Resume(id) => { c.args(["--resume", id]); }
                SessionArg::Latest => { c.arg("--continue"); }
                _ => {}
            }
            c.args(["-p", &prompt]);
            c
        }
        AgentKind::Devin => {
            let (mut c, prompt) = agent_command("devin");

            c.args(["--process-model", "in-process"]);
            match session {
                SessionArg::Resume(id) => { c.args(["--resume", id]); }
                SessionArg::Latest | SessionArg::New(_) => { c.arg("--continue"); }
                SessionArg::Fresh => {}
            }
            if auto_approve {
                c.arg("--permission-mode=dangerous");
            }
            c.args(["--print", &prompt]);
            c
        }
        AgentKind::OpenCode => {
            let (mut c, prompt) = agent_command("opencode");
            let prompt = prompt.as_str();

            c.arg(prompt);
            c
        }
        AgentKind::Gemini => {
            let (mut c, prompt) = agent_command("gemini");
            let prompt = prompt.as_str();

            if let SessionArg::Resume(id) = session {
                c.args(["--resume", id]);
            }
            if auto_approve {
                c.arg("--yolo");
            }
            c.args(["-p", prompt]);
            c
        }
    };
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        cmd.process_group(0);
    }
    cmd
}

/// The PATH background runs and worktree setups get: the login shell's (`lsp.path_env`), and
/// on Windows the one a new pane gets (fresh from the registry, with `~/.local/bin`), so an
/// agent installed after TernaryCode started is found as it is in a terminal.
fn automation_path_env(lsp_path: Option<std::ffi::OsString>) -> Option<std::ffi::OsString> {
    #[cfg(windows)]
    {
        crate::cli::pane_path().or(lsp_path)
    }
    #[cfg(not(windows))]
    {
        lsp_path
    }
}

pub(crate) fn is_fish_shell() -> bool {
    !cfg!(windows)
        && std::env::var_os("SHELL")
            .and_then(|s| s.into_string().ok())
            .is_some_and(|s| s.ends_with("/fish") || s == "fish")
}

/// The prompt as an agent CLI gets it: trailing whitespace dropped, and a space in front of one
/// that starts with `-` so the CLI never reads it as an option (`- fix tests` as a Markdown list
/// is `error: unknown option` for Claude Code and Codex).
fn prompt_arg(prompt: &str) -> String {
    let p = prompt.trim_end();
    if p.starts_with('-') { format!(" {p}") } else { p.to_string() }
}

/// The PowerShell-encoded twin of a live run's prompt file (`run-1-….txt` → `run-1-….ps5.txt`).
fn legacy_prompt_path(raw: &Path) -> PathBuf {
    raw.with_extension("ps5.txt")
}

/// Removes a live run's prompt file and its PowerShell-encoded twin.
fn remove_prompt_files(raw: &Path) {
    let _ = std::fs::remove_file(raw);
    let _ = std::fs::remove_file(legacy_prompt_path(raw));
}

/// `prompt` as the string to hand a native program from Windows PowerShell 5.1 (or pwsh in its
/// Legacy argument mode) so that the program reads `prompt` back as one argument.
///
/// Those PowerShells pass a string on as `"…"` when it has whitespace outside an even count of
/// `"`, else as it is, and never escape the `"` inside: `Buat video "Tutorial di Remotion"`
/// reached `agy` as three arguments (`unexpected argument "di"`). So the quotes and the
/// backslashes before them are escaped here as the program's argument parser reads them, and a
/// leading space makes sure PowerShell adds the outer quotes when the escaped text would not get
/// them. A prompt never ends with `\` here: pwsh 7's Legacy mode doubles trailing backslashes
/// and 5.1 does not.
#[cfg(test)]
fn powershell_legacy_arg(prompt: &str) -> String {
    let mut text = prompt.to_string();
    if text.ends_with('\\') {
        text.push(' ');
    }
    let mut body = String::with_capacity(text.len() + 8);
    let mut slashes = 0usize;
    for c in text.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                body.extend(std::iter::repeat_n('\\', slashes * 2 + 1));
                body.push('"');
                slashes = 0;
            }
            _ => {
                body.extend(std::iter::repeat_n('\\', slashes));
                body.push(c);
                slashes = 0;
            }
        }
    }
    body.extend(std::iter::repeat_n('\\', slashes));
    // PowerShell 5.1 counts every `"`; pwsh 7 (Legacy) skips a `"` after `\`. Either must see
    // plain whitespace outside "quotes" to wrap the text, else it gets a leading space.
    let wraps = |skip_escaped: bool| {
        let mut quotes = 0usize;
        let mut after_slash = false;
        for c in body.chars() {
            if c == '"' && !(skip_escaped && after_slash) {
                quotes += 1;
            } else if matches!(c, ' ' | '\t' | '\n' | '\r') && quotes.is_multiple_of(2) {
                return true;
            }
            after_slash = c == '\\';
        }
        false
    };
    if wraps(false) && wraps(true) { body } else { format!(" {body}") }
}

/// Writes a live run's prompt to `raw` (and, for PowerShell, its encoded twin beside it).
#[cfg(test)]
pub(crate) fn write_prompt_files(raw: &Path, prompt: &str, powershell: bool) {
    let text = prompt_arg(prompt);
    let _ = paths::write_private(raw, text.as_bytes());
    if powershell {
        let _ = paths::write_private(&legacy_prompt_path(raw), powershell_legacy_arg(&text).as_bytes());
    }
}

/// Shell-safe single-argument expression that reads a UTF-8 prompt file verbatim (preserving
/// arbitrary newlines, quotes, `$`, backticks, and Unicode across PowerShell, zsh/bash, and fish).
/// PowerShell reads the encoded twin (`legacy_prompt_path`) unless it passes arguments to
/// programs the standard way (pwsh 7.3+: `$PSNativeCommandArgumentPassing` Windows/Standard).
#[cfg(test)]
pub(crate) fn prompt_shell_expr(path: &Path, powershell: bool, fish: bool) -> String {
    let raw = path.to_string_lossy();
    if powershell {
        let ps = |s: &str| format!("'{}'", s.replace('\'', "''"));
        format!(
            "(Get-Content -Raw -Encoding UTF8 ({},{})[[int](-not ((Get-Variable PSNativeCommandArgumentPassing -ValueOnly -ErrorAction Ignore) -in 'Standard','Windows'))])",
            ps(&raw),
            ps(&legacy_prompt_path(path).to_string_lossy())
        )
    } else if fish {
        format!("(string collect < '{}')", raw.replace('\\', "\\\\").replace('\'', "\\'"))
    } else {
        format!("\"$(cat '{}')\"", raw.replace('\'', "'\\''"))
    }
}

/// Builds the interactive CLI command launched inside a live PTY terminal tab for `agent`.
#[cfg(test)]
pub(crate) fn build_live_base_command(
    agent: AgentKind,
    preset_cmd: &str,
    prompt_expr: &str,
    raw_prompt: &str,
    session: SessionArg<'_>,
    auto_approve: bool,
) -> String {
    if agent == AgentKind::Custom {
        return raw_prompt.trim().to_string();
    }
    let base = {
        let trimmed = preset_cmd.trim();
        if trimmed.is_empty() { profiles::default_command(agent) } else { trimmed }
    };
    let has_flag = |flag: &str| base.split_whitespace().any(|w| w == flag);
    let mut parts: Vec<String> = vec![base.to_string()];

    match agent {
        AgentKind::Antigravity => {
            match session {
                SessionArg::Fresh => {}
                SessionArg::Resume(id) => parts.push(format!("--conversation {id}")),
                SessionArg::Latest | SessionArg::New(_) => parts.push("--continue".into()),
            }
            if auto_approve && !has_flag("--dangerously-skip-permissions") {
                parts.push("--dangerously-skip-permissions".into());
            }
            parts.push(format!("--prompt-interactive {prompt_expr}"));
        }
        AgentKind::Claude => {
            match session {
                SessionArg::Fresh => {}
                SessionArg::Resume(id) => parts.push(format!("--resume {id}")),
                SessionArg::Latest => parts.push("--continue".into()),
                SessionArg::New(id) => parts.push(format!("--session-id {id}")),
            }
            if auto_approve && !has_flag("--dangerously-skip-permissions") {
                parts.push("--dangerously-skip-permissions".into());
            }
            parts.push(prompt_expr.to_string());
        }
        AgentKind::Codex => {
            if session != SessionArg::Fresh {
                parts.push("resume".into());
            }
            if auto_approve && !has_flag("--dangerously-bypass-approvals-and-sandbox") {
                parts.push("--dangerously-bypass-approvals-and-sandbox".into());
            }
            match session {
                SessionArg::Fresh => {}
                SessionArg::Resume(id) => parts.push(id.into()),
                SessionArg::Latest | SessionArg::New(_) => parts.push("--last".into()),
            }
            parts.push(prompt_expr.to_string());
        }
        AgentKind::Copilot => {
            match session {
                SessionArg::Resume(id) => parts.push(format!("--resume {id}")),
                SessionArg::Latest => parts.push("--continue".into()),
                _ => {}
            }
            parts.push(format!("-i {prompt_expr}"));
        }
        AgentKind::Devin => {
            match session {
                SessionArg::Fresh => {}
                SessionArg::Resume(id) => parts.push(format!("--resume {id}")),
                SessionArg::Latest | SessionArg::New(_) => parts.push("--continue".into()),
            }
            if auto_approve && !base.contains("--permission-mode") {
                parts.push("--permission-mode=dangerous".into());
            }
            parts.push(format!("-- {prompt_expr}"));
        }
        AgentKind::OpenCode => {
            match session {
                SessionArg::Fresh => {}
                SessionArg::Resume(id) => parts.push(format!("--session {id}")),
                SessionArg::Latest | SessionArg::New(_) => parts.push("--continue".into()),
            }
            parts.push(format!("--prompt {prompt_expr}"));
        }
        AgentKind::Gemini => {
            if let SessionArg::Resume(id) = session {
                parts.push(format!("--resume {id}"));
            }
            if auto_approve && !has_flag("--yolo") {
                parts.push("--yolo".into());
            }
            parts.push(format!("-i {prompt_expr}"));
        }
        AgentKind::Custom => unreachable!(),
    }
    parts.join(" ")
}

/// The line a live run types for a Shell-command automation. One line goes as it is; a script of
/// several lines is read from `file` and run as one command, so the run ends after its last line
/// (typed line by line, the first line's prompt would end the run while the rest still ran).
fn live_shell_line(script: &str, file: &Path, powershell: bool, fish: bool) -> String {
    let script = script.trim();
    if !script.contains('\n') {
        return script.to_string();
    }
    let raw = file.to_string_lossy();
    if powershell {
        format!("Invoke-Expression (Get-Content -Raw -Encoding UTF8 '{}')", raw.replace('\'', "''"))
    } else if fish {
        format!("eval (string collect < '{}')", raw.replace('\\', "\\\\").replace('\'', "\\'"))
    } else {
        format!("eval \"$(cat '{}')\"", raw.replace('\'', "'\\''"))
    }
}

/// None means the local CLI login. Only use it for an unmanaged provider or
/// an older configuration without any entry for this provider.
fn automation_accounts(
    auto: &Automation, profiles: &[AgentProfile], device: Option<&str>, cross: bool,
    ready: impl Fn(&AgentProfile) -> bool,
) -> Vec<Option<AgentProfile>> {
    if !profiles::supports_profile(auto.agent) { return vec![None]; }
    let mut result: Vec<Option<AgentProfile>> = Vec::new();
    if auto.profile_id.is_none() && !profiles.iter().any(|p| p.agent == auto.agent) {
        result.push(None);
    }
    let allow_cross = cross && auto.model.is_none() && auto.execution_mode == ExecutionMode::Background;
    let mut accounts: Vec<_> = profiles.iter().filter(|p| {
        if !p.enabled || !profiles::supports_profile(p.agent)
            || (p.agent == AgentKind::Antigravity && device != Some(p.id.as_str()))
        {
            return false;
        }
        if let Some(id) = &auto.profile_id {
            return p.agent == auto.agent && p.id == *id;
        }
        (p.agent == auto.agent || allow_cross) && ready(p)
    }).collect();
    accounts.sort_by_key(|p| (p.agent != auto.agent, p.fallback_order, p.id.as_str()));
    for p in accounts {
        if !result.iter().flatten().any(|other| profiles::same_login(p, other)
            || (other.agent == p.agent && !profiles::supports_multi_profile(p.agent)))
        {
            result.push(Some(p.clone()));
        }
    }
    result
}

/// Detects headless agent failures where the CLI exited with code 0 despite blocking/denying tools
/// (for example `agy` printing `jetski: no output produced — a tool required ... so it was auto-denied`).
fn detect_headless_failure(lines: &[String]) -> Option<String> {
    let joined = lines.join("\n");
    let lower = joined.to_ascii_lowercase();
    if lower.contains("headless mode cannot prompt")
        || (lower.contains("no output produced") && (lower.contains("auto-denied") || lower.contains("permission")))
        || (lower.contains("tool required") && lower.contains("auto-denied"))
    {
        return Some("Tool permission denied in headless mode (enable Auto-approve tools)".into());
    }
    None
}

fn execute_run(spec: RunSpec, tx: std::sync::mpsc::Sender<AppMsg>, ctx: egui::Context) {
    let started = Instant::now();
    let emit_log = |line: String| {
        let clean = profiles::redact_secrets(&strip_ansi(&line), &spec.secrets);
        let _ = tx.send(AppMsg::Automation(AutomationMsg::Log {
            auto_id: spec.auto_id.clone(),
            run_id: spec.run_id.clone(),
            line: clean,
        }));
        ctx.request_repaint();
    };

    if !spec.project_path.is_dir() {
        let _ = tx.send(AppMsg::Automation(AutomationMsg::Finished {
            auto_id: spec.auto_id,
            run_id: spec.run_id,
            outcome: RunOutcome {
                status: RunStatus::Failed,
                duration_secs: started.elapsed().as_secs(),
                account_used: "none".into(),
                session_id: None,
                run_session: None,
                workspace_path: spec.project_path.clone(),
                worktree_branch: None,
                worktree_base_commit: None,
                files_changed: 0,
                additions: 0,
                deletions: 0,
                summary_title: "Project folder not found".into(),
                summary_body: format!("Directory `{}` does not exist.", paths::contract_tilde(&spec.project_path)),
                notified_inbox: true,
            },
        }));
        ctx.request_repaint();
        return;
    }

    // 1. Provision isolated Git worktree if requested and repo is a git repo.
    let mut work_dir = spec.project_path.clone();
    let mut wt_repo_root: Option<PathBuf> = None;
    let mut wt_branch: Option<String> = None;
    let mut wt_base_commit: Option<String> = None;

    if spec.workspace_mode == WorkspaceMode::Worktree {
        if !spec.worktree_setup.run.trim().is_empty() {
            emit_log(format!("Running worktree setup: {}", spec.worktree_setup.run.trim()));
        }
        match provision_worktree(
            &spec.project_path,
            &spec.name,
            spec.run_number,
            &spec.worktree_prefix,
            &spec.worktree_setup,
            spec.path_env.as_ref(),
            &spec.cancel,
            &spec.child_pid,
        ).and_then(|w| w.ok_or_else(|| t("Git repository required.").into())) {
            Ok(wt) => {
                emit_log(format!("Isolated worktree ready ({})", wt.branch));
                work_dir = wt.dir.clone();
                let _ = tx.send(AppMsg::Automation(AutomationMsg::WorktreeReady {
                    auto_id: spec.auto_id.clone(),
                    run_id: spec.run_id.clone(),
                    path: wt.dir,
                    branch: wt.branch.clone(),
                    base_commit: wt.base_commit.clone(),
                }));
                ctx.request_repaint();
                wt_repo_root = Some(wt.repo);
                wt_branch = Some(wt.branch);
                wt_base_commit = Some(wt.base_commit);
            }
            // Never fall back to the project itself: the agent was meant to work apart from it
            // (with its tools approved).
            Err(e) => {
                emit_log(format!("Could not create the isolated worktree: {e}"));
                let _ = tx.send(AppMsg::Automation(AutomationMsg::Finished {
                    auto_id: spec.auto_id,
                    run_id: spec.run_id,
                    outcome: RunOutcome {
                        status: RunStatus::Failed,
                        duration_secs: started.elapsed().as_secs(),
                        account_used: "none".into(),
                        session_id: None,
                        run_session: None,
                        workspace_path: spec.project_path.clone(),
                        worktree_branch: None,
                        worktree_base_commit: None,
                        files_changed: 0,
                        additions: 0,
                        deletions: 0,
                        summary_title: "Could not create the isolated worktree".into(),
                        summary_body: format!("{e} — the run did not start. Choose Project folder to run without isolation."),
                        notified_inbox: true,
                    },
                }));
                ctx.request_repaint();
                return;
            }
        }
    }

    // Take baseline git snapshot so we can detect exact changed files after the run.
    let base_snap = tc_git::snapshot(&work_dir).ok();

    // 2. Execute command across candidate accounts (supports automatic rate-limit failover).
    let mut collected_lines: Vec<String> = Vec::new();
    let mut accounts_chain: Vec<String> = Vec::new();
    let mut exit_ok = false;
    let mut last_err: Option<String> = None;

    let candidates = if spec.candidates.is_empty() { vec![None] } else { spec.candidates.clone() };
    // The conversation the agent was told to continue or start (Continue mode), and the agent.
    let mut used_session: Option<String> = None;
    let mut ran_agent = spec.agent;
    let mut ran_profile: Option<AgentProfile> = None;
    for (attempt_idx, cand) in candidates.iter().enumerate() {
        if spec.cancel.load(Ordering::SeqCst) {
            break;
        }
        // A cross-provider fallback account runs its own agent's CLI, in a new conversation.
        let agent = cand.as_ref().map_or(spec.agent, |p| p.agent);
        let same_agent = agent == spec.agent;
        ran_agent = agent;
        ran_profile = cand.clone();
        let session = if same_agent {
            SessionArg::of(agent, spec.session_mode, spec.last_session_id.as_deref(), spec.new_session_id.as_deref())
        } else {
            SessionArg::Fresh
        };
        used_session = match session {
            SessionArg::Resume(id) | SessionArg::New(id) => Some(id.to_string()),
            SessionArg::Fresh | SessionArg::Latest => None,
        };
        let acc_name = match cand {
            Some(p) => p.id.clone(),
            None if spec.agent == AgentKind::Custom => "shell".into(),
            None => "default".into(),
        };
        if !accounts_chain.contains(&acc_name) {
            accounts_chain.push(acc_name.clone());
        }
        emit_log(format!(
            "Starting {} ({acc_name}, {} session) in {}",
            automation_agent_label(agent),
            if session == SessionArg::Fresh { "fresh" } else { "continue" },
            paths::contract_tilde(&work_dir)
        ));

        let mut cmd = build_command(
            agent,
            &spec.prompt,
            session,
            spec.auto_approve,
            spec.claude_mcp.as_ref().filter(|_| agent == AgentKind::Claude),
            spec.codex_mcp.as_ref().filter(|_| agent == AgentKind::Codex),
            spec.path_env.as_ref(),
            spec.model.as_ref(),
        );
        cmd.current_dir(&work_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("TERNARYCODE_AUTOMATION", &spec.auto_id)
            .env("TERNARYCODE_AUTOMATION_RUN", &spec.run_id);
        for (k, v) in &spec.extra_env {
            cmd.env(k, v);
        }
        if let Some((sock, pane, token)) = &spec.hook_env {
            cmd.env(tc_agent::ENV_SOCK, sock)
                .env(tc_agent::ENV_PANE, pane.to_string())
                .env(tc_agent::ENV_TOKEN, token);
        }
        if let Some(p) = &spec.path_env {
            cmd.env("PATH", p);
        }
        if let Some(prof) = cand {
            for k in profiles::profile_unset_env(prof) {
                cmd.env_remove(k);
            }
            for (k, v) in profiles::profile_env(prof, &spec.home, &spec.data_dir) {
                cmd.env(k, v);
            }
        }

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                let msg = format!("Failed to start {}: {e}", automation_agent_label(agent));
                emit_log(msg.clone());
                last_err = Some(msg);
                break;
            }
        };
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let attempt_lines: Arc<Mutex<std::collections::VecDeque<String>>> =
            Arc::new(Mutex::new(std::collections::VecDeque::new()));

        let spawn_reader = |stream: Box<dyn std::io::Read + Send>,
                            lines_acc: Arc<Mutex<std::collections::VecDeque<String>>>,
                            tx_r: std::sync::mpsc::Sender<AppMsg>,
                            ctx_r: egui::Context,
                            auto_id: String,
                            run_id: String,
                            secrets: Vec<String>| {
            std::thread::spawn(move || {
                let reader = BufReader::new(stream);
                let mut batch: Vec<String> = Vec::with_capacity(32);
                let mut last_flush = Instant::now();
                let flush = |batch: &mut Vec<String>, last: &mut Instant| {
                    if batch.is_empty() {
                        return;
                    }
                    let lines = std::mem::take(batch);
                    let _ = tx_r.send(AppMsg::Automation(AutomationMsg::Logs {
                        auto_id: auto_id.clone(),
                        run_id: run_id.clone(),
                        lines,
                    }));
                    ctx_r.request_repaint_after(Duration::from_millis(60));
                    *last = Instant::now();
                };
                for bytes in reader.split(b'\n').map_while(Result::ok) {
                    let line = String::from_utf8_lossy(&bytes);
                    let clean = profiles::redact_secrets(&strip_ansi(line.trim_end_matches('\r')), &secrets);
                    {
                        let mut acc = lines_acc.lock().unwrap_or_else(|p| p.into_inner());
                        if acc.len() >= MAX_LOG_LINES_PER_RUN {
                            acc.pop_front();
                        }
                        acc.push_back(clean.clone());
                    }
                    batch.push(clean);
                    if batch.len() >= 32 || last_flush.elapsed() >= Duration::from_millis(60) {
                        flush(&mut batch, &mut last_flush);
                    }
                }
                flush(&mut batch, &mut last_flush);
            })
        };

        let deadline = Arc::new(std::sync::OnceLock::new());
        let h_out = stdout.map(|s| {
            spawn_reader(
                Box::new(RunPipe(s, deadline.clone())),
                attempt_lines.clone(),
                tx.clone(),
                ctx.clone(),
                spec.auto_id.clone(),
                spec.run_id.clone(),
                spec.secrets.clone(),
            )
        });
        let h_err = stderr.map(|s| {
            spawn_reader(
                Box::new(RunPipe(s, deadline.clone())),
                attempt_lines.clone(),
                tx.clone(),
                ctx.clone(),
                spec.auto_id.clone(),
                spec.run_id.clone(),
                spec.secrets.clone(),
            )
        });

        let status = wait_child_cancellable(&mut child, &spec.cancel, &spec.child_pid);
        let _ = deadline.set(Instant::now() + Duration::from_millis(500));
        if let Some(h) = h_out {
            let _ = h.join();
        }
        if let Some(h) = h_err {
            let _ = h.join();
        }
        let lines_now: Vec<String> = attempt_lines.lock().unwrap_or_else(|p| p.into_inner()).iter().cloned().collect();
        collected_lines.extend(lines_now.iter().cloned());

        if spec.cancel.load(Ordering::SeqCst) {
            break;
        }
        match status {
            Ok(st) if st.success() => {
                if let Some(reason) = detect_headless_failure(&lines_now) {
                    last_err = Some(reason);
                    exit_ok = false;
                } else {
                    exit_ok = true;
                }
                break;
            }
            Ok(st) => {
                let tail_text = lines_now.iter().rev().take(24).rev().cloned().collect::<Vec<_>>().join("\n");
                if spec.auto_failover
                    && attempt_idx + 1 < candidates.len()
                    && let Some(hit) = profiles::detect_rate_limit(&tail_text)
                {
                    let next_name = candidates[attempt_idx + 1]
                        .as_ref()
                        .map_or_else(|| "next".into(), |p| p.id.clone());
                    emit_log(format!("Rate limit on {acc_name} ({}) → failing over to {next_name}…", hit.reason));
                    let _ = tx.send(AppMsg::Automation(AutomationMsg::AccountSwitched {
                        auto_id: spec.auto_id.clone(),
                        run_id: spec.run_id.clone(),
                        account_used: format!("{acc_name} → {next_name}"),
                        limited_profile: acc_name,
                        workspace_credits: hit.reason == tc_agent::protocol::CODEX_WORKSPACE_CREDITS,
                        retry_after: hit.retry_after,
                    }));
                    ctx.request_repaint();
                    continue;
                }
                let code = st.code().map_or_else(|| "signal".into(), |c| format!("exit {c}"));
                last_err = Some(format!("Exited with {code}"));
                break;
            }
            Err(e) => {
                last_err = Some(format!("Wait failed: {e}"));
                break;
            }
        }
    }

    // 3. Inspect git diff & auto-clean untouched worktrees.
    let mut files_changed = 0usize;
    let mut additions = 0u32;
    let mut deletions = 0u32;
    let mut has_new_commits = false;
    let mut verified = false;
    if let Some(before) = &base_snap
        && let Ok(after) = tc_git::snapshot(&work_dir)
    {
        if let Ok(changes) = tc_git::changes(&work_dir, &before.tree, &after.tree) {
            verified = before.head == wt_base_commit && after.head == wt_base_commit;
            files_changed = changes.len();
            additions = changes.iter().filter_map(|c| c.additions).sum();
            deletions = changes.iter().filter_map(|c| c.deletions).sum();
        }
        if let (Some(base_c), Some(now_c)) = (&wt_base_commit, tc_git::worktree::head(&work_dir))
            && now_c != *base_c
        {
            has_new_commits = true;
            if files_changed == 0
                && let Ok((fc, a, d)) = tc_git::worktree::diff_stat(&work_dir, base_c, &now_c)
            {
                files_changed = fc;
                additions = a;
                deletions = d;
            }
        }
    }

    if let (Some(repo), Some(branch)) = (&wt_repo_root, &wt_branch)
        && files_changed == 0
        && verified && !has_new_commits && wt_base_commit.is_some()
        && tc_git::worktree::head(&work_dir) == wt_base_commit
        && tc_git::worktree::remove(repo, &work_dir, false).is_ok()
    {
        let _ = tc_git::worktree::delete_branch(repo, branch, false);
        emit_log("No file changes — auto-cleaned empty worktree.".into());
        wt_branch = None;
        wt_base_commit = None;
        work_dir = spec.project_path.clone();
    }

    // 4. Derive status, summary, and Inbox routing.
    let timed_out = spec.timed_out.load(Ordering::SeqCst);
    let cancelled = !timed_out && spec.cancel.load(Ordering::SeqCst);
    let non_empty: Vec<&str> = collected_lines
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    let tail_snippet = non_empty.iter().rev().take(2).rev().copied().collect::<Vec<_>>().join(" · ");

    let (status, notified_inbox, summary_title, summary_body) = if timed_out {
        (
            RunStatus::Failed,
            true,
            format!("Timed out after {}m", spec.timeout_mins),
            if tail_snippet.is_empty() { "The run was stopped at its time limit.".into() } else { tail_snippet },
        )
    } else if cancelled {
        (
            RunStatus::Cancelled,
            false,
            "Run stopped by user".into(),
            if tail_snippet.is_empty() { "Execution cancelled before completion.".into() } else { tail_snippet },
        )
    } else if !exit_ok {
        let title = last_err.unwrap_or_else(|| "Run failed".into());
        (
            RunStatus::Failed,
            true,
            title,
            if tail_snippet.is_empty() { "Check the terminal log below for error details.".into() } else { tail_snippet },
        )
    } else if files_changed > 0 || has_new_commits {
        let title = if files_changed > 0 {
            format!(
                "Completed with {} changed {} (+{additions} -{deletions})",
                files_changed,
                if files_changed == 1 { "file" } else { "files" }
            )
        } else {
            "Completed with new commits in worktree".into()
        };
        let body = if tail_snippet.is_empty() {
            "Isolated changes are ready for Review diff or Open in Focus.".into()
        } else {
            tail_snippet
        };
        (RunStatus::NeedsReview, true, title, body)
    } else if wt_branch.is_some() {
        (RunStatus::NeedsReview, true, t("Worktree retained for review").into(), tail_snippet)
    } else if !spec.quiet_when_clean {
        (
            RunStatus::NeedsReview,
            true,
            "Completed — report ready".into(),
            if tail_snippet.is_empty() { "Finished cleanly with no file changes.".into() } else { tail_snippet },
        )
    } else {
        (
            RunStatus::Clean,
            false,
            "Clean run — no action needed (quiet)".into(),
            if tail_snippet.is_empty() { "Finished cleanly; Inbox stayed quiet.".into() } else { tail_snippet },
        )
    };

    // Continue mode: the conversation the next run resumes. One it resumed (a failed run makes
    // `on_automation_msg` forget it), one it started under a chosen id once that worked, or one
    // the agent printed (Codex). Never a made-up id that would break `--resume`.
    let session_id = if spec.session_mode != SessionMode::Continue {
        None
    } else if let Some(id) = used_session.clone() {
        let resumed = spec.last_session_id.as_deref() == Some(id.as_str());
        (resumed || exit_ok).then_some(id)
    } else if ran_agent == spec.agent {
        printed_session_id(&collected_lines)
    } else {
        None
    };
    // This run's own conversation, to open again from the run: the one it was told to use, the
    // one the agent printed, or the one it wrote to in the folder since the run started.
    let run_session = if ran_agent == AgentKind::Custom {
        None
    } else {
        // A chosen id (`--session-id`) is a conversation only once the agent ran on it.
        used_session
            .filter(|id| exit_ok || spec.last_session_id.as_deref() == Some(id.as_str()))
            .or_else(|| (ran_agent == AgentKind::Codex).then(|| printed_session_id(&collected_lines)).flatten())
            .or_else(|| {
                let roots = profiles::session_roots(ran_profile.as_ref(), &spec.home, &spec.data_dir);
                let since = SystemTime::now().checked_sub(started.elapsed() + Duration::from_secs(3))?;
                conversation_since(ran_agent, &work_dir, &roots, since, &spec.prompt)
            })
    };

    let _ = tx.send(AppMsg::Automation(AutomationMsg::Finished {
        auto_id: spec.auto_id,
        run_id: spec.run_id,
        outcome: RunOutcome {
            status,
            duration_secs: started.elapsed().as_secs(),
            account_used: accounts_chain.join(" → "),
            session_id,
            run_session,
            workspace_path: work_dir,
            worktree_branch: wt_branch,
            worktree_base_commit: wt_base_commit,
            files_changed,
            additions,
            deletions,
            summary_title,
            summary_body,
            notified_inbox,
        },
    }));
    ctx.request_repaint();
}

impl App {
    /// Loads saved automations from `<data_dir>/automations.json`, marking any run left
    /// `Running` from a previous crash/quit as `Cancelled` and recomputing next schedule slots.
    pub fn load_automations() -> Vec<Automation> {
        // Prune leftover temp prompt files older than 24h from crashed runs.
        if let Ok(entries) = std::fs::read_dir(paths::automation_prompts_dir()) {
            let cutoff = SystemTime::now().checked_sub(Duration::from_secs(86_400));
            for entry in entries.flatten() {
                let old = entry
                    .metadata()
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .is_some_and(|t| cutoff.is_some_and(|c| t < c));
                if old {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
        let save: AutomationsSave = tc_core::persist::load_json(&paths::automations_file());
        let now = now_epoch_secs();
        let mut items = save.items;
        for a in &mut items {
            if a.last_session_id.as_deref().is_some_and(|s| s.starts_with("auto-")) {
                a.last_session_id = None;
            }
            for r in &mut a.runs {
                if r.status == RunStatus::Running {
                    r.status = RunStatus::Cancelled;
                    r.finished_at = Some(now);
                    r.summary_title = "Interrupted when TernaryCode closed".into();
                }
            }
            if a.enabled && a.next_run_at.is_none() {
                a.recompute_next(now);
            }
        }
        items
    }

    pub fn mark_automations_dirty(&mut self) {
        self.automations_dirty = true;
        self.mark_dirty();
    }

    pub fn save_automations_if_dirty(&mut self) {
        if !self.automations_dirty {
            return;
        }
        self.automations_dirty = false;
        let save = AutomationsSave { version: 1, items: self.automations.clone() };
        if let Ok(data) = serde_json::to_vec_pretty(&save) {
            self.saver.queue(&self.rt, paths::automations_file(), data);
        }
    }

    /// Number of automations currently executing in the background.
    pub fn running_automations_count(&self) -> usize {
        self.active_automation_runs.len()
    }

    /// Number of unreviewed Automation alerts (findings, diffs, failures) waiting in Inbox.
    pub fn unreviewed_automation_alerts_count(&self) -> usize {
        self.automations
            .iter()
            .flat_map(|a| a.runs.iter())
            .filter(|r| r.unreviewed_alert())
            .count()
    }

    fn interrupt_live_pane(&mut self, id: tc_core::PaneId) {
        if let Some(chat) = self.chats.get_mut(&id) {
            if let Some(driver) = &chat.driver { driver.send(tc_chat::ChatCommand::Interrupt); }
        } else if let Some(pane) = self.panes.get_mut(&id) {
            pane.clear_pending_command();
            pane.write(vec![0x03]);
        }
    }

    /// Cancels all running automation child processes and live runs (called on app quit).
    pub fn stop_all_automations(&mut self) {
        let panes: Vec<tc_core::PaneId> = self
            .active_automation_runs
            .values()
            .filter_map(|a| a.mcp_pane)
            .collect();
        let live_panes: Vec<tc_core::PaneId> = self
            .active_automation_runs
            .values()
            .filter_map(|a| a.live_pane)
            .collect();
        for active in self.active_automation_runs.values() {
            active.cancel_now();
            if let Some(pf) = active.live.as_ref().and_then(|l| l.prompt_file.as_ref()) {
                remove_prompt_files(pf);
            }
        }
        self.active_automation_runs.clear();
        for p in live_panes { self.interrupt_live_pane(p); }
        for p in panes {
            self.cleanup_automation_mcp(Some(p));
        }
    }

    /// Before a restart in place (an update): a background run's process cannot be handed over
    /// to the new run, so it stops now and is recorded as Cancelled. Live runs go on in their
    /// tabs, which the new run takes over.
    pub fn stop_background_automations(&mut self) {
        let ids: Vec<String> = self
            .active_automation_runs
            .iter()
            .filter(|(_, a)| a.live.is_none())
            .map(|(id, _)| id.clone())
            .collect();
        if ids.is_empty() {
            return;
        }
        let now = now_epoch_secs();
        for id in ids {
            let Some(active) = self.active_automation_runs.remove(&id) else { continue };
            active.cancel_now();
            if let Some(a) = self.automations.iter_mut().find(|x| x.id == id)
                && let Some(r) = a.runs.iter_mut().find(|r| r.id == active.run_id)
            {
                r.status = RunStatus::Cancelled;
                r.finished_at = Some(now);
                r.summary_title = "Stopped for the update restart".into();
            }
            self.cleanup_automation_mcp(active.mcp_pane);
        }
        self.mark_automations_dirty();
    }

    /// Maps an active background automation's virtual MCP pane ID to its project ID (for Built-in Browser MCP).
    pub fn automation_mcp_project(&self, pane: tc_core::PaneId) -> Option<ProjectId> {
        self.active_automation_runs
            .values()
            .find(|r| r.mcp_pane == Some(pane))
            .and_then(|r| r.project_id)
    }

    pub fn automation_mcp_running(&self, pane: tc_core::PaneId) -> bool {
        self.active_automation_runs
            .values()
            .any(|r| r.mcp_pane == Some(pane) || r.live_pane == Some(pane))
    }

    pub fn automation_mcp_auto_approve(&self, pane: tc_core::PaneId) -> bool {
        self.active_automation_runs
            .values()
            .find(|r| r.mcp_pane == Some(pane) || r.live_pane == Some(pane))
            .is_some_and(|r| r.auto_approve)
    }

    pub fn automation_mcp_work_dir(&self, pane: tc_core::PaneId) -> Option<PathBuf> {
        self.active_automation_runs
            .values()
            .find(|r| r.mcp_pane == Some(pane) || r.live_pane == Some(pane))
            .map(|r| r.work_dir.clone())
    }

    pub fn automation_mcp_label(&self, pane: tc_core::PaneId) -> Option<String> {
        self.active_automation_runs
            .values()
            .find(|r| r.mcp_pane == Some(pane) || r.live_pane == Some(pane))
            .map(|r| format!("{} ({})", automation_agent_label(r.agent), r.name))
    }

    fn cleanup_automation_mcp(&mut self, mcp_pane: Option<tc_core::PaneId>) {
        let Some(pane) = mcp_pane else { return };
        if let Some(h) = &self.hooks {
            h.unregister(pane);
        }
        self.agent_pane_closed(pane);
        self.agent_panel_shown.remove(&pane);
    }

    /// Notified by `UiMsg::Hook` when a live automation's interactive agent finishes its turn.
    pub fn on_live_automation_turn_done(
        &mut self,
        pane: tc_core::PaneId,
        message: Option<String>,
        session: Option<String>,
    ) {
        for active in self.active_automation_runs.values_mut() {
            if active.live_pane == Some(pane)
                && let Some(live) = active.live.as_mut()
                && !live.finishing
            {
                live.hook_done = true;
                if message.is_some() {
                    live.hook_message = message;
                }
                if session.is_some() {
                    live.hook_session = session;
                }
                self.ctx.request_repaint();
                break;
            }
        }
    }

    /// Periodic scheduler tick called from `frame_logic`: checks timeouts, polls live sessions, and fires scheduled triggers.
    pub fn automations_tick(&mut self, ctx: &egui::Context) {
        let now_inst = Instant::now();
        // 1. Check active run timeouts (each run once: it is then being stopped).
        let timed_out: Vec<(String, String, bool, u32)> = self
            .active_automation_runs
            .iter()
            .filter(|(_, r)| {
                now_inst.duration_since(r.started) >= r.timeout
                    && !r.timed_out.load(Ordering::SeqCst)
                    && r.live.as_ref().is_none_or(|l| !l.finishing)
            })
            .map(|(id, r)| {
                let mins = self
                    .automations
                    .iter()
                    .find(|x| x.id == *id)
                    .map_or(30, |x| x.timeout_mins);
                (id.clone(), r.run_id.clone(), r.live.is_some(), mins)
            })
            .collect();
        for (id, run_id, is_live, mins) in timed_out {
            if let Some(a) = self.automations.iter_mut().find(|x| x.id == id)
                && let Some(r) = a.runs.iter_mut().find(|r| r.id == run_id)
                && r.status == RunStatus::Running
            {
                r.log_lines.push(format!("Timed out after {}m — terminating run.", mins));
            }
            if let Some(active) = self.active_automation_runs.get(&id) {
                active.timed_out.store(true, Ordering::SeqCst);
                // Background: the run ends as Failed once its process is gone. Live: this also
                // stops a worktree setup command still running.
                active.cancel_now();
            }
            if is_live {
                if let Some(pid) = self.active_automation_runs.get(&id).and_then(|r| r.live_pane) { self.interrupt_live_pane(pid); }
                self.finalize_live_run(&id, false, false, Some(format!("Timed out after {}m", mins)));
            }
        }

        // 2. Poll active live interactive session runs (stream screen tail + detect completion).
        self.poll_live_automation_runs(ctx);

        if !self.active_automation_runs.is_empty() {
            let has_live = self.active_automation_runs.values().any(|r| r.live.is_some());
            ctx.request_repaint_after(Duration::from_millis(if has_live { 250 } else { 1000 }));
        }

        // 2. Check scheduled triggers once per second. Even on early return, re-issue the
        // wakeup timer so intermediate frames (mouse/terminal) never cancel a scheduled trigger.
        if self.automations_checked_at.is_some_and(|t| now_inst.duration_since(t) < Duration::from_secs(1)) {
            let now_epoch = now_epoch_secs();
            if let Some(secs) = self
                .automations
                .iter()
                .filter(|a| a.enabled)
                .filter_map(|a| a.next_run_at)
                .map(|due| due.saturating_sub(now_epoch))
                .min()
            {
                ctx.request_repaint_after(Duration::from_secs((secs.clamp(1, 30)) as u64));
            }
            return;
        }
        self.automations_checked_at = Some(now_inst);
        let now_epoch = now_epoch_secs();

        let mut to_fire: Vec<(String, RunTrigger)> = Vec::new();
        let mut next_wake_secs: Option<i64> = None;
        let mut dirty = false;

        for a in &mut self.automations {
            if !a.enabled {
                continue;
            }
            let due = match a.next_run_at {
                Some(t) => t,
                None => {
                    // Saved only when something changed: a schedule with no next time (a cron
                    // that never comes round) would otherwise rewrite the file every second.
                    a.recompute_next(now_epoch);
                    if a.next_run_at.is_some() || a.pause_if_spent() {
                        dirty = true;
                    }
                    continue;
                }
            };
            if due <= now_epoch {
                let late_secs = now_epoch - due;
                let trigger = if late_secs > 120 {
                    match a.missed {
                        MissedPolicy::Skip => {
                            a.recompute_next(now_epoch);
                            a.pause_if_spent();
                            dirty = true;
                            continue;
                        }
                        MissedPolicy::RunOnWake => RunTrigger::OnWake,
                    }
                } else {
                    RunTrigger::Scheduled
                };
                if matches!(a.schedule, ScheduleKind::Once { .. }) {
                    a.enabled = false;
                    a.next_run_at = None;
                } else {
                    a.recompute_next(now_epoch);
                }
                a.last_triggered_at = Some(now_epoch);
                dirty = true;
                to_fire.push((a.id.clone(), trigger));
            } else {
                let left = due - now_epoch;
                next_wake_secs = Some(next_wake_secs.map_or(left, |w| w.min(left)));
            }
        }

        if dirty {
            self.mark_automations_dirty();
        }
        for (id, trigger) in to_fire {
            self.start_automation_run(&id, trigger);
        }
        if let Some(secs) = next_wake_secs {
            ctx.request_repaint_after(Duration::from_secs((secs.clamp(1, 30)) as u64));
        }
    }

    /// Starts a run of automation `auto_id`, honoring its `OverlapPolicy`.
    pub fn start_automation_run(&mut self, auto_id: &str, trigger: RunTrigger) {
        let Some(idx) = self.automations.iter().position(|a| a.id == auto_id) else {
            return;
        };
        // Validate before cancelling a previous run. A pinned profile must not silently
        // execute with the default login if it has since been disabled or removed.
        let agent = self.automations[idx].agent;
        if self.automations[idx].model.as_ref().is_some_and(|m| !m.valid_for(agent)) {
            self.toast_err(t("Invalid automation model or effort. Choose a model again.").into());
            return;
        }
        let program = if self.automations[idx].model.is_some() {
            match crate::model_catalog::direct_cli(agent, &self.preset_for_agent(agent).command) {
                Ok((program, _)) => Some(program),
                Err(e) => { self.toast_err(e); return; }
            }
        } else { None };
        let pinned = self.automations[idx].profile_id.clone();
        if profiles::supports_profile(agent) && !self.launch_account_available(agent, pinned.as_deref()) {
            return;
        }
        let overlap = self.automations[idx].overlap;
        if let Some(active) = self.active_automation_runs.get_mut(auto_id) {
            match overlap {
                OverlapPolicy::Skip => {
                    if trigger == RunTrigger::Manual {
                        self.toast(t("This automation is already running.").into());
                    }
                    return;
                }
                OverlapPolicy::Queue => {
                    active.queued = Some(trigger);
                    if trigger == RunTrigger::Manual {
                        self.toast(t("Queued next run after the active one finishes.").into());
                    }
                    return;
                }
                OverlapPolicy::CancelPrevious => {}
            }
        }
        // Cancel previous: the active run stops and is recorded as Cancelled (a live one through
        // `finalize_live_run`; a background one when its thread sees the cancel).
        if let Some(active) = self.active_automation_runs.get(auto_id) {
            let (prev_live, is_live, prev_mcp) = (active.live_pane, active.live.is_some(), active.mcp_pane);
            active.cancel_now();
            if let Some(pid) = prev_live { self.interrupt_live_pane(pid); }
            if is_live {
                self.finalize_live_run(auto_id, true, false, Some("Replaced by a newer run".into()));
            }
            self.active_automation_runs.remove(auto_id);
            self.cleanup_automation_mcp(prev_mcp);
        }

        let now_epoch = now_epoch_secs();
        let run_number = self.automations[idx].next_run_number();
        let run_id = format!("run-{run_number}-{}", crate::companion::random_token(20));
        let auto = self.automations[idx].clone();

        // Build candidate profiles (pinned or auto-failover sorted by fallback order, healthy first).
        let now_inst = Instant::now();
        let all_profiles = self.effective_profiles();
        let device = self.active_agy_profile_id().filter(|_| !self.agy_vault_busy && self.agy_login_pending.is_none());
        let auto_failover = profiles::supports_profile(auto.agent) && auto.profile_id.is_none();
        let candidates = automation_accounts(&auto, &all_profiles, device.as_deref(), self.settings.failover.cross_provider,
            |p| self.profiles_rt.get(&p.id).map_or(p.agent == auto.agent, |rt| {
                rt.is_ready(p, now_inst) && (p.agent == auto.agent || matches!(self.effective_profile_auth(p, rt),
                    profiles::AuthStatus::SignedIn | profiles::AuthStatus::ApiKey))
            }));
        if candidates.is_empty() {
            self.toast_err(t("No available account for this automation. Check Accounts.").into());
            return;
        }

        let account_used = candidates[0]
            .as_ref()
            .map_or_else(|| if auto.agent == AgentKind::Custom { "shell".into() } else { "default".into() }, |p| p.id.clone());

        let worktree_setup = self
            .projects
            .iter()
            .find(|p| p.path == auto.project_path)
            .map(|p| self.worktree_setup_of(p.id))
            .unwrap_or_default();

        let is_live_mode = auto.execution_mode == ExecutionMode::LiveSession;
        let initial_run = AutomationRun {
            id: run_id.clone(),
            run_number,
            trigger,
            status: RunStatus::Running,
            started_at: now_epoch,
            finished_at: None,
            duration_secs: 0,
            account_used: account_used.clone(),
            session_id: auto.last_session_id.clone().filter(|_| auto.session_mode == SessionMode::Continue),
            workspace_path: auto.project_path.clone(),
            worktree_branch: None,
            worktree_base_commit: None,
            files_changed: 0,
            additions: 0,
            deletions: 0,
            summary_title: if is_live_mode {
                format!("Running #{} in live session…", run_number)
            } else {
                format!("Running #{} in background…", run_number)
            },
            summary_body: if is_live_mode {
                "Live interactive tab active in sidebar (Active) — click Open live tab to watch & interact.".into()
            } else if auto.session_mode == SessionMode::Fresh {
                "Fresh isolated session streaming live output below.".into()
            } else {
                "Continuing previous session context.".into()
            },
            log_lines: Vec::new(),
            reviewed: false,
            notified_inbox: false,
            live_pane: None,
        };

        let slot = &mut self.automations[idx];
        slot.runs.insert(0, initial_run);
        if slot.runs.len() > MAX_RUNS_PER_AUTOMATION {
            slot.runs.truncate(MAX_RUNS_PER_AUTOMATION);
        }
        slot.last_triggered_at = Some(now_epoch);
        // Run now shows the new run; a scheduled one does not take the selection (a key pressed
        // just then would act on it), it only keeps the open automation's run list in place.
        if trigger == RunTrigger::Manual || self.automation_sel.as_deref() == Some(auto.id.as_str()) {
            self.automation_sel = Some(auto.id.clone());
            self.automation_run_ix = 0;
        }
        self.mark_automations_dirty();

        let cancel = Arc::new(AtomicBool::new(false));
        let timed_out = Arc::new(AtomicBool::new(false));
        let child_pid = Arc::new(Mutex::new(None));
        let timeout = {
            #[cfg(debug_assertions)]
            let override_ms = std::env::var("TERNARYCODE_AUTO_TIMEOUT_MS").ok().and_then(|v| v.parse::<u64>().ok());
            #[cfg(not(debug_assertions))]
            let override_ms: Option<u64> = None;
            override_ms.map(Duration::from_millis).unwrap_or_else(|| Duration::from_secs(u64::from(auto.timeout_mins.max(1)) * 60))
        };

        let mut secrets = Vec::new();
        for p in &all_profiles {
            if let Some(k) = &p.api_key
                && k.len() >= 8
            {
                secrets.push(k.clone());
            }
        }

        let canonical_proj = paths::canonical(&auto.project_path);
        let project_id = self
            .projects
            .iter()
            .find(|p| paths::canonical(&p.path) == canonical_proj)
            .map(|p| p.id);

        if is_live_mode {
            let profile = candidates.first().cloned().flatten();
            self.start_live_session_run(
                auto,
                run_id,
                run_number,
                project_id,
                profile,
                account_used,
                worktree_setup,
                secrets,
                timeout,
                cancel,
                timed_out,
                child_pid,
            );
            return;
        }

        let mcp_pane = if project_id.is_some() && self.hooks.is_some() {
            Some(self.new_id())
        } else {
            None
        };
        let hook_env = mcp_pane.and_then(|pane_id| {
            self.hooks.as_ref().map(|h| {
                (
                    h.path().to_string_lossy().into_owned(),
                    pane_id,
                    h.register(pane_id),
                )
            })
        });

        // Carry over TernaryCode MCP & agent env (excluding interactive shell prompt overrides)
        // plus any preset-configured env vars so headless automations match main terminal prompts.
        const SKIP_SHELL_ENV: &[&str] = &["ZDOTDIR", "BASH_ENV", "ENV", "XDG_DATA_DIRS", "PROMPT_COMMAND"];
        let mut extra_env: Vec<(String, String)> = self
            .base_env
            .iter()
            .filter(|(k, _)| !SKIP_SHELL_ENV.contains(&k.as_str()))
            .cloned()
            .collect();
        if let Some(preset) = self.presets().into_iter().find(|p| p.agent == Some(auto.agent)) {
            for (k, v) in preset.env {
                extra_env.retain(|(ek, _)| ek != &k);
                extra_env.push((k, v));
            }
        }
        let env_val = |key: &str| -> Option<String> {
            self.base_env.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone()).filter(|v| !v.is_empty())
        };
        let browser_mcp_on = self.settings.browser_agents && hook_env.is_some();
        let claude_mcp = if browser_mcp_on && auto.agent == AgentKind::Claude {
            env_val(tc_agent::integrate::ENV_CLAUDE_MCP).map(|mcp| {
                let settings = env_val(tc_agent::integrate::ENV_CLAUDE_INSTALLED_SETTINGS);
                (mcp, settings)
            })
        } else {
            None
        };
        let codex_mcp = if browser_mcp_on && auto.agent == AgentKind::Codex {
            env_val(tc_agent::integrate::ENV_CODEX_MCP).map(|mcp| {
                let guide = env_val(tc_agent::integrate::ENV_CODEX_GUIDE);
                (mcp, guide)
            })
        } else {
            None
        };

        self.active_automation_runs.insert(
            auto.id.clone(),
            ActiveAutomationRun {
                stale: false,
                run_id: run_id.clone(),
                name: auto.name.clone(),
                agent: auto.agent,
                project_id,
                mcp_pane,
                live_pane: None,
                live: None,
                auto_approve: auto.auto_approve,
                work_dir: auto.project_path.clone(),
                started: Instant::now(),
                timeout,
                cancel: cancel.clone(),
                timed_out: timed_out.clone(),
                child_pid: child_pid.clone(),
                queued: None,
            },
        );

        let new_session_id = (auto.agent == AgentKind::Claude
            && auto.session_mode == SessionMode::Continue
            && !auto.last_session_id.as_deref().is_some_and(tc_agent::sessions::valid_session_id))
        .then(new_uuid)
        .flatten();
        let spec = RunSpec {
            auto_id: auto.id.clone(),
            run_id,
            run_number,
            name: auto.name.clone(),
            project_path: auto.project_path,
            agent: auto.agent,
            prompt: auto.prompt,
            session_mode: auto.session_mode,
            last_session_id: auto.last_session_id,
            workspace_mode: auto.workspace_mode,
            worktree_setup,
            quiet_when_clean: auto.quiet_when_clean,
            auto_approve: auto.auto_approve,
            auto_failover,
            model: program.zip(auto.model),
            candidates,
            secrets,
            path_env: automation_path_env(self.lsp.path_env.clone()),
            extra_env,
            hook_env,
            claude_mcp,
            codex_mcp,
            home: paths::home_dir(),
            data_dir: paths::data_dir().to_path_buf(),
            worktree_prefix: self.settings.worktrees.prefix.clone(),
            cancel,
            timed_out,
            timeout_mins: auto.timeout_mins.max(1),
            new_session_id,
            child_pid,
        };

        let tx = self.app_tx.clone();
        let ctx = self.ctx.clone();
        self.rt.spawn_blocking(move || execute_run(spec, tx, ctx));
        self.push_agent_log(
            LogLevel::Info,
            None,
            None,
            None,
            format!("Started automation \"{}\" (#{run_number})", auto.name),
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn start_live_session_run(
        &mut self,
        auto: Automation,
        run_id: String,
        run_number: u32,
        project_id: Option<ProjectId>,
        profile: Option<AgentProfile>,
        account_used: String,
        worktree_setup: WorktreeSetup,
        secrets: Vec<String>,
        timeout: Duration,
        cancel: Arc<AtomicBool>,
        timed_out: Arc<AtomicBool>,
        child_pid: Arc<Mutex<Option<u32>>>,
    ) {
        let auto_id = auto.id.clone();
        let auto_name = auto.name.clone();
        let project_path = auto.project_path.clone();
        let workspace_mode = auto.workspace_mode;
        let path_env = automation_path_env(self.lsp.path_env.clone());
        let worktree_prefix = self.settings.worktrees.prefix.clone();

        self.active_automation_runs.insert(
            auto_id.clone(),
            ActiveAutomationRun {
                stale: false,
                run_id: run_id.clone(),
                name: auto_name.clone(),
                agent: auto.agent,
                project_id,
                mcp_pane: None,
                live_pane: None,
                live: Some(LiveRunState {
                    run_number,
                    auto: auto.clone(),
                    profile,
                    account_used: account_used.clone(),
                    secrets,
                    cmd_sent: false,
                    seen_running: false,
                    hook_done: false,
                    hook_message: None,
                    hook_session: None,
                    finishing: false,
                    base_snap: None,
                    worktree_branch: None,
                    worktree_base_commit: None,
                    prompt_file: None,
                    last_tail_at: None,
                }),
                auto_approve: auto.auto_approve,
                work_dir: project_path.clone(),
                started: Instant::now(),
                timeout,
                cancel: cancel.clone(),
                timed_out,
                child_pid: child_pid.clone(),
                queued: None,
            },
        );

        let tx = self.app_tx.clone();
        let ctx = self.ctx.clone();
        if !project_path.is_dir() {
            let _ = tx.send(AppMsg::Automation(AutomationMsg::Finished {
                auto_id,
                run_id,
                outcome: RunOutcome {
                    status: RunStatus::Failed,
                    duration_secs: 0,
                    account_used,
                    session_id: None,
                    run_session: None,
                    workspace_path: project_path.clone(),
                    worktree_branch: None,
                    worktree_base_commit: None,
                    files_changed: 0,
                    additions: 0,
                    deletions: 0,
                    summary_title: "Project folder not found".into(),
                    summary_body: format!("Directory `{}` does not exist.", paths::contract_tilde(&project_path)),
                    notified_inbox: true,
                },
            }));
            ctx.request_repaint();
            return;
        }

        // Provision isolated Git worktree (when requested on a git repo) and capture baseline git
        // snapshot off the UI thread so opening the live tab never blocks rendering.
        self.rt.spawn_blocking(move || {
            let mut work_dir = project_path.clone();
            let (mut repo, mut branch, mut base_commit, mut error) = (None, None, None, None);
            if workspace_mode == WorkspaceMode::Worktree {
                match provision_worktree(
                    &project_path,
                    &auto_name,
                    run_number,
                    &worktree_prefix,
                    &worktree_setup,
                    path_env.as_ref(),
                    &cancel,
                    &child_pid,
                ) {
                    Ok(Some(wt)) => {
                        work_dir = wt.dir;
                        repo = Some(wt.repo);
                        branch = Some(wt.branch);
                        base_commit = Some(wt.base_commit);
                    }
                    Ok(None) => error = Some(t("Git repository required.").into()),
                    Err(e) => error = Some(e),
                }
            }
            let base_snap = if error.is_none() { tc_git::snapshot(&work_dir).ok() } else { None };
            let _ = tx.send(AppMsg::Automation(AutomationMsg::LiveWorktreeReady {
                auto_id,
                run_id,
                work_dir,
                repo,
                branch,
                base_commit,
                base_snap,
                error,
            }));
            ctx.request_repaint();
        });

        self.push_agent_log(
            LogLevel::Info,
            project_id,
            None,
            None,
            format!("Started live automation \"{}\" (#{run_number})", auto.name),
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn launch_live_pane(
        &mut self,
        auto_id: &str,
        run_id: &str,
        work_dir: PathBuf,
        repo: Option<PathBuf>,
        branch: Option<String>,
        base_commit: Option<String>,
        base_snap: Option<tc_git::Snapshot>,
        error: Option<String>,
    ) {
        // The worktree made for a run that is over already (stopped, timed out, replaced) or
        // that cannot start: nothing was done in it yet.
        let discard = |dir: &Path| {
            if let (Some(repo), Some(branch)) = (repo.clone(), branch.clone()) {
                discard_fresh_worktree(repo, dir.to_path_buf(), branch);
            }
        };
        let Some((auto, run_number, profile, account_used, over)) = self
            .active_automation_runs
            .get(auto_id)
            .filter(|a| a.run_id == run_id)
            .and_then(|a| {
                let l = a.live.as_ref()?;
                Some((
                    l.auto.clone(),
                    l.run_number,
                    l.profile.clone(),
                    l.account_used.clone(),
                    a.cancel.load(Ordering::SeqCst) || l.finishing,
                ))
            })
        else {
            discard(&work_dir);
            return;
        };

        if over {
            // Already finalized (timeout) or stopped while the worktree was being made.
            self.finalize_live_run(auto_id, true, false, Some("Run stopped by user".into()));
            discard(&work_dir);
            return;
        }
        if let Some(e) = error {
            self.finalize_live_run(auto_id, false, false, Some(format!("Could not create the isolated worktree: {e}")));
            return;
        }

        let ctx = self.ctx.clone();
        let canonical_dir = paths::canonical(&work_dir);
        let canonical_proj = paths::canonical(&auto.project_path);
        let tab_title = format!("{} #{}", auto.name, run_number);
        let root_id = self
            .projects
            .iter()
            .find(|p| paths::canonical(&p.path) == canonical_proj)
            .map(|p| p.id);

        let native = tc_chat::supported(auto.agent);
        if !native && auto.agent != AgentKind::Custom {
            self.finalize_live_run(auto_id, false, false, Some(t("Choose a native provider for live sessions.").into()));
            discard(&work_dir);
            return;
        }
        let sid = auto.last_session_id.as_ref().filter(|sid| native && auto.session_mode == SessionMode::Continue
            && tc_agent::sessions::valid_session_id(sid)).cloned();
        let existing = sid.as_ref().and_then(|sid| self.panes.values().find(|p| p.is_live()
            && p.tracker.agent == Some(auto.agent) && p.agent_session.as_ref() == Some(sid)));
        let reusable = existing.filter(|p| {
            paths::canonical(&p.cwd) == canonical_dir
                && p.active_profile.as_ref() == profile.as_ref().map(|p| &p.id)
                && self.chats.get(&p.id).is_some_and(|c| {
                    c.automation_owner.as_ref().is_some_and(|(id, seq)| id == auto_id && *seq == c.next_item_id)
                        && c.session_id == sid && c.turn_state == tc_chat::TurnState::Idle
                        && c.last_error.is_none() && c.pending_handoff.is_none()
                        && c.pending_approval.is_none() && c.pending_question.is_none()
                        && c.queued_prompts.is_empty() && c.composer_text.is_empty() && c.attachments.is_empty()
                })
        }).map(|p| (p.project, p.id));
        if existing.is_some() && reusable.is_none() {
            self.finalize_live_run(auto_id, false, false, Some(t("This conversation is already open. Close it before resuming the scheduled task.").into()));
            discard(&work_dir);
            return;
        }
        let allocate = |app: &mut Self, project| {
            if !native {
                let size = app.grid_in(&tc_term::layout::Layout::Pane(0), 0);
                return app.new_pane(&ctx, project, canonical_dir.clone(), size);
            }
            let preset = app.preset_for_agent(auto.agent);
            let (model, effort) = crate::model_catalog::chat_selection(auto.agent,
                auto.model.as_ref().map(|m| m.id.as_str()), auto.model.as_ref().and_then(|m| m.effort.as_deref()));
            let mode = if auto.auto_approve { tc_chat::bypass_mode_id(auto.agent) } else {
                Some(match auto.agent {
                    AgentKind::Codex => "on-request",
                    AgentKind::Antigravity => "auto",
                    _ => "default",
                })
            };
            let settings = tc_core::model::ChatPaneSave {
                agent: Some(auto.agent), model: model.map(str::to_owned), effort: effort.map(str::to_owned),
                mode: mode.map(str::to_owned), session_id: sid.clone(), ..Default::default()
            };
            app.native_pane(&ctx, project, canonical_dir.clone(), &preset, profile.as_ref().map(|p| p.id.clone()), &settings)
        };
        let spawned: Option<(ProjectId, tc_core::PaneId)> = if reusable.is_some() {
            reusable
        } else if let Some(existing_pid) = self
            .projects
            .iter()
            .find(|p| paths::canonical(&p.path) == canonical_dir)
            .map(|p| p.id)
        {
            let pane_id = allocate(self, existing_pid);
            let keep_user_tab = self.view == tc_core::model::View::Focus && self.active == Some(existing_pid);
            if let Some(proj) = self.project_mut(existing_pid) {
                proj.tabs.push(crate::project::Tab {
                    layout: tc_term::layout::Layout::Pane(pane_id),
                    focused: pane_id,
                    title: Some(tab_title.clone()),
                    zoomed: None,
                });
                if !keep_user_tab {
                    proj.active_tab = proj.tabs.len() - 1;
                }
            }
            Some((existing_pid, pane_id))
        } else if let (Some(br), Some(bc), Some(root_pid)) = (&branch, &base_commit, root_id) {
            let wt_pid = self.new_id();
            let color = self.project(root_pid).map_or(0, |p| p.color);
            let wt_save = tc_core::model::WorktreeSave {
                branch: br.clone(),
                base: tc_git::worktree::current_branch(&auto.project_path).unwrap_or_else(|| "main".into()),
                start: bc.clone(),
            };
            let pane_id = allocate(self, wt_pid);
            let mut proj = crate::project::Project::from_save(&tc_core::model::ProjectSave {
                id: wt_pid,
                name: br.clone(),
                path: canonical_dir.clone(),
                color,
                parent: Some(root_pid),
                worktree: Some(wt_save),
                ..Default::default()
            });
            proj.tabs = vec![crate::project::Tab {
                layout: tc_term::layout::Layout::Pane(pane_id),
                focused: pane_id,
                title: Some(tab_title.clone()),
                zoomed: None,
            }];
            self.watch_project(&ctx, &proj);
            self.projects.push(proj);
            if let Some(parent) = self.project_mut(root_pid) {
                parent.folded = false;
            }
            self.sort_projects();
            self.refresh_git(wt_pid);
            Some((wt_pid, pane_id))
        } else if let Some(root_pid) = root_id {
            let pane_id = allocate(self, root_pid);
            let keep_user_tab = self.view == tc_core::model::View::Focus && self.active == Some(root_pid);
            if let Some(proj) = self.project_mut(root_pid) {
                proj.tabs.push(crate::project::Tab {
                    layout: tc_term::layout::Layout::Pane(pane_id),
                    focused: pane_id,
                    title: Some(tab_title.clone()),
                    zoomed: None,
                });
                if !keep_user_tab {
                    proj.active_tab = proj.tabs.len() - 1;
                }
            }
            Some((root_pid, pane_id))
        } else {
            None
        };

        let Some((target_pid, pane_id)) = spawned else {
            self.finalize_live_run(
                auto_id,
                false,
                false,
                Some("Project is no longer in the workspace.".into()),
            );
            discard(&work_dir);
            return;
        };

        let mut prompt_file = None;
        if native {
            self.ensure_chat_driver(pane_id);
        } else {
            let pfile = paths::automation_prompts_dir().join(format!("{run_id}.txt"));
            let script = auto.prompt.trim();
            if script.contains('\n') {
                if paths::write_private(&pfile, script.as_bytes()).is_err() {
                    self.finalize_live_run(auto_id, false, false, Some(t("Could not prepare the shell script.").into()));
                    return;
                }
                prompt_file = Some(pfile.clone());
            }
            if let Some(pane) = self.panes.get_mut(&pane_id) {
                pane.type_command(live_shell_line(script, &pfile, cfg!(windows), is_fish_shell()));
            }
        }

        if let Some(act) = self.active_automation_runs.get_mut(auto_id)
            && act.run_id == run_id
        {
            act.project_id = Some(target_pid);
            act.live_pane = Some(pane_id);
            act.work_dir = canonical_dir.clone();
            if let Some(live) = act.live.as_mut() {
                live.base_snap = base_snap;
                live.worktree_branch = branch.clone();
                live.worktree_base_commit = base_commit.clone();
                live.prompt_file = prompt_file;
            }
        }
        if let Some(a) = self.automations.iter_mut().find(|x| x.id == auto_id)
            && let Some(r) = a.runs.iter_mut().find(|r| r.id == run_id)
        {
            r.live_pane = Some(pane_id);
            r.workspace_path = canonical_dir.clone();
            r.worktree_branch = branch;
            r.worktree_base_commit = base_commit;
            r.log_lines.push(format!(
                "Started live {} ({account_used}) in tab \"{tab_title}\" · {}",
                automation_agent_label(auto.agent),
                paths::contract_tilde(&canonical_dir)
            ));
        }

        self.mark_dirty();
        self.mark_automations_dirty();
        self.ctx.request_repaint();
    }

    /// Streams chat or shell output into `run.log_lines` and detects when each live
    /// interactive automation tab completes its turn or exits.
    fn poll_live_automation_runs(&mut self, ctx: &egui::Context) {
        let live_ids: Vec<String> = self
            .active_automation_runs
            .iter()
            .filter_map(|(id, act)| {
                let l = act.live.as_ref()?;
                (act.live_pane.is_some() && !l.finishing).then(|| id.clone())
            })
            .collect();
        if live_ids.is_empty() {
            return;
        }
        let now = Instant::now();
        let mut to_finish: Vec<(String, bool, bool, Option<String>)> = Vec::new();
        let mut start = Vec::new();
        for id in live_ids {
            let preview = self.active_automation_runs.get(&id).and_then(|act| {
                let live = act.live.as_ref()?;
                let pid = act.live_pane?;
                (self.chats.contains_key(&pid) && live.last_tail_at.is_none_or(|t| now.duration_since(t) >= Duration::from_millis(400)))
                    .then(|| self.chat_preview_lines(pid, 120))
            });
            let Some(act) = self.active_automation_runs.get_mut(&id) else { continue };
            let Some(pane_id) = act.live_pane else { continue };
            let Some(live) = act.live.as_mut() else { continue };
            let run_id = act.run_id.clone();

            let Some(pane) = self.panes.get(&pane_id) else {
                to_finish.push((id, true, false, Some("Live session tab closed".into())));
                continue;
            };

            if let Some(chat) = self.chats.get(&pane_id) {
                if let Some(lines) = preview {
                    live.last_tail_at = Some(now);
                    if !lines.is_empty() && let Some(a) = self.automations.iter_mut().find(|a| a.id == id)
                        && let Some(r) = a.runs.iter_mut().find(|r| r.id == run_id)
                    {
                        r.log_lines = lines.iter().map(|l| profiles::redact_secrets(l, &live.secrets)).collect();
                    }
                }
                if let Some(error) = chat.last_error.as_deref() {
                    to_finish.push((id, false, false, Some(profiles::redact_secrets(error, &live.secrets))));
                } else if !live.cmd_sent && chat.driver_ready && chat.driver.is_some() && chat.turn_state == tc_chat::TurnState::Idle {
                    let m = live.auto.model.as_ref();
                    if !chat.composer_text.is_empty() || !chat.attachments.is_empty() || !chat.queued_prompts.is_empty() {
                        to_finish.push((id, false, false, Some(t("A draft or queued prompt is waiting in this conversation.").into())));
                        continue;
                    }
                    if !chat.matches_selection(live.auto.agent, m.map(|m| m.id.as_str()), m.and_then(|m| m.effort.as_deref()))
                        || tc_chat::is_bypass_mode(chat.agent, chat.mode.as_deref()) != live.auto.auto_approve
                    {
                        to_finish.push((id, false, false, Some(t("The agent did not accept the scheduled model, effort or permission mode.").into())));
                        continue;
                    }
                    live.cmd_sent = true;
                    start.push((id, pane_id, live.auto.prompt.clone()));
                } else if live.cmd_sent && chat.turn_state == tc_chat::TurnState::Idle {
                    match pane.tracker.status {
                        tc_core::status::Status::Done => to_finish.push((id, false, true, None)),
                        tc_core::status::Status::Failed(_) => to_finish.push((id, false, false, Some(t("Agent turn failed").into()))),
                        _ => {}
                    }
                }
                continue;
            }
            if !live.cmd_sent && !pane.has_pending_command() {
                live.cmd_sent = true;
            }

            // Only ordinary shell scripts have terminal output.
            if live.last_tail_at.is_none_or(|t| now.duration_since(t) >= Duration::from_millis(400)) {
                live.last_tail_at = Some(now);
                let tail = pane.screen_tail(120);
                if !tail.trim().is_empty()
                    && let Some(a) = self.automations.iter_mut().find(|x| x.id == id)
                    && let Some(r) = a.runs.iter_mut().find(|r| r.id == run_id)
                {
                    r.log_lines = tail
                        .lines()
                        .map(|l| profiles::redact_secrets(l, &live.secrets))
                        .collect();
                }
            }
            if live.cmd_sent
                && (pane.tracker.status == tc_core::status::Status::Running
                    || matches!(pane.tracker.fg, tc_core::status::Foreground::Program { .. })
                    || pane.cmd_done_seq != pane.typed_cmd_seq
                    || live.hook_done)
            {
                live.seen_running = true;
            }

            if !live.cmd_sent {
                continue;
            }

            if live.hook_done {
                let failed = matches!(pane.tracker.status, tc_core::status::Status::Failed(_));
                let error = failed.then(|| live.hook_message.clone().unwrap_or_else(|| "Agent turn failed".into()));
                to_finish.push((id, false, !failed, error));
            } else if let Some(exit) = pane.exit {
                let ok = matches!(exit, tc_term::pty::ExitInfo::Code(0));
                let err = (!ok).then(|| "Live session shell exited with error".into());
                to_finish.push((id, false, ok, err));
            } else if pane.cmd_done_seq != pane.typed_cmd_seq {
                let ok = pane.last_cmd_exit.is_none_or(|c| c == 0);
                let err = pane.last_cmd_exit.filter(|&c| c != 0).map(|c| format!("Exited with exit {c}"));
                to_finish.push((id, false, ok, err));
            } else if pane.tracker.status == tc_core::status::Status::Done {
                to_finish.push((id, false, true, None));
            } else if let tc_core::status::Status::Failed(code) = pane.tracker.status {
                to_finish.push((id, false, false, Some(format!("Exited with exit {code}"))));
            } else if live.seen_running
                && matches!(pane.tracker.fg, tc_core::status::Foreground::Shell)
                && pane.tracker.status != tc_core::status::Status::Running
                && act.started.elapsed() >= Duration::from_secs(2)
            {
                to_finish.push((id, false, true, None));
            }
        }

        for (id, pane, text) in start {
            if !self.send_background_chat_turn(pane, text.clone(), text) {
                to_finish.push((id, false, false, Some(t("The agent is not connected. Try again after it connects.").into())));
            }
        }
        if !to_finish.is_empty() {
            for (id, cancelled, exit_ok, err) in to_finish {
                self.finalize_live_run(&id, cancelled, exit_ok, err);
            }
            ctx.request_repaint();
        }
    }

    /// Captures the final live run output and computes Git diff stats off the UI thread,
    /// leaving the live tab and its worktree open for inspection / follow-up.
    fn finalize_live_run(&mut self, auto_id: &str, cancelled: bool, mut exit_ok: bool, mut last_err: Option<String>) {
        let Some(act) = self.active_automation_runs.get_mut(auto_id) else { return };
        let Some(live) = act.live.as_mut() else { return };
        if live.finishing {
            return;
        }
        live.finishing = true;

        let run_id = act.run_id.clone();
        let work_dir = act.work_dir.clone();
        let duration_secs = act.started.elapsed().as_secs();
        let run_since = SystemTime::now().checked_sub(act.started.elapsed() + Duration::from_secs(3));
        let pane = act.live_pane.filter(|p| self.chats.contains_key(p)).and_then(|p| self.panes.get(&p));
        let run_agent = pane.and_then(|p| p.last_agent).unwrap_or(live.auto.agent);
        let switched = run_agent != live.auto.agent;
        let run_prompt = live.auto.prompt.clone();
        let pane_id = act.live_pane;
        let secrets = live.secrets.clone();
        let base_snap = live.base_snap.clone();
        let wt_branch = live.worktree_branch.clone();
        let wt_base_commit = live.worktree_base_commit.clone();
        let account_used = pane.and_then(|p| p.active_profile.clone()).unwrap_or_else(|| live.account_used.clone());
        let quiet_when_clean = live.auto.quiet_when_clean;
        let session_mode = live.auto.session_mode;
        let last_session_id = live.auto.last_session_id.clone();
        let hook_message = live.hook_message.clone();
        let hook_session = live.hook_session.clone().filter(|_| !switched);
        if let Some(pf) = live.prompt_file.take() {
            remove_prompt_files(&pf);
        }

        let mut final_lines: Vec<String> = Vec::new();
        let mut pane_session: Option<String> = None;
        let mut pane_last_words: Option<String> = None;
        if let Some(pid) = pane_id
            && let Some(pane) = self.panes.get(&pid)
        {
            if !cancelled && exit_ok && let Some(chat) = self.chats.get_mut(&pid) {
                chat.automation_owner = Some((auto_id.to_string(), chat.next_item_id));
            }
            pane_session = pane.agent_session.clone();
            pane_last_words = pane.last_words.clone();
            let tail = if self.chats.contains_key(&pid) {
                self.chat_preview_lines(pid, 120).join("\n")
            } else { pane.screen_tail(120) };
            if !tail.trim().is_empty() {
                final_lines = tail
                    .lines()
                    .map(|l| profiles::redact_secrets(l, &secrets))
                    .collect();
            }
        }
        if !final_lines.is_empty()
            && let Some(a) = self.automations.iter_mut().find(|x| x.id == auto_id)
            && let Some(r) = a.runs.iter_mut().find(|r| r.id == run_id)
        {
            r.log_lines = final_lines.clone();
        }
        if exit_ok
            && !cancelled
            && !tc_chat::supported(run_agent)
            && let Some(reason) = detect_headless_failure(&final_lines)
        {
            exit_ok = false;
            last_err = Some(reason);
        }

        let told = hook_session.or(pane_session).filter(|s| tc_agent::sessions::valid_session_id(s) && !s.starts_with("auto-"));
        let session_id = told
            .clone()
            .or(last_session_id)
            .filter(|s| !switched && session_mode == SessionMode::Continue && !s.starts_with("auto-"));
        // This run's own conversation (opened again from the run), found below when no hook
        // told it (Antigravity CLI).
        let run_roots = {
            let profile = self.profile_by_id(&account_used);
            profiles::session_roots(profile.as_ref(), &paths::home_dir(), paths::data_dir())
        };

        let preferred_snippet = hook_message
            .or(pane_last_words)
            .map(|s| profiles::redact_secrets(s.trim(), &secrets))
            .filter(|s| !s.is_empty());

        let auto_id_owned = auto_id.to_string();
        let tx = self.app_tx.clone();
        let ctx = self.ctx.clone();
        self.rt.spawn_blocking(move || {
            let mut files_changed = 0usize;
            let mut additions = 0u32;
            let mut deletions = 0u32;
            let mut has_new_commits = false;

            if let Some(before) = &base_snap
                && let Ok(after) = tc_git::snapshot(&work_dir)
            {
                if let Ok(changes) = tc_git::changes(&work_dir, &before.tree, &after.tree) {
                    files_changed = changes.len();
                    additions = changes.iter().filter_map(|c| c.additions).sum();
                    deletions = changes.iter().filter_map(|c| c.deletions).sum();
                }
                if let (Some(base_c), Some(now_c)) = (&wt_base_commit, tc_git::worktree::head(&work_dir))
                    && now_c != *base_c
                {
                    has_new_commits = true;
                    if files_changed == 0
                        && let Ok((fc, a, d)) = tc_git::worktree::diff_stat(&work_dir, base_c, &now_c)
                    {
                        files_changed = fc;
                        additions = a;
                        deletions = d;
                    }
                }
            }

            let non_empty: Vec<&str> = final_lines
                .iter()
                .map(|s| s.trim())
                .filter(|s| {
                    !s.is_empty()
                        && !s.ends_with(" %")
                        && !s.ends_with(" $")
                        && !s.ends_with(" >")
                        && !matches!(*s, "%" | "$" | ">" | "❯")
                        && !s.chars().all(|c| matches!(c, '─' | '━' | '═' | '-' | '_' | ' '))
                })
                .collect();
            let tail_snippet = preferred_snippet.unwrap_or_else(|| {
                non_empty.iter().rev().take(2).rev().copied().collect::<Vec<_>>().join(" · ")
            });

            let (status, notified_inbox, summary_title, summary_body) = if cancelled {
                (
                    RunStatus::Cancelled,
                    false,
                    last_err.unwrap_or_else(|| "Run stopped by user".into()),
                    if tail_snippet.is_empty() {
                        "Execution cancelled before completion.".into()
                    } else {
                        tail_snippet
                    },
                )
            } else if !exit_ok {
                (
                    RunStatus::Failed,
                    true,
                    last_err.unwrap_or_else(|| "Run failed".into()),
                    if tail_snippet.is_empty() {
                        "Open the live tab or inspect the log below for error details.".into()
                    } else {
                        tail_snippet
                    },
                )
            } else if files_changed > 0 || has_new_commits {
                let title = if files_changed > 0 {
                    format!(
                        "Completed with {} changed {} (+{additions} -{deletions})",
                        files_changed,
                        if files_changed == 1 { "file" } else { "files" }
                    )
                } else {
                    "Completed with new commits in worktree".into()
                };
                let body = if tail_snippet.is_empty() {
                    "Live session tab is still open for follow-up or Review diff.".into()
                } else {
                    tail_snippet
                };
                (RunStatus::NeedsReview, true, title, body)
            } else if !quiet_when_clean {
                (
                    RunStatus::NeedsReview,
                    true,
                    "Completed — report ready".into(),
                    if tail_snippet.is_empty() {
                        "Live session finished with no file changes.".into()
                    } else {
                        tail_snippet
                    },
                )
            } else {
                (
                    RunStatus::Clean,
                    false,
                    "Clean run — no action needed (quiet)".into(),
                    if tail_snippet.is_empty() {
                        "Live session finished cleanly; tab stays open for follow-up.".into()
                    } else {
                        tail_snippet
                    },
                )
            };

            let run_session = if run_agent == AgentKind::Custom {
                None
            } else {
                told.or_else(|| run_since.and_then(|since| conversation_since(run_agent, &work_dir, &run_roots, since, &run_prompt)))
            };
            let _ = tx.send(AppMsg::Automation(AutomationMsg::Finished {
                auto_id: auto_id_owned,
                run_id,
                outcome: RunOutcome {
                    status,
                    duration_secs,
                    account_used,
                    session_id,
                    run_session,
                    workspace_path: work_dir,
                    worktree_branch: wt_branch,
                    worktree_base_commit: wt_base_commit,
                    files_changed,
                    additions,
                    deletions,
                    summary_title,
                    summary_body,
                    notified_inbox,
                },
            }));
            ctx.request_repaint();
        });
    }

    pub fn stop_automation_run(&mut self, auto_id: &str) {
        let live_info = self.active_automation_runs.get(auto_id).map(|a| (a.live.is_some(), a.live_pane));
        let Some((is_live, live_pane)) = live_info else { return };
        if let Some(active) = self.active_automation_runs.get_mut(auto_id) {
            // Stop means stop: a run queued behind this one does not start in its place.
            active.queued = None;
            active.cancel_now();
        }
        if is_live {
            if let Some(pid) = live_pane { self.interrupt_live_pane(pid); }
            self.finalize_live_run(auto_id, true, false, Some("Run stopped by user".into()));
        }
        self.toast(t("Stopping automation run…").into());
    }

    pub fn on_automation_msg(&mut self, msg: AutomationMsg) {
        match msg {
            AutomationMsg::Log { auto_id, run_id, line } => {
                if let Some(a) = self.automations.iter_mut().find(|x| x.id == auto_id)
                    && let Some(r) = a.runs.iter_mut().find(|r| r.id == run_id)
                {
                    if r.log_lines.len() >= MAX_LOG_LINES_PER_RUN {
                        r.log_lines.remove(0);
                    }
                    r.log_lines.push(line);
                }
            }
            AutomationMsg::Logs { auto_id, run_id, lines } => {
                if !lines.is_empty()
                    && let Some(a) = self.automations.iter_mut().find(|x| x.id == auto_id)
                    && let Some(r) = a.runs.iter_mut().find(|r| r.id == run_id)
                {
                    let total = r.log_lines.len() + lines.len();
                    if total > MAX_LOG_LINES_PER_RUN {
                        let drop_n = total - MAX_LOG_LINES_PER_RUN;
                        if drop_n >= r.log_lines.len() {
                            r.log_lines.clear();
                            let skip = lines.len().saturating_sub(MAX_LOG_LINES_PER_RUN);
                            r.log_lines.extend(lines.into_iter().skip(skip));
                            return;
                        }
                        r.log_lines.drain(..drop_n);
                    }
                    r.log_lines.extend(lines);
                }
            }
            AutomationMsg::WorktreeReady { auto_id, run_id, path, branch, base_commit } => {
                if let Some(act) = self.active_automation_runs.get_mut(&auto_id)
                    && act.run_id == run_id
                {
                    act.work_dir = path.clone();
                }
                if let Some(a) = self.automations.iter_mut().find(|x| x.id == auto_id)
                    && let Some(r) = a.runs.iter_mut().find(|r| r.id == run_id)
                {
                    r.workspace_path = path;
                    r.worktree_branch = Some(branch);
                    r.worktree_base_commit = Some(base_commit);
                }
            }
            AutomationMsg::LiveWorktreeReady {
                auto_id,
                run_id,
                work_dir,
                repo,
                branch,
                base_commit,
                base_snap,
                error,
            } => {
                self.launch_live_pane(&auto_id, &run_id, work_dir, repo, branch, base_commit, base_snap, error);
            }
            AutomationMsg::AccountSwitched { auto_id, run_id, account_used, limited_profile, workspace_credits, retry_after } => {
                let now = Instant::now();
                let cooldown = retry_after.unwrap_or_else(|| Duration::from_secs(u64::from(self.settings.failover.default_cooldown_mins) * 60));
                let rt = self.profiles_rt.entry(limited_profile.clone()).or_default();
                rt.state = profiles::ProfileState::RateLimited;
                rt.reset_at = Some(now + cooldown);
                rt.rate_limited_at_unix = Some(profiles::now_unix_secs());
                rt.reset_reason = Some(if workspace_credits {
                    tc_agent::protocol::CODEX_WORKSPACE_CREDITS.into()
                } else {
                    "Usage limit hit during automation".into()
                });
                if let Some(a) = self.automations.iter_mut().find(|x| x.id == auto_id)
                    && let Some(r) = a.runs.iter_mut().find(|r| r.id == run_id)
                {
                    r.account_used = account_used;
                }
            }
            AutomationMsg::Finished { auto_id, run_id, outcome } => {
                let valid = self.active_automation_runs.get(&auto_id).is_some_and(|r| r.run_id == run_id && !r.stale);
                let (queued, finished_mcp_pane) = if self
                    .active_automation_runs
                    .get(&auto_id)
                    .is_some_and(|act| act.run_id == run_id)
                {
                    let removed = self.active_automation_runs.remove(&auto_id);
                    (
                        removed.as_ref().and_then(|act| act.queued),
                        removed.and_then(|act| act.mcp_pane),
                    )
                } else {
                    (None, None)
                };
                self.cleanup_automation_mcp(finished_mcp_pane);

                let mut notify_info: Option<(String, String, String)> = None;
                let mut live_conversation: Option<(tc_core::PaneId, String)> = None;
                if let Some(a) = self.automations.iter_mut().find(|x| x.id == auto_id) {
                    match (outcome.session_id.as_ref().filter(|_| valid), outcome.status) {
                        // A run that failed on the conversation it resumed (gone, or from
                        // another agent) does not hand it on: the next run starts or picks the
                        // latest one instead of failing the same way.
                        (Some(sid), RunStatus::Failed) if a.last_session_id.as_ref() == Some(sid) => a.last_session_id = None,
                        (Some(sid), _) => a.last_session_id = Some(sid.clone()),
                        (None, _) => {}
                    }
                    if let Some(r) = a.runs.iter_mut().find(|r| r.id == run_id) {
                        r.status = outcome.status;
                        r.finished_at = Some(now_epoch_secs());
                        r.duration_secs = outcome.duration_secs;
                        r.account_used = outcome.account_used;
                        r.session_id = outcome.run_session.or(outcome.session_id);
                        live_conversation = r.live_pane.zip(r.session_id.clone());
                        r.workspace_path = outcome.workspace_path;
                        r.worktree_branch = outcome.worktree_branch;
                        r.worktree_base_commit = outcome.worktree_base_commit;
                        r.files_changed = outcome.files_changed;
                        r.additions = outcome.additions;
                        r.deletions = outcome.deletions;
                        r.summary_title = outcome.summary_title.clone();
                        r.summary_body = outcome.summary_body.clone();
                        r.notified_inbox = outcome.notified_inbox;
                        if outcome.notified_inbox {
                            notify_info = Some((a.name.clone(), a.project_name.clone(), outcome.summary_title));
                        }
                    }
                }
                // The run's tab still open: it holds that conversation (no hook said so for
                // Antigravity CLI), so opening the run goes to it instead of a second agent.
                if let Some((pid, sid)) = live_conversation
                    && let Some(pane) = self.panes.get_mut(&pid)
                    && pane.is_live()
                    && pane.agent_session.is_none()
                    // Its agent still there (a shell it left holds no conversation).
                    && (pane.tracker.agent.is_some() || matches!(pane.tracker.fg, tc_core::status::Foreground::Program { agent: Some(_), .. }))
                {
                    pane.agent_session = Some(sid);
                }
                self.mark_automations_dirty();
                let n = &self.settings.notifications;
                let notify_ok = if outcome.status == RunStatus::Failed { n.failed } else { n.done };
                if let Some((name, proj, title)) = notify_info
                    && !self.window_focused
                    && notify_ok
                {
                    crate::platform::notify(&name, &proj, &title);
                }
                if let Some(next_trigger) = queued {
                    self.start_automation_run(&auto_id, next_trigger);
                }
            }
        }
    }

    pub fn mark_automation_run_reviewed(&mut self, auto_id: &str, run_id: &str) {
        if let Some(a) = self.automations.iter_mut().find(|x| x.id == auto_id)
            && let Some(r) = a.runs.iter_mut().find(|r| r.id == run_id)
        {
            r.reviewed = true;
            if r.status == RunStatus::NeedsReview {
                r.status = RunStatus::Clean;
            }
            self.mark_automations_dirty();
        }
    }

    pub fn mark_all_automation_alerts_reviewed(&mut self) {
        let mut changed = false;
        for a in &mut self.automations {
            for r in &mut a.runs {
                if r.unreviewed_alert() {
                    r.reviewed = true;
                    if r.status == RunStatus::NeedsReview {
                        r.status = RunStatus::Clean;
                    }
                    changed = true;
                }
            }
        }
        if changed {
            self.mark_automations_dirty();
        }
    }

    /// Registers/selects the automation run's live tab or worktree (or project) and opens Focus or Review.
    pub fn open_automation_run_workspace(&mut self, ctx: &egui::Context, auto_id: &str, run_id: &str, open_review: bool) {
        let Some((proj_path, run)) = self.automations.iter().find(|a| a.id == auto_id).and_then(|a| {
            let r = a.runs.iter().find(|r| r.id == run_id)?.clone();
            Some((a.project_path.clone(), r))
        }) else {
            return;
        };
        // The run's tab, still open, and whether it holds the run's own agent, there since the
        // run (still running, or started before it finished) with a conversation no hook told:
        // a second agent on that conversation would write over the first.
        let running = run.finished_at.is_none();
        let finished = run.finished_at.and_then(|f| {
            let ago = SystemTime::now().duration_since(UNIX_EPOCH + Duration::from_secs(u64::try_from(f).unwrap_or(0))).ok()?;
            Instant::now().checked_sub(ago)
        });
        let live = run.live_pane.and_then(|id| {
            let p = self.panes.get(&id)?;
            let agent_there = p.is_live()
                && (p.tracker.agent.is_some() || matches!(p.tracker.fg, tc_core::status::Foreground::Program { agent: Some(_), .. }));
            let since_run = running || p.agent_started_at.zip(finished).is_some_and(|(started, finished)| started <= finished);
            Some((id, p.project, agent_there && since_run && p.agent_session.is_none()))
        });
        let own_agent = running || live.is_some_and(|(_, _, own)| own);
        // The run's conversation, continued where it ran (Focus opens on it, not on a shell): in
        // the tab that has it open (the run's own while its agent is still there: tagged with it
        // as the run finished), else in a tab of its own.
        let conversation = if open_review || own_agent { None } else { self.run_conversation(auto_id, &run) };
        // The run's tab: for Review, while it runs or holds the run's own agent, or when the
        // run's conversation is not known.
        if let Some((live_pid, live_proj, _)) = live.filter(|_| open_review || own_agent || conversation.is_none()) {
            if open_review {
                self.active = Some(live_proj);
                self.view = tc_core::model::View::Focus;
                self.ensure_terminals_visible();
                self.actions.push(crate::actions::Action::Review);
            } else {
                self.focus_pane(live_pid);
            }
            self.toast_with(
                ToastKind::Ok,
                tf("Opened run #{} in {}", &[&run.run_number.to_string(), &self.project_label(live_proj)]),
                None,
            );
            return;
        }
        let raw_dir = if run.workspace_path.is_dir() { run.workspace_path.clone() } else { proj_path.clone() };
        let target_dir = crate::paths::canonical(&raw_dir);
        let canonical_proj = crate::paths::canonical(&proj_path);
        let pid: ProjectId = if let Some(existing) = self
            .projects
            .iter()
            .find(|p| crate::paths::canonical(&p.path) == target_dir)
            .map(|p| p.id)
        {
            existing
        } else if let (Some(branch), Some(base_commit)) = (&run.worktree_branch, &run.worktree_base_commit)
            && let Some(root_id) = self
                .projects
                .iter()
                .find(|p| crate::paths::canonical(&p.path) == canonical_proj)
                .map(|p| p.id)
        {
            // Attach this automation's worktree as a real child project so Review / Ship / Terminal all work natively!
            let id = self.new_id();
            let color = self.project(root_id).map_or(0, |p| p.color);
            let canonical_dir = target_dir.clone();
            let wt_save = tc_core::model::WorktreeSave {
                branch: branch.clone(),
                base: tc_git::worktree::current_branch(&proj_path).unwrap_or_else(|| "main".into()),
                start: base_commit.clone(),
            };
            let size = self.grid_in(&tc_term::layout::Layout::Pane(0), 0);
            let pane_id = self.new_pane(ctx, id, canonical_dir.clone(), size);
            let mut proj = crate::project::Project::from_save(&tc_core::model::ProjectSave {
                id,
                name: branch.clone(),
                path: canonical_dir,
                color,
                parent: Some(root_id),
                worktree: Some(wt_save),
                ..Default::default()
            });
            proj.tabs = vec![crate::project::Tab {
                layout: tc_term::layout::Layout::Pane(pane_id),
                focused: pane_id,
                title: None,
                zoomed: None,
            }];
            self.watch_project(ctx, &proj);
            self.projects.push(proj);
            if let Some(parent) = self.project_mut(root_id) {
                parent.folded = false;
            }
            self.sort_projects();
            self.refresh_git(id);
            self.mark_dirty();
            id
        } else if let Some(root_id) = self
            .projects
            .iter()
            .find(|p| crate::paths::canonical(&p.path) == canonical_proj)
            .map(|p| p.id)
        {
            root_id
        } else {
            self.toast(t("Project is no longer in the workspace.").into());
            return;
        };

        self.active = Some(pid);
        self.view = tc_core::model::View::Focus;
        self.ensure_terminals_visible();
        if open_review {
            self.actions.push(crate::actions::Action::Review);
        } else if let Some((agent, session, profile)) = conversation {
            self.resume_project_session(ctx, pid, agent, session, profile);
            self.toast_with(
                ToastKind::Ok,
                tf("Opened run #{}'s conversation in {}", &[&run.run_number.to_string(), &self.project_label(pid)]),
                None,
            );
            return;
        } else {
            self.focus_request = self.current_pane();
        }
        self.toast_with(
            ToastKind::Ok,
            tf("Opened run #{} in {}", &[&run.run_number.to_string(), &self.project_label(pid)]),
            None,
        );
    }

    /// The agent, conversation id and account of a run's conversation, when it can be continued:
    /// the one the run recorded, or (a run from before runs recorded it) the one begun with the
    /// automation's prompt in the run's folder since the run started.
    fn run_conversation(&self, auto_id: &str, run: &AutomationRun) -> Option<(AgentKind, String, Option<String>)> {
        let auto = self.automations.iter().find(|a| a.id == auto_id)?;
        if auto.agent == AgentKind::Custom {
            return None;
        }
        // The account the run ended on ("a → b": the last); a fallback account may be another
        // agent's.
        let account = run.account_used.rsplit(" → ").next().unwrap_or("").trim();
        let profile = self.profile_by_id(account);
        let agent = profile.as_ref().map_or(auto.agent, |p| p.agent);
        let dir = if run.workspace_path.is_dir() { run.workspace_path.as_path() } else { auto.project_path.as_path() };
        let session = run.session_id.clone().filter(|s| !s.starts_with("auto-") && !s.starts_with("pane-")).or_else(|| {
            // Begun with the prompt while the run ran (a later run's has the same prompt).
            let roots = profiles::session_roots(profile.as_ref(), &paths::home_dir(), paths::data_dir());
            let at = |secs: i64| UNIX_EPOCH + Duration::from_secs(u64::try_from(secs).unwrap_or(0));
            let since = at(run.started_at.saturating_sub(5));
            let until = run.finished_at.map(|f| at(f.saturating_add(120)));
            tc_agent::sessions::begun_with(agent, dir, &roots, &auto.prompt, since, until)
        })?;
        tc_agent::sessions::resume_command(agent, "agent", &session)?;
        // Claude Code keeps a conversation under the folder it ran in: one from a worktree
        // removed since cannot be continued elsewhere.
        if agent == AgentKind::Claude && !run.workspace_path.is_dir() {
            return None;
        }
        Some((agent, session, profile.map(|p| p.id)))
    }

    pub fn toggle_automation_enabled(&mut self, auto_id: &str) {
        let now = now_epoch_secs();
        if let Some(a) = self.automations.iter_mut().find(|x| x.id == auto_id) {
            a.enabled = !a.enabled;
            a.recompute_next(now);
            if a.enabled && a.next_run_at.is_none() {
                // A one-shot whose time passed, or a cron that never comes round.
                a.enabled = false;
                self.toast(t("This schedule has no time left to run. Edit it to pick a new time.").into());
                return;
            }
            let msg = if a.enabled {
                tf("Enabled automation \"{}\".", &[&a.name])
            } else {
                tf("Paused automation \"{}\".", &[&a.name])
            };
            self.mark_automations_dirty();
            self.toast_ok(msg);
        }
    }

    pub fn delete_automation(&mut self, auto_id: &str) {
        if let Some(active) = self.active_automation_runs.remove(auto_id) {
            active.cancel_now();
            if let Some(pf) = active.live.as_ref().and_then(|l| l.prompt_file.as_ref()) {
                remove_prompt_files(pf);
            }
            if let Some(pid) = active.live_pane { self.interrupt_live_pane(pid); }
            self.cleanup_automation_mcp(active.mcp_pane);
        }
        let name = self.automations.iter().find(|a| a.id == auto_id).map(|a| a.name.clone());
        self.automations.retain(|a| a.id != auto_id);
        if self.automation_sel.as_deref() == Some(auto_id) {
            self.automation_sel = self.automations.first().map(|a| a.id.clone());
            self.automation_run_ix = 0;
        }
        self.mark_automations_dirty();
        if let Some(name) = name {
            self.toast(tf("Deleted automation \"{}\".", &[&name]));
        }
    }

    pub fn save_automation_draft(&mut self, draft: &AutomationDraft, run_now: bool) -> Result<String, String> {
        let now = now_epoch_secs();
        let name = draft.name.trim();
        if name.is_empty() {
            return Err("Give this automation a name.".into());
        }
        if draft.prompt.trim().is_empty() {
            return Err("Write a prompt or command for this automation.".into());
        }
        if draft.project_path.as_os_str().is_empty() || !self.projects.iter().any(|p| p.path == draft.project_path) {
            return Err(t("Choose a project folder first.").into());
        }
        let model = draft.model();
        if model.as_ref().is_some_and(|m| !m.valid_for(draft.agent)) {
            return Err(t("Invalid automation model or effort. Choose a model again.").into());
        }
        let schedule = draft.build_schedule(now)?;
        schedule.validate()?;
        if draft.agent != AgentKind::Custom
            && draft.session_mode == SessionMode::Continue
            && draft.workspace_mode == WorkspaceMode::Worktree
        {
            return Err("Continue last session needs the Project folder workspace: each worktree run starts in a new folder, where the agent cannot find the earlier session.".into());
        }

        let id = if let Some(edit_id) = draft.editing_id.clone() {
            if let Some(slot) = self.automations.iter_mut().find(|a| a.id == edit_id) {
                // Another agent or folder cannot resume this one's conversation.
                if slot.agent != draft.agent || slot.project_path != draft.project_path
                    || slot.session_mode != draft.session_mode || slot.workspace_mode != draft.workspace_mode
                    || slot.profile_id != draft.profile_id || slot.model != model {
                    if let Some(r) = self.active_automation_runs.get_mut(&edit_id) { r.stale = true; }
                    slot.last_session_id = None;
                }
                slot.name = name.to_string();
                slot.project_path = draft.project_path.clone();
                slot.project_name = draft.project_name.clone();
                slot.agent = draft.agent;
                slot.profile_id = draft.profile_id.clone();
                slot.model = model;
                slot.schedule = schedule;
                slot.prompt = draft.prompt.trim().to_string();
                slot.execution_mode = draft.execution_mode;
                slot.session_mode = draft.session_mode;
                slot.workspace_mode = draft.workspace_mode;
                slot.quiet_when_clean = draft.quiet_when_clean;
                slot.auto_approve = draft.auto_approve;
                slot.overlap = draft.overlap;
                slot.timeout_mins = draft.timeout_mins.max(1);
                slot.missed = draft.missed;
                slot.recompute_next(now);
                slot.pause_if_spent();
            }
            edit_id
        } else {
            let base_id = format!("auto-{}-{}", profiles::sanitize_id(name), now);
            let mut new_id = base_id.clone();
            let mut k = 2;
            while self.automations.iter().any(|a| a.id == new_id) {
                new_id = format!("{base_id}-{k}");
                k += 1;
            }
            let mut item = Automation {
                id: new_id.clone(),
                name: name.to_string(),
                project_path: draft.project_path.clone(),
                project_name: draft.project_name.clone(),
                agent: draft.agent,
                profile_id: draft.profile_id.clone(),
                model,
                schedule,
                prompt: draft.prompt.trim().to_string(),
                enabled: draft.enabled,
                execution_mode: draft.execution_mode,
                session_mode: draft.session_mode,
                workspace_mode: draft.workspace_mode,
                quiet_when_clean: draft.quiet_when_clean,
                auto_approve: draft.auto_approve,
                overlap: draft.overlap,
                timeout_mins: draft.timeout_mins.max(1),
                missed: draft.missed,
                last_session_id: None,
                last_triggered_at: None,
                next_run_at: None,
                runs: Vec::new(),
            };
            item.recompute_next(now);
            self.automations.insert(0, item);
            new_id
        };

        self.automation_sel = Some(id.clone());
        self.automation_run_ix = 0;
        self.automation_tab = AutomationDetailTab::Runs;
        self.mark_automations_dirty();

        if run_now {
            self.start_automation_run(&id, RunTrigger::Manual);
        } else {
            self.toast_ok(tf("Saved automation \"{}\".", &[name]));
        }
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automation_respects_pins_and_never_retries_a_disabled_or_duplicate_login() {
        let profile = |id: &str, agent, key: &str| AgentProfile {
            id: id.into(), agent, api_key: Some(key.into()), ..Default::default()
        };
        let mut all = vec![
            profile("first", AgentKind::Codex, "key1"), profile("second", AgentKind::Codex, "key1"),
            profile("third", AgentKind::Codex, "key2"), profile("other", AgentKind::Claude, "key3"),
            profile("saved", AgentKind::Antigravity, "key4"),
        ];
        all[2].enabled = false;
        let mut auto = Automation { agent: AgentKind::Codex, ..Default::default() };
        let ids = |a: &Automation| automation_accounts(a, &all, None, true, |_| true)
            .into_iter().flatten().map(|p| p.id).collect::<Vec<_>>();
        assert_eq!(ids(&auto), ["first"]);
        assert!(automation_accounts(&auto, &all, None, true, |_| false).is_empty());
        auto.execution_mode = ExecutionMode::Background;
        assert_eq!(ids(&auto), ["first", "other"]);
        auto.profile_id = Some("second".into());
        assert_eq!(ids(&auto), ["second"]);
        auto.profile_id = Some("third".into());
        assert!(automation_accounts(&auto, &all, None, true, |_| true).is_empty());
    }

    #[test]
    fn cron_parser_handles_ranges_steps_lists_and_rejects_invalid() {
        let monday = CronExpr::parse("0 9 */1 * 1").unwrap();
        assert!(monday.matches_day(1, 1, 1));
        assert!(!monday.matches_day(1, 2, 2));
        let c = CronExpr::parse("*/15 9-17 * * 1-5").unwrap();
        assert!(c.minutes.contains(&0) && c.minutes.contains(&15) && c.minutes.contains(&45) && !c.minutes.contains(&10));
        assert!(c.hours.contains(&9) && c.hours.contains(&17) && !c.hours.contains(&18));
        assert!(c.dows.contains(&1) && c.dows.contains(&5) && !c.dows.contains(&0));

        // Sunday as 7 maps cleanly to 0.
        let sun = CronExpr::parse("30 8 * * 7").unwrap();
        assert!(sun.dows.contains(&0));

        assert!(CronExpr::parse("0 25 * * *").is_err());
        assert!(CronExpr::parse("60 2 * * *").is_err());
        assert!(CronExpr::parse("* * *").is_err());
        assert!(CronExpr::parse("*/0 * * * *").is_err());

        let now = now_epoch_secs();
        let next = c.next_after(now).expect("must find next weekday slot");
        assert!(next > now);
        let dt = Local.timestamp_opt(next, 0).single().unwrap();
        assert!(c.minutes.contains(&dt.minute()));
        assert!(c.hours.contains(&dt.hour()));
        assert!(c.dows.contains(&dt.weekday().num_days_from_sunday()));
    }

    #[test]
    fn schedule_kinds_compute_future_slots_and_summaries() {
        let now = now_epoch_secs();
        for s in [
            ScheduleKind::Interval { every_minutes: 30 },
            ScheduleKind::Daily { hour: 2, minute: 0 },
            ScheduleKind::Weekdays { hour: 9, minute: 0 },
            ScheduleKind::Weekly { weekday: 0, hour: 8, minute: 30 },
            ScheduleKind::Cron { expr: "0 */4 * * *".into() },
            ScheduleKind::Once { at_epoch_secs: now + 600 },
        ] {
            assert!(s.validate().is_ok(), "{s:?}");
            let next = s.next_after(now).expect("future slot");
            assert!(next > now, "{s:?}");
            assert!(!s.short_label().is_empty());
            assert!(!s.preview_sentence().is_empty());
        }
        // Past one-shot returns None.
        assert_eq!(ScheduleKind::Once { at_epoch_secs: now - 10 }.next_after(now), None);
    }

    #[test]
    fn natural_language_parser_extracts_cadence_time_and_isolation() {
        let mut d = AutomationDraft::new_for(PathBuf::from("/tmp/demo"), "demo".into());
        d.nl_input = "Every weekday at 9am check open PRs and fix failing clippy lints in a worktree using claude".into();
        d.apply_natural_language();
        assert_eq!(d.agent, AgentKind::Claude);
        assert_eq!(d.cadence_kind, CadenceKind::Weekdays);
        assert_eq!(d.time_text, "09:00");
        assert_eq!(d.workspace_mode, WorkspaceMode::Worktree);
        assert_eq!(d.session_mode, SessionMode::Fresh);
        assert!(!d.name.is_empty());

        let mut d2 = AutomationDraft::new_for(PathBuf::from("/tmp/demo"), "demo".into());
        d2.nl_input = "Every 4 hours continue previous run to watch staging logs".into();
        d2.apply_natural_language();
        assert_eq!(d2.cadence_kind, CadenceKind::Interval);
        assert_eq!(d2.time_text, "240");
        assert_eq!(d2.workspace_mode, WorkspaceMode::ProjectDir);
        assert_eq!(d2.session_mode, SessionMode::Continue);
    }

    #[cfg(unix)]
    #[test]
    fn inherited_output_does_not_hold_automation_open() {
        use std::io::{Read, Write};
        let (mut inherited, output) = std::os::unix::net::UnixStream::pair().unwrap();
        inherited.write_all(b"last line").unwrap();
        let deadline = Arc::new(std::sync::OnceLock::new());
        deadline.set(Instant::now() + Duration::from_millis(150)).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut log = String::new();
            RunPipe(output, deadline).read_to_string(&mut log).unwrap();
            let _ = tx.send(log);
        });
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), "last line");
        drop(inherited);
    }

    #[test]
    fn strip_ansi_cleans_csi_and_osc_sequences() {
        let raw = "\x1b[32mPASS\x1b[0m \x1b]0;Title\x07done\r\n";
        assert_eq!(strip_ansi(raw), "PASS done\n");
    }

    #[test]
    fn real_shell_automation_in_isolated_worktree_preserves_changes_and_cleans_empty_runs() {
        // Create a real temp git repo so we exercise real worktree add, diff stats, and cleanup.
        let root = std::env::temp_dir().join(format!("tc-auto-test-{}", now_epoch_secs()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let git = |args: &[&str]| {
            let st = Command::new("git")
                .args(args)
                .current_dir(&root)
                .env("GIT_AUTHOR_NAME", "Test")
                .env("GIT_AUTHOR_EMAIL", "test@example.com")
                .env("GIT_COMMITTER_NAME", "Test")
                .env("GIT_COMMITTER_EMAIL", "test@example.com")
                .status()
                .unwrap();
            assert!(st.success(), "git {args:?} failed");
        };
        git(&["init", "-b", "main"]);
        std::fs::write(root.join("hello.txt"), "hello\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-m", "init"]);

        // 1. Clean run with no edits: worktree must be auto-cleaned and status == Clean (quiet).
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = egui::Context::default();
        execute_run(
            RunSpec {
                auto_id: "a1".into(),
                run_id: "r1".into(),
                run_number: 1,
                name: "Clean Check".into(),
                project_path: root.clone(),
                agent: AgentKind::Custom,
                prompt: "echo all-ok".into(),
                session_mode: SessionMode::Fresh,
                last_session_id: None,
                workspace_mode: WorkspaceMode::Worktree,
                worktree_setup: WorktreeSetup::default(),
                quiet_when_clean: true,
                auto_approve: true,
                auto_failover: false,
                model: None,
                candidates: vec![None],
                secrets: Vec::new(),
                path_env: std::env::var_os("PATH"),
                extra_env: Vec::new(),
                hook_env: None,
                claude_mcp: None,
                codex_mcp: None,
                home: paths::home_dir(),
                data_dir: paths::data_dir().to_path_buf(),
                worktree_prefix: "tc/".into(),
                cancel: Arc::new(AtomicBool::new(false)),
                timed_out: Arc::new(AtomicBool::new(false)),
                timeout_mins: 30,
                new_session_id: None,
                child_pid: Arc::new(Mutex::new(None)),
            },
            tx,
            ctx.clone(),
        );
        let fin1 = rx
            .try_iter()
            .find_map(|m| match m {
                AppMsg::Automation(AutomationMsg::Finished { outcome, .. }) => Some(outcome),
                _ => None,
            })
            .expect("finished outcome");
        assert_eq!(fin1.status, RunStatus::Clean);
        assert!(!fin1.notified_inbox);
        assert!(fin1.worktree_branch.is_none(), "empty worktree must be auto-cleaned");

        // 2. Run that edits a file: worktree must be preserved with diff stats & NeedsReview!
        let (tx2, rx2) = std::sync::mpsc::channel();
        execute_run(
            RunSpec {
                auto_id: "a1".into(),
                run_id: "r2".into(),
                run_number: 2,
                name: "Edit Fix".into(),
                project_path: root.clone(),
                agent: AgentKind::Custom,
                prompt: "echo fixed >> hello.txt && echo patched-file".into(),
                session_mode: SessionMode::Fresh,
                last_session_id: None,
                workspace_mode: WorkspaceMode::Worktree,
                worktree_setup: WorktreeSetup::default(),
                quiet_when_clean: true,
                auto_approve: true,
                auto_failover: false,
                model: None,
                candidates: vec![None],
                secrets: Vec::new(),
                path_env: std::env::var_os("PATH"),
                extra_env: Vec::new(),
                hook_env: None,
                claude_mcp: None,
                codex_mcp: None,
                home: paths::home_dir(),
                data_dir: paths::data_dir().to_path_buf(),
                worktree_prefix: "tc/".into(),
                cancel: Arc::new(AtomicBool::new(false)),
                timed_out: Arc::new(AtomicBool::new(false)),
                timeout_mins: 30,
                new_session_id: None,
                child_pid: Arc::new(Mutex::new(None)),
            },
            tx2,
            ctx,
        );
        let fin2 = rx2
            .try_iter()
            .find_map(|m| match m {
                AppMsg::Automation(AutomationMsg::Finished { outcome, .. }) => Some(outcome),
                _ => None,
            })
            .expect("finished outcome 2");
        assert_eq!(fin2.status, RunStatus::NeedsReview);
        assert!(fin2.notified_inbox);
        assert_eq!(fin2.files_changed, 1);
        assert_eq!(fin2.additions, 1);
        assert!(fin2.worktree_branch.is_some(), "dirty worktree must be kept for review");
        assert_eq!(std::fs::read_to_string(root.join("hello.txt")).unwrap(), "hello\n", "main repo untouched!");

        // Cleanup test worktree + temp repo.
        if let Some(br) = &fin2.worktree_branch {
            let _ = tc_git::worktree::remove(&root, &fin2.workspace_path, true);
            let _ = tc_git::worktree::delete_branch(&root, br, true);
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn automation_model_round_trip_and_provider_changes() {
        let legacy: Automation = serde_json::from_str(r#"{"name":"existing","agent":"codex"}"#).unwrap();
        assert!(legacy.model.is_none());
        let model = AutomationModel { id: "example".into(), effort: Some("high".into()) };
        let saved = Automation { model: Some(model.clone()), profile_id: Some("work".into()), ..legacy };
        let restored = serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap();
        let mut draft = AutomationDraft::from_automation(&restored);
        draft.set_agent(AgentKind::Codex);
        assert_eq!(draft.model(), Some(model));
        assert_eq!(draft.profile_id.as_deref(), Some("work"));
        draft.nl_input = "Every day at 16:00 use Claude to check changes".into();
        draft.apply_natural_language();
        assert_eq!(draft.agent, AgentKind::Claude);
        assert!(draft.model().is_none() && draft.profile_id.is_none());
    }

    #[test]
    fn scheduled_models_use_explicit_cli_flags_and_reject_invalid_saved_options() {
        for (agent, id, effort, expected) in [
            (AgentKind::Claude, "sonnet", Some("high"), "--model sonnet --effort high"),
            (AgentKind::Codex, "example", Some("low"), "--model example -c model_reasoning_effort=low"),
            (AgentKind::OpenCode, "provider/model", Some("high"), "run --model provider/model --variant high"),
            (AgentKind::Antigravity, "example-high", None, "--model example-high"),
            (AgentKind::Devin, "sample-high", None, "--model sample-high"),
            (AgentKind::Gemini, "sample", None, "--model sample"),
        ] {
            let selection = AutomationModel { id: id.into(), effort: effort.map(String::from) };
            assert!(selection.valid_for(agent));
            let base = profiles::default_command(agent);
            let live = selection.command(agent, &format!("{base} --model old"));
            assert_eq!(live.matches("--model").count(), 1);
            assert!(live.contains(&format!("--model {id}")) && !live.contains("old"));
            let model = (base.to_owned(), selection);
            for session in [SessionArg::Fresh, SessionArg::Resume("session-1")] {
                let cmd = build_command(agent, "run test", session, false, None, None, None, Some(&model));
                let args = cmd.get_args().map(|v| v.to_string_lossy()).collect::<Vec<_>>().join(" ");
                assert!(args.contains(expected), "{args}");
            }
        }
        let mut model = AutomationModel { id: "foo; echo test".into(), effort: None };
        assert!(!model.valid_for(AgentKind::Claude));
        model.id = "valid-id".into();
        assert!(!model.valid_for(AgentKind::Custom));
        model.effort = Some("high --other".into());
        assert!(!model.valid_for(AgentKind::Codex));
        model.effort = Some("high".into());
        assert!(!model.valid_for(AgentKind::Devin));
    }

    #[test]
    fn headless_command_flags_auto_approve_and_permission_deny_detection() {
        let args_of = |c: &Command| -> Vec<String> {
            c.get_args().map(|a| a.to_string_lossy().into_owned()).collect()
        };

        let devin = build_command(AgentKind::Devin, "check repo", SessionArg::Resume("s1"), false, None, None, None, None);
        assert_eq!(args_of(&devin), ["--process-model", "in-process", "--resume", "s1", "--print", "check repo"]);

        // Antigravity with auto_approve passes --dangerously-skip-permissions and never passes --mode auto.
        let agy_on = build_command(AgentKind::Antigravity, "check repo", SessionArg::Fresh, true, None, None, None, None);
        let a_on = args_of(&agy_on);
        assert!(a_on.contains(&"--dangerously-skip-permissions".to_string()), "{a_on:?}");
        assert!(!a_on.contains(&"auto".to_string()), "must not emit --mode auto: {a_on:?}");

        let agy_off = build_command(AgentKind::Antigravity, "check repo", SessionArg::Latest, false, None, None, None, None);
        let a_off = args_of(&agy_off);
        assert!(!a_off.contains(&"--dangerously-skip-permissions".to_string()));
        assert!(a_off.contains(&"--continue".to_string()));

        // Claude & Codex auto-approve + Built-in Browser MCP flags.
        let cmcp = ("/tmp/claude-mcp.json".to_string(), Some("/tmp/claude-settings.json".to_string()));
        let claude_on = args_of(&build_command(AgentKind::Claude, "hi", SessionArg::Fresh, true, Some(&cmcp), None, None, None));
        assert!(claude_on.contains(&"--dangerously-skip-permissions".to_string()));
        assert!(claude_on.contains(&"--mcp-config".to_string()));
        assert!(claude_on.contains(&"/tmp/claude-mcp.json".to_string()));
        let xm = ("mcp_servers.ternarycode={}".to_string(), Some("developer_instructions=\"use browser\"".to_string()));
        let codex_on = args_of(&build_command(AgentKind::Codex, "hi", SessionArg::Fresh, true, None, Some(&xm), None, None));
        assert!(codex_on.contains(&"--dangerously-bypass-approvals-and-sandbox".to_string()));
        assert!(codex_on.contains(&"mcp_servers.ternarycode={}".to_string()));

        // Legacy saved automation without `auto_approve` field defaults to true.
        let legacy: Automation = serde_json::from_str(r#"{"id":"a1","name":"Legacy"}"#).unwrap();
        assert!(legacy.auto_approve);

        // Headless auto-deny detection catches agy's exact Windows/headless error even on exit 0.
        let denied_log = vec![
            "warning: --mode auto is not available".to_string(),
            r#"jetski: no output produced — a tool required the "command" permission that headless mode cannot prompt for, so it was auto-denied."#.to_string(),
        ];
        assert!(detect_headless_failure(&denied_log).is_some());

        // Normal clean output must not false-positive.
        let ok_log = vec!["agy-headless-ok".to_string(), "All tests passed.".to_string()];
        assert!(detect_headless_failure(&ok_log).is_none());
    }

    #[test]
    fn live_session_mode_defaults_prompt_expressions_and_cli_commands() {
        // Legacy saved AI automation without `execution_mode` upgrades seamlessly to LiveSession.
        let legacy: Automation = serde_json::from_str(r#"{"id":"a1","name":"Video","agent":"antigravity"}"#).unwrap();
        assert_eq!(legacy.execution_mode, ExecutionMode::LiveSession);

        // Prompt shell expression escapes single quotes cleanly for PowerShell, POSIX, and fish.
        let p = Path::new("/tmp/it's/run-1.txt");
        assert_eq!(
            prompt_shell_expr(p, true, false),
            "(Get-Content -Raw -Encoding UTF8 ('/tmp/it''s/run-1.txt','/tmp/it''s/run-1.ps5.txt')[[int](-not ((Get-Variable PSNativeCommandArgumentPassing -ValueOnly -ErrorAction Ignore) -in 'Standard','Windows'))])"
        );
        assert_eq!(
            prompt_shell_expr(p, false, false),
            "\"$(cat '/tmp/it'\\''s/run-1.txt')\""
        );
        assert_eq!(
            prompt_shell_expr(p, false, true),
            "(string collect < '/tmp/it\\'s/run-1.txt')"
        );

        let expr = "\"$(cat '/tmp/p.txt')\"";
        // Antigravity interactive fresh + continue + auto_approve toggle.
        assert_eq!(
            build_live_base_command(AgentKind::Antigravity, "agy", expr, "hi", SessionArg::Fresh, true),
            "agy --dangerously-skip-permissions --prompt-interactive \"$(cat '/tmp/p.txt')\""
        );
        assert_eq!(
            build_live_base_command(AgentKind::Antigravity, "agy", expr, "hi", SessionArg::Resume("conv-42"), false),
            "agy --conversation conv-42 --prompt-interactive \"$(cat '/tmp/p.txt')\""
        );
        assert_eq!(
            build_live_base_command(AgentKind::Antigravity, "agy", expr, "hi", SessionArg::Latest, true),
            "agy --continue --dangerously-skip-permissions --prompt-interactive \"$(cat '/tmp/p.txt')\""
        );

        // Claude interactive fresh + continue.
        assert_eq!(
            build_live_base_command(AgentKind::Claude, "claude", expr, "hi", SessionArg::Fresh, true),
            "claude --dangerously-skip-permissions \"$(cat '/tmp/p.txt')\""
        );
        assert_eq!(
            build_live_base_command(AgentKind::Claude, "claude", expr, "hi", SessionArg::Resume("sess-1"), false),
            "claude --resume sess-1 \"$(cat '/tmp/p.txt')\""
        );

        // Codex interactive fresh + continue.
        assert_eq!(
            build_live_base_command(AgentKind::Codex, "codex", expr, "hi", SessionArg::Fresh, true),
            "codex --dangerously-bypass-approvals-and-sandbox \"$(cat '/tmp/p.txt')\""
        );
        assert_eq!(
            build_live_base_command(AgentKind::Codex, "codex", expr, "hi", SessionArg::Latest, true),
            "codex resume --dangerously-bypass-approvals-and-sandbox --last \"$(cat '/tmp/p.txt')\""
        );

        // OpenCode & Gemini & Custom shell.
        assert_eq!(
            build_live_base_command(AgentKind::OpenCode, "opencode", expr, "hi", SessionArg::Latest, true),
            "opencode --continue --prompt \"$(cat '/tmp/p.txt')\""
        );
        assert_eq!(
            build_live_base_command(AgentKind::Gemini, "gemini", expr, "hi", SessionArg::Fresh, true),
            "gemini --yolo -i \"$(cat '/tmp/p.txt')\""
        );
        assert_eq!(
            build_live_base_command(AgentKind::Custom, "", expr, "  echo hello  ", SessionArg::Fresh, true),
            "echo hello"
        );
    }

    /// The command line Windows PowerShell 5.1 builds for one argument `arg` of a native program.
    fn ps51_pass(arg: &str) -> String {
        let mut quotes = 0;
        let need = arg.chars().any(|c| {
            if c == '"' {
                quotes += 1;
                false
            } else {
                c.is_whitespace() && quotes % 2 == 0
            }
        });
        if need { format!("\"{arg}\"") } else { arg.to_string() }
    }

    /// The same for pwsh 7 in its Legacy mode: a `"` after `\` does not count, and trailing
    /// backslashes are doubled inside the added quotes.
    fn ps7_legacy_pass(arg: &str) -> String {
        let (mut quotes, mut after_slash, mut need) = (0, false, false);
        for c in arg.chars() {
            if c == '"' && !after_slash {
                quotes += 1;
            } else if c.is_whitespace() && quotes % 2 == 0 {
                need = true;
            }
            after_slash = c == '\\';
        }
        if !need {
            return arg.to_string();
        }
        let trailing = arg.len() - arg.trim_end_matches('\\').len();
        format!("\"{arg}{}\"", "\\".repeat(trailing))
    }

    /// Splits a Windows command line as a C program does (MSVC 2008+: `""` inside quotes is a `"`)
    /// or as Go does (`agy`; the pre-2008 rule: `""` inside quotes is a `"` and ends them).
    fn parse_cmdline(line: &str, go: bool) -> Vec<String> {
        let chars: Vec<char> = line.chars().collect();
        let (mut args, mut cur, mut in_arg, mut quoted) = (Vec::new(), String::new(), false, false);
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            if c == '\\' {
                let mut n = 0;
                while i < chars.len() && chars[i] == '\\' {
                    n += 1;
                    i += 1;
                }
                in_arg = true;
                if i < chars.len() && chars[i] == '"' {
                    cur.extend(std::iter::repeat_n('\\', n / 2));
                    if n % 2 == 1 {
                        cur.push('"');
                        i += 1;
                    }
                } else {
                    cur.extend(std::iter::repeat_n('\\', n));
                }
                continue;
            }
            if c == '"' {
                in_arg = true;
                if quoted && chars.get(i + 1) == Some(&'"') {
                    cur.push('"');
                    i += 2;
                    if go {
                        quoted = false;
                    }
                    continue;
                }
                quoted = !quoted;
                i += 1;
                continue;
            }
            if (c == ' ' || c == '\t') && !quoted {
                if in_arg {
                    args.push(std::mem::take(&mut cur));
                    in_arg = false;
                }
                i += 1;
                continue;
            }
            cur.push(c);
            in_arg = true;
            i += 1;
        }
        if in_arg {
            args.push(cur);
        }
        args
    }

    #[test]
    fn windows_powershell_prompts_reach_the_agent_as_one_argument() {
        let mut prompts: Vec<String> = [
            "Buat video \"Tutorial di Remotion\" pendek",
            "\"a b\"",
            "say \"hi\"",
            "\"",
            "x",
            "no-space\"quote",
            "ends with backslash\\",
            "ends with \\\"quote\\\"",
            "C:\\Users\\ilham\\Videos\\ \"dir with space\\\"",
            "line one \"quoted words\" here\nback\\slash \\\"pre-escaped\\\" trailing\\\ntab\tand $env:PATH `tick` 'single' & | < > ^ % !x! ; (paren) @{}",
            "unicode: Ñandú — “smart” 日本語 🎬 \u{a0}nbsp\u{3000}ideo",
            "- buat video\n- upload ke \"fb\"",
            "\"\"\"\" four quotes \"\"",
            "trailing quote then slash \"\\",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        // Deterministic fuzz over the characters that matter to the parsers.
        let alphabet = ['a', ' ', '"', '\\', '\t', '\n', 'é', '%', '\''];
        let mut seed: u64 = 0x5eed;
        for _ in 0..4000 {
            let len = 1 + (seed % 14) as usize;
            let mut s = String::new();
            for _ in 0..len {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                s.push(alphabet[(seed >> 33) as usize % alphabet.len()]);
            }
            prompts.push(s);
        }
        for prompt in prompts {
            let want = prompt_arg(&prompt);
            if want.trim().is_empty() {
                continue;
            }
            let arg = powershell_legacy_arg(&want);
            for (shell, line) in [("5.1", ps51_pass(&arg)), ("7-legacy", ps7_legacy_pass(&arg))] {
                for go in [false, true] {
                    let got = parse_cmdline(&line, go);
                    assert_eq!(got.len(), 1, "{shell} go={go}: {prompt:?} → {line:?} → {got:?}");
                    let got = &got[0];
                    // A leading space may be added (harmless to an agent), and one after a
                    // trailing backslash; nothing else changes.
                    let core = got.strip_prefix(' ').filter(|_| !want.starts_with(' ')).unwrap_or(got);
                    let core = if want.ends_with('\\') { core.strip_suffix(' ').unwrap_or(core) } else { core };
                    assert_eq!(core, want, "{shell} go={go}: {prompt:?} → {line:?}");
                }
            }
        }
        // The prompt from the bug report reaches agy unchanged (no leading space needed).
        let arg = powershell_legacy_arg("Buat video \"Tutorial di Remotion\" pendek");
        assert_eq!(arg, "Buat video \\\"Tutorial di Remotion\\\" pendek");
        assert_eq!(parse_cmdline(&ps51_pass(&arg), true), ["Buat video \"Tutorial di Remotion\" pendek"]);
        // What 0.3.32 sent: the raw prompt through 5.1 → split at the quotes.
        let old = parse_cmdline(&ps51_pass("Buat video \"Tutorial di Remotion\" pendek"), true);
        assert_eq!(old, ["Buat video Tutorial", "di", "Remotion pendek"]);
        // A Markdown list is not an option to the CLI.
        assert_eq!(prompt_arg("- fix tests\n- lint\n\n"), " - fix tests\n- lint");
        assert_eq!(prompt_arg("fix tests  \n"), "fix tests");
    }

    #[test]
    fn prompt_files_are_written_and_removed_together() {
        let dir = std::env::temp_dir().join(format!("tc-prompt-files-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let raw = dir.join("run-7-1.txt");
        write_prompt_files(&raw, "Buat video \"X di Y\"\n", true);
        assert_eq!(std::fs::read_to_string(&raw).unwrap(), "Buat video \"X di Y\"");
        assert_eq!(legacy_prompt_path(&raw), dir.join("run-7-1.ps5.txt"));
        assert_eq!(std::fs::read_to_string(legacy_prompt_path(&raw)).unwrap(), "Buat video \\\"X di Y\\\"");
        remove_prompt_files(&raw);
        assert!(!raw.exists() && !legacy_prompt_path(&raw).exists());
        write_prompt_files(&raw, "posix only", false);
        assert!(raw.exists() && !legacy_prompt_path(&raw).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn background_agy_continue_uses_conversation_flag() {
        let args_of = |c: &Command| -> Vec<String> { c.get_args().map(|a| a.to_string_lossy().into_owned()).collect() };
        let a = args_of(&build_command(AgentKind::Antigravity, "- next step", SessionArg::Resume("conv-42"), true, None, None, None, None));
        assert_eq!(&a[..2], ["--conversation", "conv-42"], "{a:?}");
        assert!(!a.iter().any(|x| x == "--resume"), "{a:?}");
        // A prompt starting with `-` gets a leading space so it is never read as a flag.
        assert!(a.iter().any(|x| x == " - next step"), "{a:?}");
        let c = args_of(&build_command(AgentKind::Claude, "-v please", SessionArg::Fresh, false, None, None, None, None));
        assert!(c.iter().any(|x| x == " -v please"), "{c:?}");
    }

    #[test]
    fn continue_mode_session_flags_per_agent() {
        // Mapping from the automation's mode and saved id.
        assert_eq!(SessionArg::of(AgentKind::Claude, SessionMode::Fresh, Some("abc"), Some("new")), SessionArg::Fresh);
        assert_eq!(SessionArg::of(AgentKind::Claude, SessionMode::Continue, Some("abc"), Some("new")), SessionArg::Resume("abc"));
        assert_eq!(SessionArg::of(AgentKind::Claude, SessionMode::Continue, None, Some("new")), SessionArg::New("new"));
        assert_eq!(SessionArg::of(AgentKind::Codex, SessionMode::Continue, None, Some("new")), SessionArg::Latest);
        assert_eq!(SessionArg::of(AgentKind::Claude, SessionMode::Continue, Some("--bad id"), None), SessionArg::Latest);

        let args_of = |c: &Command| -> Vec<String> { c.get_args().map(|a| a.to_string_lossy().into_owned()).collect() };
        let id = new_uuid().unwrap();
        assert_eq!(id.len(), 36);
        assert_eq!(&id[14..15], "4", "v4 uuid: {id}");
        let c = args_of(&build_command(AgentKind::Claude, "hi", SessionArg::New(&id), false, None, None, None, None));
        assert_eq!(&c[..2], ["--session-id", id.as_str()]);
        let c = args_of(&build_command(AgentKind::Claude, "hi", SessionArg::Latest, false, None, None, None, None));
        assert_eq!(c[0], "--continue");
        let x = args_of(&build_command(AgentKind::Codex, "hi", SessionArg::Resume("s-1"), true, None, None, None, None));
        assert_eq!(x, ["exec", "--dangerously-bypass-approvals-and-sandbox", "resume", "s-1", "hi"]);
        let x = args_of(&build_command(AgentKind::Codex, "hi", SessionArg::Latest, false, None, None, None, None));
        assert_eq!(x, ["exec", "resume", "--last", "hi"]);
        let a = args_of(&build_command(AgentKind::Antigravity, "hi", SessionArg::Latest, false, None, None, None, None));
        assert_eq!(a, ["--continue", "-p", "hi", "--output-format", "text"]);

        // Live: Claude starts a new conversation under a chosen id instead of `--continue`.
        let expr = "\"$(cat '/tmp/p.txt')\"";
        assert_eq!(
            build_live_base_command(AgentKind::Claude, "claude", expr, "hi", SessionArg::New("1234"), false),
            "claude --session-id 1234 \"$(cat '/tmp/p.txt')\""
        );
        assert_eq!(
            build_live_base_command(AgentKind::Codex, "codex", expr, "hi", SessionArg::Resume("s-9"), false),
            "codex resume s-9 \"$(cat '/tmp/p.txt')\""
        );

        // Codex prints its session id in the header of `codex exec`.
        let lines = vec!["--------".to_string(), "workdir: /x".into(), "session id: 0199a213-81c0-7800-8aa1-bbab2a035a53".into()];
        assert_eq!(printed_session_id(&lines).as_deref(), Some("0199a213-81c0-7800-8aa1-bbab2a035a53"));
        assert_eq!(printed_session_id(&["Session ID: nope nope".to_string()]), None);
    }

    #[test]
    fn live_shell_scripts_of_several_lines_run_as_one_command() {
        let f = Path::new("/tmp/run 1.txt");
        assert_eq!(live_shell_line("  echo one  ", f, false, false), "echo one");
        assert_eq!(live_shell_line("echo one\necho two", f, false, false), "eval \"$(cat '/tmp/run 1.txt')\"");
        assert_eq!(live_shell_line("echo one\necho two", f, false, true), "eval (string collect < '/tmp/run 1.txt')");
        assert_eq!(
            live_shell_line("echo one\r\necho two", Path::new("C:\\tmp\\it's.txt"), true, false),
            "Invoke-Expression (Get-Content -Raw -Encoding UTF8 'C:\\tmp\\it''s.txt')"
        );
        // The eval line runs the whole script in a real shell, with the last line's status.
        #[cfg(unix)]
        {
            let dir = std::env::temp_dir().join(format!("tc-live-sh-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let file = dir.join("script.txt");
            std::fs::write(&file, "printf 'a'\nprintf 'b'\nexit 3").unwrap();
            let line = live_shell_line("x\ny", &file, false, false);
            let out = Command::new("/bin/sh").args(["-c", &line]).output().unwrap();
            assert_eq!(String::from_utf8_lossy(&out.stdout), "ab");
            assert_eq!(out.status.code(), Some(3));
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn natural_language_agent_words_and_continue_needs_project_folder() {
        let mut d = AutomationDraft::new_for(PathBuf::from("/tmp/demo"), "demo".into());
        d.nl_input = "Every day at 9am fix TypeScript lint errors using claude".into();
        d.apply_natural_language();
        assert_eq!(d.agent, AgentKind::Claude, "TypeScript is not a shell script");
        assert_eq!(d.execution_mode, ExecutionMode::LiveSession);
        d.nl_input = "Every day at 9am run lint using opencode".into();
        d.apply_natural_language();
        assert_eq!(d.agent, AgentKind::OpenCode);
        assert_eq!(d.execution_mode, ExecutionMode::Background);

        let mut d = AutomationDraft::new_for(PathBuf::from("/tmp/demo"), "demo".into());
        d.nl_input = "Run a bash script to clean caches every 2 hours".into();
        d.apply_natural_language();
        assert_eq!(d.agent, AgentKind::Custom);

        let mut d = AutomationDraft::new_for(PathBuf::from("/tmp/demo"), "demo".into());
        d.nl_input = "Every 4 hours continue previous run and fix new lint warnings with codex".into();
        d.apply_natural_language();
        assert_eq!(d.agent, AgentKind::Codex);
        assert_eq!(d.session_mode, SessionMode::Continue);
        assert_eq!(d.workspace_mode, WorkspaceMode::ProjectDir, "a worktree is a new folder every run");
    }

    #[test]
    fn one_shots_keep_their_time_when_edited_and_pause_when_spent() {
        let now = now_epoch_secs();
        let at = now + 48 * 3600 + 120;
        let auto = Automation {
            id: "a".into(),
            name: "Later".into(),
            schedule: ScheduleKind::Once { at_epoch_secs: at },
            enabled: true,
            ..Default::default()
        };
        let mut d = AutomationDraft::from_automation(&auto);
        assert_eq!(d.build_schedule(now).unwrap(), ScheduleKind::Once { at_epoch_secs: at }, "not moved to the next HH:MM");
        // A new time typed in is resolved as before.
        d.time_text = "90m".into();
        assert_eq!(d.build_schedule(now).unwrap(), ScheduleKind::Once { at_epoch_secs: now + 90 * 60 });

        let mut spent = Automation {
            schedule: ScheduleKind::Once { at_epoch_secs: now - 600 },
            enabled: true,
            ..Default::default()
        };
        spent.recompute_next(now);
        assert_eq!(spent.next_run_at, None);
        assert!(spent.pause_if_spent());
        assert!(!spent.enabled);
        assert!(!spent.pause_if_spent(), "only once");
        // A cron that never comes round stays as it is (and is not saved again and again).
        let mut never = Automation { schedule: ScheduleKind::Cron { expr: "0 0 31 2 *".into() }, enabled: true, ..Default::default() };
        never.recompute_next(now);
        assert_eq!(never.next_run_at, None);
        assert!(!never.pause_if_spent());
    }

    #[test]
    fn worktree_names_never_collide_with_kept_branches() {
        let root = std::env::temp_dir().join(format!("tc-auto-wt-{}-{}", std::process::id(), now_epoch_secs()));
        std::fs::create_dir_all(&root).unwrap();
        let git = |args: &[&str]| {
            let st = Command::new("git")
                .args(args)
                .current_dir(&root)
                .env("GIT_AUTHOR_NAME", "T")
                .env("GIT_AUTHOR_EMAIL", "t@example.com")
                .env("GIT_COMMITTER_NAME", "T")
                .env("GIT_COMMITTER_EMAIL", "t@example.com")
                .output()
                .unwrap();
            assert!(st.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&st.stderr));
        };
        git(&["init", "-b", "main"]);
        std::fs::write(root.join("a.txt"), "a\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-m", "init"]);
        // A branch kept from a deleted automation of the same name and run number.
        let name = format!("Collide {}", std::process::id());
        let slug = profiles::sanitize_id(&name);
        git(&["branch", &format!("tc/auto-{slug}-r1")]);
        let pid = Arc::new(Mutex::new(None));
        let cancel = AtomicBool::new(false);
        let wt = provision_worktree(&root, &name, 1, "tc/", &WorktreeSetup::default(), None, &cancel, &pid)
            .expect("worktree made")
            .expect("git repo");
        assert_eq!(wt.branch, format!("tc/auto-{slug}-r1-2"));
        assert!(wt.dir.join("a.txt").is_file());
        let _ = tc_git::worktree::remove(&wt.repo, &wt.dir, true);
        let _ = tc_git::worktree::delete_branch(&wt.repo, &wt.branch, true);
        // Not a repository: no worktree, no error.
        let plain = root.join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        let _ = std::fs::remove_dir_all(root.join(".git"));
        let cancel = AtomicBool::new(false);
        assert!(provision_worktree(&plain, &name, 1, "tc/", &WorktreeSetup::default(), None, &cancel, &pid).unwrap().is_none());
        let _ = std::fs::remove_dir_all(&root);
    }
}
