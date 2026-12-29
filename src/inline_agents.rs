//! One read-only view of delegated work, shared by native chat and Companion.
//! Never project the worker's draft, wire instructions, thinking, raw tool input or session ID.
use crate::{app::App, i18n::{t, tf}};
use serde::{Deserialize, Serialize};
use tc_chat::{ChatItem, ToolStatus};
use tc_core::{PaneId, agent::AgentKind};

#[derive(Default)]
pub(crate) struct AgentView {
    pub selected: Option<String>,
    pub open_child: Option<PaneId>,
    pub compare: Option<PaneId>,
    pub folded: std::collections::HashMap<Option<u64>, bool>,
    archived: Vec<Task>,
    pending: Vec<Note>,
}

// Desktop-only metadata. Do not serialize local paths into the transcript or Companion.
#[derive(Clone)]
pub(crate) struct WorkspaceInfo {
    pub label: &'static str,
    pub branch: Option<String>,
    pub context: String,
    pub path: std::path::PathBuf,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Task {
    #[serde(skip)]
    pub workspace: Option<WorkspaceInfo>,
    pub anchor: Option<u64>,
    pub key: String,
    #[serde(skip)]
    pub child: Option<PaneId>,
    #[serde(skip)]
    pub details: Vec<String>,
    #[serde(skip)]
    pub dependencies: Vec<PaneId>,
    pub title: String,
    #[serde(rename = "provider")]
    pub agent: AgentKind,
    pub native: bool,
    #[serde(default)]
    pub workflow: bool,
    #[serde(default)]
    pub parent_key: Option<String>,
    #[serde(default)]
    pub depth: Option<u8>,
    #[serde(default)]
    pub tokens: Option<u64>,
    pub model: String,
    #[serde(default)]
    position: Option<Position>,
    pub state: String,
    #[serde(default)]
    pub history: Vec<(bool, String)>,
    pub brief: String,
    #[serde(default)]
    pub response: String,
    pub question: String,
    pub answer: String,
    pub report: String,
    pub activity: Vec<Step>,
    pub seconds: Option<u64>,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Step {
    pub label: String,
    pub failed: bool,
    pub running: bool,
}

fn preview(value: &str, limit: usize, secrets: Option<&[String]>) -> String {
    // Scrub before truncation, including a secret straddling the display boundary.
    let clean = secrets.map(|keys| crate::profiles::redact_secrets(value, keys));
    let value = clean.as_deref().unwrap_or(value).trim();
    if value.len() <= limit { return value.to_owned(); }
    format!("{}…", &value[..value.floor_char_boundary(limit)])
}

fn visible_prompt(text: &str) -> &str {
    let text = text.trim();
    if text.starts_with("<conversation_handoff ") {
        return text.split_once("</conversation_handoff>").map_or("", |(_, prompt)| prompt.trim());
    }
    text
}

fn progress(items: &[ChatItem], secrets: Option<&[String]>) -> Vec<Step> {
    let clipped = |value: &str, limit| preview(value, limit, secrets);
    let mut rows: Vec<_> = items.iter().rev().take(100).filter_map(|item| {
        let (label, failed, running) = match item {
            ChatItem::ToolCall { title, target, status, .. } => (
                if title.trim() == target.trim() || target.trim().is_empty() { clipped(title, 180) }
                else { format!("{} {}", clipped(title, 100), clipped(target, 180)) },
                *status == ToolStatus::Error, *status == ToolStatus::Running),
            ChatItem::ResolvedTrace { label, ok, .. } => (clipped(label, 280), !ok, false),
            ChatItem::SystemNote { text, is_error: true, .. } => (clipped(text, 280), true, false),
            _ => return None,
        };
        Some(Step { label, failed, running })
    }).take(12).collect();
    rows.reverse();
    rows
}

impl Task {
    pub fn kind(&self) -> &'static str {
        if self.workflow { t("Workflow") } else if self.native { t("Subagent") } else { t("Delegated agent") }
    }

    pub fn finished(&self) -> bool { matches!(self.state.as_str(), "done" | "completed") }
    pub fn failed(&self) -> bool { matches!(self.state.as_str(), "failed" | "errored" | "blocked" | "rate_limited" | "interrupted" | "budget") }
    pub fn active(&self) -> bool { matches!(self.state.as_str(), "verifying" | "running" | "working" | "starting" | "pendingInit" | "switching" | "background") }
    pub fn in_progress(&self) -> bool {
        self.active() || matches!(self.state.as_str(), "asking_parent" | "needs_input" | "ready" | "queued" | "retrying" | "paused")
    }
    fn disconnected(&mut self) {
        if self.in_progress() {
            let uncertain = self.native && (self.workflow || self.state == "background");
            self.state = if uncertain { "unconfirmed" } else { "interrupted" }.into();
        }
        for step in &mut self.activity { step.running = false; }
    }

    pub fn label(&self) -> &'static str {
        match self.state.as_str() {
            "unconfirmed" => t("Status unknown"),
            "verifying" => t("Verifying"),
            "queued" => t("Queued"),
            "paused" => t("Paused"),
            "retrying" => t("Retrying"),
            "budget" => t("Budget reached"),
            "asking_parent" => t("Waiting for parent"),
            "done" | "completed" => t("Completed"),
            "running" | "working" => t("Running"),
            "blocked" => t("Blocked"),
            "failed" | "errored" => t("Failed"),
            "needs_input" => t("Needs input"),
            "ready" => t("Ready"),
            "starting" | "pendingInit" => t("Starting"),
            "rate_limited" => t("Rate limited"),
            "restored" => t("Restored"),
            "switching" => t("Switching account"),
            "unreported" => t("No report"),
            "background" => t("Background task"),
            "interrupted" => t("Interrupted"),
            "closed" | "shutdown" | "exited" => t("Closed"),
            _ => t("Unavailable"),
        }
    }
}

