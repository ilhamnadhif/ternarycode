//! Delegation lives on the existing, authenticated pane socket. A parent never writes
//! keystrokes into a worker (or vice versa): reports wake a pending MCP call instead.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

use eframe::egui;
use serde::Deserialize;
use serde_json::{Value, json};
use tc_agent::integrate;
use tc_agent::protocol::CallMsg;
use tc_agent::server::Reply;
use tc_core::PaneId;
use tc_core::agent::AgentKind;
use tc_core::model::{PaneSave, WorkerLink};
use tc_core::status::{Foreground, Status};
use tc_term::layout::Layout;

use crate::actions::Action;
use crate::app::{App, ToastKind};
use crate::automations::{SessionArg, build_live_base_command};
use crate::i18n::{count, t, tf};
use crate::pane::Pane;
use crate::project::{Project, Tab};
use crate::{paths, profiles};

const MAX_WORKERS: usize = 8;
const MAX_TOTAL: usize = 32;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Task {
    title: String,
    prompt: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Batch {
    provider: String,
    model: Option<String>,
    effort: Option<String>,
    profile: Option<String>,
    tasks: Vec<Task>,
}

impl Batch {
    fn validate(&self, parent: PaneId, count: usize) -> Result<WorkerLink, &'static str> {
        let provider = AgentKind::from_slug(&self.provider).filter(|a| *a != AgentKind::Custom)
            .ok_or("Choose a supported CLI provider, not a shell command.")?;
        if self.tasks.is_empty() || count + self.tasks.len() > MAX_WORKERS {
            return Err("A parent can have 1-8 open workers. Close finished workers first.");
        }
        for task in &self.tasks {
            if task.title.trim().is_empty() || task.title.chars().count() > 80 || task.title.chars().any(char::is_control)
                || task.prompt.trim().is_empty() || task.prompt.len() > 12_000 || task.prompt.contains('\0')
            {
                return Err("Provide a single-line title (1-80 characters) and prompt (1-12000 bytes) for every task.");
            }
        }
        let link = WorkerLink { parent, provider, model: self.model.clone(), effort: self.effort.clone() };
        validate_options(&link)?;
        Ok(link)
    }
}

fn validate_options(link: &WorkerLink) -> Result<(), &'static str> {
    if let Some(model) = &link.model
        && (model.is_empty() || model.len() > 128 || !model.as_bytes()[0].is_ascii_alphanumeric()
            || !model.bytes().all(|b| b.is_ascii_alphanumeric() || b"._:/-".contains(&b)))
    {
        return Err("Use a model ID, not CLI flags or a command.");
    }
    if let Some(effort) = link.effort.as_deref() {
        if !matches!(link.provider, AgentKind::Claude | AgentKind::Codex | AgentKind::Antigravity) {
            return Err("This CLI has no separate effort flag. Use the full model ID instead.");
        }
        if !matches!(effort, "low" | "medium" | "high" | "xhigh" | "max")
            || (link.provider == AgentKind::Codex && effort == "max")
        {
            return Err("Unsupported reasoning effort.");
        }
    }
    Ok(())
}

pub(crate) fn worker_program(link: &WorkerLink, program: &str) -> String {
    let mut cmd = program.trim().to_string();
    if let Some(model) = &link.model {
        cmd = integrate::set_agent_option(&cmd, "--model", model);
    }
    if let Some(effort) = &link.effort {
        if link.provider == AgentKind::Codex {
            cmd.push_str(&format!(" -c model_reasoning_effort={effort}"));
        } else {
            cmd = integrate::set_agent_option(&cmd, "--effort", effort);
        }
    }
    cmd
}

fn worker_command(link: &WorkerLink, program: &str) -> String {
    build_live_base_command(link.provider, &worker_program(link, program), &integrate::env_ref("TC_WORKER_TASK"), "", SessionArg::Fresh, false)
}

struct Worker {
    link: WorkerLink,
    profile: Option<String>,
    state: &'static str,
    report: Option<String>,
    last_status: Option<Status>,
    started: bool,
}

impl Worker {
    fn new(link: WorkerLink, state: &'static str) -> Self {
        Self { link, profile: None, state, report: None, last_status: None, started: false }
    }

