//! A read-only view of the latest turn. Never start a driver, focus a composer or
//! mutate the full conversation's scroll position merely because a tile is visible.

use super::*;
use crate::ui::{grid::tile_font, kit, status};

#[derive(Default)]
struct Turn<'a> {
    prompt: Option<&'a str>,
    reply: Option<&'a str>,
    alert: Option<&'a str>,
    tools: usize,
    errors: usize,
    running: Option<&'a str>,
}

fn latest_turn(items: &[ChatItem]) -> Turn<'_> {
    let mut turn = Turn::default();
    for item in items.iter().rev() {
        match item {
            ChatItem::User { text, attachments, .. } => {
                turn.prompt = if text.trim().is_empty() {
                    attachments.first().and_then(|a| a.path.file_name()?.to_str())
                } else {
                    Some(text)
                };
                break;
            }
            ChatItem::ToolCall { title, status, .. } => {
                turn.tools += 1;
                turn.errors += usize::from(*status == ToolStatus::Error);
                if *status == ToolStatus::Running && turn.running.is_none() {
                    turn.running = Some(tool_display_title(title, *status));
                }
            }
            ChatItem::Assistant { text, .. } if !text.trim().is_empty() => {
                turn.reply.get_or_insert(text);
            }
            ChatItem::SystemNote { text, is_error: true, .. } => {
                if turn.reply.is_none() {
                    turn.alert.get_or_insert(text);
                }
            }
            ChatItem::SystemNote { text, .. } | ChatItem::UsageCard { title: text, .. } => {
                turn.reply.get_or_insert(text);
            }
            _ => {}
        }
    }
    turn
}

fn waiting_text(chat: &ChatSession) -> Option<&str> {
    match chat.turn_state {
        TurnState::WaitingQuestion => chat.pending_question.as_ref().and_then(|q| {
            q.questions.get(chat.question_draft.active_step).or_else(|| q.questions.first()).map(|step| step.prompt.as_str())
        }),
        TurnState::WaitingApproval => chat.pending_approval.as_ref().map(|a| {
            if a.detail.trim().is_empty() { a.title.as_str() } else { a.detail.as_str() }
        }),
        _ => None,
    }
}

// Bound parsing and text layout even when a provider returns a very large message.
fn excerpt(text: &str) -> std::borrow::Cow<'_, str> {
    let text = text.trim();
    if text.len() <= 4096 {
        return text.into();
    }
    let end = (0..=4096).rev().find(|i| text.is_char_boundary(*i)).unwrap_or_default();
    format!("{}…", &text[..end]).into()
}

impl App {
    pub(crate) fn overview_chat_hovered(&self, ctx: &egui::Context) -> bool {
        self.chats.keys().any(|id| {
            ctx.read_response(Id::new(("grid-chat-tile", *id))).is_some_and(|r| r.hovered())
        })
    }