impl App {
    // Pre-timeline workspaces only saved the worker link. Restore placement
    // from a successful launch in this parent's log, never from title similarity.
    pub(crate) fn recover_delegations(&mut self, parent: PaneId, items: &[ChatItem], records: Vec<tc_chat::transcript::Delegation>) {
        let source = positions(items);
        let current = positions(&self.chats[&parent].items);
        let secrets = self.known_profile_secrets();
        for record in records {
            let id = record.id;
            if !self.team.inline(id) || self.team.link(id).is_none_or(|w| w.parent != parent)
                || !self.chats[&parent].agents.needs_position(id)
                || self.panes.get(&id).and_then(|p| p.title.as_deref()) != Some(record.title.as_str())
                || !self.team.restored_worker(id) { continue; }
            let Some((_, _, pos)) = source.iter().find(|(_, item, _)| *item == record.prompt_id) else { continue };
            let Some(mut live) = self.worker_task(id, Some(&secrets)) else { continue };
            if live.anchor.is_some() { continue; }
            let view = &mut self.chats.get_mut(&parent).unwrap().agents;
            let archived = view.archived.iter().position(|t| t.key == live.key);
            if let Some(i) = archived {
                live = view.archived.remove(i);
            }
            live.position = Some(pos.clone());
            live.anchor = current.iter().find(|p| &p.2 == pos).map(|p| p.1);
            if let Some(report) = record.report.filter(|s| !s.trim().is_empty())
                && (archived.is_none() || matches!(live.state.as_str(), "ready" | "restored"))
            {
                live.state = "done".into();
                live.report = preview(&report, 16000, Some(&secrets));
                self.team.hide_worker(id, Some(&live.report));
            }
            view.archived.push(live);
            self.mark_dirty();
        }
    }

    pub(crate) fn drop_inline_children(&mut self, parent: PaneId) {
        let children: Vec<_> = self.team.children(parent).filter(|&id| self.team.inline(id)).collect();
        for child in children { self.drop_pane(child); }
    }

    pub(crate) fn archive_inline(&mut self, child: PaneId) {
        if let Some(parent) = self.team.link(child).map(|l| l.parent)
            && let Some(mut row) = self.worker_task(child, Some(&self.known_profile_secrets()))
            && let Some(c) = self.chats.get_mut(&parent)
        {
            if let Some(saved) = c.agents.archived.iter().find(|t| t.key == row.key)
                && (matches!(row.state.as_str(), "ready" | "restored")
                    || (saved.finished() && self.team.restored_worker(child)))
            {
                return;
            }
            if !row.finished() && !row.failed() { row.state = "closed".into(); }
            c.agents.archived.retain(|t| t.key != row.key);
            if c.agents.archived.len() >= 64 { c.agents.archived.remove(0); }
            c.agents.archived.push(row);
        }
    }