    fn observe(&mut self, pane: &Pane) {
        if pane.dormant() || pane.resume.is_some() || pane.has_pending_command() {
            return;
        }
        let status = pane.tracker.status;
        let changed = self.last_status.replace(status) != Some(status);
        let active = pane.tracker.agent.is_some() || matches!(pane.tracker.fg, Foreground::Program { .. });
        let exited = !pane.alive() || (!active && self.started)
            || (pane.cmd_done_seq != pane.typed_cmd_seq && !matches!(pane.tracker.fg, Foreground::Program { .. }));
        self.started |= active;
        if exited {
            if !matches!(self.state, "done" | "failed" | "rate_limited") {
                self.state = if pane.last_cmd_exit.is_some_and(|c| c != 0) || !pane.alive() { "failed" } else { "exited" };
            }
        } else if pane.rate_limit.as_ref().is_some_and(|b| b.auto_switched_to.is_none()) {
            self.state = "rate_limited";
        } else if changed && active {
            self.state = match status {
                Status::NeedsInput if self.state != "rate_limited" => "needs_input",
                Status::Failed(_) => "failed",
                Status::Running if !matches!(self.state, "done" | "blocked" | "failed" | "rate_limited") => "working",
                Status::Done if !matches!(self.state, "blocked" | "failed" | "rate_limited") => "done",
                _ if matches!(self.state, "starting" | "restored" | "switching") => "active",
                _ => self.state,
            };
        }
    }
}

#[derive(Default)]
struct Inbox {
    cursor: u64,
    events: VecDeque<Value>,
    wait: Option<(u64, Instant, Reply)>,
}

impl Inbox {
    fn push(&mut self, id: PaneId, state: &str, retry: Option<Duration>) {
        self.cursor += 1;
        if self.events.len() == 64 {
            self.events.pop_front();
        }
        self.events.push_back(json!({"seq":self.cursor, "id":id, "state":state, "retry_after_seconds":retry.map(|r| r.as_secs())}));
    }

    fn since(&self, after: u64) -> impl Iterator<Item = &Value> {
        self.events.iter().filter(move |e| e["seq"].as_u64().is_some_and(|n| n > after || after > self.cursor))
    }
}

#[derive(Default)]
pub(crate) struct Team {
    workers: BTreeMap<PaneId, Worker>,
    inboxes: HashMap<PaneId, Inbox>,
}

impl Team {
    pub fn link(&self, id: PaneId) -> Option<&WorkerLink> {
        self.workers.get(&id).map(|w| &w.link)
    }

