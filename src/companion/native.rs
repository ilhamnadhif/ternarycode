//! Paired devices receive only visible conversation content. Do not serialize
//! ChatSession wholesale: it also holds drafts, local paths and driver internals.
use crate::{app::App, chat::ChatSession, i18n::{t, tf}, profiles::redact_secrets};
use serde_json::{Value, json};
use tc_chat::{ChatItem, PlanStepStatus, ToolStatus, TurnState};
use tc_core::PaneId;

mod queue;
pub use queue::QueueRequest;

#[derive(Clone, Debug, serde::Deserialize)]
pub struct ProviderRequest {
    pane: PaneId,
    thread: String,
    select: ProviderSelection,
}

#[derive(Clone, Debug, serde::Deserialize)]
struct ProviderSelection {
    provider: tc_core::agent::AgentKind,
    profile: Option<String>,
    model: Option<String>,
    version: u64,
}

pub(super) fn clipped(text: &str, limit: usize, secrets: &[String]) -> String {
    let clean = redact_secrets(text, secrets);
    if clean.len() <= limit { return clean; }
    let end = clean.floor_char_boundary(limit);
    format!("{}…", &clean[..end])
}

// Only send display fields. Bound the combined detail payload independently of
// transcript pagination, keeping the task list available even for large teams.
pub(crate) fn agent_rows(tasks: Vec<crate::inline_agents::Task>, secrets: &[String]) -> Value {
    let mut budget = 96 * 1024usize;
    let parents = tasks.iter().filter_map(|task| task.parent_key.clone()).collect::<std::collections::HashSet<_>>();
    // A long history must not crowd out the current turn. Allocate detail to
    // active agents first, then recent history, preserving the timeline order.
    let mut rows = vec![Value::Null; tasks.len()];
    let mut priority: Vec<_> = tasks.into_iter().enumerate().rev().collect();
    priority.sort_by_key(|(_, task)| !task.in_progress());
    for (index, mut task) in priority {
        for value in [&mut task.title, &mut task.model, &mut task.brief, &mut task.question,
            &mut task.answer, &mut task.report, &mut task.response].into_iter()
            .chain(task.history.iter_mut().map(|(_, text)| text))
            .chain(task.activity.iter_mut().map(|s| &mut s.label)) {
            *value = clipped(value, 16000, secrets);
        }
        let mut row = json!(&task);
        row.as_object_mut().unwrap().remove("position");
        row["label"] = json!(task.label());
        row["kind"] = json!(task.kind());
        if task.state == "unconfirmed" {
            row["visibility"] = json!(t("Connection lost. Background work may still be running."));
        } else if task.workflow && !parents.contains(&task.key) {
            row["visibility"] = json!(t("Only the workflow was reported. Individual agents may not be visible."));
        }
        if let Some(tokens) = task.tokens {
            row["usage"] = json!(tf("Reported tokens · {}", &[&tokens.to_string()]));
        }
        if let Some(ws) = &task.workspace {
            row["workspace"] = json!(ws.label);
            if let Some(branch) = &ws.branch { row["branch"] = json!(clipped(branch, 160, secrets)); }
        }
        row["tone"] = json!(if task.failed() { "error" } else if task.finished() { "done" }
            else if task.active() { "live" } else if matches!(task.state.as_str(), "asking_parent" | "needs_input") {
                "waiting"
            } else { "quiet" });
        let size = row.to_string().len();
        if size > budget {
            row["activity"] = json!([]);
            row["history"] = json!([]);
            row["response"] = json!("");
            row["brief"] = json!("");
            row["report"] = json!(clipped(&task.report, 240, secrets));
            row["partial"] = json!(true);
        } else {
            budget -= size;
        }
        rows[index] = row;
    }
    Value::Array(rows)
}

// A newly connected driver may reuse request IDs from a previous account.
pub(crate) fn approval_id(generation: u64, request: &str) -> String {
    format!("chat-app-{generation}-{request}")
}

pub(crate) fn question_id(generation: u64, request: &str, step: usize) -> String {
    format!("chat-q-{generation}-{request}-{step}")
}

// A revision changes on local edits as well as remote writes, including a send
// which starts and ends empty. A slow upload must also conflict if the user
// switched conversations while both composers were empty.
#[derive(Default)]
pub struct DraftVersion(parking_lot::Mutex<(u64, String, String)>);

impl DraftVersion {
    pub fn changed(&self, c: &ChatSession) -> bool {
        let last = self.0.lock();
        last.0 != 0 && last.1 != c.composer_text
    }