    pub(crate) fn overview_chat(&mut self, ui: &mut Ui, id: PaneId, rect: Rect) {
        if !rect.is_positive() { return; }
        self.shown_now.insert(id, crate::pane::Shown::Preview);
        let response = ui.interact(rect, Id::new(("grid-chat-tile", id)), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        if response.clicked() {
            self.actions.push(Action::FocusPane(id));
        }
        #[cfg(debug_assertions)]
        crate::devtest::record(format!("tile-chat:{id}"), rect);

        let p = style::pal(ui);
        let painter = ui.painter_at(rect);
        if !style::is_translucent() {
            painter.rect_filled(rect, style::RADIUS_LG - 2, p.canvas);
        }
        let inset = (rect.width() * 0.045).clamp(8.0, 22.0);
        let inner = rect.shrink2(vec2(inset.max((rect.width() - MAX_COL_W) * 0.5), 10.0));
        if inner.width() < 28.0 || inner.height() < 14.0 { return; }
        let painter = ui.painter_at(inner);
        let size = tile_font(self.settings.chat_font_size, rect);
        let line = size * 1.45;
        let small = (size - 1.5).max(11.0);
        let Some(chat) = self.chats.get(&id) else {
            truncated_label(&painter, inner.left_center(), inner.width(), t("Open in Focus view"), style::medium(size), p.text_muted);
            return;
        };
        let turn = latest_turn(&chat.items);
        let waiting = waiting_text(chat);
        let error = chat.last_error.as_deref().or(turn.alert);
        let busy = chat.turn_state == TurnState::Running;
        let compact = inner.height() < line * 3.0 + 38.0 || inner.width() < 180.0;
        let prompt = turn.prompt.or_else(|| self.panes.get(&id)?.first_task.as_deref().filter(|_| chat.items.is_empty()));
        let mut top = inner.top();
        if !compact && let Some(prompt) = prompt {
            let max = (inner.width() * 0.85 - 24.0).max(1.0);
            let mut job = rich_text::preview_job(&excerpt(prompt), size, &p);
            job.wrap.max_width = max;
            job.wrap.max_rows = if inner.height() >= line * 9.0 { 3 } else { 1 };
            let g = painter.layout_job(job);
            let bubble = Rect::from_min_size(pos2(inner.right() - g.size().x - 24.0, top), g.size() + vec2(24.0, 14.0));
            painter.rect_filled(bubble, 12, user_bubble_fill(&p));
            painter.galley(bubble.min + vec2(12.0, 7.0), g, p.text);
            #[cfg(debug_assertions)]
            crate::devtest::record(format!("tile-prompt:{id}"), bubble);
            top = bubble.bottom() + 14.0;
        }

        let cy = top + line * 0.5;
        let mark = Rect::from_center_size(pos2(inner.left() + line * 0.5, cy), vec2(line, line));
        kit::paint_agent_avatar(&painter, mark, Some(chat.agent), &p);
        let left = mark.right() + 7.0;
        if inner.height() < 2.0 * line + 8.0 {
            let (label, color) = if let Some(request) = waiting {
                (request, p.warn)
            } else if let Some(problem) = error {
                (problem, p.err)
            } else {
                (turn.reply.or(turn.running).or(prompt).unwrap_or(chat.agent.label()), p.text)
            };
            if left < inner.right() {
                truncated_label(&painter, pos2(left, cy), inner.right() - left, &excerpt(label), FontId::proportional(size), color);
            }
            return;
        }
        let name = painter.layout_no_wrap(chat.agent.label().into(), style::semibold(size), p.text);
        let meta_x = left + name.size().x + 10.0;
        painter.galley(pos2(left, cy - name.size().y * 0.5), name, p.text);
        if meta_x + 32.0 < inner.right() {
            let mut meta = Vec::new();
            if let Some(account) = self.panes.get(&id).and_then(|pane| pane.active_profile.as_deref()) {
                meta.push(account.to_string());
            }
            if chat.model.is_some() { meta.push(chat.current_model_label()); }
            if let Some(e) = chat.effort.as_deref() { meta.push(effort_short_label(e).to_string()); }
            truncated_label(&painter, pos2(meta_x, cy), inner.right() - meta_x, &meta.join("  ·  "), FontId::proportional(small), p.text_muted);
        }
        top += line + 8.0;

        let activity = if let Some(step) = chat.plan.iter().find(|s| s.status == PlanStepStatus::InProgress) {
            Some(format!("{} · {}", t("Plan"), excerpt(&step.label)))
        } else if busy {
            Some(turn.running.unwrap_or_else(|| t("Working…")).to_string())
        } else if turn.tools > 0 {
            let mut label = crate::i18n::count(turn.tools, t("1 step"), t("{} steps"));
            if turn.errors > 0 {
                label.push_str("  ·  ");
                label.push_str(&crate::i18n::count(turn.errors, t("1 issue"), t("{} issues")));
            }
            Some(label)
        } else {
            None
        };
        let text = if let Some(request) = waiting {
            Some((request, p.warn))
        } else if let Some(problem) = error {
            Some((problem, p.err))
        } else if let Some(reply) = turn.reply.or(chat.proposed_plan.as_deref()) {
            Some((reply, p.text))
        } else if activity.is_some() {
            None
        } else {
            let label = if self.team.model_mismatch(id) { t("Model mismatch") }
                else if !tc_chat::supported(chat.agent) || chat.needs_rehydrate { t("Open in Focus view") }
                else if chat.handoff_syncing { t("Resuming conversation…") }
                else if chat.turn_state == TurnState::Connecting { t("Connecting…") }
                else if self.team.read_only(id) { t("Waiting for a task") }
                else if prompt.is_some() { t("Open in Focus view") }
                else { t("What are we building?") };
            Some((label, p.text_muted))
        };
        if let Some(label) = activity.filter(|_| text.is_none() || inner.bottom() - top >= line * 3.0) {
            let c = pos2(inner.left() + 7.0, top + line * 0.5);
            let color = if turn.errors > 0 { p.warn } else { p.text_muted };
            if busy {
                status::paint_spinner(&painter, c, 13.0, p.info);
            } else {
                let icon = if turn.errors > 0 { icons::WARNING_CIRCLE } else { icons::CHECK_CIRCLE };
                painter.text(c, Align2::CENTER_CENTER, icon, style::icon_font(14.0), color);
            }
            truncated_label(&painter, c + vec2(14.0, 0.0), inner.width() - 21.0, &label, style::medium(small), color);
            top += line + 7.0;
        }
        if let Some((text, color)) = text {
            let mut job = if color == p.text {
                rich_text::preview_job(&excerpt(text), size, &p)
            } else {
                egui::text::LayoutJob::simple(excerpt(text).into_owned(), FontId::proportional(size), color, inner.width())
            };
            job.wrap.max_width = inner.width();
            job.wrap.max_rows = ((inner.bottom() - top) / line).floor().max(1.0) as usize;
            let g = painter.layout_job(job);
            let origin = pos2(inner.left(), top);
            #[cfg(debug_assertions)]
            crate::devtest::record(format!("tile-message:{id}"), Rect::from_min_size(origin, g.size()));
            painter.galley(origin, g, color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latest_turn_only_shows_current_public_content() {
        let items = [
            ChatItem::SystemNote { id: 1, text: "previous turn".into(), is_error: false },
            ChatItem::User { id: 2, text: "retry".into(), attachments: vec![] },
            ChatItem::Thinking { id: 3, text: "internal".into(), done: true, duration_ms: None },
            ChatItem::SystemNote { id: 4, text: "temporary".into(), is_error: true },
            ChatItem::Assistant { id: 5, text: "recovered".into(), done: true, metrics: None },
        ];
        assert_eq!(latest_turn(&items[..3]).reply, None);
        assert_eq!(latest_turn(&items[..4]).alert, Some("temporary"));
        let turn = latest_turn(&items);
        assert_eq!(turn.prompt, Some("retry"));
        assert_eq!(turn.reply, Some("recovered"));
        assert_eq!(turn.alert, None);
    }
}