    pub fn state(&self, id: PaneId) -> Option<&'static str> {
        self.workers.get(&id).map(|w| w.state)
    }

    pub fn children(&self, parent: PaneId) -> impl Iterator<Item = PaneId> + '_ {
        self.workers.iter().filter_map(move |(&id, w)| (w.link.parent == parent).then_some(id))
    }

    pub fn restore(&mut self, project: &Project, saved: &HashMap<PaneId, PaneSave>) {
        let ids: HashSet<_> = project.panes().into_iter().collect();
        for &id in &ids {
            let Some(link) = saved.get(&id).and_then(|p| p.worker.as_ref()) else { continue };
            if ids.contains(&link.parent) && saved.get(&link.parent).is_some_and(|p| p.worker.is_none())
                && validate_options(link).is_ok()
            {
                let mut worker = Worker::new(link.clone(), "restored");
                worker.profile.clone_from(&saved[&id].profile);
                self.workers.insert(id, worker);
            }
        }
    }

    pub fn remove(&mut self, id: PaneId) {
        if let Some(worker) = self.workers.remove(&id) {
            self.inboxes.entry(worker.link.parent).or_default().push(id, "closed", None);
        }
        // Closing the main session must not destroy work the user can still inspect.
        self.workers.retain(|_, w| w.link.parent != id);
        self.inboxes.remove(&id);
    }

    fn owns(&self, parent: PaneId, id: PaneId) -> bool {
        self.link(id).is_some_and(|link| link.parent == parent)
    }

    fn update(&mut self, id: PaneId, state: &'static str, message: Option<String>, retry: Option<Duration>) {
        if let Some(w) = self.workers.get_mut(&id) {
            if w.state == state && message.is_none() && retry.is_none() {
                return;
            }
            w.state = state;
            if message.is_some() {
                w.report = message;
            }
            self.inboxes.entry(w.link.parent).or_default().push(id, state, retry);
        }
    }

    pub fn limit(&mut self, id: PaneId, retry: Option<Duration>) {
        self.update(id, "rate_limited", None, retry);
    }

    pub fn started(&mut self, id: PaneId) {
        if let Some(worker) = self.workers.get_mut(&id) {
            worker.report = None;
            self.update(id, "working", None, None);
        }
    }

    pub fn rename_profile(&mut self, old: &str, new: &str) {
        for worker in self.workers.values_mut() {
            if worker.profile.as_deref() == Some(old) {
                worker.profile = Some(new.into());
            }
        }
    }

    pub fn switching(&mut self, id: PaneId, next: &str, provider: AgentKind) {
        let Some(w) = self.workers.get_mut(&id) else { return };
        let inbox = self.inboxes.entry(w.link.parent).or_default();
        inbox.push(id, "switching", None);
        if let Some(event) = inbox.events.back_mut() {
            event["from_profile"] = json!(w.profile);
            event["switched_to"] = json!(next);
        }
        w.state = "switching";
        w.profile = Some(next.to_string());
        if provider != w.link.provider {
            w.link.provider = provider;
            w.link.model = None;
            w.link.effort = None;
        }
        w.report = None;
        w.last_status = None;
        w.started = false;
    }

    pub fn turn_ended(&mut self, id: PaneId, failed: bool) {
        if !matches!(self.state(id), Some("blocked" | "rate_limited" | "failed")) {
            self.update(id, if failed { "failed" } else { "done" }, None, None);
        }
    }

    fn snapshot(&self, parent: PaneId, panes: &HashMap<PaneId, Pane>, after: u64) -> Value {
        let workers: Vec<_> = self.children(parent).filter_map(|id| {
            let pane = panes.get(&id)?;
            let w = &self.workers[&id];
            Some(json!({
                "id":id, "title":pane.title, "provider":w.link.provider.slug(),
                "model":w.link.model, "effort":w.link.effort, "profile":pane.active_profile.as_ref().or(w.profile.as_ref()),
                "state":w.state, "report":w.report, "exit_code":pane.last_cmd_exit,
                "switched_to":pane.rate_limit.as_ref().and_then(|b| b.auto_switched_to.as_deref())
            }))
        }).collect();
        let inbox = self.inboxes.get(&parent);
        let events: Vec<_> = inbox.into_iter().flat_map(|i| i.since(after)).collect();
        json!({"cursor":inbox.map_or(0, |i| i.cursor), "workers":workers, "events":events})
    }

    pub fn tick(&mut self, ctx: &egui::Context, panes: &HashMap<PaneId, Pane>) {
        for (&id, w) in &mut self.workers {
            let Some(pane) = panes.get(&id) else { continue };
            let before = w.state;
            w.observe(pane);
            if before != w.state {
                self.inboxes.entry(w.link.parent).or_default().push(id, w.state, None);
            }
        }
        let now = Instant::now();
        let mut ready = Vec::new();
        for (&parent, inbox) in &mut self.inboxes {
            if let Some((after, deadline, reply)) = inbox.wait.take() {
                if reply.is_closed() {
                    continue;
                }
                if now >= deadline || inbox.cursor != after {
                    ready.push((parent, after, reply));
                } else {
                    ctx.request_repaint_after(deadline - now);
                    inbox.wait = Some((after, deadline, reply));
                }
            }
        }
        for (parent, after, reply) in ready {
            send(reply, Ok(self.snapshot(parent, panes, after)));
        }
    }
}

fn send(reply: Reply, result: Result<Value, String>) {
    let _ = reply.send(match result {
        Ok(data) => json!({"text":data.to_string()}),
        Err(message) => json!({"error":message}),
    });
}