    fn observe(&self, text: &str, thread: String, force: bool) -> u64 {
        let (revision, previous, session) = &mut *self.0.lock();
        if force || *revision == 0 || previous != text || *session != thread {
            *revision = (*revision + 1).max(chrono::Utc::now().timestamp_micros() as u64);
            text.clone_into(previous);
            *session = thread;
        }
        *revision
    }
}

fn shareable(text: &str, secrets: &[String]) -> bool {
    // Preserve trailing line breaks. The transcript redactor normalizes line endings.
    text.len() <= 48 * 1024 && redact_secrets(text, secrets) == text.strip_suffix('\n').unwrap_or(text)
}

fn draft(c: &ChatSession, secrets: &[String], force: bool) -> Value {
    if c.queue_edit.is_some() { return Value::Null; }
    let text = &c.composer_text;
    let revision = c.remote_draft.observe(text, thread_id(c), force);
    // Never send a clipped or redacted value back as an editable replacement.
    if !shareable(text, secrets) {
        return Value::Null;
    }
    json!({"version":revision,"text":text,"local_files":c.attachments.len()})
}

#[derive(Clone, Debug)]
pub enum Query {
    QueueImage(usize, String),
    Before(u64),
    Message(u64),
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct Page {
    pub items: Vec<Value>,
    pub older: bool,
    #[serde(skip)]
    pub images: std::collections::HashMap<String, std::path::PathBuf>,
}

fn handle(value: impl std::hash::Hash) -> String {
    use std::hash::{BuildHasher, RandomState};
    static IDS: std::sync::LazyLock<RandomState> = std::sync::LazyLock::new(RandomState::new);
    format!("{:016x}", IDS.hash_one(value))
}

fn thread_id(chat: &ChatSession) -> String {
    handle((chat.driver_gen, chat.remote_session_key()))
}

// Cursor IDs belong to one native session. Reject stale requests when the pane
// switches sessions or is cleared while the phone is reading a previous page.
pub(crate) fn read(chat: &ChatSession, secrets: &[String], thread: &str, query: Query) -> Option<Page> {
    if thread != thread_id(chat) { return None; }
    let id = match &query {
        Query::QueueImage(i, key) => return queue::images(chat, secrets, *i, key),
        Query::Before(id) | Query::Message(id) => *id,
    };
    let cursor = chat.items.iter().rposition(|item| item.id() == id)?;
    let slice = if matches!(query, Query::Before(_)) { &chat.items[..cursor] } else { &chat.items[cursor..=cursor] };
    Some(page(slice, secrets, 96 * 1024))
}

fn page(items: &[ChatItem], secrets: &[String], budget: usize) -> Page {
    let mut messages = Vec::new();
    let mut images = std::collections::HashMap::new();
    let mut remaining = budget;
    let mut older = false;
    for item in items.iter().rev() {
        if matches!(item, ChatItem::Thinking { .. }) { continue; }
        if messages.len() >= 60 || remaining < 128 { older = true; break; }
        let clean = |text: &str| clipped(text, budget, secrets);
        let mut row = match item {
            ChatItem::Thinking { .. } => continue,
            ChatItem::User { text, attachments, .. } | ChatItem::Steer { text, attachments, .. } => json!({
                "role":"user", "text":clean(text),
                "files":attachments.iter().take(16).map(|f| clipped(&f.display_name, 180, secrets)).collect::<Vec<_>>()
            }),
            ChatItem::Assistant { text, metrics, done, .. } => {
                // A long reply can finish with the only link to a generated file.
                // Keep the live stream small, but use the same link list as the
                // authenticated, single-message download route.
                let mut body = clipped(text, 96 * 1024, secrets);
                let outputs = super::files::links(&body);
                let partial = body.len() > budget && budget < 96 * 1024;
                if partial {
                    body.truncate(body.floor_char_boundary(budget));
                    body.push('…');
                }
                json!({
                    "role":"assistant", "text":body, "done":done, "tokens":metrics.as_ref().map(|m| m.total_tokens),
                    "outputs":outputs, "expandable":partial && *done,
                    "ms":metrics.as_ref().and_then(|m| m.duration_ms),
                    "model":metrics.as_ref().and_then(|m| m.model_label.as_deref())
                })
            }
            ChatItem::ToolCall { title, target, status, diff, .. } => json!({
                "diff":diff.as_deref().map(|d| clipped(d, 4096, secrets)),
                "role":"tool", "text":clipped(title, 160, secrets), "target":clipped(target, 360, secrets),
                "state":match status { ToolStatus::Running=>"running", ToolStatus::Done=>"done", ToolStatus::Error=>"failed" }
            }),
            ChatItem::SystemNote { text, is_error, .. } => json!({"role":if *is_error {"error"} else {"note"}, "text":clean(text)}),
            ChatItem::ResolvedTrace { label, ok, .. } => json!({"role":"tool","text":clean(label),"state":if *ok {"done"} else {"failed"}}),
            ChatItem::UsageCard { title, subtitle, .. } => json!({"role":"note", "text":clean(&format!("{title} · {subtitle}"))}),
        };
        row["id"] = json!(item.id());
        // Only visible images and managed uploads get a process-local handle. Never publish a
        // path, include draft images, or put image bytes in the live event stream.
        if let ChatItem::User { attachments, .. } | ChatItem::Steer { attachments, .. } = item {
            for (i, file) in attachments.iter().take(16).enumerate() {
                let kind = if file.is_image { "images" }
                    else if super::files::uploaded(&file.path, &file.display_name) { "uploads" }
                    else { continue };
                let id = handle(&file.path);
                images.insert(id.clone(), file.path.clone());
                row[kind][i.to_string()] = json!(id);
            }
        }
        // Push a boundary message to the next page instead of silently cutting it in half.
        let cost = row.to_string().len();
        if !messages.is_empty() && cost > remaining { older = true; break; }
        remaining = remaining.saturating_sub(cost);
        messages.push(row);
    }
    messages.reverse();
    Page { items: messages, older, images }
}

// Bind a paired device's Resume action to the same session and queue head
// it saw. Never expose attachment paths or use the clipped label as an ID.
fn resume_token(chat: &ChatSession) -> Option<String> {
    if chat.turn_state != TurnState::Idle || chat.pending_approval.is_some() || chat.queue_edit.is_some() || chat.steering_row().is_some() { return None; }
    let first = chat.queued_prompts.front()?;
    let paths: Vec<_> = first.attachments.iter().map(|file| &file.path).collect();
    Some(handle((thread_id(chat), chat.queued_prompts.len(), &first.text, paths)))
}
fn queue_key(c: &ChatSession, index: usize) -> Option<String> {
    let q = c.queued_prompts.get(index)?;
    let paths: Vec<_> = q.attachments.iter().map(|f| &f.path).collect();
    Some(handle((thread_id(c), c.queued_prompts.len(), index, &q.text, paths)))
}
pub(crate) fn snapshot(chat: &ChatSession, secrets: &[String], writable: bool) -> Value {
    let messages = page(&chat.items, secrets, 24 * 1024);
    let plan: Vec<_> = chat.plan.iter().take(40).map(|step| json!({
        "label":clipped(&step.label, 320, secrets),
        "status":match step.status {
            PlanStepStatus::Completed=>"done", PlanStepStatus::InProgress=>"running",
            PlanStepStatus::Pending=>"pending", PlanStepStatus::Failed=>"failed", PlanStepStatus::Skipped=>"skipped"
        }
    })).collect();
    let modes: Vec<_> = chat.modes.iter().filter(|m| matches!(m.id.as_str(), "plan" | "default" | "on-request" | "untrusted")
        || tc_chat::is_bypass_mode(chat.agent, Some(&m.id))).map(|m| json!({
            "id":m.id, "label":m.label, "bypass":tc_chat::is_bypass_mode(chat.agent, Some(&m.id))
        })).collect();
    let queue: Vec<_> = chat.queued_prompts.iter().take(10).map(|q| clipped(&q.text, 256, secrets)).collect();
    json!({
        "queue_rows":writable.then(|| queue::page(chat, secrets, 0)),
        "steer_turn":writable.then(|| queue::turn_key(chat)),
        "steer_files":writable, "steer_images":writable && chat.capabilities.supports_images,
        "queue_keys":(0..queue.len()).map(|i| queue_key(chat,i)).collect::<Vec<_>>(),
        "draft":writable.then(|| draft(chat, secrets, false)), "provider_picker":writable,
        "driver":chat.driver_gen, "context":{
            "used":chat.context_usage.used_tokens, "window":chat.context_usage.window_tokens,
            "total":chat.context_usage.session_total_tokens, "input":chat.context_usage.session_input_tokens,
            "output":chat.context_usage.session_output_tokens, "cached":chat.context_usage.session_cached_tokens,
            "cost":chat.context_usage.session_cost_usd.map(tc_chat::format_cost_usd),
            "protocol":chat.capabilities.protocol_label,
        }, "has_turns":chat.has_turns,
        "editable_queue":chat.queued_prompts.iter().take(10)
            .map(|q| chat.queue_edit.is_none() && chat.steering_row().is_none() && q.attachments.is_empty() && q.text.len()<=256 && shareable(&q.text,secrets)).collect::<Vec<_>>(),
        "commands":chat.commands, "queue":queue, "bypass":tc_chat::is_bypass_mode(chat.agent, chat.mode.as_deref()),
        "steer":chat.attachments.is_empty() && chat.steer_unavailable().is_none(),
        "queue_paused":chat.queue_is_paused(),
        "resume_queue":if writable { resume_token(chat) } else { None },
        "items":messages.items, "older":messages.older, "thread":thread_id(chat),
        "model":chat.model, "model_label":chat.current_model_label(),
        "effort":chat.effort, "mode":chat.mode, "mode_label":chat.current_mode_label(),
        "models":chat.models, "efforts":chat.efforts, "modes":modes,
        "ready":chat.driver_ready && chat.turn_state == TurnState::Idle,
        "queued":chat.queued_prompts.len(), "plan":plan,
        "proposal":chat.proposed_plan.as_ref().map(|s| clipped(s, 8192, secrets)),
        "can_implement":chat.plan_execution_mode().is_some() && chat.proposed_plan.as_ref().is_none_or(|s| s.len() <= 8192)
            && chat.plan.len() <= 40 && chat.plan.iter().all(|s| s.label.len() <= 320)
            && { let text = chat.plan_text(); redact_secrets(&text, secrets) == text },
        "error":chat.last_error.as_ref().map(|s| clipped(s, 1024, secrets)),
    })
}

impl ProviderSelection {
    fn valid_target(&self) -> bool {
        tc_chat::interactive(self.provider)
            && crate::profiles::supports_profile(self.provider) == self.profile.is_some()
            && self.profile.as_ref().is_none_or(|id| !id.is_empty())
            && self.model.as_ref().is_none_or(|id| self.profile.is_some() && !id.is_empty())
    }
}

impl App {
    // Browsing uses the profile catalogs already in the snapshot. A selection
    // is rechecked on the UI thread before the original driver is stopped.
    pub(crate) fn companion_chat_providers(&mut self, ctx: &eframe::egui::Context, request: ProviderRequest) -> Value {
        let ProviderRequest { pane, thread, select: pick } = request;
        let changed = json!({"error":t("Session changed. Reopen the model picker.")});
        let Some(source) = self.panes.get(&pane) else { return changed };
        let Some(chat) = self.chats.get(&pane) else { return changed };
        if self.team.read_only(pane) || self.team.inline(pane) || !source.is_companion_active()
            || source.mode != tc_core::model::PaneMode::Chat || thread_id(chat) != thread
            || chat.turn_state != TurnState::Idle || (!chat.driver_ready && source.rate_limit.is_none())
            || !pick.valid_target()
            || draft(chat, &self.known_profile_secrets(), false)["version"].as_u64() != Some(pick.version)
        {
            return changed;
        }
        let profiles = self.effective_profiles();
        if chat.agent == pick.provider && self.resolved_pane_profile_id(source, chat.agent, &profiles) == pick.profile {
            return changed;
        }
        if let Some((program, _)) = self.missing_agent(&self.preset_for_agent(pick.provider)) {
            return json!({"error":tf("Install {} from Run agent first.", &[&program])});
        }
        if let Some(id) = &pick.profile {
            let Some(profile) = profiles.iter().find(|pr| pr.agent == pick.provider && pr.id == *id && pr.enabled)
                else { return changed };
            if self.profiles_rt.get(id).is_some_and(|rt| !rt.is_ready(profile, std::time::Instant::now()))
                || !self.launch_account_available(pick.provider, Some(id)) { return changed; }
            if let Some(model) = &pick.model
                && !self.chat_catalog_for_profile(pick.provider, id).is_some_and(|c| c.models.iter().any(|m| &m.id == model))
            {
                return json!({"error":t("Model unavailable for this account")});
            }
            self.switch_pane_profile_and_resume(ctx, pane, id, false);
        } else {
            self.switch_cli_chat(ctx, pane, pick.provider);
        }
        let Some(target) = self.chats.get(&pane) else { return changed };
        if target.agent != pick.provider || self.panes.get(&pane)
            .and_then(|p| self.resolved_pane_profile_id(p, target.agent, &profiles)) != pick.profile
        {
            return json!({"error":t("Could not switch account. Check the desktop session.")});
        }
        if let Some(model) = pick.model {
            if !target.models.iter().any(|m| m.id == model) {
                return json!({"error":t("Model unavailable for this account")});
            }
            self.chat_select_model(pane, model);
        }
        self.push_companion_now();
        json!({"ok":true})
    }

