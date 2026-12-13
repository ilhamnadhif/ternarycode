//! Delegation lives on the authenticated pane socket. A parent may submit a new prompt
//! only to its own idle agent, never arbitrary keystrokes or answers to permission prompts.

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
use crate::model_catalog::{self, Catalog, Lookup, Target};
use crate::pane::Pane;
use crate::project::{Project, Tab};
use crate::{paths, profiles};

const MAX_WORKERS: usize = 8;
const MAX_TOTAL: usize = 32;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Task {
    title: String,
    #[serde(default)]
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
                || !valid_prompt(&task.prompt)
            {
                return Err("Provide a single-line title (1-80 characters) and optional prompt (up to 12000 bytes).");
            }
        }
        if self.model.as_ref().is_some_and(|s| s.trim().is_empty() || s.len() > 160 || s.chars().any(char::is_control)) {
            return Err("Choose a model from agent_models.");
        }
        if self.model.is_none() && self.effort.is_some() {
            return Err("Choose a model with agent_models before specifying an effort.");
        }
        Ok(WorkerLink { parent, provider, model: self.model.clone(), effort: self.effort.clone() })
    }
}

fn valid_prompt(text: &str) -> bool {
    text.len() <= 12_000 && !text.chars().any(|c| c.is_control() && c != '\n' && c != '\t')
}

fn validate_options(link: &WorkerLink) -> Result<(), &'static str> {
    if link.model.as_ref().is_some_and(|id| !model_catalog::valid_id(id)) {
        return Err("Use a model ID, not CLI flags or a command.");
    }
    if let Some(effort) = link.effort.as_deref() {
        if !matches!(link.provider, AgentKind::Claude | AgentKind::Codex | AgentKind::Antigravity) {
            return Err("This CLI has no separate effort flag. Use the full model ID instead.");
        }
        if !model_catalog::valid_level(effort) {
            return Err("Unsupported reasoning effort.");
        }
    }
    Ok(())
}

pub(crate) fn worker_program(link: &WorkerLink, program: &str) -> String {
    integrate::model_command(link.provider, program, link.model.as_deref(), link.effort.as_deref())
}

fn worker_command(link: &WorkerLink, program: &str) -> String {
    build_live_base_command(link.provider, &worker_program(link, program), &integrate::env_ref("TC_WORKER_TASK"), "", SessionArg::Fresh, false)
}

struct PendingModels {
    call: CallMsg,
    reply: Reply,
    generation: u64,
    target: Target,
    lookup: Lookup,
}

struct PendingSubmit {
    group: i32,
    generation: u64,
    input_seq: u64,
    parent_generation: u64,
    at: Instant,
    reply: Option<Reply>,
}

struct FirstPrompt {
    text: String,
    deadline: Instant,
    parent_generation: u64,
}

struct Worker {
    link: WorkerLink,
    profile: Option<String>,
    state: &'static str,
    report: Option<String>,
    last_status: Option<Status>,
    started: bool,
    empty: bool,
    initial: Option<FirstPrompt>,
    submit: Option<PendingSubmit>,
    observed: Option<String>,
    scanned: u64,
}

impl Worker {
    fn new(link: WorkerLink, state: &'static str) -> Self {
        Self { link, profile: None, state, report: None, last_status: None, started: false,
            empty: false, initial: None, submit: None, observed: None, scanned: 0 }
    }

    fn mismatch(&self) -> bool {
        self.link.model.as_ref().zip(self.observed.as_ref()).is_some_and(|(expected, actual)| model_catalog::tier_mismatch(expected, actual))
    }

    fn ready(&self, pane: &Pane) -> bool {
        self.initial.is_none() && self.submit.is_none() && !self.mismatch() && pane.alive() && !pane.has_pending_command() && pane.resume.is_none()
            && (matches!(self.state, "done" | "blocked" | "ready") || (self.empty && self.state == "active"))
            && matches!(pane.tracker.status, Status::Idle | Status::Done | Status::Unknown)
            && pane.tracker.agent == Some(self.link.provider)
            && pane.rate_limit.as_ref().is_none_or(|b| b.auto_switched_to.is_some())
    }