impl App {
    pub(crate) fn team_call(&mut self, ctx: &egui::Context, call: CallMsg, reply: Reply) {
        let id = call.pane;
        let Some(pane) = self.panes.get(&id).filter(|p| p.alive() && p.hook_env.as_ref().is_some_and(|(_, token)| *token == call.token)) else {
            return send(reply, Err("Only a live TernaryCode terminal can use session tools.".into()));
        };
        let args = &call.args;
        let result = match call.call.as_str() {
            "agent_spawn" => self.spawn_workers(ctx, id, args),
            "agent_status" => {
                let after = args["after"].as_u64();
                let wait = args["wait_seconds"].as_u64().unwrap_or(0).min(30);
                let has_children = self.team.children(id).next().is_some();
                let inbox = self.team.inboxes.entry(id).or_default();
                if wait > 0 && has_children && after == Some(inbox.cursor) {
                    if inbox.wait.is_some() {
                        return send(reply, Err("This parent is already waiting for its workers.".into()));
                    }
                    let duration = Duration::from_secs(wait);
                    inbox.wait = Some((inbox.cursor, Instant::now() + duration, reply));
                    ctx.request_repaint_after(duration);
                    return;
                }
                Ok(self.team.snapshot(id, &self.panes, after.unwrap_or_default()))
            }
            "agent_report" => {
                if self.team.link(id).is_none() {
                    return send(reply, Err("Only a child session can report to its parent.".into()));
                }
                let state = ["working", "blocked", "done", "failed", "rate_limited"].into_iter()
                    .find(|s| args["state"].as_str() == Some(*s));
                let retry = match args.get("retry_after_seconds") {
                    None => None,
                    Some(n) if state == Some("rate_limited") && n.is_u64() => n.as_u64().map(Duration::from_secs),
                    _ => return send(reply, Err("Use a non-negative retry_after_seconds only for rate_limited.".into())),
                };
                let message = args["message"].as_str().map(str::trim).filter(|s| !s.is_empty() && s.chars().count() <= 4000);
                if let (Some(state), Some(message)) = (state, message) {
                    self.team.update(id, state, Some(profiles::redact_secrets(message, &self.known_profile_secrets())), retry);
                    if matches!(state, "rate_limited" | "failed" | "blocked") {
                        let label = pane.name();
                        let text = match state {
                            "rate_limited" => tf("{} reported a usage limit.", &[&label]),
                            "failed" => tf("{} reported a failure.", &[&label]),
                            _ => tf("{} needs your attention.", &[&label]),
                        };
                        self.toast_with(ToastKind::Warn, text, Some((t("Show").into(), Action::FocusPane(id))));
                    }
                    Ok(json!({"reported":true}))
                } else {
                    Err("Supply a valid state and a message of 1-4000 characters.".into())
                }
            }
            "agent_close" => {
                let Some(child) = args["id"].as_u64().filter(|&child| self.team.owns(id, child))
                    .filter(|child| self.panes.get(child).is_some_and(|p| p.project == pane.project))
                else {
                    return send(reply, Err("Not a direct child of this session.".into()));
                };
                self.close_pane(ctx, child);
                Ok(json!({"closed":child}))
            }
            _ => Err("Unknown session tool.".into()),
        };
        send(reply, result);
    }

