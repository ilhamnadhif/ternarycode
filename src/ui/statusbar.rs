//! Toasts and key-hint strips.

use std::time::{Duration, Instant};

use eframe::egui::{self, Align2, CornerRadius, Rect, Sense, Stroke, Ui, pos2, vec2};

use super::{icons, kit, style};
use crate::app::{App, ToastKind};
use crate::i18n::t;

/// Width of a toast.
const TOAST_W: f32 = 380.0;

impl App {
    /// The toasts: bottom-right of the window, stacked (three at most), newest on top.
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
        let mut bottom = screen.bottom() - 16.0;
        let (mut act, mut closed, mut held) = (None, None, Vec::new());
        // The oldest lowest, each newer one above it.
        for (i, toast) in self.toasts.iter().enumerate() {
            let shown = egui::Area::new(egui::Id::new(("toast", i)))
                .order(egui::Order::Tooltip)
                .pivot(Align2::RIGHT_BOTTOM)
                .fixed_pos(pos2(right, bottom))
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
            bottom = shown.response.rect.top() - 10.0;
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

/// Key hints in a row ("↑ ↓ choose   ↵ open"), and one at the right (Esc).
/// How wide `paint_key_hints` draws `hints` (without the one at the right).
pub fn key_hints_width(ui: &Ui, hints: &[(&[&str], &str)]) -> f32 {
    let p = style::pal(ui);
    let painter = ui.painter();
    let mut w = 0.0;
    for (keys, what) in hints {
        for k in *keys {
            w += kit::kbd_width(painter, k) + 4.0;
        }
        w += painter.layout_no_wrap(what.to_string(), egui::FontId::proportional(11.5), p.text_faint).size().x + 14.0;
    }
    (w - 14.0).max(0.0)
}

pub fn paint_key_hints(ui: &Ui, rect: Rect, hints: &[(&[&str], &str)], right: Option<&str>) {
    let p = style::pal(ui);
    let painter = ui.painter();
    let cy = rect.center().y;
    let mut x = rect.left();
    for (keys, what) in hints {
        for k in *keys {
            x += kit::paint_kbd_text(painter, pos2(x, cy), k, &p) + 4.0;
        }
        let g = painter.layout_no_wrap(what.to_string(), egui::FontId::proportional(11.5), p.text_faint);
        let w = g.size().x;
        painter.galley(pos2(x, cy - g.size().y / 2.0), g, p.text_faint);
        x += w + 14.0;
    }
    if let Some(k) = right {
        // "esc close" at the right.
        let g = painter.layout_no_wrap(t("close").to_string(), egui::FontId::proportional(11.5), p.text_faint);
        let gw = g.size().x;
        painter.galley(pos2(rect.right() - gw, cy - g.size().y / 2.0), g, p.text_faint);
        let w = kit::kbd_width(painter, k);
        kit::paint_kbd_text(painter, pos2(rect.right() - gw - 5.0 - w, cy), k, &p);
    }
}
