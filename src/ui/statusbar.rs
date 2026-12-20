//! Toasts.

use std::time::{Duration, Instant};

use eframe::egui::{self, Align2, CornerRadius, Rect, Sense, Stroke, pos2, vec2};

use super::{icons, kit, style};
use crate::app::{App, ToastKind};

/// Width of a toast.
const TOAST_W: f32 = 380.0;

impl App {
    /// Stack notifications away from the chat composer and its model picker.
    /// Each goes after 4 s (6 s with an action; not while the pointer is on it); its X closes
    /// it, its action does what it says.
    pub fn toast_ui(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        let life = |t: &crate::app::Toast| if t.action.is_some() { Duration::from_secs(6) } else { Duration::from_secs(4) };
        self.toasts.retain(|t| now.duration_since(t.at) < life(t));
        let Some(next) = self.toasts.iter().map(|t| life(t).saturating_sub(now.duration_since(t.at))).min() else { return };
        ctx.request_repaint_after(next);
        let screen = ctx.content_rect();
        let dark = ctx.global_style().visuals.dark_mode;
        let w = TOAST_W.min(screen.width() - 32.0).max(200.0);
        let right = screen.right() - 16.0;
        let bottom = screen.bottom() - 16.0;
        let chat = self.term_rects.iter().find(|(id, rect)| {
            self.pane_mode(*id) == tc_core::model::PaneMode::Chat
                && rect.right() > right - w && rect.bottom() > bottom - 80.0
        });
        let (pivot, mut y) = match chat {
            Some((_, rect)) => (Align2::RIGHT_TOP, rect.top() + 52.0),
            None => (Align2::RIGHT_BOTTOM, bottom),
        };
        let picker_open = chat.is_some_and(|(id, _)| self.chats.get(id)
            .is_some_and(|c| c.active_popover != crate::chat::ChatPopover::None));
        let (mut act, mut closed, mut held) = (None, None, Vec::new());
        for (i, toast) in self.toasts.iter().enumerate() {
            let shown = egui::Area::new(egui::Id::new(("toast", i)))
                // A previous save or delete must not intercept clicks in the next editor.
                .order(if picker_open || self.automation_draft.is_some() || self.dialog.is_some() { egui::Order::Middle } else { egui::Order::Tooltip })
                .pivot(pivot)
                .fixed_pos(pos2(right, y))
                .show(ctx, |ui| {
                    let p = style::palette(dark);
                    let painter = ui.painter().clone();
                    // Glyph 16, the text, the action (Ghost S), close (20): 10 · 10 · 10 apart, padded
                    // 10 (12 at the left).
                    let (glyph, color, filled) = match toast.kind {
                        ToastKind::Info => (icons::INFO, p.info, true),
                        ToastKind::Ok => (icons::CHECK_CIRCLE, p.ok, true),
                        ToastKind::Warn => (icons::WARNING, p.warn, true),
                        ToastKind::Err => (icons::X_CIRCLE, p.err, true),
                        ToastKind::Worktree => (icons::GIT_FORK, p.ok, false),
                    };
                    let action_w = toast.action.as_ref().map_or(0.0, |(label, _)| kit::button_width(ui, None, label, None, true) + 10.0);
                    let text_x = 12.0 + 16.0 + 10.0;
                    let text_w = (w - text_x - action_w - 20.0 - 10.0 - 10.0).max(60.0);
                    let title = painter.layout(toast.text.clone(), style::medium(style::BODY), p.text, text_w);
                    let body = toast.body.as_ref().map(|b| painter.layout(b.clone(), egui::FontId::proportional(style::SMALL), p.text_muted, text_w));
                    let text_h = title.size().y + body.as_ref().map_or(0.0, |g| 2.0 + g.size().y);
                    let h = 10.0 + text_h.max(if toast.action.is_some() { 24.0 } else { 20.0 }) + 10.0;
                    let (rect, resp) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
                    #[cfg(debug_assertions)]
                    crate::devtest::record(format!("toast:{i}"), rect);
                    let radius = CornerRadius::same(10);
                    painter.add(egui::epaint::Shadow { offset: [0, 12], blur: 32, spread: 0, color: egui::Color32::from_black_alpha(0x66) }.as_shape(rect, radius));
                    painter.rect(rect, radius, p.menu, Stroke::new(1.0, p.border_strong), egui::StrokeKind::Inside);
                    let top = rect.top() + 10.0;
                    let first_row = title.rows.first().map_or(18.0, |r| r.rect().height());
                    let font = if filled { style::icon_fill(16.0) } else { style::icon_font(16.0) };
                    painter.text(pos2(rect.left() + 12.0 + 8.0, top + first_row / 2.0), Align2::CENTER_CENTER, glyph, font, color);
                    painter.galley(pos2(rect.left() + text_x, top), title.clone(), p.text);
                    if let Some(g) = body {
                        painter.galley(pos2(rect.left() + text_x, top + title.size().y + 2.0), g, p.text_muted);
                    }
                    // Close, at the top right.
                    let close = Rect::from_min_size(pos2(rect.right() - 10.0 - 20.0, top), vec2(20.0, 20.0));
                    let cr = ui.interact(close, egui::Id::new(("toast-close", i)), Sense::click());
                    #[cfg(debug_assertions)]
                    crate::devtest::record(format!("toast-close:{i}"), close);
                    if cr.hovered() {
                        painter.rect_filled(close, CornerRadius::same(5), p.hover);
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    painter.text(close.center(), Align2::CENTER_CENTER, icons::X, style::icon_font(12.0), if cr.hovered() { p.text } else { p.text_faint });
                    if cr.clicked() {
                        closed = Some(i);
                    }
                    if let Some((label, action)) = &toast.action {
                        let bw = action_w - 10.0;
                        let br = Rect::from_min_size(pos2(close.left() - 10.0 - bw, top), vec2(bw, 24.0));
                        let r = ui.scope_builder(egui::UiBuilder::new().max_rect(br), |ui| kit::button_ex(ui, kit::Kind::Ghost, None, label, true)).inner;
                        #[cfg(debug_assertions)]
                        crate::devtest::record(format!("toast-action:{i}"), r.rect);
                        if r.clicked() {
                            act = Some((i, action.clone()));
                        }
                    }
                    resp.contains_pointer() || cr.contains_pointer()
                });
            if shown.inner {
                held.push(i);
            }
            y = if chat.is_some() { shown.response.rect.bottom() + 10.0 } else { shown.response.rect.top() - 10.0 };
        }
        // Not gone while the pointer is on it.
        for i in held {
            if let Some(t) = self.toasts.get_mut(i) {
                let keep = life(t).saturating_sub(Duration::from_millis(1500));
                if now.duration_since(t.at) > keep
                    && let Some(at) = now.checked_sub(keep)
                {
                    t.at = at;
                }
            }
        }
        if let Some((i, a)) = act {
            self.actions.push(a);
            self.toasts.remove(i);
        } else if let Some(i) = closed {
            self.toasts.remove(i);
        }
    }
}