    fn spawn_workers(&mut self, ctx: &egui::Context, parent: PaneId, args: &Value) -> Result<Value, String> {
        if self.team.link(parent).is_some() {
            return Err("A child cannot create nested workers. Report back to the parent.".into());
        }
        let batch: Batch = serde_json::from_value(args.clone()).map_err(|e| format!("Invalid worker batch: {e}"))?;
        let link = batch.validate(parent, self.team.children(parent).count())?;
        if self.team.workers.len() + batch.tasks.len() > MAX_TOTAL {
            return Err("Close finished worker sessions before starting more.".into());
        }
        let owner = &self.panes[&parent];
        let project = owner.project;
        let cwd = owner.cwd.clone();
        if !cwd.is_dir() || self.project(project).is_none() {
            return Err("Parent project or working directory is no longer available.".into());
        }
        let agent = link.provider;
        if agent == AgentKind::Antigravity && (self.agy_vault_busy || self.agy_login_pending.is_some()) {
            return Err("Wait for the Antigravity device login change to finish.".into());
        }
        let profile = if let Some(id) = batch.profile {
            Some(self.profile_by_id(&id).filter(|p| p.enabled && p.agent == agent)
                .filter(|p| agent != AgentKind::Antigravity || self.is_agy_profile_active(&p.id))
                .ok_or("Choose an enabled profile for this provider (active login for Antigravity).")?)
        } else {
            self.preferred_profile_for(agent, Some(project))
        };
        let mut preset = self.preset_for_agent(agent);
        if let Some((program, _)) = self.missing_agent(&preset) {
            return Err(format!("{program} is not installed. Install it from Run agent first."));
        }
        let base = worker_command(&link, preset.command.trim());
        let mut environment = std::mem::take(&mut preset.env);
        let mut unset = Vec::new();
        if let Some(p) = &profile {
            environment.extend(profiles::profile_env(p, &paths::home_dir(), paths::data_dir()));
            unset = profiles::profile_unset_env(p);
            unset.retain(|k| !environment.contains_key(*k));
        }
        let command = self.launch_command_for_profile_ex(&preset, &base, None, false);
        let command = integrate::with_env_and_unset(&command, &BTreeMap::new(), &unset);
        let size = self.grid_in(&Layout::Pane(0), 0);
        let mut created = Vec::new();
        for task in batch.tasks {
            let id = self.new_id();
            let mut spawn = self.spawn_ctx(ctx, Some(id));
            // Keep prompts and account values out of the shell's command line and history.
            // The shell expands a single quoted reference; the task cannot become shell code.
            let mut env = spawn.env.to_vec();
            env.extend(environment.clone());
            env.push(("TC_WORKER_TASK".into(), format!(
                "Task: {}\n\nYou are a TernaryCode worker. Work only on this assignment. Report blockers and the final result to your parent with agent_report (or ternarycode call agent_report with JSON state and message).",
                task.prompt.trim()
            )));
            spawn.env = &env;
            let mut pane = Pane::new(id, project, cwd.clone(), size, &spawn, true);
            pane.title = Some(task.title.trim().into());
            pane.last_agent = Some(agent);
            pane.preset = Some(preset.id.clone());
            pane.active_profile = profile.as_ref().map(|p| p.id.clone());
            if pane.alive() {
                pane.type_command(command.clone());
            }
            let state = if pane.alive() { "starting" } else { "failed" };
            self.panes.insert(id, pane);
            let mut worker = Worker::new(link.clone(), state);
            worker.profile = profile.as_ref().map(|p| p.id.clone());
            self.team.workers.insert(id, worker);
            self.team.inboxes.entry(parent).or_default().push(id, state, None);
            created.push(id);
        }
        if let Some(pr) = self.projects.iter_mut().find(|pr| pr.id == project) {
            pr.folded = false;
            pr.tabs.extend(created.iter().map(|&id| Tab { layout: Layout::Pane(id), focused: id, title: None, zoomed: None }));
        }
        self.mark_dirty();
        self.toast(count(created.len(), t("1 child session opened"), t("{} child sessions opened")));
        let mut data = self.team.snapshot(parent, &self.panes, 0);
        data["created"] = json!(created);
        Ok(data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn batch() -> Batch {
        serde_json::from_value(json!({"provider":"claude","model":"sonnet","effort":"high",
            "tasks":[{"title":"Intro","prompt":"a"},{"title":"Demo","prompt":"b"},{"title":"Credits","prompt":"c"}]})).unwrap()
    }

    #[test]
    fn validates_the_whole_batch_before_launching() {
        let mut b = batch();
        let link = b.validate(1, 5).unwrap();
        let cmd = worker_command(&link, "claude");
        assert!(cmd.starts_with("claude --model sonnet --effort high "));
        assert_eq!(worker_program(&link, r#""/My Tools/claude" --model 'opus' --effort=low --debug"#),
            r#""/My Tools/claude" --model sonnet --effort high --debug"#);
        assert!(b.validate(1, 6).is_err());
        b.tasks[2].prompt.clear();
        assert!(b.validate(1, 0).is_err());
        for model in ["a;echo", "--help", "$(id)", "a b", "x\ny", ""] {
            let mut b = batch();
            b.model = Some(model.into());
            assert!(b.validate(1, 0).is_err());
        }
        let mut b = batch();
        b.provider = "custom".into();
        assert!(b.validate(1, 0).is_err());
        b.provider = "devin".into();
        assert!(b.validate(1, 0).is_err());
        b.effort = None;
        assert!(worker_command(&b.validate(1, 0).unwrap(), "devin").starts_with("devin --model sonnet -- "));
    }

    #[test]
    fn ownership_and_limits_survive_out_of_order_stop() {
        let mut team = Team::default();
        for (parent, id) in [(1, 3), (1, 4), (2, 5)] {
            team.workers.insert(id, Worker::new(batch().validate(parent, 0).unwrap(), "working"));
        }
        assert!(team.owns(1, 3));
        assert!(!team.owns(2, 3) && !team.owns(3, 4) && !team.owns(3, 1));
        team.limit(3, Some(Duration::from_secs(120)));
        team.turn_ended(3, false);
        assert_eq!(team.state(3), Some("rate_limited"));
        assert_eq!(team.inboxes[&1].events[0]["retry_after_seconds"], 120);
        assert!(!team.inboxes.contains_key(&2));
        team.switching(3, "claude2", AgentKind::Claude);
        team.started(3);
        team.turn_ended(3, false);
        assert_eq!(team.state(3), Some("done"));
        let inbox = &team.inboxes[&1];
        assert_eq!(inbox.since(1).next().unwrap()["switched_to"], "claude2");
        assert_eq!(inbox.since(1).count(), 3);
        assert_eq!(inbox.since(inbox.cursor).count(), 0);
        team.switching(3, "devin1", AgentKind::Devin);
        let link = team.link(3).unwrap();
        assert_eq!(link.provider, AgentKind::Devin);
        assert!(link.model.is_none() && link.effort.is_none());
        team.remove(3);
        assert_eq!(team.inboxes[&1].events.back().unwrap()["state"], "closed");
        team.remove(1);
        assert_eq!(team.link(4), None);
        assert!(team.owns(2, 5));
    }
}
