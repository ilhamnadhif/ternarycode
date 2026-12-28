//! A read-only view of the latest turn. Never start a driver, focus a composer or
//! mutate the full conversation's scroll position merely because a tile is visible.

use super::*;
use crate::ui::{grid::tile_font, status};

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
    let mut notice = None;
    for item in items.iter().rev() {
        match item {
            ChatItem::User { text, attachments, .. } => {
                if turn.prompt.is_some() { break; }
                turn.prompt = if text.trim().is_empty() {
                    attachments.first().and_then(|a| a.path.file_name()?.to_str())
                } else {
                    Some(text)
                };
                break;
            }
            ChatItem::Steer { text, attachments, .. } if turn.prompt.is_none() => {
                turn.prompt = if text.trim().is_empty() {
                    attachments.first().map(|file| file.display_name.as_str())
                } else { Some(text) };
            }
            ChatItem::ToolCall { title, status, .. } => {
                turn.tools += 1;
                turn.errors += usize::from(*status == ToolStatus::Error);
                if *status == ToolStatus::Running && turn.running.is_none() {
                    turn.running = Some(tool_display_title(title, *status));
                }
            }
            ChatItem::Assistant { text, .. } if turn.prompt.is_none() && !text.trim().is_empty() => {
                turn.reply.get_or_insert(text);
            }
            ChatItem::SystemNote { text, is_error: true, .. } => {
                if turn.prompt.is_none() && turn.reply.is_none() {
                    turn.alert.get_or_insert(text);
                }
            }
            ChatItem::SystemNote { text, .. } | ChatItem::UsageCard { title: text, .. }
                if turn.prompt.is_none() => {
                notice.get_or_insert(text.as_str());
            }
            _ => {}
        }
    }
    turn.reply = turn.reply.or(notice);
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