    pub(crate) fn edit_companion_draft(&mut self, pane: PaneId, version: u64, text: String,
        operation: &str, files: Vec<tc_chat::ChatAttachment>, turn: Option<&str>) -> Value
    {
        let unavailable = json!({"error":"Draft unavailable. Check the desktop composer."});
        if self.team.read_only(pane) { return unavailable; }
        if !self.chats.contains_key(&pane) || self.pane_mode(pane) != tc_core::model::PaneMode::Chat { return unavailable; }
        if operation == "files" {
            let Some(p) = self.panes.get(&pane) else { return unavailable };
            let (id, root) = (p.project, p.cwd.clone());
            self.want_project_files(id);
            let query = text.to_lowercase();
            let paths: Vec<_> = self.project_files.get(&id).into_iter().flatten()
                .filter_map(|f| f.strip_prefix(&root).ok().or_else(|| f.is_relative().then_some(f)))
                .filter(|f| !f.components().any(|x| x.as_os_str().to_string_lossy().starts_with('.')))
                .map(|f| f.to_string_lossy().into_owned())
                .filter(|s| s.to_lowercase().contains(&query)).take(40).collect();
            return json!({"files":paths, "loading":!self.project_files.contains_key(&id)});
        }
        let secrets = self.known_profile_secrets();
        let Some(c) = self.chats.get_mut(&pane) else { return unavailable };
        let current = draft(c, &secrets, false);
        if current.is_null() || !shareable(&text, &secrets) {
            return unavailable;
        }
        if current["version"] != version {
            return json!({"conflict":current});
        }
        match operation {
            "edit-queue" if c.queue_edit.is_none() && c.steering_row().is_none() => {
                let Ok((index, expected)) = serde_json::from_str::<(usize, String)>(&text) else { return unavailable };
                let Some(q) = c.queued_prompts.get(index) else { return unavailable };
                if !q.attachments.is_empty() || expected != q.text || !c.attachments.is_empty() { return unavailable; }
                let mut q = c.queued_prompts.remove(index).unwrap();
                std::mem::swap(&mut q.text, &mut c.composer_text);
                if !q.text.is_empty() {
                    // The displaced composer draft has never been submitted.
                    c.queue_mode = crate::chat::QueueMode::NeedsResume;
                    c.queued_prompts.insert(index, q);
                }
            }
            "edit" => {
                c.composer_text = text;
                c.history_cursor = None;
                c.ac_selected = 0;
            }
            "send" if files.is_empty() && c.attachments.is_empty() && !c.turn_state.is_busy()
                && matches!(text.trim(), "/compact" | "/status" | "/usage" | "/quota" | "/help" | "/plan" | "/review") =>
                self.chat_send_prompt(pane, text),
            "send" if !text.trim().is_empty() || !files.is_empty() => {
                if !c.attachments.is_empty() {
                    return json!({"error":"Send or remove local attachments on desktop first."});
                }
                let prompt = crate::chat::QueuedPrompt { text, attachments: files };
                if c.should_queue() {
                    c.queued_prompts.push_back(prompt);
                } else if !self.dispatch_detached_prompt(pane, prompt) {
                    return json!({"error":"Could not start turn. Your draft was kept."});
                }
                self.chats.get_mut(&pane).unwrap().composer_text.clear();
            }
            "steer" if c.attachments.is_empty() && turn.is_none_or(|key| key == queue::turn_key(c)) => {
                if let Some(reason) = c.steer_prompt_blocker(&text, &files) {
                    return json!({"error":reason});
                }
                c.attachments = files;
                if !self.chat_steer(pane, text) {
                    self.chats.get_mut(&pane).unwrap().attachments.clear();
                    return unavailable;
                }
            }
            _ => return json!({"error":"This action is no longer available."}),
        }
        let result = draft(&self.chats[&pane], &secrets, true);
        self.mark_dirty();
        self.push_companion_now();
        json!({"draft":result})
    }