    fn paste(&mut self, ctx: &egui::Context, pane: &Pane, parent_generation: u64, text: &str) -> Result<&mut PendingSubmit, &'static str> {
        let group = pane.agent_input_group(self.link.provider)
            .ok_or("Worker not at an interactive agent prompt. Check agent_status or use agent_focus.")?;
        let bytes = tc_term::widget::paste_bytes(&pane.shared, &assignment(text));
        if !bytes.starts_with(b"\x1b[200~") {
            return Err("Worker is not accepting bracketed paste. Use agent_focus to inspect it.");
        }
        pane.write(bytes);
        let delay = Duration::from_millis(220);
        ctx.request_repaint_after(delay);
        Ok(self.submit.insert(PendingSubmit {
            group, parent_generation, generation: pane.generation, input_seq: pane.input_seq, at: Instant::now() + delay, reply: None,
        }))
    }

    fn observe(&mut self, pane: &Pane) {
        if pane.dormant() || pane.resume.is_some() || pane.has_pending_command() {
            return;
        }
        let status = pane.tracker.status;
        let active = pane.tracker.agent.is_some() || matches!(pane.tracker.fg, Foreground::Program { .. });
        // The shell and a newly opened blank agent can both be Idle.
        let changed = self.last_status.replace(status) != Some(status) || (active && !self.started);
        let exited = !pane.alive() || (!active && self.started)
            || (pane.cmd_done_seq != pane.typed_cmd_seq && !matches!(pane.tracker.fg, Foreground::Program { .. }));
        self.started |= active;
        if active && self.scanned != pane.output_seq {
            self.scanned = pane.output_seq;
            let model = match self.link.provider {
                AgentKind::Antigravity => model_catalog::agy_footer(&pane.screen_tail(3)),
                AgentKind::Devin => model_catalog::devin_footer(&pane.screen_tail(1)),
                _ => None,
            };
            if let Some(model) = model {
                self.observed = Some(model);
            }
        }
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
                Status::Idle | Status::Unknown if self.state == "restored" || (self.empty && self.state != "rate_limited") => "ready",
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
    pending: Vec<PendingModels>,
}

impl Team {
    pub fn link(&self, id: PaneId) -> Option<&WorkerLink> {
        self.workers.get(&id).map(|w| &w.link)
    }