/// Paint only blocks that fit in the tile. No scroll areas, link targets, or
/// copy buttons here: the entire preview opens the conversation.
fn preview_markdown(pt: &egui::Painter, bounds: Rect, text: &str, size: f32, p: &style::Palette) {
    let line = size * 1.45;
    let text = excerpt(text);
    let mut lines = text.lines().peekable();
    let mut y = bounds.top();
    let x = bounds.left();
    let w = bounds.width();
    while let Some(raw) = lines.next() {
        let s = raw.trim();
        if s.is_empty() { y += 5.0; continue; }
        if bounds.bottom() - y < line { break; }
        if let Some((marker, lang)) = code_fence(s) {
            let code = lines.by_ref().take_while(|l| !l.trim_start().starts_with(marker)).collect::<Vec<_>>().join("\n");
            if code.is_empty() { continue; }
            let mut job = rich_text::code_job(&code, lang, (size-1.5).max(10.0), p);
            job.wrap.max_width = (w-22.0).max(1.0);
            job.wrap.max_rows = ((bounds.bottom()-y-14.0)/line).floor().max(1.0) as usize;
            let g = pt.layout_job(job);
            let block = Rect::from_min_size(pos2(x,y),vec2(w,g.size().y+14.0));
            #[cfg(debug_assertions)]
            crate::devtest::record("tile-code", block);
            pt.rect_filled(block,6,p.inset);
            pt.galley(block.min+vec2(11.0,7.0),g,p.text);
            y = block.bottom()+4.0;
            continue;
        }
        if s.contains('|') && lines.peek().is_some_and(|l| parse_table_separator(l).is_some()) {
            lines.next();
            let head = split_table_cells(s);
            let count = head.len().min((w/86.0).floor().max(1.0) as usize);
            let clipped = count < head.len();
            let col = (w - if clipped { 22.0 } else { 0.0 }) / count as f32;
            let h = line+7.0;
            let mut cells = head;
            let mut header = true;
            loop {
                if y+h > bounds.bottom() { return; }
                let row = Rect::from_min_size(pos2(x,y),vec2(w,h));
                if header {
                    #[cfg(debug_assertions)]
                    crate::devtest::record("tile-table", row);
                    pt.rect_filled(row,4,p.subtle);
                    if clipped {
                        pt.text(row.right_center()-vec2(5.0,0.0), Align2::RIGHT_CENTER, "…", style::medium(size), p.text_muted);
                    }
                }
                for (i,cell) in cells.iter().take(count).enumerate() {
                    let mut job = rich_text::preview_job(cell,(size-1.0).max(10.0),p,header);
                    job.wrap = egui::text::TextWrapping::truncate_at_width((col-16.0).max(1.0));
                    let g = pt.layout_job(job);
                    pt.galley(pos2(x+i as f32*col+8.0,row.center().y-g.size().y/2.0),g,p.text);
                }
                y += h;
                pt.hline(row.x_range(),y,Stroke::new(1.0,p.border));
                let Some(next) = lines.next_if(|l| l.contains('|')) else { break };
                cells = split_table_cells(next);
                header = false;
            }
            y += 4.0;
            continue;
        }
        let mut left = x;
        let mut strong = false;
        let mut quote = false;
        let body = if let Some((_,title)) = heading(s) {
            strong = true;
            title
        } else if let Some((marker,body)) = list_item(s) {
            let (icon,ink) = match marker {
                ListMarker::Bullet => (icons::CIRCLE,p.text_faint),
                ListMarker::Task(false) => (icons::SQUARE,p.text_faint),
                ListMarker::Task(true) => (icons::CHECK,p.ok),
                ListMarker::Number(_) => ("",p.text_muted),
            };
            let at = pos2(x+7.0,y+line/2.0);
            if let ListMarker::Number(n) = marker {
                left = pt.text(pos2(x,at.y),Align2::LEFT_CENTER,format!("{n}."),style::medium(size),ink).right()+6.0;
            } else {
                if matches!(marker,ListMarker::Bullet) { pt.circle_filled(at,2.0,ink); }
                else { pt.text(at,Align2::CENTER_CENTER,icon,style::icon_font(13.0),ink); }
                left += 20.0;
            }
            body
        } else if let Some(body) = s.strip_prefix("> ") {
            quote = true;
            left += 12.0;
            body
        } else { s };
        let mut job = rich_text::preview_job(body,size,p,strong);
        job.wrap.max_width = (bounds.right()-left).max(1.0);
        job.wrap.max_rows = ((bounds.bottom()-y)/line).floor().max(1.0) as usize;
        let g = pt.layout_job(job);
        if quote { pt.vline(x+1.0,y..=y+g.size().y,Stroke::new(2.0,p.border_strong)); }
        let pos = pos2(left,y);
        y += g.size().y + if strong { 5.0 } else { 2.0 };
        pt.galley(pos,g,p.text);
    }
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
        self.load_chat_history(id);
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
        let inset = (rect.width()*0.035).clamp(10.0,20.0);
        let inner = rect.shrink2(vec2(inset.max((rect.width()-MAX_COL_W)*0.5), 12.0));
        if inner.width() < 28.0 || inner.height() < 14.0 { return; }
        let painter = ui.painter_at(inner);
        let size = tile_font(self.settings.chat_font_size, rect);
        let line = size * 1.45;
        let small = (size - 1.5).clamp(11.0,13.0);
        let Some(chat) = self.chats.get(&id) else {
            painter.text(inner.center(),Align2::CENTER_CENTER,t("Open conversation"),style::medium(small),p.text_muted);
            return;
        };
        let turn = if chat.show_onboarding() { Turn::default() } else { latest_turn(&chat.items) };
        let waiting = waiting_text(chat);
        let error = chat.last_error.as_deref().or(turn.alert);
        let busy = chat.turn_state == TurnState::Running;
        let prompt = turn.prompt.or_else(|| self.panes.get(&id)?.first_task.as_deref().filter(|_| chat.items.is_empty()));
        let reply = turn.reply.or(chat.proposed_plan.as_deref());
        let activity = chat.plan.iter().find(|s| s.status == PlanStepStatus::InProgress)
            .map(|s| s.label.as_str()).or(turn.running);
        let (state, ink) = if self.team.model_mismatch(id) { (t("Model mismatch"),p.warn) }
            else if waiting.is_some() { (t("Needs input"),p.warn) }
            else if error.is_some() { (t("Needs attention"),p.err) }
            else if busy { (t("Working"),p.accent_text) }
            else if chat.handoff_syncing || chat.turn_state == TurnState::Connecting { (t("Connecting…"),p.text_muted) }
            else if chat.needs_rehydrate || !tc_chat::interactive(chat.agent) { (t("Resume chat"),p.text_muted) }
            else if turn.errors > 0 { (t("Finished"),p.warn) }
            else if reply.is_some() || turn.tools > 0 { (t("Finished"),p.ok) }
            else if self.team.read_only(id) { (t("Waiting for a task"),p.text_muted) }
            else { (t("Ready"),p.text_muted) };
        if inner.height() < 3.0*line+40.0 || inner.width() < 175.0 {
            if waiting.is_none() && error.is_none() && !busy && inner.height() >= line
                && let Some(text) = reply
            {
                preview_markdown(&painter,inner,text,size,&p);
                return;
            }
            let label = waiting.or(error).or(activity).or(reply).or(prompt).unwrap_or(state);
            let mut job = rich_text::preview_job(&excerpt(label),size,&p,false);
            job.wrap.max_width = inner.width();
            job.wrap.max_rows = (inner.height()/line).floor().max(1.0) as usize;
            painter.galley(inner.min,painter.layout_job(job),ink);
            return;
        }
        // Keep the provider and live state in a consistent position across tiles.
        let cy = inner.bottom()-10.0;
        let mut right = inner.right();
        let content = Rect::from_min_max(inner.min,pos2(right,cy-27.0));
        painter.hline(inner.x_range(),cy-20.0,Stroke::new(1.0,p.border));
        let mut label = state.to_string();
        if inner.width() >= 390.0 {
            if !chat.queued_prompts.is_empty() {
                label = crate::i18n::tf("{} · {} queued", &[state,&chat.queued_prompts.len().to_string()]);
            } else if turn.tools > 0 && !busy && waiting.is_none() && error.is_none() {
                label.push_str(" · ");
                label.push_str(&if turn.errors > 0 {
                    crate::i18n::count(turn.errors,t("1 issue"),t("{} issues"))
                } else {
                    crate::i18n::count(turn.tools,t("1 step"),t("{} steps"))
                });
            }
        }
        let badge = painter.text(pos2(right,cy),Align2::RIGHT_CENTER,label,style::medium(small),ink);
        let at = pos2(badge.left()-10.0,cy);
        if busy { status::paint_spinner(&painter,at,13.0,ink); }
        else { painter.circle_filled(at,3.0,ink); }
        right = at.x-14.0;
        let mark = Rect::from_center_size(pos2(inner.left()+9.0,cy),vec2(18.0,18.0));
        agent_logo::paint(&painter,mark,chat.agent,p.text_muted,false);
        let mut meta = vec![chat.agent.label().to_owned()];
        if let Some(account) = self.panes.get(&id).and_then(|pane| pane.active_profile.as_deref()) {
            meta.push(account.to_owned());
        }
        if chat.model.is_some() { meta.push(chat.current_model_label()); }
        if let Some(e) = chat.effort.as_deref() { meta.push(effort_short_label(e).to_string()); }
        let left = mark.right()+7.0;
        truncated_label(&painter,pos2(left,cy),right-left,&meta.join("  ·  "),FontId::proportional(small),p.text_muted);

        let painter = ui.painter_at(content);
        let mut top = content.top()+2.0;
        if let Some(prompt) = prompt {
            let mut job = rich_text::preview_job(&excerpt(prompt),size,&p,true);
            job.wrap.max_width = content.width();
            job.wrap.max_rows = if content.height() >= line*6.0 { 2 } else { 1 };
            let g = painter.layout_job(job);
            let title = Rect::from_min_size(pos2(content.left(),top),g.size());
            #[cfg(debug_assertions)]
            crate::devtest::record(format!("tile-prompt:{id}"), title);
            painter.galley(title.min,g,p.text);
            top = title.bottom()+10.0;
        }
        if busy && let Some(step) = activity && content.bottom()-top > line*2.0+8.0 {
            truncated_label(&painter,pos2(inner.left(),top+line/2.0),inner.width(),&excerpt(step),style::medium(small),p.accent_text);
            top += line+7.0;
        }
        let body = Rect::from_min_max(pos2(inner.left(),top),content.max);
        if !body.is_positive() { return; }
        if let Some(message) = waiting.or(error).or(reply) {
            #[cfg(debug_assertions)]
            crate::devtest::record(format!("tile-message:{id}"), body);
            if waiting.is_some() || error.is_some() {
                let mut job = egui::text::LayoutJob::simple(excerpt(message).into_owned(),FontId::proportional(size),p.text,(body.width()-14.0).max(1.0));
                job.wrap.max_rows = (body.height()/line).floor().max(1.0) as usize;
                let g = painter.layout_job(job);
                painter.vline(body.left()+1.0,top..=top+g.size().y,Stroke::new(2.0,ink));
                painter.galley(body.min+vec2(12.0,0.0),g,p.text);
            } else {
                preview_markdown(&painter,body,message,size,&p);
            }
        } else if !busy || activity.is_none() {
            let empty = prompt.is_none() && !busy && !chat.needs_rehydrate && !chat.has_turns;
            let label = if empty { t("New conversation") } else if busy { t("Working…") } else { t("Open conversation") };
            let center = body.center();
            if body.height() >= 80.0 {
                let icon = if empty { icons::CHAT_CIRCLE_DOTS } else { icons::CHAT_CENTERED_TEXT };
                painter.text(center-vec2(0.0,13.0),Align2::CENTER_CENTER,icon,style::icon_font(24.0),p.text_faint);
            }
            let y = if body.height() >= 80.0 { center.y+15.0 } else { center.y };
            painter.text(pos2(center.x,y),Align2::CENTER_CENTER,label,style::medium(small),p.text_muted);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steer_supersedes_earlier_reply_and_notices_do_not_hide_the_answer() {
        let items = [
            ChatItem::User { id: 1, text: "original".into(), attachments: vec![] },
            ChatItem::Assistant { id: 2, text: "old".into(), done: true, metrics: None },
            ChatItem::Steer { id: 3, text: "change".into(), attachments: vec![], question: None },
            ChatItem::Assistant { id: 4, text: "new".into(), done: true, metrics: None },
            ChatItem::SystemNote { id: 5, text: "switched".into(), is_error: false },
        ];
        assert_eq!(latest_turn(&items[..3]).reply, None);
        let turn = latest_turn(&items);
        assert_eq!(turn.prompt, Some("change"));
        assert_eq!(turn.reply, Some("new"));
    }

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