    pub(crate) fn worker_workspace_info(&self, id: PaneId) -> Option<WorkspaceInfo> {
        let pane = self.panes.get(&id)?;
        let (tree, read_only, non_git) = self.team.worker_workspace(id)?;
        let (label, branch, mut context) = if let Some(wt) = tree {
            let branch = self.project(pane.project).and_then(|p| p.git.as_ref())
                .map(|git| &git.branch).filter(|s| !s.is_empty()).unwrap_or(&wt.branch);
            (t("Worktree"), Some(branch.clone()), crate::i18n::tf("From {} at {}", &[&wt.base, &wt.start.chars().take(8).collect::<String>()]))
        } else {
            (t("Shared"), None, if non_git { t("No Git repository") } else { t("Parent workspace") }.to_owned())
        };
        if read_only { context.push_str(&format!(" · {}", t("Read only"))); }
        else if tree.is_none() { context.push_str(&format!(" · {}", t("One writer at a time"))); }
        Some(WorkspaceInfo { label, branch, context, path: pane.cwd.clone() })
    }

    fn worker_task(&self, id: PaneId, secrets: Option<&[String]>) -> Option<Task> {
        let clipped = |value: &str, limit| preview(value, limit, secrets);
        let link = self.team.link(id)?;
        let c = self.chats.get(&id)?;
        let (question, answer) = self.team.exchange(id).unwrap_or_default();
        let state = if self.team.model_mismatch(id) { "blocked" }
            else if c.pending_question.is_some() || (!question.is_empty() && answer.is_none()) { "asking_parent" }
            else { self.team.state(id)? };
        let model = self.team.observed_model(id).or(c.model.as_deref()).or(link.model.as_deref());
        // Keep recent dialogue separate from tool activity. The report to the
        // parent can be a short summary, distinct from the full assistant reply.
        let mut history = Vec::new();
        let mut remaining = 32_000usize;
        for item in c.items.iter().rev() {
            let (parent, text) = match item {
                ChatItem::User { text, .. } => {
                    let prompt = visible_prompt(text);
                    (true, prompt.split_once("\n\nYou are a TernaryCode worker.")
                        .map_or(prompt, |(task, _)| task.trim_start_matches("Task: ")))
                }
                ChatItem::Assistant { text, .. } => (false, text.as_str()),
                _ => continue,
            };
            if text.trim().is_empty() { continue; }
            let value = clipped(text, remaining.min(if parent { 12000 } else { 16000 }));
            remaining = remaining.saturating_sub(value.len());
            history.push((parent, value));
            if remaining == 0 || history.len() == 24 { break; }
        }
        history.reverse();
        let start = history.iter().rposition(|(parent, _)| *parent).unwrap_or(0);
        let mut current = history.drain(start..).peekable();
        let brief = current.next_if(|(parent, _)| *parent).map(|v| v.1).unwrap_or_default();
        let response = current.map(|v| v.1).collect::<Vec<_>>().join("\n\n");
        let report = clipped(self.team.report(id).or(c.last_error.as_deref()).unwrap_or_default(), 16000);
        let mut details = self.team.job_details(id);
        if !c.subagents.is_empty() {
            details.push(tf("Nested tasks reported · {}. Check for provider background work.", &[&c.subagents.len().to_string()]));
        }
        Some(Task {
            workspace: self.worker_workspace_info(id),
            anchor: self.team.anchor(id),
            key: format!("worker-{id}"), native: false, workflow: false, parent_key: None, depth: None, tokens: None,
            child: Some(id), details, dependencies: self.team.dependencies(id),
            title: clipped(self.panes.get(&id)?.title.as_deref().unwrap_or(c.agent.label()), 180),
            agent: c.agent, position: None, state: state.into(),
            model: [model, c.effort.as_deref()].into_iter().flatten().collect::<Vec<_>>().join(" · "),
            history, brief, question: clipped(question, 900), answer: clipped(answer.unwrap_or_default(), 900),
            response: if response == report || response == question { String::new() } else { response },
            report,
            activity: progress(&c.items, secrets),
            seconds: c.turn_started_at.map(|start| start.elapsed().as_secs()).or_else(|| {
                c.items.iter().rev().find_map(|m| match m {
                    ChatItem::Assistant { metrics: Some(m), .. } => m.duration_ms.map(|v| v / 1000),
                    _ => None,
                })
            }),
        })
    }

