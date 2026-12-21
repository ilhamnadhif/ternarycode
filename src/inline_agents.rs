//! One read-only view of delegated work, shared by native chat and Companion.
//! Never project the worker's draft, wire instructions, thinking, raw tool input or session ID.
use crate::{app::App, i18n::t};
use serde::Serialize;
use tc_chat::{ChatItem, ToolStatus};
use tc_core::{PaneId, agent::AgentKind};

#[derive(Default)]
pub(crate) struct AgentView {
    pub selected: Option<String>,
    pub folded: std::collections::HashMap<Option<u64>, bool>,
    archived: Vec<Task>,
}

#[derive(Clone, Serialize)]
pub(crate) struct Task {
    pub anchor: Option<u64>,
    pub key: String,
    pub title: String,
    pub provider: &'static str,
    #[serde(skip)]
    pub agent: AgentKind,
    pub native: bool,
    pub model: String,
    #[serde(skip)]
    pub state: String,
    pub brief: String,
    pub question: String,
    pub answer: String,
    pub report: String,
    pub activity: Vec<Step>,
    pub seconds: Option<u64>,
}

#[derive(Clone, Serialize)]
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

fn progress(items: &[ChatItem], secrets: Option<&[String]>) -> Vec<Step> {
    let clipped = |value: &str, limit| preview(value, limit, secrets);
    let mut rows: Vec<_> = items.iter().rev().take(100).filter_map(|item| {
        let (label, failed, running) = match item {
            ChatItem::ToolCall { title, target, status, .. } => (
                format!("{} {}", clipped(title, 100), clipped(target, 180)),
                *status == ToolStatus::Error, *status == ToolStatus::Running),
            ChatItem::ResolvedTrace { label, ok, .. } => (clipped(label, 280), !ok, false),
            ChatItem::Assistant { text, done, .. } if !text.trim().is_empty() => (clipped(text, 500), false, !*done),
            ChatItem::SystemNote { text, is_error: true, .. } => (clipped(text, 280), true, false),
            _ => return None,
        };
        Some(Step { label, failed, running })
    }).take(12).collect();
    rows.reverse();
    rows
}

impl Task {
    pub fn finished(&self) -> bool { matches!(self.state.as_str(), "done" | "completed") }
    pub fn failed(&self) -> bool { matches!(self.state.as_str(), "failed" | "errored" | "blocked" | "rate_limited" | "interrupted") }
    pub fn active(&self) -> bool { matches!(self.state.as_str(), "running" | "working" | "starting" | "pendingInit" | "switching") }
    pub fn label(&self) -> &'static str {
        match self.state.as_str() {
            "asking_parent" => t("Waiting for parent"),
            "done" | "completed" => t("Completed"),
            "running" | "working" => t("Running"),
            "blocked" => t("Blocked"),
            "failed" | "errored" => t("Failed"),
            "needs_input" => t("Needs approval"),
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
    pub(crate) fn drop_inline_children(&mut self, parent: PaneId) {
        let children: Vec<_> = self.team.children(parent).filter(|&id| self.team.inline(id)).collect();
        for child in children { self.drop_pane(child); }
    }

    pub(crate) fn archive_inline(&mut self, child: PaneId) {
        if let Some(parent) = self.team.link(child).map(|l| l.parent)
            && let Some(mut row) = self.worker_task(child, Some(&self.known_profile_secrets()))
            && let Some(c) = self.chats.get_mut(&parent)
        {
            if !row.finished() && !row.failed() { row.state = "closed".into(); }
            if c.agents.archived.len() >= 32 { c.agents.archived.remove(0); }
            c.agents.archived.push(row);
        }
    }

    pub(crate) fn inline_approval(&self, parent: PaneId) -> Option<PaneId> {
        let c = self.chats.get(&parent)?;
        if c.pending_approval.is_some() || c.pending_question.is_some() { return None; }
        self.team.children(parent).find(|&id| self.team.inline(id)
            && self.chats.get(&id).is_some_and(|c| c.pending_approval.is_some()))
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
        let brief = c.items.iter().find_map(|m| match m {
            ChatItem::User { text, .. } => Some(clipped(text.split("\n\nYou are a TernaryCode worker.").next().unwrap_or(text).trim_start_matches("Task: "), 800)), _ => None,
        }).unwrap_or_default();
        Some(Task {
            anchor: self.team.anchor(id),
            key: format!("worker-{id}"), native: false,
            title: clipped(self.panes.get(&id)?.title.as_deref().unwrap_or(c.agent.label()), 180),
            agent: c.agent, provider: c.agent.slug(), state: state.into(),
            model: [model, c.effort.as_deref().or(link.effort.as_deref())].into_iter().flatten().collect::<Vec<_>>().join(" · "),
            brief, question: clipped(question, 900), answer: clipped(answer.unwrap_or_default(), 900),
            report: clipped(self.team.report(id).or(c.last_error.as_deref()).unwrap_or_default(), 4000),
            activity: progress(&c.items, secrets),
            seconds: c.turn_started_at.map(|start| start.elapsed().as_secs()).or_else(|| {
                c.items.iter().rev().find_map(|m| match m {
                    ChatItem::Assistant { metrics: Some(m), .. } => m.duration_ms.map(|v| v / 1000),
                    _ => None,
                })
            }),
        })
    }

    pub(crate) fn inline_tasks(&self, parent: PaneId) -> Vec<Task> {
        self.project_tasks(parent, None)
    }

    pub(crate) fn project_tasks(&self, parent: PaneId, secrets: Option<&[String]>) -> Vec<Task> {
        let clipped = |value: &str, limit| preview(value, limit, secrets);
        let Some(c) = self.chats.get(&parent) else { return Vec::new() };
        let mut tasks = c.agents.archived.clone();
        tasks.extend(self.team.children(parent).filter(|&id| self.team.inline(id)).filter_map(|id| self.worker_task(id, secrets)));
        for (key, a) in &c.subagents {
            use std::hash::{BuildHasher, RandomState};
            static IDS: std::sync::LazyLock<RandomState> = std::sync::LazyLock::new(RandomState::new);
            tasks.push(Task {
                anchor: a.anchor, seconds: None,
                key: format!("native-{:016x}", IDS.hash_one(key)), native: true,
                title: clipped(a.task.as_deref().filter(|v| !v.trim().is_empty()).unwrap_or(t("Subagent")), 180),
                agent: c.agent, provider: c.agent.slug(), state: a.status.clone().unwrap_or_default(),
                model: String::new(), question: String::new(), answer: String::new(), activity: vec![],
                brief: clipped(a.task.as_deref().unwrap_or_default(), 800),
                report: clipped(a.message.as_deref().unwrap_or_default(), 1600),
            });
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
}