    pub fn state(&self, id: PaneId) -> Option<&'static str> {
        self.workers.get(&id).map(|w| w.state)
    }

    pub fn model_mismatch(&self, id: PaneId) -> bool {
        self.workers.get(&id).is_some_and(Worker::mismatch)
    }

    pub fn observed_model(&self, id: PaneId) -> Option<&str> {
        self.workers.get(&id)?.observed.as_deref()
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
        self.pending.retain(|q| q.call.pane != id);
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
            worker.empty = false;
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
        w.observed = None;
        w.initial = None;
        if let Some(reply) = w.submit.take().and_then(|pending| pending.reply) {
            send(reply, Err("Account changed. The prompt was not submitted.".into()));
        }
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
                "observed_model":w.observed, "model_mismatch":w.mismatch(),
                "can_send":w.ready(pane) && pane.agent_input_group(w.link.provider).is_some(),
                "state":w.state, "report":w.report, "exit_code":pane.last_cmd_exit,
                "switched_to":pane.rate_limit.as_ref().and_then(|b| b.auto_switched_to.as_deref())
            }))
        }).collect();
        let inbox = self.inboxes.get(&parent);
        let events: Vec<_> = inbox.into_iter().flat_map(|i| i.since(after)).collect();
        json!({"cursor":inbox.map_or(0, |i| i.cursor), "workers":workers, "events":events})
    }

    pub fn tick(&mut self, ctx: &egui::Context, panes: &mut HashMap<PaneId, Pane>) {
        let now = Instant::now();
        for (&id, w) in &mut self.workers {
            let parent = panes.get(&w.link.parent).filter(|p| p.alive()).map(|p| p.generation);
            let Some(pane) = panes.get_mut(&id) else { continue };
            let before = w.state;
            let mismatch = w.mismatch();
            w.observe(pane);
            if mismatch != w.mismatch() {
                self.inboxes.entry(w.link.parent).or_default().push(id, if w.mismatch() { "model_mismatch" } else { "model_matched" }, None);
            }
            // agy can silently fall back to the device default. Never pass the task
            // on argv when we need to check the live tier before the first turn.
            if let Some(first) = w.initial.take() {
                if w.mismatch() || now >= first.deadline || Some(first.parent_generation) != parent
                    || pane.input_seq != 0 || !matches!(w.state, "starting" | "active" | "ready")
                {
                    if !matches!(w.state, "failed" | "rate_limited" | "exited" | "needs_input") { w.state = "blocked"; }
                    w.report = Some(t("Initial task not sent. Inspect the session before using agent_send.").into());
                } else if w.observed.is_none() || !w.ready(pane) || w.paste(ctx, pane, first.parent_generation, &first.text).is_err() {
                    ctx.request_repaint_after(first.deadline - now);
                    w.initial = Some(first);
                }
            }
            if let Some(pending) = w.submit.take() {
                if now < pending.at {
                    ctx.request_repaint_after(pending.at - now);
                    w.submit = Some(pending);
                } else if Some(pending.parent_generation) == parent && pending.reply.as_ref().is_none_or(|r| !r.is_closed())
                    && pane.generation == pending.generation
                    && pane.input_seq == pending.input_seq && w.ready(pane)
                    && pane.agent_input_group(w.link.provider) == Some(pending.group)
                {
                    pane.arm_new_limit_turn();
                    pane.last_prompt = Some(now);
                    pane.write(vec![b'\r']);
                    w.state = "working";
                    w.empty = false;
                    w.report = None;
                    if let Some(reply) = pending.reply { send(reply, Ok(json!({"submitted":id,"state":"working"}))); }
                } else {
                    if pane.generation == pending.generation && pane.input_seq == pending.input_seq {
                        pane.input_draft = true;
                    }
                    let message = "Worker changed while pasting. Not submitted; inspect the child with agent_focus.";
                    if let Some(reply) = pending.reply {
                        send(reply, Err(message.into()));
                    } else {
                        if w.state == "ready" { w.state = "blocked"; }
                        w.report = Some(message.into());
                    }
                }
            }
            if before != w.state {
                self.inboxes.entry(w.link.parent).or_default().push(id, w.state, None);
            }
        }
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

fn assignment(prompt: &str) -> String {
    format!("Task: {}\n\nYou are a TernaryCode worker. Work only on this assignment. Report blockers and the final result to your parent with the agent_report MCP tool. If unavailable, use ternarycode call agent_report with JSON state and message.", prompt.trim())
}

impl App {
    pub(crate) fn finish_model_calls(&mut self, ctx: &egui::Context) {
        for mut pending in std::mem::take(&mut self.team.pending) {
            if pending.reply.is_closed() { continue; }
            let result = match pending.lookup.try_recv() {
                Ok(result) => result,
                Err(tokio::sync::oneshot::error::TryRecvError::Empty) => {
                    self.team.pending.push(pending);
                    continue;
                }
                Err(_) => Err("Model lookup interrupted. Retry.".into()),
            };
            let PendingModels { call, reply, generation, target, .. } = pending;
            let result = result.and_then(|catalog| {
                let pane = self.panes.get(&call.pane).filter(|p| p.alive() && p.generation == generation
                    && p.hook_env.as_ref().is_some_and(|(_, token)| *token == call.token)).ok_or("Parent session changed.")?;
                let provider = target.preset.agent.ok_or("Missing provider.")?;
                let current = self.model_target(self.preset_for_agent(provider), Some(pane.project), call.args["profile"].as_str())?;
                if target != current { return Err("Account or preset changed during discovery. Retry agent_models.".into()); }
                if call.call == "agent_models" {
                    return Ok(catalog.list(call.args["query"].as_str().unwrap_or(""), target.profile.as_ref().map(|p| p.id.as_str())));
                }
                self.spawn_workers(ctx, call.pane, &call.args, Some(&catalog))
            });
            send(reply, result);
        }
    }

    pub(crate) fn team_call(&mut self, ctx: &egui::Context, call: CallMsg, reply: Reply) {
        let id = call.pane;
        let Some(pane) = self.panes.get(&id).filter(|p| p.alive() && p.hook_env.as_ref().is_some_and(|(_, token)| *token == call.token)) else {
            return send(reply, Err("Only a live TernaryCode terminal can use session tools.".into()));
        };
        let args = &call.args;
        if call.call == "agent_models" || (call.call == "agent_spawn" && args["model"].is_string()) {
            if self.team.pending.len() >= MAX_TOTAL {
                return send(reply, Err("Too many concurrent model lookups. Retry shortly.".into()));
            }
            let target = (|| -> Result<_, String> {
                let provider = args["provider"].as_str().and_then(AgentKind::from_slug)
                    .filter(|a| *a != AgentKind::Custom).ok_or("Choose claude, devin, codex, antigravity, gemini or opencode.")?;
                if call.call == "agent_spawn" {
                    self.worker_batch(id, args)?;
                } else if args.get("query").is_some_and(|q| q.as_str().is_none_or(|s| s.len() > 128))
                    || args.get("profile").is_some_and(|p| !p.is_string())
                {
                    return Err("Use an optional profile ID and a short model query.".into());
                }
                self.model_target(self.preset_for_agent(provider), Some(pane.project), args["profile"].as_str())
            })();
            let target = match target { Ok(t) => t, Err(e) => return send(reply, Err(e)) };
            let lookup = self.load_models(&target);
            self.team.pending.push(PendingModels { call, reply, generation: pane.generation, target, lookup });
            return;
        }
        let result = match call.call.as_str() {
            "agent_spawn" => self.spawn_workers(ctx, id, args, None),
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
            "agent_close" | "agent_focus" | "agent_send" => {
                let Some(child) = args["id"].as_u64().filter(|&child| self.team.owns(id, child))
                    .filter(|child| self.panes.get(child).is_some_and(|p| p.project == pane.project))
                else {
                    return send(reply, Err("Not a direct child of this session.".into()));
                };
                if call.call == "agent_focus" {
                    self.actions.push(Action::FocusPane(child));
                    Ok(json!({"focused":child}))
                } else if call.call == "agent_send" {
                    let Some(prompt) = args["prompt"].as_str().filter(|s| !s.trim().is_empty() && valid_prompt(s)) else {
                        return send(reply, Err("Send a non-empty text prompt (up to 12000 bytes), not terminal keys.".into()));
                    };
                    let parent_generation = pane.generation;
                    let worker = self.team.workers.get_mut(&child).unwrap();
                    let pane = &self.panes[&child];
                    if !worker.ready(pane) || self.answer_jobs.contains_key(&child) {
                        return send(reply, Err(format!("Cannot send now ({}). Check agent_status; use agent_focus for approvals or a model mismatch.", worker.state)));
                    }
                    match worker.paste(ctx, pane, parent_generation, prompt) {
                        Ok(pending) => pending.reply = Some(reply),
                        Err(e) => return send(reply, Err(e.into())),
                    }
                    return;
                } else {
                    let worker = &self.team.workers[&child];
                    let busy = matches!(worker.state, "working" | "starting" | "switching") || worker.submit.is_some() || worker.initial.is_some()
                        || self.panes[&child].tracker.status == Status::Running;
                    if busy && args["confirm_interrupt"] != true {
                        return send(reply, Err("Child is busy. Confirm interruption with the user, then retry with confirm_interrupt=true.".into()));
                    }
                    self.close_pane(ctx, child);
                    Ok(json!({"closed":child}))
                }
            }
            _ => Err("Unknown session tool.".into()),
        };
        send(reply, result);
    }

    fn worker_batch(&self, parent: PaneId, args: &Value) -> Result<(Batch, WorkerLink), String> {
        if self.team.link(parent).is_some() {
            return Err("A child cannot create nested workers. Report back to the parent.".into());
        }
        let batch: Batch = serde_json::from_value(args.clone()).map_err(|e| format!("Invalid worker batch: {e}"))?;
        let link = batch.validate(parent, self.team.children(parent).count())?;
        if self.team.workers.len() + batch.tasks.len() > MAX_TOTAL {
            return Err("Close finished worker sessions before starting more.".into());
        }
        Ok((batch, link))
    }

    fn spawn_workers(&mut self, ctx: &egui::Context, parent: PaneId, args: &Value, catalog: Option<&Catalog>) -> Result<Value, String> {
        let (batch, mut link) = self.worker_batch(parent, args)?;
        if let Some(model) = &batch.model {
            let (id, level) = catalog.ok_or("Check agent_models first.")?.resolve(model, batch.effort.as_deref())?;
            link.model = Some(id);
            link.effort = level;
        }
        validate_options(&link)?;
        let owner = &self.panes[&parent];
        let parent_generation = owner.generation;
        let project = owner.project;
        let cwd = owner.cwd.clone();
        if !cwd.is_dir() || self.project(project).is_none() {
            return Err("Parent project or working directory is no longer available.".into());
        }
        let agent = link.provider;
        let verify_tier = agent == AgentKind::Antigravity && link.model.as_deref()
            .and_then(|s| s.rsplit_once('-')).is_some_and(|(_, tier)| model_catalog::valid_level(tier));
        let Target { mut preset, profile, .. } = self.model_target(self.preset_for_agent(agent), Some(project), batch.profile.as_deref())?;
        if let Some((program, _)) = self.missing_agent(&preset) {
            return Err(format!("{program} is not installed. Install it from Run agent first."));
        }
        if self.settings.worker_full_access {
            preset.command = integrate::worker_full_access(agent, &preset.command);
        }
        let mut environment = std::mem::take(&mut preset.env);
        let mut unset = Vec::new();
        if let Some(p) = &profile {
            environment.extend(profiles::profile_env(p, &paths::home_dir(), paths::data_dir()));
            unset = profiles::profile_unset_env(p);
            unset.retain(|k| !environment.contains_key(*k));
        }
        let launch = |base: String| {
            let command = self.launch_command_for_profile_ex(&preset, &base, None, false);
            integrate::with_env_and_unset(&command, &BTreeMap::new(), &unset)
        };
        let interactive = launch(worker_program(&link, &preset.command));
        let assigned = launch(worker_command(&link, &preset.command));
        let size = self.grid_in(&Layout::Pane(0), 0);
        let mut created = Vec::new();
        for task in batch.tasks {
            let id = self.new_id();
            let mut spawn = self.spawn_ctx(ctx, Some(id));
            // Keep prompts and account values out of the shell's command line and history.
            // The shell expands a single quoted reference; the task cannot become shell code.
            let mut env = spawn.env.to_vec();
            env.extend(environment.clone());
            let empty = task.prompt.trim().is_empty() || verify_tier;
            if !empty { env.push(("TC_WORKER_TASK".into(), assignment(&task.prompt))); }
            spawn.env = &env;
            let mut pane = Pane::new(id, project, cwd.clone(), size, &spawn, true);
            pane.title = Some(task.title.trim().into());
            pane.last_agent = Some(agent);
            pane.preset = Some(preset.id.clone());
            pane.active_profile = profile.as_ref().map(|p| p.id.clone());
            if pane.alive() {
                pane.type_command(if empty { interactive.clone() } else { assigned.clone() });
            }
            let state = if pane.alive() { "starting" } else { "failed" };
            self.panes.insert(id, pane);
            let mut worker = Worker::new(link.clone(), state);
            worker.empty = empty;
            if verify_tier && !task.prompt.trim().is_empty() && state == "starting" {
                worker.initial = Some(FirstPrompt { text: task.prompt, deadline: Instant::now() + Duration::from_secs(20), parent_generation });
            }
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
            r#""/My Tools/claude" --debug --model sonnet --effort high"#);
        assert!(b.validate(1, 6).is_err());
        b.tasks[2].prompt.clear();
        assert!(b.validate(1, 0).is_ok());
        b.tasks[2].title.clear();
        assert!(b.validate(1, 0).is_err());
        for model in ["a;echo", "--help", "$(id)", "a b", "x\ny", ""] {
            let mut b = batch();
            b.model = Some(model.into());
            assert!(b.validate(1, 0).and_then(|link| validate_options(&link)).is_err());
        }
        let mut b = batch();
        b.provider = "custom".into();
        assert!(b.validate(1, 0).is_err());
        b = batch();
        b.provider = "devin".into();
        assert!(validate_options(&b.validate(1, 0).unwrap()).is_err());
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