    /// A new driver cannot track the previous CLI's private subagent IDs.
    /// Keep their original provider and stop counting disconnected work as running.
    pub(crate) fn archive_native_subagents(&mut self, parent: PaneId) {
        if self.chats.get(&parent).is_none_or(|c| c.subagents.is_empty()) { return; }
        let tasks = self.project_tasks(parent, Some(&self.known_profile_secrets()));
        let Some(chat) = self.chats.get_mut(&parent) else { return };
        chat.subagents.clear();
        chat.agents.archived.retain(|t| !t.native);
        for mut task in tasks.into_iter().filter(|t| t.native) {
            task.disconnected();
            chat.agents.archived.push(task);
        }
    }

    pub(crate) fn inline_tasks(&self, parent: PaneId) -> Vec<Task> {
        self.project_tasks(parent, None)
    }

    pub(crate) fn project_tasks(&self, parent: PaneId, secrets: Option<&[String]>) -> Vec<Task> {
        let clipped = |value: &str, limit| preview(value, limit, secrets);
        let Some(c) = self.chats.get(&parent) else { return Vec::new() };
        let mut tasks = c.agents.archived.clone();
        for id in self.team.children(parent) {
            let Some(live) = self.worker_task(id, secrets) else { continue };
            if let Some(saved) = tasks.iter_mut().find(|t| t.key == live.key) {
                // A resume error belongs to the connection, not to the completed turn.
                saved.child = Some(id);
                saved.workspace.clone_from(&live.workspace);
                saved.details.clone_from(&live.details);
                saved.dependencies.clone_from(&live.dependencies);
                let keep_result = saved.finished() && self.team.restored_worker(id);
                if !keep_result && !matches!(live.state.as_str(), "restored" | "ready") {
                    *saved = Task { anchor: live.anchor.or(saved.anchor), position: saved.position.clone(), ..live };
                } else if saved.brief.is_empty() && !live.brief.is_empty() {
                    // The worker's own transcript can arrive after the parent.
                    saved.brief = live.brief;
                    saved.history = live.history;
                    saved.response = live.response;
                    saved.activity = live.activity;
                }
            } else { tasks.push(live); }
        }
        // Do not expose raw session or task IDs in the saved timeline or Companion.
        let key_for = |id: &str| {
            use sha2::{Digest, Sha256};
            let digest = Sha256::digest(id.as_bytes());
            format!("native-{:032x}", u128::from_be_bytes(digest[..16].try_into().unwrap()))
        };
        let ids: std::collections::HashMap<_,_> = c.subagents.iter().filter_map(|(key, a)|
            Some((a.task_id.as_deref()?, key_for(key)))).collect();
        for (key, a) in &c.subagents {
            let key = key_for(key);
            let parent_key = a.parent_task.as_deref().and_then(|id| ids.get(id)).filter(|id| **id != key).cloned();
            let previous = tasks.iter().position(|t| t.key == key).map(|i| tasks.remove(i));
            let mut row = Task {
                anchor: a.anchor.or_else(|| previous.as_ref()?.anchor), seconds: a.seconds(),
                workflow: a.workflow, parent_key, depth: a.depth, tokens: a.tokens,
                key, native: true, workspace: None, child: None, details: vec![], dependencies: vec![], history: vec![], response: String::new(),
                title: clipped(a.task.as_deref().filter(|v| !v.trim().is_empty()).unwrap_or_else(|| if a.workflow { t("Workflow") } else { t("Subagent") }), 180),
                agent: c.agent, position: previous.and_then(|t| t.position), state: a.status.clone().unwrap_or_default(),
                model: clipped(a.model.as_deref().unwrap_or_default(), 100),
                question: String::new(), answer: String::new(), activity: vec![],
                brief: clipped(a.task.as_deref().unwrap_or_default(), 800),
                report: clipped(a.message.as_deref().unwrap_or_default(), 1600),
            };
            if row.in_progress() {
                row.response = std::mem::take(&mut row.report);
            }
            for (i, label) in a.activity.iter().enumerate() {
                let latest = i + 1 == a.activity.len();
                row.activity.push(Step {
                    label: clipped(label, 180), failed: false, running: latest && row.in_progress(),
                });
            }
            tasks.push(row);
        }
        // A restored or compacted transcript may no longer contain its launch turn.
        if !tasks.is_empty() {
            let prompts: std::collections::HashSet<_> = c.items.iter().filter_map(|item| match item {
                ChatItem::User { id, .. } => Some(*id), _ => None,
            }).collect();
            for task in &mut tasks { task.anchor = task.anchor.filter(|id| prompts.contains(id)); }
            tasks.sort_by_key(|task| task.anchor);
        }
        tasks
    }
}

