//! Paired devices receive only visible conversation content. Do not serialize
//! ChatSession wholesale: it also holds drafts, local paths and driver internals.
use crate::{app::App, chat::ChatSession, profiles::redact_secrets};
use serde_json::{Value, json};
use tc_chat::{ChatItem, PlanStepStatus, ToolStatus, TurnState};
use tc_core::PaneId;

fn clipped(text: &str, limit: usize, secrets: &[String]) -> String {
    let clean = redact_secrets(text, secrets);
    if clean.len() <= limit { return clean; }
    let end = clean.floor_char_boundary(limit);
    format!("{}…", &clean[..end])
}

// A newly connected driver may reuse request IDs from a previous account.
pub(crate) fn approval_id(generation: u64, request: &str) -> String {
    format!("chat-app-{generation}-{request}")
}

pub(crate) fn question_id(generation: u64, request: &str, step: usize) -> String {
    format!("chat-q-{generation}-{request}-{step}")
}

pub(crate) fn snapshot(chat: &ChatSession, secrets: &[String]) -> Value {
    // Bound each pane's contribution to the live stream. Stop at whole messages.
    let mut messages = Vec::new();
    let mut remaining = 24 * 1024;
    for item in chat.items.iter().rev() {
        if messages.len() >= 60 || remaining < 128 { break; }
        let clean = |text: &str| clipped(text, remaining, secrets);
        let mut row = match item {
            ChatItem::Thinking { .. } => continue,
            ChatItem::User { text, attachments, .. } => json!({
                "role":"user", "text":clean(text),
                "files":attachments.iter().take(16).map(|f| clipped(&f.display_name, 180, secrets)).collect::<Vec<_>>()
            }),
            ChatItem::Assistant { text, metrics, .. } => json!({
                "role":"assistant", "text":clean(text), "tokens":metrics.as_ref().map(|m| m.total_tokens),
                "ms":metrics.as_ref().and_then(|m| m.duration_ms),
                "model":metrics.as_ref().and_then(|m| m.model_label.as_deref())
            }),
            ChatItem::ToolCall { title, target, status, .. } => json!({
                "role":"tool", "text":clipped(title, 160, secrets), "target":clipped(target, 360, secrets),
                "state":match status { ToolStatus::Running=>"running", ToolStatus::Done=>"done", ToolStatus::Error=>"failed" }
            }),
            ChatItem::SystemNote { text, is_error, .. } => json!({"role":if *is_error {"error"} else {"note"}, "text":clean(text)}),
            ChatItem::ResolvedTrace { label, ok, .. } => json!({"role":"tool","text":clean(label),"state":if *ok {"done"} else {"failed"}}),
            ChatItem::UsageCard { title, subtitle, .. } => json!({"role":"note", "text":clean(&format!("{title} · {subtitle}"))}),
        };
        row["id"] = json!(item.id());
        remaining = remaining.saturating_sub(row.to_string().len());
        messages.push(row);
    }
    messages.reverse();
    let plan: Vec<_> = chat.plan.iter().take(40).map(|step| json!({
        "label":clipped(&step.label, 320, secrets),
        "status":match step.status {
            PlanStepStatus::Completed=>"done", PlanStepStatus::InProgress=>"running",
            PlanStepStatus::Pending=>"pending", PlanStepStatus::Failed=>"failed", PlanStepStatus::Skipped=>"skipped"
        }
    })).collect();
    let modes: Vec<_> = chat.modes.iter().filter(|m| matches!(m.id.as_str(), "plan" | "default" | "on-request")).collect();
    json!({
        "items":messages, "model":chat.model, "model_label":chat.current_model_label(),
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

impl App {
    pub(crate) fn companion_chat_action(&mut self, pane: PaneId, action: &str, value: String) {
        if self.team.read_only(pane) { return; }
        let Some(c) = self.chats.get(&pane) else { return };
        if c.turn_state != TurnState::Idle { return; }
        match action {
            "retry" if c.last_error.is_some() => self.chat_retry_last(pane),
            "implement" if c.plan_execution_mode().is_some() && c.plan_text() == value => self.chat_approve_plan(pane),
            "model" if c.driver_ready && c.models.iter().any(|m| m.id == value) => self.chat_select_model(pane, value),
            "effort" if c.driver_ready && c.efforts.contains(&value) => self.chat_select_effort(pane, value),
            "mode" if c.driver_ready && matches!(value.as_str(), "plan" | "on-request" | "default")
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
        if self.team.read_only(pane) { return; }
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
        let Some(q) = &c.pending_question else { return };
        let draft = &mut c.question_draft;
        let step = draft.active_step.min(q.questions.len().saturating_sub(1));
        if id != question_id(c.driver_gen, &q.request_id, step) { return; }
        if cancel {
            self.chat_dismiss_question(pane);
            return;
        }
        let Some(question) = q.questions.get(step) else { return };
        let mut choices = checked.unwrap_or_default();
        choices.extend(option);
        choices.sort_unstable();
        choices.dedup();
        let Some(mut values) = choices.iter().map(|&i| question.options.get(i).map(|o| o.label.clone())).collect::<Option<Vec<_>>>() else { return };
        if let Some(s) = text.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            values.push(s.into());
        }
        if values.is_empty() || (!question.multi_select && values.len() != 1) { return; }
        draft.selections.insert(step, values);
        if let Some(next) = (0..q.questions.len()).find(|i| draft.selections.get(i).is_none_or(Vec::is_empty)) {
            draft.active_step = next;
            draft.focused_opt = 0;
            return;
        }
        let answers = q.questions.iter().enumerate().map(|(i, item)| (item.id.clone(), draft.selections[&i].clone())).collect();
        let request = q.request_id.clone();
        self.chat_resolve_question(pane, request, answers);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tc_core::agent::AgentKind;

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
        let snapshot = snapshot(&chat, &["secret-value".into()]);
        assert_eq!(snapshot["items"].as_array().unwrap().len(), 1);
        assert_eq!(snapshot["items"][0]["text"], "Hello [REDACTED]");
        assert!(!snapshot.to_string().contains("private"));
        assert_eq!(clipped("hello 🌙", 8, &[]), "hello …");
    }

    #[test]
    fn remote_answers_are_scoped_to_driver_and_question_step() {
        assert_ne!(approval_id(1, "7"), approval_id(2, "7"));
        assert_ne!(question_id(1, "7", 0), question_id(2, "7", 0));
        assert_ne!(question_id(2, "7", 0), question_id(2, "7", 1));
    }
}