    pub(crate) fn companion_chat_action(&mut self, pane: PaneId, action: &str, value: String) {
        if self.team.read_only(pane) { return; }
        let Some(c) = self.chats.get(&pane) else { return };
        if action == "unqueue" && c.queue_edit.is_none() && c.steering_row().is_none() {
            if let Ok((index, text)) = serde_json::from_str::<(usize, String)>(&value)
                && queue_key(c, index).as_ref() == Some(&text)
            {
                self.chats.get_mut(&pane).unwrap().queued_prompts.remove(index);
                self.mark_dirty();
                self.push_companion_now();
            }
            return;
        }
        if c.turn_state != TurnState::Idle { return; }
        match action {
            "resume-queue" if resume_token(c).as_ref() == Some(&value)
                && self.pane_mode(pane) == tc_core::model::PaneMode::Chat => self.resume_chat_queue(pane),
            "configure" if c.driver_ready => {
                type Selection = (u64, Option<String>, String, Option<String>);
                let Ok((generation, profile, model, effort)) = serde_json::from_str::<Selection>(&value) else { return };
                if generation != c.driver_gen || self.panes.get(&pane).and_then(|p| self.resolved_pane_profile_id(p, c.agent, &self.effective_profiles())) != profile
                    || !c.models.iter().any(|m| m.id == model && effort.as_ref().is_none_or(|e| m.efforts.contains(e))) { return; }
                self.chat_select_model(pane, model);
                if let Some(effort) = effort { self.chat_select_effort(pane, effort); }
            }
            "confirm-bypass" if c.driver_ready => {
                let Ok((generation, mode)) = serde_json::from_str::<(u64, String)>(&value) else { return };
                if generation != c.driver_gen || !tc_chat::is_bypass_mode(c.agent, Some(&mode))
                    || !c.modes.iter().any(|m| m.id == mode) { return; }
                self.chat_select_mode(pane, mode);
            }
            "branch" if self.can_branch_chat(pane) => self.actions.push(crate::actions::Action::ChatBranch(pane)),
            "retry" if c.last_error.is_some() => self.chat_retry_last(pane),
            "implement" if c.plan_execution_mode().is_some() && c.plan_text() == value => self.chat_approve_plan(pane),
            "model" if c.driver_ready && c.models.iter().any(|m| m.id == value) => self.chat_select_model(pane, value),
            "effort" if c.driver_ready && c.efforts.contains(&value) => self.chat_select_effort(pane, value),
            "mode" if c.driver_ready && matches!(value.as_str(), "plan" | "on-request" | "default" | "untrusted")
                && c.modes.iter().any(|m| m.id == value) => self.chat_select_mode(pane, value),
            _ => return,
        }
        self.push_companion_now();
    }