// Item IDs are allocated afresh by each provider replay. Anchor to the visible
// user message and its occurrence, without duplicating the prompt on disk.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
struct Position {
    digest: [u8; 32],
    occurrence: usize,
}

fn positions(items: &[ChatItem]) -> Vec<(usize, u64, Position)> {
    use sha2::{Digest, Sha256};
    let mut seen = std::collections::HashMap::new();
    items.iter().enumerate().filter_map(|(index, item)| {
        let ChatItem::User { id, text, .. } = item else { return None };
        // The driver logs the full continuation, the feed shows its short label.
        let prompt = match visible_prompt(text) {
            tc_chat::transcript::LIMIT_RETRY_PROMPT => tc_chat::transcript::LIMIT_RETRY_LABEL,
            prompt => prompt,
        };
        let digest: [u8; 32] = Sha256::digest(prompt.as_bytes()).into();
        let count = seen.entry(digest).or_insert(0);
        *count += 1;
        Some((index, *id, Position { digest, occurrence: *count }))
    }).collect()
}

#[derive(Clone, Serialize, Deserialize)]
struct Note {
    after: Option<Position>,
    text: String,
    error: bool,
}

#[derive(Default, Serialize, Deserialize)]
struct Timeline {
    notes: Vec<Note>,
    tasks: Vec<Task>,
}

pub(crate) fn restore(value: Option<&serde_json::Value>) -> AgentView {
    let mut timeline: Timeline = value.and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default();
    for row in &mut timeline.tasks {
        row.anchor = None;
        row.disconnected();
    }
    // Local notes are not a transcript. Keep them off the feed until the
    // provider supplies the matching turn, even if startup takes several frames.
    AgentView { archived: timeline.tasks, pending: timeline.notes, ..Default::default() }
}

impl AgentView {
    pub(crate) fn earlier_notices(&self) -> impl DoubleEndedIterator<Item = &str> {
        self.pending.iter().map(|note| note.text.as_str())
    }

    pub(crate) fn needs_position(&self, id: PaneId) -> bool {
        let key = format!("worker-{id}");
        !self.archived.iter().any(|t| t.key == key && t.position.is_some())
    }

    pub(crate) fn completed_report(&self, id: PaneId) -> Option<&str> {
        let key = format!("worker-{id}");
        self.archived.iter().find(|t| t.key == key && t.finished() && !t.report.is_empty()).map(|t| t.report.as_str())
    }

    fn notes(&self, items: &[ChatItem], prompts: &[(usize, u64, Position)]) -> Vec<Note> {
        let mut notes = Vec::new();
        for (index,item) in items.iter().enumerate().rev() {
            let ChatItem::SystemNote { text, is_error, .. } = item else { continue };
            // The provider does not record /compact as a user message.
            let after = prompts.iter().rev().find(|p| p.0 < index
                && !matches!(&items[p.0], ChatItem::User { text, .. } if text == "/compact"))
                .map(|p| p.2.clone());
            notes.push(Note { after, text: text.clone(), error: *is_error });
            if notes.len() == 64 { break; }
        }
        notes.extend(self.pending.iter().rev().take(64 - notes.len()).cloned());
        notes.reverse();
        notes
    }

    pub(crate) fn replay(&mut self, old: &[ChatItem], mut items: Vec<ChatItem>) -> Vec<ChatItem> {
        if items.is_empty() { return old.to_owned(); }
        if self.pending.is_empty() && self.archived.is_empty()
            && !old.iter().any(|item| matches!(item, ChatItem::SystemNote { .. }))
        {
            return crate::chat::merge_hydrated_items(old, items);
        }
        let notes = self.notes(old, &positions(old));
        let prompts = positions(&items);
        self.pending.clear();
        let mut extra = Vec::new();
        for n in notes {
            if !n.error && crate::chat::manual_switch_note(&n.text) {
                self.pending.push(n);
                continue;
            }
            let Some(turn) = prompts.iter().position(|p| Some(&p.2) == n.after.as_ref()) else {
                // Never guess the first or last turn when history was compacted,
                // the provider changed or an older workspace lost the anchor.
                self.pending.push(n);
                continue;
            };
            let start = prompts[turn].0 + 1;
            let end = prompts.get(turn + 1).map_or(items.len(), |p| p.0);
            let duplicate = |m: &ChatItem| match m {
                ChatItem::SystemNote { text, .. } => text.trim() == n.text.trim(),
                ChatItem::Assistant { text, .. } => n.error && text.trim() == n.text.trim()
                    && crate::ui::chat_ui::is_quota_limit_text(text),
                _ => false,
            };
            if !items[start..end].iter().any(duplicate)
                && !extra.iter().any(|(at, item)| *at == end && duplicate(item))
            {
                extra.push((end, ChatItem::SystemNote { id: 0, text: n.text, is_error: n.error }));
            }
        }
        extra.sort_by_key(|e| e.0);
        for (at, item) in extra.into_iter().rev() { items.insert(at, item); }
        let merged = crate::chat::merge_hydrated_items(old, items);
        let new_prompts = positions(&merged);
        for task in &mut self.archived {
            task.anchor = new_prompts.iter().find(|p| Some(&p.2) == task.position.as_ref()).map(|p| p.1);
        }
        merged
    }
}