    // The prompt can change between HTTP validation and dispatch to the UI thread.
    pub(crate) fn companion_answer_chat(&mut self, pane: PaneId, id: &str, option: Option<usize>,
        text: Option<String>, checked: Option<Vec<usize>>, cancel: bool)
    {
        use tc_chat::ApprovalDecision::{AllowOnce, AllowSession, Deny};
        if self.team.read_only(pane) || self.team.inline(pane) { return; }
        let Some(c) = self.chats.get_mut(&pane) else { return };
        if let Some(app) = &c.pending_approval {
            if id != approval_id(c.driver_gen, &app.request_id) { return; }
            let session = app.options.iter().any(|o| o.decision == AllowSession);
            let decision = match (cancel, option) {
                (true, _) => Deny,
                (_, Some(0)) => AllowOnce,
                (_, Some(1)) if session => AllowSession,
                (_, Some(1)) if !session => Deny,
                (_, Some(2)) if session => Deny,
                _ => return,
            };
            let opt = app.options.iter().find(|o| o.decision == decision).map(|o| o.id.clone());
            let request = app.request_id.clone();
            self.chat_resolve_approval(pane, request, decision, opt);
            return;
        }
        if cancel {
            if c.active_question_id().as_deref() == Some(id) {
                self.chat_dismiss_question(pane);
            }
            return;
        }
        self.answer_chat_step(pane, id, option, text, checked);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tc_core::agent::AgentKind;

    #[test]
    fn active_agent_keeps_detail_when_history_exceeds_the_companion_budget() {
        let tasks = (0..10).map(|i| serde_json::from_value(json!({
            "key":format!("worker-{i}"), "provider":"codex", "native":false,
            "title":"Check", "model":"", "brief":"", "question":"", "answer":"",
            "report":"a".repeat(15000), "activity":[], "state":if i == 8 {"working"} else {"completed"}
        })).unwrap()).collect();
        let rows = agent_rows(tasks, &[]);
        assert_eq!(rows[0]["partial"], true);
        assert_eq!(rows[8]["key"], "worker-8");
        assert_eq!(rows[8]["tone"], "live");
        assert_eq!(rows[8]["report"].as_str().unwrap().len(), 15000);
        assert_eq!(rows[9]["report"].as_str().unwrap().len(), 15000);
    }

    #[test]
    fn first_provider_id_keeps_the_phone_thread_until_a_real_switch() {
        let mut chat = ChatSession::new(AgentKind::Codex, None, None);
        let initial = thread_id(&chat);
        let empty = draft(&chat, &[], false);
        for _ in 0..2 {
            chat.apply_event(tc_chat::ChatEvent::SessionId("first".into()));
            assert_eq!(thread_id(&chat), initial);
            assert_eq!(draft(&chat, &[], false), empty);
        }
        chat.apply_event(tc_chat::ChatEvent::SessionId("other".into()));
        let switched = thread_id(&chat);
        assert_ne!(switched, initial);
        assert_ne!(draft(&chat, &[], false), empty);
        chat.driver_gen += 1;
        assert_ne!(thread_id(&chat), switched);
    }

    #[test]
    fn context_usage_separates_current_window_from_session_totals() {
        let mut chat = ChatSession::new(AgentKind::Codex, None, None);
        assert!(snapshot(&chat, &[], true)["context"]["cost"].is_null());
        let usage = &mut chat.context_usage;
        usage.used_tokens = 12;
        usage.window_tokens = 50;
        usage.session_input_tokens = 120;
        usage.session_cached_tokens = 80;
        usage.session_output_tokens = 9;
        usage.session_total_tokens = 129;
        usage.session_cost_usd = Some(0.012);
        assert_eq!(snapshot(&chat, &[], true)["context"], json!({
            "used":12, "window":50, "input":120, "cached":80, "output":9, "total":129,
            "cost":"$0.012", "protocol":chat.capabilities.protocol_label
        }));
    }

    #[test]
    fn provider_selection_requires_a_matching_login_type_and_a_writable_chat() {
        let mut pick = ProviderSelection { provider:AgentKind::Claude, profile:Some("work".into()),
            model:Some("sonnet".into()), version:12 };
        assert!(pick.valid_target());
        pick.profile = None;
        assert!(!pick.valid_target());
        pick.provider = AgentKind::OpenCode;
        assert!(!pick.valid_target());
        pick.model = None;
        assert!(pick.valid_target());
        pick.provider = AgentKind::Custom;
        assert!(!pick.valid_target());
        pick.provider = AgentKind::Copilot;
        pick.profile = Some("work".into());
        assert!(!pick.valid_target());
        let chat = ChatSession::new(AgentKind::Codex, None, None);
        assert_eq!(snapshot(&chat, &[], false)["provider_picker"], false);
        assert_eq!(snapshot(&chat, &[], true)["provider_picker"], true);
    }

    #[test]
    fn paired_resume_rejects_stale_or_busy_queue_heads() {
        let mut c = ChatSession::new(AgentKind::Codex, None, None);
        c.turn_state = TurnState::Idle;
        c.queued_prompts.push_back(crate::chat::QueuedPrompt { text: "one".into(), attachments: vec![] });
        let old = resume_token(&c).unwrap();
        assert!(snapshot(&c, &[], false)["resume_queue"].is_null());
        c.queued_prompts[0].text = "two".into();
        assert_ne!(resume_token(&c).unwrap(), old);
        assert!(c.begin_queue_edit(0));
        assert!(resume_token(&c).is_none());
        assert!(c.finish_queue_edit(false));
        c.turn_state = TurnState::Running;
        assert!(resume_token(&c).is_none());
    }

    #[test]
    fn snapshot_excludes_private_content_and_redacts_visible_text() {
        let mut chat = ChatSession::new(AgentKind::Codex, None, None);
        chat.composer_text = "private draft".into();
        chat.items.push(ChatItem::Thinking {
            id: 1, text: "private reasoning".into(), done: true, duration_ms: None,
        });
        chat.items.push(ChatItem::User {
            id: 2, text: "Hello secret-value".into(), attachments: vec![],
        });
        let snapshot = snapshot(&chat, &["secret-value".into()], false);
        assert_eq!(snapshot["items"].as_array().unwrap().len(), 1);
        assert_eq!(snapshot["items"][0]["text"], "Hello [REDACTED]");
        assert!(!snapshot.to_string().contains("private"));
        assert_eq!(clipped("hello 🌙", 8, &[]), "hello …");
    }

    #[test]
    fn history_pages_reach_the_oldest_visible_item_without_repeating_or_exposing_private_data() {
        let mut c = ChatSession::new(AgentKind::Codex, None, None);
        let file = tc_chat::ChatAttachment::from_path("private/sent.png".into());
        c.attachments.push(tc_chat::ChatAttachment::from_path("private/draft.png".into()));
        c.items.push(ChatItem::User { id:1, text:"secret-value".into(), attachments:vec![file] });
        for id in 2..=145 {
            if id % 10 == 0 {
                c.items.push(ChatItem::Thinking { id, text:"private".into(), done:true, duration_ms:None });
            } else {
                c.items.push(ChatItem::User { id, text:format!("Message {id}"), attachments:vec![] });
            }
        }
        let secrets = ["secret-value".into()];
        let snap = snapshot(&c, &secrets, true);
        let thread = snap["thread"].as_str().unwrap();
        assert_eq!(snap["older"], true);
        let mut items = snap["items"].as_array().unwrap().clone();
        assert_eq!(items.len(), 60);
        loop {
            let cursor = items[0]["id"].as_u64().unwrap();
            let page = read(&c, &secrets, thread, Query::Before(cursor)).unwrap();
            assert!(!json!(page).to_string().contains("private"));
            items.splice(0..0, page.items);
            if !page.older { break; }
        }
        assert_eq!(items.iter().map(|m| m["id"].as_u64().unwrap()).collect::<Vec<_>>(),
            (1..=145).filter(|i| i%10 != 0).collect::<Vec<_>>());
        assert_eq!(items[0]["text"], "[REDACTED]");
        let image = read(&c, &secrets, thread, Query::Message(1)).unwrap();
        let id = items[0]["images"]["0"].as_str().unwrap();
        assert_eq!(image.images[id], std::path::Path::new("private/sent.png"));
        assert!(read(&c, &secrets, thread, Query::Before(404)).is_none());
        c.session_id = Some("other".into());
        assert!(read(&c, &secrets, thread, Query::Message(1)).is_none());
    }

    #[test]
    fn long_reply_publishes_the_same_files_as_the_download_route() {
        let mut c = ChatSession::new(AgentKind::Codex, None, None);
        c.items.push(ChatItem::Assistant { id:7, done:true, metrics:None,
            text:format!("{} secret-value [Report](reports/final.pdf)", "海".repeat(10_000)) });
        let secrets = ["secret-value".into()];
        let tail = page(&c.items, &secrets, 24 * 1024);
        let detail = read(&c, &secrets, &thread_id(&c), Query::Message(7)).unwrap();
        assert_eq!(tail.items[0]["expandable"], true);
        assert_eq!(tail.items[0]["outputs"][0]["name"], "final.pdf");
        assert_eq!(tail.items[0]["outputs"], detail.items[0]["outputs"]);
        assert!(!detail.items[0].to_string().contains("secret-value"));
        assert!(detail.items[0]["text"].as_str().unwrap().contains("[Report]"));
    }

    #[test]
    fn page_boundary_preserves_the_whole_previous_message() {
        let items = vec![
            ChatItem::User { id:1, text:"a".repeat(18_000), attachments:vec![] },
            ChatItem::User { id:2, text:"b".repeat(12_000), attachments:vec![] },
        ];
        let latest = page(&items, &[], 24*1024);
        assert!(latest.older);
        assert_eq!(latest.items.len(), 1);
        assert_eq!(page(&items[..1], &[], 96*1024).items[0]["text"].as_str().unwrap().len(), 18_000);
    }

    #[test]
    fn editable_draft_tracks_both_writers_and_rejects_stale_empty_revisions() {
        let mut c = ChatSession::new(AgentKind::Codex, None, None);
        let initial = draft(&c, &[], false);
        c.composer_text = "📲 draft secret-value\n\n".into();
        let edited = snapshot(&c, &[], true);
        assert!(!shareable("API_KEY=sensitive\n", &[]));
        assert_eq!(edited["draft"]["text"], c.composer_text);
        assert_eq!(edited["draft"], draft(&c, &[], false));
        assert!(draft(&c, &["secret-value".into()], false).is_null());
        c.composer_text.clear();
        assert!(c.remote_draft.changed(&c));
        let empty = draft(&c, &[], false);
        assert_ne!(initial, empty);
        assert_ne!(empty, draft(&c, &[], true));
    }

    #[test]
    fn remote_answers_are_scoped_to_driver_and_question_step() {
        assert_ne!(approval_id(1, "7"), approval_id(2, "7"));
        assert_ne!(question_id(1, "7", 0), question_id(2, "7", 0));
        assert_ne!(question_id(2, "7", 0), question_id(2, "7", 1));
    }
}