impl App {
    pub(crate) fn save_chat_with_timeline(&self, id: PaneId, secrets: &[String]) -> Option<tc_core::model::ChatPaneSave> {
        let c = self.chats.get(&id)?;
        let mut save = c.to_save();
        save.resume = c.save_input(secrets);
        let mut tasks = self.project_tasks(id, Some(secrets));
        if tasks.is_empty() && c.agents.pending.is_empty() && !c.items.iter().any(|m| matches!(m, ChatItem::SystemNote { .. })) {
            return Some(save);
        }
        let prompts = positions(&c.items);
        let mut notes = c.agents.notes(&c.items, &prompts);
        for note in &mut notes { note.text = preview(&note.text, 2048, Some(secrets)); }
        tasks.drain(..tasks.len().saturating_sub(64));
        for task in &mut tasks {
            if let Some(p) = prompts.iter().find(|p| Some(p.1) == task.anchor) {
                task.position = Some(p.2.clone());
            }
        }
        save.timeline = serde_json::to_value(Timeline { notes, tasks }).ok();
        Some(save)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detail_scrubs_before_clipping_and_excludes_thinking() {
        let keys = ["long-secret-value".to_owned()];
        assert_eq!(preview("ok long-secret-value", 11, Some(&keys)), "ok [REDACTE…");
        let items = [
            ChatItem::Thinking { id: 1, text: "hidden".into(), done: true, duration_ms: None },
            ChatItem::SystemNote { id: 2, text: "failure long-secret-value".into(), is_error: true },
        ];
        let steps = progress(&items, Some(&keys));
        assert_eq!(steps.len(), 1);
        assert!(steps[0].failed);
        assert_eq!(steps[0].label, "failure [REDACTED]");
    }

    #[test]
    fn notes_and_tasks_follow_repeated_prompts_after_replay() {
        assert_eq!(visible_prompt("<conversation_handoff from='agent'>prior</conversation_handoff>\nrepeat me"), "repeat me");
        let prompt = |id| ChatItem::User { id, text: "repeat me".into(), attachments: vec![] };
        let note = |id| ChatItem::SystemNote { id, text: "limit".into(), is_error: true };
        let old = [prompt(7), prompt(12), note(13)];
        let prompts = positions(&old);
        let notes = AgentView::default().notes(&old, &prompts);
        let value = serde_json::json!({"notes":notes, "tasks":[{
            "provider":"codex","key":"worker-4","anchor":12,"native":false,"position":prompts[1].2,
            "state":"working","title":"Review","model":"","brief":"","question":"","answer":"",
            "report":"","activity":[],"seconds":null
        }]});
        assert!(!value.to_string().contains("repeat me"));
        let mut view = restore(Some(&value));
        assert_eq!(view.archived[0].state, "interrupted");
        assert!(view.replay(&[], vec![]).is_empty());
        let items = view.replay(&[], vec![prompt(40),prompt(41),prompt(42)]);
        assert_eq!(view.archived[0].anchor, Some(2));
        assert!(matches!(items[2], ChatItem::SystemNote { id:3, is_error:true, .. }));
        let items = view.replay(&items, vec![prompt(99),prompt(100),note(101),prompt(102)]);
        assert_eq!(items.len(), 4);
        assert_eq!(view.archived[0].anchor, Some(2));
    }

    #[test]
    fn restart_does_not_attach_unplaced_limits_to_the_newest_message() {
        let quota = "Your workspace is out of credits. Ask your workspace owner to refill in order to continue.";
        let value = serde_json::json!({"notes":[
            {"after":null,"error":true,"text":quota},
            {"after":null,"error":false,"text":"Requested context compaction from Codex."},
            {"after":null,"error":true,"text":quota}
        ], "tasks":[]});
        let mut view = restore(Some(&value));
        let prompt = ChatItem::User { id: 1, text: "unrelated".into(), attachments: vec![] };
        let items = view.replay(&[], vec![prompt]);
        assert_eq!(items.len(), 1);
        let saved = view.notes(&items, &positions(&items));
        assert_eq!(saved.len(), 3);
        assert!(saved.iter().all(|note| note.after.is_none()));
    }

    #[test]
    fn failover_label_matches_the_provider_continuation() {
        let row = |s: &str| ChatItem::User { id: 1, text: s.into(), attachments: vec![] };
        assert!(positions(&[row(tc_chat::transcript::LIMIT_RETRY_LABEL)])
            == positions(&[row(tc_chat::transcript::LIMIT_RETRY_PROMPT)]));
    }

    #[test]
    fn compact_and_replayed_errors_stay_with_the_original_turn_once() {
        let prompt = |id, text: &str| ChatItem::User { id, text: text.into(), attachments: vec![] };
        let quota = "Your workspace is out of credits. Ask your workspace owner to refill in order to continue.";
        let error = |id| ChatItem::SystemNote { id, text: quota.into(), is_error: true };
        let old = [prompt(1, "first"), prompt(2, "/compact"), error(3),
            ChatItem::SystemNote { id: 4, text: "Auto-switched".into(), is_error: false }, error(5),
            prompt(6, "next"), error(7)];
        let transcript = vec![prompt(1, "first"), prompt(2, "next")];
        let mut view = AgentView::default();
        let items = view.replay(&old, transcript.clone());
        assert_eq!(items.len(), 5);
        assert!(matches!(items[1], ChatItem::SystemNote { is_error: true, .. }));
        assert!(matches!(items[3], ChatItem::User { .. }));
        assert!(matches!(items[4], ChatItem::SystemNote { is_error: true, .. }));
        let mut richer = transcript;
        richer.insert(1, ChatItem::Assistant { id: 3, text: quota.into(), done: true, metrics: None });
        let items = view.replay(&items, richer);
        assert_eq!(items.len(), 5);
        assert!(matches!(items[1], ChatItem::Assistant { .. }));
    }

    #[test]
    fn replay_keeps_local_switch_if_provider_omits_original_turn() {
        let old = [ChatItem::User { id: 1, text: "old".into(), attachments: vec![] },
            ChatItem::SystemNote { id: 2, text: "switched".into(), is_error: false }];
        let new = vec![ChatItem::User { id: 5, text: "recent".into(), attachments: vec![] }];
        let mut view = AgentView::default();
        let items = view.replay(&old, new);
        assert_eq!(items.len(), 1);
        assert_eq!(view.earlier_notices().collect::<Vec<_>>(), ["switched"]);
        let restored = view.replay(&items, vec![old[0].clone(), items[0].clone()]);
        assert!(matches!(&restored[1], ChatItem::SystemNote { id: 2, text, .. } if text == "switched"));
        assert!(view.pending.is_empty());
    }
}
