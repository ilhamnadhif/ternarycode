//! Modal dialogs: add project, quit and remove confirmations (FR-L2, FR-P6), rename, the diff
//! shown before installing hooks, Run Agent, and messages.
//!
//! Every dialog is one frame (Slate): the overlay colour, a line, rounded 16, over a scrim. A
//! header (an icon tile tinted by what the dialog is for: the accent to do, amber to decide, red
//! for what can't be undone, green when done; the title, one sentence, ×), the body, and a
//! footer on the hover fill with a quiet hint at the left and the buttons at the right:
//! Secondary, then Primary with its ↵. A dialog that destroys something has a Danger button
//! without ↵, and Enter does nothing there; Esc and a click outside always cancel. Widths: 440
//! to confirm, 480 for a confirmation with a list, 560 for a form, 760 for lists and diffs, 860
//! for Run agent.

use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Key, Margin, Rect, RichText, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use tc_core::agent::AgentKind;

use super::{icons, kit, style};
use crate::actions::Action;
use crate::app::{App, Busy, Dialog};
use crate::i18n::{t, tf};
use crate::model_catalog::Picker;

/// A confirmation.
pub const W_CONFIRM: f32 = 440.0;
/// A confirmation with a list (programs, a file).
pub const W_LIST: f32 = 480.0;
/// A form.
pub const W_FORM: f32 = 560.0;
/// Lists and diffs.
pub const W_WIDE: f32 = 760.0;
/// Run agent.
pub const W_RUN: f32 = 860.0;

/// Space between the dialog's sides and its content.
const PAD: i8 = 20;

/// The card every dialog sits on (its parts add their own margins): the overlay colour, a
/// line, rounded 16, Shadow/Dialog.
pub fn frame(ctx: &egui::Context) -> egui::Frame {
    let dark = ctx.global_style().visuals.dark_mode;
    let p = style::palette(dark);
    egui::Frame::NONE
        .fill(p.overlay)
        .stroke(Stroke::new(1.0, p.border_strong))
        .corner_radius(CornerRadius::same(style::RADIUS_DIALOG))
        .shadow(egui::epaint::Shadow { offset: [0, 24], blur: 64, spread: 0, color: Color32::from_black_alpha(if dark { 128 } else { 40 }) })
}

/// The dimming behind a dialog (bg/scrim: black 65% dark, 30% light).
pub fn scrim(dark: bool) -> Color32 {
    Color32::from_black_alpha(if dark { 166 } else { 77 })
}

/// Starts a dialog `w` wide (less on a narrow window), its parts edge to edge. Returns the
/// width of its content.
pub fn begin(ui: &mut Ui, w: f32) -> f32 {
    let w = w.min(ui.ctx().content_rect().width() - 32.0).max(320.0) - 2.0;
    ui.set_width(w);
    ui.spacing_mut().item_spacing.y = 0.0;
    w
}

/// What a dialog is for, as its icon tile says at a glance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Intent {
    /// Something to do: the accent.
    Do,
    /// A choice to make: amber.
    Decide,
    /// What can't be undone: red.
    Danger,
    /// Done: green.
    Done,
}

impl Intent {
    /// The intent a colour stands for: red, amber, green, else the accent.
    pub fn of(color: Color32, p: &style::Palette) -> Self {
        if color == p.err {
            Intent::Danger
        } else if color == p.warn {
            Intent::Decide
        } else if color == p.ok {
            Intent::Done
        } else {
            Intent::Do
        }
    }

    /// The tile's fill and the glyph's colour.
    fn colors(self, p: &style::Palette, dark: bool) -> (Color32, Color32) {
        match self {
            Intent::Do => (p.accent_tint, p.accent_text),
            Intent::Decide => (style::tint(p.warn, dark), p.warn),
            Intent::Danger => (style::tint(p.err, dark), p.err),
            Intent::Done => (style::tint(p.ok, dark), p.ok),
        }
    }
}

fn icon_tile(ui: &mut Ui, icon: &str, intent: Intent) -> egui::Response {
    let p = style::pal(ui);
    let (fill, ink) = intent.colors(&p, ui.visuals().dark_mode);
    let (rect, resp) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(9), fill);
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, icon, style::icon_font(17.0), ink);
    resp
}

/// A dialog's header: the icon tile in `color`'s intent, the title, one sentence. Returns
/// whether its close button was clicked.
pub fn header(ui: &mut Ui, icon: &str, color: Color32, title: &str, sub: Option<&str>) -> bool {
    let p = style::pal(ui);
    let intent = Intent::of(color, &p);
    head(ui, &mut |ui: &mut Ui| {
        icon_tile(ui, icon, intent);
    }, title, sub, false)
}

/// A header with what `lead` draws before the title (a 34 tile, or nothing); `sub` in the data
/// font when `mono_sub`. Returns whether its close button was clicked.
pub fn head(ui: &mut Ui, lead: &mut dyn FnMut(&mut Ui), title: &str, sub: Option<&str>, mono_sub: bool) -> bool {
    let p = style::pal(ui);
    let mut close = false;
    egui::Frame::NONE.inner_margin(Margin { left: PAD, right: 14, top: 16, bottom: 6 }).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing = vec2(14.0, 0.0);
            lead(ui);
            let text_w = (ui.available_width() - 24.0 - 14.0).max(80.0);
            ui.vertical(|ui| {
                ui.set_width(text_w);
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.add(egui::Label::new(RichText::new(title).font(style::semibold(style::TITLE)).color(p.text).line_height(Some(24.0))).wrap());
                if let Some(sub) = sub {
                    let (font, color) = if mono_sub { (style::mono(style::DATA), p.text_faint) } else { (FontId::proportional(style::SMALL), p.text_muted) };
                    ui.add(egui::Label::new(RichText::new(sub).font(font).color(color).line_height(Some(16.0))).wrap());
                }
            });
            close = kit::icon_button_ex(ui, icons::X, t("Close"), false, 24.0).clicked();
        });
    });
    close
}

/// The content between the header and the footer (its parts 12 apart). Empty, it still leaves
/// the room the design has between the two.
pub fn body<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::NONE
        .inner_margin(Margin { left: PAD, right: PAD, top: 10, bottom: 18 })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 12.0;
            // Fields are sunken, so they read as places to type.
            let p = style::pal(ui);
            ui.visuals_mut().text_edit_bg_color = Some(p.inset);
            ui.visuals_mut().extreme_bg_color = p.inset;
            add(ui)
        })
        .inner
}

/// A label over what follows it (Small Strong).
pub(super) fn field_label(ui: &mut Ui, text: &str) {
    let p = style::pal(ui);
    ui.label(RichText::new(text).font(style::medium(style::SMALL)).color(p.text));
}

/// A single-line text field the width of the dialog (minus `leave` for what follows it).
fn text_field(ui: &mut Ui, text: &mut String, hint: &str, leave: f32) -> egui::Response {
    let id = ui.next_auto_id();
    let w = (ui.available_width() - leave).max(80.0);
    kit::field(ui, id, text, None, hint, w, false)
}

/// A field in the data font (a folder, a command), `w` wide: as `kit::field`, in Mono 12.
pub(super) fn mono_field(ui: &mut Ui, id: egui::Id, text: &mut String, hint: &str, w: f32) -> egui::Response {
    let p = style::pal(ui);
    let (rect, outer) = ui.allocate_exact_size(vec2(w, 30.0), Sense::click());
    if outer.clicked() {
        ui.memory_mut(|m| m.request_focus(id));
    }
    let focused = ui.ctx().memory(|m| m.has_focus(id));
    if focused {
        ui.painter().rect_stroke(rect.expand(3.0), CornerRadius::same(style::RADIUS + 4), Stroke::new(3.0, style::soft(p.accent, 0.25)), StrokeKind::Inside);
    }
    ui.painter().rect(rect, CornerRadius::same(style::RADIUS + 1), p.inset, Stroke::new(1.0, if focused { p.accent } else { p.border_strong }), StrokeKind::Inside);
    let inner = rect.shrink2(vec2(10.0, 1.0));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::left_to_right(egui::Align::Center)));
    child.add_sized(
        inner.size(),
        egui::TextEdit::singleline(text)
            .id(id)
            .char_limit(4_096)
            .frame(egui::Frame::NONE)
            .margin(Margin::ZERO)
            .font(style::mono(style::MONO))
            .hint_text(RichText::new(hint).font(style::mono(style::MONO)).color(p.text_faint))
            .vertical_align(egui::Align::Center),
    )
}

/// The main button asks (↵ on it, Enter confirms), or destroys something (Danger: no ↵, Enter
/// does nothing, "esc cancel" at the left).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Confirm {
    Primary,
    Danger,
}

/// The usual footer: `hint` at the left ("esc cancel" for a Danger one without), Cancel and the
/// main button at the right. Returns (cancel, ok).
pub(super) fn footer(ui: &mut Ui, hint: Option<&str>, ok: &str, kind: Confirm, enabled: bool) -> (bool, bool) {
    let mut out = (false, false);
    footer_left(
        ui,
        |ui| match hint {
            Some(h) => self::hint(ui, h),
            None if kind == Confirm::Danger => esc_hint(ui),
            None => {}
        },
        |ui| {
            let okr = ui
                .add_enabled_ui(enabled, |ui| match kind {
                    Confirm::Primary => kit::button_keys(ui, kit::Kind::Primary, None, ok, Some("↵"), false),
                    Confirm::Danger => kit::button_ex(ui, kit::Kind::Danger, None, ok, false),
                })
                .inner;
            #[cfg(debug_assertions)]
            crate::devtest::record("dialog-ok", okr.rect);
            out.1 = okr.clicked();
            out.0 = kit::secondary(ui, None, t("Cancel")).clicked();
        },
    );
    out
}

/// A footer's quiet hint at its left (Mono Small, tertiary).
pub fn hint(ui: &mut Ui, text: &str) {
    let p = style::pal(ui);
    ui.add(egui::Label::new(RichText::new(text).font(style::mono(style::DATA)).color(p.text_faint)).truncate());
}

/// A footer's hint that does something when clicked ("Run anyway", "Review first").
pub fn hint_link(ui: &mut Ui, text: &str) -> egui::Response {
    let p = style::pal(ui);
    let g = ui.painter().layout_no_wrap(text.to_string(), style::mono(style::DATA), Color32::PLACEHOLDER);
    let (rect, resp) = ui.allocate_exact_size(vec2(g.size().x, style::CONTROL_H), Sense::click());
    let hovered = resp.hovered();
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, text));
    let pos = pos2(rect.left(), rect.center().y - g.size().y / 2.0);
    let w = g.size().x;
    ui.painter().galley(pos, g, if hovered { p.text } else { p.text_faint });
    if hovered {
        ui.painter().hline(rect.left()..=rect.left() + w, pos.y + 14.0, Stroke::new(1.0, p.text_muted));
    }
    resp
}

/// "esc cancel" at a footer's left.
pub fn esc_hint(ui: &mut Ui) {
    hint(ui, &format!("esc {}", t("cancel")));
}

/// A footer with its own buttons: `hint` at the left, and what `buttons` adds at the right
/// (right to left: the main button first).
pub fn footer_with(ui: &mut Ui, hint: Option<&str>, buttons: impl FnOnce(&mut Ui)) {
    footer_left(
        ui,
        |ui| {
            if let Some(h) = hint {
                self::hint(ui, h);
            }
        },
        buttons,
    );
}

/// The footer, on the hover fill: what `left` adds at its left (a hint, a quiet choice) and
/// `buttons` at its right (right to left: the main button first). The buttons are placed
/// first, so a long hint is cut before it reaches them.
pub fn footer_left(ui: &mut Ui, left: impl FnOnce(&mut Ui), buttons: impl FnOnce(&mut Ui)) {
    let p = style::pal(ui);
    let r = style::RADIUS_DIALOG - 1;
    egui::Frame::NONE
        .fill(p.hover)
        .corner_radius(CornerRadius { nw: 0, ne: 0, sw: r, se: r })
        .inner_margin(Margin { left: PAD, right: 16, top: 12, bottom: 12 })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.set_min_height(style::CONTROL_H);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    buttons(ui);
                    ui.add_space(8.0);
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        left(ui);
                    });
                });
            });
        });
}

/// Programs that will be stopped and files not saved, in an inset well: rows of 28, the
/// program (an agent's logo, a terminal, a file), and what it is about at the right.
fn busy_list(ui: &mut Ui, items: &[Busy]) {
    let p = style::pal(ui);
    // "{name} · worktree, its folder stays", as Remove builds it.
    let worktree_tail = tf("{} · worktree, its folder stays", &[""]);
    egui::Frame::NONE
        .fill(p.inset)
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::vertical().id_salt("dlg-busy-list").max_height(180.0).auto_shrink([false, true]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for b in items {
                    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
                    let worktree = !b.file && b.text.ends_with(&worktree_tail);
                    let (text, detail) = match b.text.rsplit_once(" · ") {
                        Some((a, d)) => (a.to_string(), d.to_string()),
                        None if b.file => (b.text.clone(), String::new()),
                        None => (b.text.clone(), t("running").to_string()),
                    };
                    let agent = if b.file || worktree { None } else { AgentKind::ALL.into_iter().find(|a| a.label() == text) };
                    let painter = ui.painter();
                    let cy = r.center().y;
                    let icon_c = pos2(r.left() + 10.0 + 7.0, cy);
                    if b.file {
                        painter.text(icon_c, Align2::CENTER_CENTER, icons::FILE_CODE, style::icon_font(14.0), p.warn);
                    } else if worktree {
                        painter.text(icon_c, Align2::CENTER_CENTER, icons::GIT_FORK, style::icon_font(14.0), p.text_muted);
                    } else if !agent.is_some_and(|a| super::agent_logo::paint(painter, Rect::from_center_size(icon_c, vec2(14.0, 14.0)), a, p.text, false)) {
                        painter.text(icon_c, Align2::CENTER_CENTER, icons::TERMINAL_WINDOW, style::icon_font(14.0), p.text_muted);
                    }
                    let mut right = r.right() - 10.0;
                    if !detail.is_empty() {
                        let g = painter.layout_no_wrap(detail, FontId::proportional(style::SMALL), p.text_faint);
                        right -= g.size().x;
                        painter.galley(pos2(right, cy - g.size().y / 2.0), g, p.text_faint);
                        right -= 8.0;
                    }
                    let x = r.left() + 10.0 + 14.0 + 8.0;
                    let font = if agent.is_some() || worktree { FontId::proportional(style::SMALL) } else { style::mono(style::DATA) };
                    let mut job = egui::text::LayoutJob::simple_singleline(text, font, p.text);
                    job.wrap = egui::text::TextWrapping::truncate_at_width((right - x).max(20.0));
                    let g = painter.layout_job(job);
                    painter.galley(pos2(x, cy - g.size().y / 2.0), g, p.text);
                }
            });
        });
}

/// Projects in an inset well (rows of 28: a folder, the name, a quiet note at the right).
fn project_list(ui: &mut Ui, rows: &[(String, String)]) {
    let p = style::pal(ui);
    egui::Frame::NONE.fill(p.inset).corner_radius(CornerRadius::same(8)).inner_margin(Margin::same(4)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        egui::ScrollArea::vertical().id_salt("dlg-project-list").max_height(180.0).auto_shrink([false, true]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for (name, note) in rows {
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
                let painter = ui.painter();
                let cy = r.center().y;
                painter.text(pos2(r.left() + 10.0 + 7.0, cy), Align2::CENTER_CENTER, icons::FOLDER_SIMPLE, style::icon_fill(14.0), p.folder);
                let g = painter.layout_no_wrap(note.clone(), FontId::proportional(style::SMALL), p.text_faint);
                let right = r.right() - 10.0 - g.size().x;
                painter.galley(pos2(right, cy - g.size().y / 2.0), g, p.text_faint);
                let x = r.left() + 10.0 + 14.0 + 8.0;
                let mut job = egui::text::LayoutJob::simple_singleline(name.clone(), FontId::proportional(style::SMALL), p.text);
                job.wrap = egui::text::TextWrapping::truncate_at_width((right - 8.0 - x).max(20.0));
                let g = painter.layout_job(job);
                painter.galley(pos2(x, cy - g.size().y / 2.0), g, p.text);
            }
        });
    });
}

/// A browser profile's colours to pick from (the one picked ringed).
fn colour_swatches(ui: &mut Ui, color: &mut u8) {
    let p = style::pal(ui);
    let dark = ui.visuals().dark_mode;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        field_label(ui, t("Colour"));
        ui.add_space(4.0);
        for i in 1..crate::web_profiles::COLORS {
            let (r, resp) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::click());
            #[cfg(debug_assertions)]
            crate::devtest::record(format!("web-profile-color:{i}"), r);
            let c = crate::web_profiles::color(i, &p, dark);
            if *color == i {
                ui.painter().circle_stroke(r.center(), 12.5, Stroke::new(2.0, p.text_muted));
            }
            ui.painter().circle_filled(r.center(), if *color == i { 9.0 } else { 10.0 }, c);
            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                *color = i;
            }
        }
    });
}

/// A checkbox and its label, the whole row clickable.
fn checkbox_row(ui: &mut Ui, on: &mut bool, text: &str, key: &str) {
    let p = style::pal(ui);
    let g = ui.painter().layout_no_wrap(text.to_string(), FontId::proportional(style::SMALL), p.text);
    let (r, resp) = ui.allocate_exact_size(vec2(16.0 + 9.0 + g.size().x, 20.0), Sense::click());
    #[cfg(debug_assertions)]
    crate::devtest::record(key.to_string(), r);
    #[cfg(not(debug_assertions))]
    let _ = key;
    let bx = Rect::from_center_size(pos2(r.left() + 8.0, r.center().y), vec2(16.0, 16.0));
    kit::paint_checkbox(ui.painter(), bx, *on, resp.hovered(), &p);
    ui.painter().galley(pos2(r.left() + 25.0, r.center().y - g.size().y / 2.0), g, p.text);
    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
        *on = !*on;
    }
}

/// A quiet sentence under a dialog's body (Small, tertiary).
fn note(ui: &mut Ui, text: &str) {
    let p = style::pal(ui);
    ui.add(egui::Label::new(RichText::new(text).size(style::SMALL).color(p.text_faint).line_height(Some(16.0))).wrap());
}

/// An agent's avatar (L 28, M 20, S 16): its mark on a quiet tile; a terminal for a program
/// that isn't one.
pub(super) fn paint_agent_avatar(painter: &egui::Painter, rect: Rect, agent: Option<AgentKind>, p: &style::Palette) {
    let s = rect.width();
    let r = if s >= 26.0 { 7 } else if s >= 19.0 { 5 } else { 4 };
    painter.rect_filled(rect, CornerRadius::same(r), p.subtle);
    let m = (s * 0.68).round();
    let mark = Rect::from_center_size(rect.center(), vec2(m, m));
    if !agent.is_some_and(|a| super::agent_logo::paint(painter, mark, a, p.text, false)) {
        painter.text(rect.center(), Align2::CENTER_CENTER, icons::TERMINAL, style::icon_font((s * 0.6).round()), p.text_muted);
    }
}

impl App {
    pub fn dialogs(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.dialog.take() else { return };
        let mut keep = true;
        let account_popup_was_open =
            matches!(&dialog, Dialog::Settings(super::settings::SettingsPage::Accounts)) && self.profile_draft.is_some();
        let enter = ctx.input(|i| i.key_pressed(Key::Enter));
        let dark_mode = ctx.global_style().visuals.dark_mode;
        let p = style::palette(dark_mode);
        let modal = egui::Modal::new(egui::Id::new("dialog"))
            .frame(frame(ctx))
            .backdrop_color(scrim(dark_mode))
            .show(ctx, |ui| match &mut dialog {
                Dialog::InitGit(id, folder) => {
                    begin(ui, 450.0);
                    keep = !header(ui, icons::GIT_BRANCH, p.accent, t("Initialize Git?"), None);
                    body(ui, |ui| {
                        ui.add(egui::Label::new(RichText::new(folder.display().to_string()).font(style::mono(style::DATA))).wrap());
                        note(ui, t("This creates a local repository. No files will be staged, committed or pushed."));
                        note(ui, t("Review your .gitignore and make the first commit in Changes to enable worktrees."));
                    });
                    let (cancel, ok) = footer(ui, None, t("Initialize Git"), Confirm::Primary, true);
                    if keep && !cancel && (ok || enter) {
                        self.initialize_git(ctx, *id, folder.clone());
                        keep = false;
                    }
                    keep &= !cancel;
                }
                Dialog::AddProject { path, then, found } => {
                    begin(ui, W_FORM);
                    if header(ui, icons::FOLDER_SIMPLE_PLUS, p.accent, t("Add project"), Some(t("Its terminals start in this folder."))) {
                        keep = false;
                    }
                    let presets = self.run_agent_presets();
                    let next_color = {
                        let (r, g, b) = crate::project::COLORS[self.projects.len() % crate::project::COLORS.len()];
                        Color32::from_rgb(r, g, b)
                    };
                    body(ui, |ui| {
                        // Label at the left (70), the control at the right.
                        let row = |ui: &mut Ui, label: &str, add: &mut dyn FnMut(&mut Ui)| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 10.0;
                                let (r, _) = ui.allocate_exact_size(vec2(70.0, 30.0), Sense::hover());
                                ui.painter().text(r.left_center(), Align2::LEFT_CENTER, label, FontId::proportional(style::SMALL), p.text_faint);
                                add(ui);
                            });
                        };
                        row(ui, t("Folder"), &mut |ui| {
                            let choose_w = kit::button_width(ui, Some(icons::FOLDER_OPEN), t("Choose…"), None, false);
                            let w = (ui.available_width() - choose_w - 10.0).max(80.0);
                            let id = egui::Id::new("add-project-folder");
                            let r = mono_field(ui, id, path, "~/code/app", w);
                            let init_id = egui::Id::new("add-project-init-focus");
                            if !ui.data(|d| d.get_temp::<bool>(init_id).unwrap_or(false)) {
                                ui.data_mut(|d| d.insert_temp(init_id, true));
                                r.request_focus();
                            }
                            if kit::button_ex(ui, kit::Kind::Secondary, Some(icons::FOLDER_OPEN), t("Choose…"), false).clicked()
                                && let Some(dir) = rfd::FileDialog::new().pick_folder()
                            {
                                *path = dir.display().to_string();
                            }
                        });
                        // What is at that folder (looked at again when the path changes): its
                        // letter in the colour it will get, its kind and branch.
                        let typed = path.trim().to_string();
                        let letters_id = egui::Id::new("add-project-letters");
                        if found.as_ref().is_none_or(|(checked, _)| *checked != typed) {
                            let summary = folder_summary(&typed);
                            let letters = if summary.is_some() {
                                let dir = crate::app::absolute(&typed);
                                let folder = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                                crate::project::initial(&folder)
                            } else {
                                String::new()
                            };
                            ui.data_mut(|d| d.insert_temp(letters_id, (typed.clone(), letters)));
                            *found = Some((typed.clone(), summary));
                        }
                        if let Some((_, Some(line))) = found.as_ref() {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 10.0;
                                ui.allocate_exact_size(vec2(70.0, 1.0), Sense::hover());
                                let w = ui.available_width();
                                let (r, _) = ui.allocate_exact_size(vec2(w, 36.0), Sense::hover());
                                let dark = ui.visuals().dark_mode;
                                ui.painter().rect_filled(r, CornerRadius::same(8), p.hover);
                                let letters = ui
                                    .data(|d| d.get_temp::<(String, String)>(letters_id))
                                    .filter(|(k, _)| k == &typed)
                                    .map(|(_, l)| l)
                                    .unwrap_or_else(|| {
                                        let dir = crate::app::absolute(&typed);
                                        let folder = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                                        crate::project::initial(&folder)
                                    });
                                let tile = Rect::from_min_size(pos2(r.left() + 10.0, r.center().y - 10.0), vec2(20.0, 20.0));
                                kit::paint_project_tile(ui.painter(), tile, &letters, next_color, dark);
                                // "TypeScript · ⑂ main".
                                let small = FontId::proportional(style::SMALL);
                                let mut job = egui::text::LayoutJob::default();
                                let parts: Vec<&str> = line.split(" · ").collect();
                                job.append(parts.first().copied().unwrap_or(""), 0.0, egui::TextFormat::simple(small.clone(), p.text_muted));
                                if let Some(branch) = parts.get(1) {
                                    job.append(" ·", 0.0, egui::TextFormat::simple(small, p.text_muted));
                                    job.append(icons::GIT_BRANCH, 8.0, egui::TextFormat::simple(style::icon_font(12.0), p.text_faint));
                                    job.append(branch, 8.0, egui::TextFormat::simple(style::mono(style::DATA), p.text_muted));
                                }
                                job.wrap = egui::text::TextWrapping::truncate_at_width(w - 48.0);
                                let g = ui.painter().layout_job(job);
                                ui.painter().galley(pos2(tile.right() + 8.0, r.center().y - g.size().y / 2.0), g, p.text_muted);
                            });
                        }
                        // An agent to start in it once added.
                        row(ui, t("Then run"), &mut |ui| {
                            let mut options = vec![kit::Seg::new(t("Nothing"), "")];
                            options.extend(presets.iter().map(|x| kit::Seg::new(if x.id == "antigravity" { t("Agy") } else { x.name.as_str() }, x.command.as_str())));
                            if let Some(i) = kit::segmented(ui, &options, *then) {
                                *then = i;
                            }
                        });
                    });
                    let ready = !path.trim().is_empty();
                    let (cancel, ok) = footer(ui, None, t("Add project"), Confirm::Primary, ready);
                    if cancel {
                        keep = false;
                    }
                    if (ok || enter) && ready {
                        let p = crate::app::absolute(path.trim());
                        self.actions.push(Action::AddProjectPath(p));
                        if *then > 0
                            && let Some(preset) = presets.get(*then - 1)
                        {
                            self.actions.push(Action::RunAgent(preset.id.clone(), crate::actions::Launch::New, 0, None));
                        }
                        keep = false;
                    }
                }
                Dialog::ConfirmUninstall(agent) => {
                    begin(ui, W_LIST);
                    if header(
                        ui,
                        icons::PLUGS,
                        p.warn,
                        &tf("Uninstall hooks for {}?", &[agent.label()]),
                        Some(t("Its settings file goes back to how it was before Install; changes you made since are kept.")),
                    ) {
                        keep = false;
                        self.actions.push(Action::Integrations);
                    }
                    body(ui, |_| {});
                    let (cancel, ok) = footer(ui, None, t("Uninstall"), Confirm::Danger, true);
                    if cancel {
                        keep = false;
                        self.actions.push(Action::Integrations);
                    }
                    if ok {
                        self.actions.push(Action::UninstallNow(*agent));
                        self.actions.push(Action::Integrations);
                        keep = false;
                    }
                }
                Dialog::WorkerMessage { parent, child, generation, question, text, error } => {
                    let current = self.panes.get(child).is_some_and(|p| p.generation == *generation)
                        && self.session_parent(*child) == Some(*parent) && self.team.read_only(*child);
                    let asking = self.team.message_question(*child);
                    let valid = current && question.as_deref() == asking.map(|q| q.0);
                    begin(ui, W_FORM);
                    let title = if question.is_some() { t("Answer question") } else { t("Send task") };
                    if header(ui, icons::ARROW_ELBOW_DOWN_RIGHT, p.accent, title, Some(&self.session_name(*child))) {
                        keep = false;
                    }
                    body(ui, |ui| {
                        // Keep the footer accessible for long questions, tasks and small windows.
                        egui::ScrollArea::vertical().id_salt(("worker-message", *child))
                            .max_height((ui.ctx().content_rect().height() - 210.0).clamp(100.0, 480.0))
                            .auto_shrink([false, true]).show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 8.0;
                                if !valid { ui.colored_label(p.warn, t("The child or question changed. Reopen this dialog.")); }
                                else if let Some((_, prompt)) = asking { ui.label(prompt); }
                                let input = ui.add(egui::TextEdit::multiline(text).desired_rows(4).desired_width(f32::INFINITY));
                                #[cfg(debug_assertions)]
                                crate::devtest::record("tree-input", input.rect.intersect(ui.clip_rect()));
                                if ui.memory(|m| m.focused().is_none()) { input.request_focus(); }
                                if !error.is_empty() { ui.colored_label(p.err, error.as_str()); }
                            });
                    });
                    let ready = valid && !text.trim().is_empty();
                    let (cancel, send) = footer(ui, None, t("Send"), Confirm::Primary, ready);
                    if cancel { keep = false; }
                    if keep && send && ready {
                        match self.send_worker_message(ctx, *parent, *child, question.as_deref(), text) {
                            Ok(()) => keep = false,
                            Err(e) => *error = e,
                        }
                    }
                }
                Dialog::Impact { project, path, revision, at } => {
                    begin(ui, W_FORM);
                    let file = path.file_name().and_then(|name| name.to_str());
                    keep = !header(ui, icons::MAGNIFYING_GLASS, p.accent, t("Impact analysis"), file);
                    body(ui, |ui| {
                        let current = self.editors.get(project).and_then(|e| e.file())
                            .is_some_and(|f| f.path == *path && f.rev == *revision);
                        if !current {
                            ui.weak(t("The source changed. Reopen this dialog."));
                        } else if let Some(summary) = self.impact_summary(*project, path, *revision, *at) {
                            let mut rows = summary.lines();
                            let _label = ui.strong(rows.next().unwrap_or_default());
                            #[cfg(debug_assertions)]
                            crate::devtest::record("impact-results", _label.rect);
                            egui::ScrollArea::vertical().max_height(280.0).show(ui, |ui| {
                                for row in rows { ui.monospace(row); }
                            });
                        } else {
                            ui.weak(t("No reference list available yet."));
                        }
                    });
                }
                Dialog::RunAgent { selected, place, wt, options } => {
                    keep = self.run_agent_dialog(ui, selected, place, wt, options, enter);
                }
                Dialog::MergeWorktree { id, commit_first, message, message_init, committing, error } => {
                    keep = self.merge_worktree_dialog(ui, *id, commit_first, message, message_init, committing, error, enter);
                }
                Dialog::RemoveWorktree(id, branch) => {
                    keep = self.remove_worktree_dialog(ui, *id, branch);
                }
                Dialog::WorktreeSetup { id, copy, adding, run, fresh } => {
                    keep = self.worktree_setup_dialog(ui, *id, copy, adding, run, fresh, enter);
                }
                Dialog::AgentMissing { preset, launch, place, profile, program, npm } => {
                    keep = self.agent_missing_dialog(ui, preset, launch, *place, profile.as_deref(), program, *npm, enter);
                }
                Dialog::ConfirmCloseFile(project, path, name) => {
                    begin(ui, W_LIST);
                    if header(ui, icons::FLOPPY_DISK, p.warn, &tf("Save changes to {}?", &[name]), Some(t("Your changes are lost if you don’t save them."))) {
                        keep = false;
                    }
                    // The file: its path in the project, and how many lines were edited.
                    let root = self.project(*project).map(|x| (x.path.clone(), x.name.clone()));
                    let edited = self.editors.get(project).and_then(|e| e.files.iter().find(|f| f.path == *path)).map(|f| {
                        let (a, b): (Vec<&str>, Vec<&str>) = (f.saved.lines().collect(), f.text.lines().collect());
                        (0..a.len().max(b.len())).filter(|i| a.get(*i) != b.get(*i)).count()
                    });
                    body(ui, |ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::hover());
                        ui.painter().rect_filled(r, CornerRadius::same(8), p.inset);
                        ui.painter().text(pos2(r.left() + 12.0 + 7.0, r.center().y), Align2::CENTER_CENTER, icons::FILE_CODE, style::icon_font(14.0), p.text_muted);
                        let rel = root.as_ref().and_then(|(dir, _)| path.strip_prefix(dir).ok()).map_or_else(|| path.display().to_string(), |r| r.display().to_string());
                        let mut right = r.right() - 12.0;
                        let mut what = Vec::new();
                        if let Some((_, pname)) = &root {
                            what.push(pname.clone());
                        }
                        if let Some(n) = edited.filter(|n| *n > 0) {
                            what.push(crate::i18n::count(n, t("1 line edited"), t("{} lines edited")));
                        }
                        if !what.is_empty() {
                            let g = ui.painter().layout_no_wrap(what.join(" · "), FontId::proportional(style::SMALL), p.text_faint);
                            right -= g.size().x;
                            ui.painter().galley(pos2(right, r.center().y - g.size().y / 2.0), g, p.text_faint);
                            right -= 8.0;
                        }
                        let x = r.left() + 12.0 + 14.0 + 8.0;
                        let mut job = egui::text::LayoutJob::simple_singleline(rel, style::mono(style::DATA), p.text);
                        job.wrap = egui::text::TextWrapping::truncate_at_width((right - x).max(20.0));
                        let g = ui.painter().layout_job(job);
                        ui.painter().galley(pos2(x, r.center().y - g.size().y / 2.0), g, p.text);
                    });
                    let mut save = enter;
                    // ⌘⌫ (Ctrl+⌫) is Don't Save, as in the system's own dialogs.
                    let (mut discard, mut cancel) = (ui.input(|i| i.modifiers.command && i.key_pressed(Key::Backspace)), false);
                    footer_left(
                        ui,
                        |ui| {
                            discard |= hint_link(ui, &format!("⌫ {}", t("don’t save"))).clicked();
                        },
                        |ui| {
                            let okr = kit::button_keys(ui, kit::Kind::Primary, None, t("Save"), Some("↵"), false);
                            #[cfg(debug_assertions)]
                            crate::devtest::record("dialog-ok", okr.rect);
                            save |= okr.clicked();
                            cancel = kit::secondary(ui, None, t("Cancel")).clicked();
                        },
                    );
                    if cancel {
                        keep = false;
                    }
                    if discard {
                        self.actions.push(Action::DiscardAndCloseFile(*project, path.clone()));
                        keep = false;
                        save = false;
                    }
                    if save {
                        self.actions.push(Action::SaveAndCloseFile(*project, path.clone()));
                        keep = false;
                    }
                }
                Dialog::ConfirmQuit(busy) => {
                    begin(ui, W_LIST);
                    if header(
                        ui,
                        icons::SIGN_OUT,
                        p.err,
                        t("Quit TernaryCode?"),
                        Some(t("Programs still running are stopped, and changes not saved are lost.")),
                    ) {
                        keep = false;
                    }
                    body(ui, |ui| {
                        busy_list(ui, busy);
                        note(ui, t("Closing the window instead keeps them running in the background."));
                    });
                    let (cancel, ok) = footer(ui, None, t("Quit"), Confirm::Danger, true);
                    if cancel {
                        keep = false;
                    }
                    if ok {
                        self.actions.push(Action::QuitNow);
                        keep = false;
                    }
                }
                Dialog::ConfirmUpdate(busy) => {
                    begin(ui, W_LIST);
                    // Restarting in place, the programs keep running: only unsaved files are
                    // listed.
                    let in_place = crate::update::restarts_in_place();
                    let (lost, after) = if in_place {
                        (t("Changes not saved are lost."), t("TernaryCode restarts as the new version; programs and agents keep running."))
                    } else {
                        (
                            t("Programs still running are stopped, and changes not saved are lost."),
                            t("TernaryCode opens again with your projects and tabs; agents that support it can be resumed."),
                        )
                    };
                    if header(ui, icons::ARROW_CIRCLE_UP, p.warn, t("Restart to update?"), Some(lost)) {
                        keep = false;
                    }
                    body(ui, |ui| {
                        busy_list(ui, busy);
                        note(ui, after);
                    });
                    let (cancel, ok) = footer(ui, None, t("Restart and update"), Confirm::Danger, true);
                    if cancel {
                        keep = false;
                    }
                    if ok {
                        self.actions.push(Action::RestartToUpdateNow);
                        keep = false;
                    }
                }
                Dialog::ConfirmRemove(id, busy) => {
                    begin(ui, W_LIST);
                    let name = self.project(*id).map(|x| x.name.clone()).unwrap_or_default();
                    let sub = if busy.iter().any(|b| b.file) {
                        t("The folder is not deleted. Programs still running are stopped, and changes not saved are lost.")
                    } else {
                        t("The folder is not deleted. Programs still running are stopped.")
                    };
                    if header(ui, icons::TRASH, p.err, &tf("Remove {} from the workspace?", &[&name]), Some(sub)) {
                        keep = false;
                    }
                    body(ui, |ui| busy_list(ui, busy));
                    let (cancel, ok) = footer(ui, None, t("Remove"), Confirm::Danger, true);
                    if cancel {
                        keep = false;
                    }
                    if ok {
                        self.actions.push(Action::RemoveProjectNow(*id));
                        keep = false;
                    }
                }
                Dialog::ConfirmTrash(path) => {
                    begin(ui, W_CONFIRM);
                    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    if header(ui, icons::TRASH, p.err, &tf("Move \"{}\" to the Trash?", &[&name]), Some(t("You can put it back from the Trash."))) {
                        keep = false;
                    }
                    body(ui, |_| {});
                    let (cancel, ok) = footer(ui, None, t("Move to Trash"), Confirm::Danger, true);
                    if cancel {
                        keep = false;
                    }
                    if ok {
                        self.actions.push(Action::TrashPathNow(path.clone()));
                        keep = false;
                    }
                }
                Dialog::ConfirmTrashMany(paths) => {
                    begin(ui, W_CONFIRM);
                    if header(
                        ui,
                        icons::TRASH,
                        p.err,
                        &tf("Move {} items to the Trash?", &[&paths.len().to_string()]),
                        Some(t("You can put them back from the Trash.")),
                    ) {
                        keep = false;
                    }
                    body(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 3.0;
                        for path in paths.iter().take(6) {
                            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                            ui.label(egui::RichText::new(name).font(style::mono(style::DATA)).color(p.text_muted));
                        }
                        if paths.len() > 6 {
                            ui.label(
                                egui::RichText::new(tf("… and {} more", &[&(paths.len() - 6).to_string()]))
                                    .size(style::SMALL)
                                    .color(p.text_faint),
                            );
                        }
                    });
                    let (cancel, ok) = footer(ui, None, t("Move to Trash"), Confirm::Danger, true);
                    if cancel {
                        keep = false;
                    }
                    if ok {
                        self.actions.push(Action::TrashPathsNow(paths.clone()));
                        keep = false;
                    }
                }
                Dialog::ConfirmSwitchWebProfile { owner, choice, pages } => {
                    begin(ui, W_CONFIRM);
                    if header(ui, icons::GLOBE, p.err, t("Switch browser profile?"),
                        Some(t("These pages will reload. Unsaved edits may be lost and active tasks will stop.")))
                    {
                        keep = false;
                    }
                    body(ui, |ui| project_list(ui, pages));
                    let (cancel, ok) = footer(ui, None, t("Switch profile"), Confirm::Danger, true);
                    if cancel { keep = false; }
                    if ok {
                        self.switch_web_profile(*owner, choice.clone(), true);
                        keep = false;
                    }
                }
                Dialog::ConfirmClearBrowsing(store) => {
                    begin(ui, W_CONFIRM);
                    // With Default the only profile: every page; else the one profile's.
                    let only = self.settings.web_profiles.is_empty() || !crate::browser::profiles_supported();
                    let (title, sub) = if only {
                        (t("Clear logins, cookies and history?").to_string(), t("Every browser page is signed out of every site, in every project. This can't be undone."))
                    } else {
                        (
                            tf("Clear {}'s logins, cookies and history?", &[&self.web_profile_name(store.as_deref())]),
                            t("Its pages are signed out of every site. Other profiles keep theirs. This can't be undone."),
                        )
                    };
                    if header(ui, icons::TRASH, p.err, &title, Some(sub)) {
                        keep = false;
                    }
                    let rows: Vec<(String, String)> = if only {
                        Vec::new()
                    } else {
                        self.projects_on_store(store.as_deref())
                            .into_iter()
                            .map(|(id, name)| {
                                let n = self.panel_of(id).map_or(0, |panel| panel.pages.len());
                                (name, crate::i18n::count(n, "1 page", "{} pages"))
                            })
                            .collect()
                    };
                    body(ui, |ui| {
                        if !rows.is_empty() {
                            project_list(ui, &rows);
                        }
                    });
                    let (cancel, ok) = footer(ui, None, t("Clear"), Confirm::Danger, true);
                    if cancel {
                        keep = false;
                    }
                    if ok {
                        self.actions.push(Action::ClearWebProfileNow(store.clone()));
                        keep = false;
                    }
                }
                Dialog::ConfirmDeleteWebProfile(id) => {
                    begin(ui, W_CONFIRM);
                    let name = self.web_profile_name(Some(id));
                    // Where its projects go: Global, or Default when it is Global itself.
                    let global = self.global_web_store();
                    let to = if global.as_deref() == Some(id.as_str()) { self.web_profile_name(None) } else { self.web_profile_name(global.as_deref()) };
                    let sub = if global.as_deref() == Some(id.as_str()) {
                        tf("Its logins and cookies are deleted. The projects that use it go back to {}.", &[&to])
                    } else {
                        tf("Its logins and cookies are deleted. The projects that use it go back to Global ({}).", &[&to])
                    };
                    if header(ui, icons::TRASH, p.err, &tf("Delete {}?", &[&name]), Some(&sub)) {
                        keep = false;
                    }
                    let rows: Vec<(String, String)> = self.projects_on_store(Some(id)).into_iter().map(|(_, n)| (n, format!("→ {to}"))).collect();
                    body(ui, |ui| {
                        if !rows.is_empty() {
                            project_list(ui, &rows);
                        }
                    });
                    let (cancel, ok) = footer(ui, None, t("Delete"), Confirm::Danger, true);
                    if cancel {
                        keep = false;
                    }
                    if ok {
                        self.actions.push(Action::DeleteWebProfileNow(id.clone()));
                        keep = false;
                    }
                }
                Dialog::WebProfile { editing, name, color, project, use_it } => {
                    begin(ui, W_CONFIRM);
                    let new = editing.is_none();
                    let is_default = matches!(editing, Some(None));
                    let (icon, title, sub) = if new {
                        (icons::USER_PLUS, t("New browser profile"), Some(t("Its own logins, cookies and site permissions. Sign in once; every project that uses it stays signed in.")))
                    } else {
                        (icons::PENCIL_SIMPLE, t("Rename browser profile"), None)
                    };
                    if header(ui, icon, p.accent, title, sub) {
                        keep = false;
                    }
                    let project_name = project.and_then(|id| self.project(id)).map(|x| x.name.clone());
                    body(ui, |ui| {
                        let r = text_field(ui, name, t("Name, like Work or Client Acme"), 0.0);
                        let init_id = egui::Id::new("web-profile-init-focus");
                        if !ui.data(|d| d.get_temp::<bool>(init_id).unwrap_or(false)) {
                            ui.data_mut(|d| d.insert_temp(init_id, true));
                            r.request_focus();
                        }
                        if !is_default {
                            ui.add_space(14.0);
                            colour_swatches(ui, color);
                        }
                        if let Some(pname) = &project_name {
                            ui.add_space(14.0);
                            checkbox_row(ui, use_it, &tf("Use for {}", &[pname]), "web-profile-use");
                        }
                    });
                    let ready = !name.trim().is_empty();
                    let (cancel, ok) = footer(ui, None, if new { t("Create") } else { t("Save") }, Confirm::Primary, ready);
                    if cancel {
                        keep = false;
                    }
                    if (ok || enter) && ready {
                        match editing {
                            None => self.actions.push(Action::CreateWebProfile { name: name.trim().to_string(), color: *color, project: project.filter(|_| *use_it) }),
                            Some(store) => self.actions.push(Action::SaveWebProfile { store: store.clone(), name: name.trim().to_string(), color: *color }),
                        }
                        keep = false;
                    }
                }
                Dialog::ConfirmClosePane(id, what) => {
                    begin(ui, W_CONFIRM);
                    if header(ui, icons::WARNING, p.err, t("Close this pane?"), Some(t("Active work may stop, drafts may be discarded, and linked children may lose their parent."))) {
                        keep = false;
                    }
                    // What runs: its name, its process group, since when, the project.
                    let pane = self.panes.get(id);
                    let pgid = pane.and_then(|x| x.session.as_ref()).and_then(|s| s.pty.foreground_pgid());
                    let since = pane.map(|x| super::status::age(x.tracker.since));
                    let project = self.projects.iter().find(|x| x.panes().contains(id)).map(|x| x.name.clone());
                    body(ui, |ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 58.0), Sense::hover());
                        ui.painter().rect_filled(r, CornerRadius::same(8), p.inset);
                        super::status::paint_glyph(ui.painter(), pos2(r.left() + 12.0 + 7.0, r.center().y), tc_core::status::Status::Running, &p, 14.0);
                        let x = r.left() + 12.0 + 14.0 + 10.0;
                        let max_w = (r.right() - 12.0 - x).max(20.0);
                        let mut job1 = egui::text::LayoutJob::simple_singleline(what.clone(), style::mono(style::MONO), p.text);
                        job1.wrap = egui::text::TextWrapping::truncate_at_width(max_w);
                        let g1 = ui.painter().layout_job(job1);
                        ui.painter().galley(pos2(x, r.top() + 12.0 + (16.0 - g1.size().y) / 2.0), g1, p.text);
                        let mut parts = Vec::new();
                        if let Some(g) = pgid {
                            parts.push(tf("pid {}", &[&g.to_string()]));
                        }
                        if let Some(a) = since {
                            parts.push(tf("running {}", &[&a]));
                        }
                        if let Some(n) = project {
                            parts.push(n);
                        }
                        let mut job2 = egui::text::LayoutJob::simple_singleline(parts.join(" · "), FontId::proportional(style::SMALL), p.text_faint);
                        job2.wrap = egui::text::TextWrapping::truncate_at_width(max_w);
                        let g2 = ui.painter().layout_job(job2);
                        ui.painter().galley(pos2(x, r.top() + 12.0 + 18.0 + (16.0 - g2.size().y) / 2.0), g2, p.text_faint);
                    });
                    let (cancel, ok) = footer(ui, None, t("Close pane"), Confirm::Danger, true);
                    if cancel {
                        keep = false;
                    }
                    if ok {
                        self.actions.push(Action::ClosePaneNow(*id));
                        keep = false;
                    }
                }
                Dialog::ConfirmCloseTab(panes, busy) => {
                    begin(ui, W_LIST);
                    if header(ui, icons::WARNING, p.err, t("Close this tab?"), Some(t("Active work may stop, drafts may be discarded, and linked children may lose their parent."))) {
                        keep = false;
                    }
                    body(ui, |ui| busy_list(ui, busy));
                    let (cancel, ok) = footer(ui, None, t("Close tab"), Confirm::Danger, true);
                    if cancel {
                        keep = false;
                    }
                    if ok {
                        for id in panes { self.actions.push(Action::ClosePaneNow(*id)); }
                        keep = false;
                    }
                }
                Dialog::RenamePane(id, name) => {
                    begin(ui, W_CONFIRM);
                    if header(ui, icons::PENCIL_SIMPLE, p.accent, t("Rename pane"), Some(t("Leave it empty to name it after what runs in it."))) {
                        keep = false;
                    }
                    body(ui, |ui| {
                        let r = text_field(ui, name, "", 0.0);
                        let init_id = egui::Id::new("rename-pane-init-focus");
                        if !ui.data(|d| d.get_temp::<bool>(init_id).unwrap_or(false)) {
                            ui.data_mut(|d| d.insert_temp(init_id, true));
                            r.request_focus();
                        }
                    });
                    let (cancel, ok) = footer(ui, None, t("Rename"), Confirm::Primary, true);
                    if cancel {
                        keep = false;
                    }
                    if ok || enter {
                        self.actions.push(Action::RenamePane(*id, name.trim().to_string()));
                        keep = false;
                    }
                }
                Dialog::Install(plan, diff) => {
                    begin(ui, W_WIDE);
                    if header(
                        ui,
                        icons::PLUGS,
                        p.accent,
                        &tf("Install hooks for {}?", &[plan.agent.label()]),
                        Some(t("So agents you start by hand report Needs input, Done and Failed too.")),
                    ) {
                        keep = false;
                        self.actions.push(Action::Integrations);
                    }
                    body(ui, |ui| install_preview(ui, plan, diff));
                    let note = if plan.agent == AgentKind::Antigravity {
                        t("Existing changes block installation.").to_string()
                    } else if plan.before.is_some() {
                        let dir = crate::paths::contract_tilde(&crate::paths::integrations_dir().join("backup"));
                        tf("Backup in {}", &[&dir])
                    } else {
                        t("Creates a new file.").to_string()
                    };
                    let (cancel, ok) = footer(ui, Some(&note), t("Install"), Confirm::Primary, true);
                    if cancel {
                        keep = false;
                        self.actions.push(Action::Integrations);
                    }
                    if ok || enter {
                        self.actions.push(Action::ConfirmInstall);
                    }
                }
                Dialog::Message(head, text) => {
                    begin(ui, W_CONFIRM);
                    if header(ui, icons::INFO, p.accent, head, None) {
                        keep = false;
                    }
                    body(ui, |ui| {
                        ui.add(egui::Label::new(RichText::new(text.as_str()).size(style::SMALL).color(p.text_muted).line_height(Some(16.0))).wrap());
                    });
                    footer_with(ui, None, |ui| {
                        if kit::button_keys(ui, kit::Kind::Primary, None, t("OK"), Some("↵"), false).clicked() || enter {
                            keep = false;
                        }
                    });
                }
                Dialog::Settings(page) => {
                    if !self.settings_ui(ui, page) {
                        keep = false;
                    }
                }
            });
        #[cfg(debug_assertions)]
        if matches!(dialog, Dialog::RunAgent { .. }) {
            crate::devtest::record("run-dialog", modal.response.rect);
        }
        if !account_popup_was_open && modal.should_close() {
            keep = false;
            // As its Cancel: back to the integrations it was asked from.
            if matches!(dialog, Dialog::Install(..) | Dialog::ConfirmUninstall(..)) {
                self.actions.push(Action::Integrations);
            }
            match &dialog {
                Dialog::MergeWorktree { id, .. } => ctx.data_mut(|d| {
                    d.remove::<(String, std::sync::Arc<parking_lot::Mutex<Option<(usize, u32, u32)>>>)>(
                        egui::Id::new(("merge-stat", *id)),
                    )
                }),
                Dialog::RemoveWorktree(id, _) => ctx.data_mut(|d| {
                    d.remove::<(String, std::sync::Arc<parking_lot::Mutex<Option<Vec<(String, String)>>>>)>(
                        egui::Id::new(("remove-commits", *id)),
                    )
                }),
                _ => {}
            }
        }
        // Account create/edit pop-up modal floating above Settings → Accounts.
        if keep
            && matches!(&dialog, Dialog::Settings(super::settings::SettingsPage::Accounts))
            && self.profile_draft.is_some()
        {
            self.profile_editor_modal(ctx);
        }
        // A dialog that opened another while it was drawn (Settings' "Clear…"): that one shows,
        // and this one comes back after it.
        if self.dialog.is_some() {
            if keep {
                self.dialog_back = Some(dialog);
            }
            return;
        }
        // Run Agent's "Edit…": the worktree setup opens over it, and it comes back after.
        if let Some(id) = self.pending_setup.take() {
            self.dialog_back = Some(dialog);
            let setup = self.worktree_setup_of(id);
            let fresh = self.project(id).is_some_and(|p| p.worktree_setup.is_none());
            self.dialog = Some(Dialog::WorktreeSetup { id, copy: setup.copy, adding: None, run: setup.run, fresh });
            return;
        }
        // `ConfirmInstall` takes the dialog itself.
        let install_confirmed = self.actions.contains(&Action::ConfirmInstall);
        if keep || install_confirmed {
            self.dialog = Some(dialog);
        } else {
            ctx.data_mut(|d| {
                d.remove::<bool>(egui::Id::new("add-project-init-focus"));
                d.remove::<bool>(egui::Id::new("rename-init-focus"));
                d.remove::<bool>(egui::Id::new("rename-pane-init-focus"));
                d.remove::<bool>(egui::Id::new("web-profile-init-focus"));
                d.remove::<Vec<(String, bool)>>(egui::Id::new(NO_HOOKS_ID));
            });
            if matches!(dialog, Dialog::Settings(_)) {
                self.settings_search.clear();
                self.profile_draft = None;
            }
            if let Some(back) = self.dialog_back.take() {
                self.dialog = Some(back);
            } else {
                // In the Grid, the tile typed into.
                self.focus_request = self.target_pane().or_else(|| self.current_pane());
            }
        }
    }
}

/// What is at a folder typed into Add Project: its kind and its git branch ("Rust · main");
/// nothing when it is not a folder.
fn folder_summary(typed: &str) -> Option<String> {
    if typed.is_empty() {
        return None;
    }
    let dir = crate::app::absolute(typed);
    if !dir.is_dir() {
        return None;
    }
    let kind = crate::project::Kind::detect(&dir).label();
    let branch = std::fs::read_to_string(dir.join(".git").join("HEAD"))
        .ok()
        .and_then(|h| h.trim().strip_prefix("ref: refs/heads/").map(str::to_string));
    // "Go module · main" (its kind, then its branch when it is a git repository).
    let kind = if kind.is_empty() { t("A folder").to_string() } else { kind.to_string() };
    Some(match branch {
        Some(b) => format!("{kind} · {b}"),
        None => kind,
    })
}

/// The change Install makes: the file (where, whether it is there, how much changes), what it
/// does in three, and the lines themselves with their old and new numbers (long runs of
/// unchanged lines folded).
fn install_preview(ui: &mut Ui, plan: &tc_agent::integrate::InstallPlan, diff: &str) {
    let path = &plan.path;
    let before = plan.before.as_deref();
    let p = style::pal(ui);
    let dark = ui.visuals().dark_mode;
    let lines: Vec<&str> = diff.lines().collect();
    let added = lines.iter().filter(|l| l.starts_with("+ ")).count();
    let removed = lines.iter().filter(|l| l.starts_with("- ")).count();
    let w = ui.available_width();
    let small = FontId::proportional(style::SMALL);
    // The file.
    let (head, _) = ui.allocate_exact_size(vec2(w, 36.0), Sense::hover());
    let painter = ui.painter();
    let cy = head.center().y;
    painter.text(pos2(head.left() + 12.0 + 7.0, cy), Align2::CENTER_CENTER, icons::FILE_CODE, style::icon_font(14.0), p.text_muted);
    let mut cjob = egui::text::LayoutJob::default();
    cjob.append(&format!("+{added}"), 0.0, egui::TextFormat::simple(style::mono(style::DATA), p.ok));
    cjob.append(&format!("−{removed}"), 6.0, egui::TextFormat::simple(style::mono(style::DATA), if removed > 0 { p.err } else { p.ok }));
    let cg = painter.layout_job(cjob);
    let right = head.right() - 12.0 - cg.size().x;
    painter.galley(pos2(right, cy - cg.size().y / 2.0), cg, p.text);
    let state = match before {
        Some(text) => tf("exists, {} lines", &[&text.lines().count().to_string()]),
        None => t("a new file").to_string(),
    };
    let mut job = egui::text::LayoutJob::default();
    job.append(&crate::paths::contract_tilde(path), 0.0, egui::TextFormat::simple(style::mono(style::DATA), p.text));
    job.append(&state, 8.0, egui::TextFormat::simple(small.clone(), p.text_faint));
    let x = head.left() + 12.0 + 14.0 + 8.0;
    job.wrap = egui::text::TextWrapping::truncate_at_width((right - 8.0 - x).max(40.0));
    let g = painter.layout_job(job);
    painter.galley(pos2(x, cy - g.size().y / 2.0), g, p.text);
    // What it does, in three cells.
    let items = [
        (crate::i18n::count(added, t("Adds 1 line"), t("Adds {} lines")), t("Its hooks, after yours").to_string()),
        (
            t("Keeps what is there").to_string(),
            if removed == 0 { t("Nothing is removed").to_string() } else { crate::i18n::count(removed, t("1 line is rewritten"), t("{} lines are rewritten")) },
        ),
        if plan.agent == AgentKind::Antigravity {
            (t("Plugin files").to_string(), t("Modified files are preserved").to_string())
        } else if before.is_some() {
            (t("Keeps a backup").to_string(), t("Uninstall restores it byte for byte").to_string())
        } else {
            (t("New file").to_string(), t("No backup needed").to_string())
        },
    ];
    let (strip, _) = ui.allocate_exact_size(vec2(w, 54.0), Sense::hover());
    let cw = (strip.width() - 16.0) / 3.0;
    for (i, (title, sub)) in items.iter().enumerate() {
        let cell = Rect::from_min_size(pos2(strip.left() + i as f32 * (cw + 8.0), strip.top()), vec2(cw, strip.height()));
        let painter = ui.painter();
        painter.rect_filled(cell, CornerRadius::same(8), p.hover);
        let tw = (cell.width() - 20.0).max(20.0);
        let mut job = egui::text::LayoutJob::simple_singleline(title.clone(), style::medium(style::SMALL), p.text);
        job.wrap = egui::text::TextWrapping::truncate_at_width(tw);
        let g = painter.layout_job(job);
        painter.galley(pos2(cell.left() + 10.0, cell.top() + 10.0 + (16.0 - g.size().y) / 2.0), g, p.text);
        let mut job = egui::text::LayoutJob::simple_singleline(sub.clone(), small.clone(), p.text_faint);
        job.wrap = egui::text::TextWrapping::truncate_at_width(tw);
        let g = painter.layout_job(job);
        painter.galley(pos2(cell.left() + 10.0, cell.top() + 28.0 + (16.0 - g.size().y) / 2.0), g, p.text_faint);
    }
    // The change: unchanged lines more than three away from it folded.
    let syntax = crate::editor::syntax_for(path);
    let changed = |l: &&str| l.starts_with("+ ") || l.starts_with("- ");
    let near = |i: usize| lines[i.saturating_sub(3)..(i + 4).min(lines.len())].iter().any(changed);
    // Each line's old and new numbers.
    let mut numbers = Vec::with_capacity(lines.len());
    let (mut old, mut new) = (0, 0);
    for l in &lines {
        let (add, del) = (l.starts_with("+ "), l.starts_with("- "));
        if !add {
            old += 1;
        }
        if !del {
            new += 1;
        }
        numbers.push(((!add).then_some(old), (!del).then_some(new)));
    }
    let shown: Vec<usize> = (0..lines.len()).filter(|i| near(*i)).collect();
    let hunk = match (shown.first(), shown.last()) {
        (Some(first), Some(last)) => {
            let span = &numbers[*first..=*last];
            let o = span.iter().filter_map(|(o, _)| *o).collect::<Vec<_>>();
            let n = span.iter().filter_map(|(_, n)| *n).collect::<Vec<_>>();
            let (os, ns) = (o.first().copied().unwrap_or(0), n.first().copied().unwrap_or(0));
            Some((format!("@@ -{os},{} +{ns},{} @@", o.len(), n.len()), lines[*first].get(2..).unwrap_or("").trim().to_string()))
        }
        _ => None,
    };
    egui::Frame::NONE
        .fill(p.canvas)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(CornerRadius::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let diff_height = (ui.ctx().content_rect().height() - 310.0).clamp(70.0, 320.0);
            egui::ScrollArea::both().id_salt("dlg-hooks-diff").max_height(diff_height).auto_shrink([false, true]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let font = style::mono(style::MONO);
                let rw = ui.available_width();
                if let Some((head, context)) = &hunk {
                    let (r, _) = ui.allocate_exact_size(vec2(rw, 28.0), Sense::hover());
                    ui.painter().rect_filled(r, CornerRadius { nw: 7, ne: 7, sw: 0, se: 0 }, p.accent_tint);
                    let mut job = egui::text::LayoutJob::default();
                    job.append(head, 0.0, egui::TextFormat::simple(style::mono(style::DATA), p.text_faint));
                    job.append(context, 10.0, egui::TextFormat::simple(style::mono(style::DATA), p.text_muted));
                    job.wrap = egui::text::TextWrapping::truncate_at_width(rw - 24.0);
                    let g = ui.painter().layout_job(job);
                    ui.painter().galley(pos2(r.left() + 12.0, r.center().y - g.size().y / 2.0), g, p.text);
                }
                let fold_row = |ui: &mut Ui, n: usize| {
                    let (r, _) = ui.allocate_exact_size(vec2(rw, 26.0), Sense::hover());
                    ui.painter().rect_filled(r, CornerRadius::ZERO, p.hover);
                    ui.painter().text(pos2(r.left() + 12.0 + 7.0, r.center().y), Align2::CENTER_CENTER, icons::DOTS_THREE, style::icon_font(14.0), p.text_faint);
                    ui.painter().text(pos2(r.left() + 12.0 + 14.0 + 8.0, r.center().y), Align2::LEFT_CENTER, tf("{} unchanged lines", &[&n.to_string()]), FontId::proportional(style::SMALL), p.text_faint);
                };
                let mut folded = 0;
                for (i, line) in lines.iter().enumerate() {
                    let (sign, text) = line.split_at(line.floor_char_boundary(line.len().min(2)));
                    let add = sign == "+ ";
                    let del = sign == "- ";
                    if !add && !del && !near(i) {
                        folded += 1;
                        continue;
                    }
                    // The lines before the first shown: the hunk's header says where it starts.
                    if folded > 0 && (folded < i || hunk.is_none()) {
                        fold_row(ui, folded);
                    }
                    folded = 0;
                    let (r, _) = ui.allocate_exact_size(vec2(rw, 20.0), Sense::hover());
                    if !ui.is_rect_visible(r) {
                        continue;
                    }
                    let (bg, sc) = if add {
                        (style::soft(p.ok, if dark { 0.09 } else { 0.07 }), p.ok)
                    } else if del {
                        (style::soft(p.err, if dark { 0.09 } else { 0.06 }), p.err)
                    } else {
                        (Color32::TRANSPARENT, p.text_faint)
                    };
                    let painter = ui.painter();
                    painter.rect_filled(r, CornerRadius::ZERO, bg);
                    let cy = r.center().y;
                    let (o, n) = numbers[i];
                    // Old number, new number (30 each, right-aligned), the sign, the code.
                    if let Some(o) = o {
                        painter.text(pos2(r.left() + 4.0 + 30.0, cy), Align2::RIGHT_CENTER, o.to_string(), style::mono(style::DATA), p.text_faint);
                    }
                    if let Some(n) = n {
                        painter.text(pos2(r.left() + 4.0 + 30.0 + 8.0 + 30.0, cy), Align2::RIGHT_CENTER, n.to_string(), style::mono(style::DATA), p.text_faint);
                    }
                    let sx = r.left() + 4.0 + 30.0 + 8.0 + 30.0 + 8.0;
                    painter.text(pos2(sx, cy), Align2::LEFT_CENTER, if add { "+" } else if del { "−" } else { "" }, font.clone(), sc);
                    let mut job = egui::text::LayoutJob::default();
                    for (c, piece) in crate::editor::line_colors(text, &syntax, dark, if add || del { p.text } else { p.text_muted }).iter() {
                        job.append(piece, 0.0, egui::TextFormat::simple(font.clone(), *c));
                    }
                    let cx = sx + 12.0 + 8.0;
                    let g = painter.layout_job(job);
                    let width = cx - r.left() + g.size().x + 12.0;
                    painter.galley(pos2(cx, cy - g.size().y / 2.0), g, p.text);
                    ui.set_min_width(width);
                }
                if folded > 0 {
                    fold_row(ui, folded);
                }
                for (path, contents) in &plan.extra_files {
                    ui.add_space(8.0);
                    ui.strong(crate::paths::contract_tilde(path));
                    ui.add(egui::Label::new(RichText::new(contents).monospace()).extend().selectable(true));
                }
            });
        });
}

/// Where Run Agent keeps, per preset, whether its agent reports no status (read once per
/// opening: `App::installed` reads a file).
const NO_HOOKS_ID: &str = "run-agent-no-hooks";

impl App {
    pub(super) fn run_model_picker(&self, ui: &mut Ui, preset: &tc_core::agent::Preset, picker: &mut Picker, account: Option<&str>, default_label: Option<&str>) {
        let p = style::pal(ui);
        if let Some(rx) = &mut picker.pending {
            match rx.try_recv() {
                Ok(result) => {
                    if let (Ok(catalog), Some(saved)) = (&result, &picker.selected)
                        && let Some(found) = catalog.models.iter().find(|m| m.id == saved.id)
                        && picker.effort.as_ref().is_none_or(|e| found.efforts.contains(e))
                    {
                        picker.selected = Some(found.clone());
                    }
                    picker.catalog = Some(result);
                    picker.pending = None;
                }
                Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {
                    picker.catalog = Some(Err(t("Lookup interrupted. Try again.").into()));
                    picker.pending = None;
                }
                Err(_) => {}
            }
        }
        let load = |picker: &mut Picker| {
            picker.reset_catalog();
            match self.model_target(preset.clone(), self.active, account) {
                Ok(target) => {
                    picker.pending = Some(self.load_models(&target, false));
                    picker.target = Some(target);
                }
                Err(e) => picker.catalog = Some(Err(e)),
            }
        };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let empty = default_label.unwrap_or_else(|| t("Choose model"));
            let current = picker.selected.as_ref().map_or(empty, |m| &m.label);
            let length = current.chars().count();
            let short = if length > 31 {
                format!("{}...{}", current.chars().take(17).collect::<String>(), current.chars().skip(length - 11).collect::<String>())
            } else { current.to_string() };
            let button = kit::button_ex(ui, kit::Kind::Secondary, Some(icons::CARET_DOWN), &short, false);
            if let Some(m) = &picker.selected { button.clone().on_hover_text(&m.id); }
            #[cfg(debug_assertions)]
            crate::devtest::record("run-model", button.rect);
            if button.clicked() {
                picker.filter.clear();
                if picker.catalog.is_none() && picker.pending.is_none() { load(picker); }
            }
            egui::Popup::menu(&button).width(328.0).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                ui.ctx().move_to_top(ui.layer_id());
                kit::menu_body(ui);
                ui.set_min_width(310.0);
                ui.horizontal(|ui| {
                    let field = kit::filter_field(ui, egui::Id::new("run-model-filter"), &mut picker.filter, Some(icons::MAGNIFYING_GLASS), t("Search model or effort"), 270.0);
                    if button.clicked() { field.request_focus(); }
                    #[cfg(debug_assertions)]
                    crate::devtest::record("run-model-filter", field.rect);
                    if kit::icon_button_ex(ui, icons::ARROWS_CLOCKWISE, t("Refresh models"), false, 26.0).clicked() && picker.pending.is_none() {
                        load(picker);
                    }
                });
                if let Some(label) = default_label
                    && kit::menu_item(ui, picker.selected.is_none().then_some(icons::CHECK), label, None, false).clicked()
                {
                    picker.selected = None;
                    picker.effort = None;
                    ui.close();
                }
                match &picker.catalog {
                    None => { ui.label(RichText::new(t("Reading models...")).color(p.text_muted)); }
                    Some(Err(msg)) => { ui.label(RichText::new(msg).color(p.warn)); }
                    Some(Ok(c)) => {
                        let account = picker.target.as_ref().and_then(|t| t.profile.as_ref()).map(|pr| &*pr.id);
                        let source = account.map_or_else(|| c.source.to_string(), |id| format!("{id} / {}", c.source));
                        ui.label(RichText::new(source).size(style::SMALL).color(p.text_muted));
                        if picker.selected.as_ref().is_some_and(|m| !c.models.iter().any(|found| found.id == m.id
                            && picker.effort.as_ref().is_none_or(|e| found.efforts.contains(e)))) {
                            ui.colored_label(p.warn, t("The saved model or effort is missing from this catalog."));
                        }
                        kit::menu_sep(ui);
                        egui::ScrollArea::vertical().id_salt("model-list").max_height(238.0).auto_shrink([false, true]).show(ui, |ui| {
                            let mut any = false;
                            for m in c.models.iter().filter(|m| m.matches(&picker.filter)) {
                                any = true;
                                let on = picker.selected.as_ref().is_some_and(|s| s.id == m.id);
                                let row = kit::menu_item(ui, on.then_some(icons::CHECK), &m.label, None, false);
                                #[cfg(debug_assertions)]
                                if ui.is_rect_visible(row.rect) { crate::devtest::record(format!("run-model:{}", m.id), row.rect); }
                                if row.on_hover_text(&m.id).clicked() {
                                    picker.selected = Some(m.clone());
                                    picker.effort = None;
                                    ui.close();
                                }
                            }
                            if !any { ui.label(t("No matching models. Check the spelling or refresh.")); }
                        });
                    }
                }
            });
            if let Some(m) = picker.selected.as_ref().filter(|m| !m.efforts.is_empty()) {
                let mut choices = vec![t("Auto effort")];
                choices.extend(m.efforts.iter().map(String::as_str));
                if let Some(i) = kit::select(ui, "run-effort", picker.effort.as_deref().unwrap_or(choices[0]), &choices, 102.0) {
                    picker.effort = (i > 0).then(|| choices[i].to_string());
                }
            } else if picker.pending.is_some() {
                ui.spinner();
            } else if default_label.is_some() && picker.selected.is_none() {
                ui.label(RichText::new(t("Uses saved CLI settings")).color(p.text_muted).size(style::SMALL));
            }
        });
    }

    /// The Run Agent dialog: which agent, whether to continue its last session,
    /// and where it runs. Returns whether it stays open.
    #[allow(clippy::too_many_arguments)]
    fn run_agent_dialog(&mut self, ui: &mut Ui, selected: &mut usize, place: &mut usize, wt: &mut crate::worktree::Form, options: &mut crate::app::RunOptions, enter: bool) -> bool {
        let crate::app::RunOptions { session, models, account, filter } = options;
        use crate::actions::Launch;
        let p = style::pal(ui);
        let dark = ui.visuals().dark_mode;
        let presets = self.run_agent_presets();
        let here = self.run_dialog_idle_pane().is_some();
        let project = self.active_project().map(|x| (x.name.clone(), crate::paths::contract_tilde(&x.path), x.path.clone()));
        begin(ui, if wt.quick { 470.0 } else { W_RUN });
        let mut keep = true;
        let sub = project.as_ref().map(|x| if wt.quick { x.0.clone() } else { tf("in {} · {}", &[&x.0, &x.1]) });
        let (icon, title) = if wt.on { (icons::GIT_FORK, t("New worktree")) } else { (icons::PLAY, t("Run an agent")) };
        if header(ui, icon, p.accent, title, sub.as_deref()) {
            keep = false;
        }
        // A new worktree is made of the project (of a worktree: of its project), a git one.
        let name_id = egui::Id::new("worktree-name");
        let menu_open = egui::Popup::is_any_open(ui.ctx());
        let naming = menu_open || ui.memory(|m| m.has_focus(name_id));
        let root = self
            .active
            .and_then(|id| self.root_project(id))
            .filter(|r| r.git.is_some() && !r.missing)
            .map(|r| (r.id, r.name.clone(), r.path.clone(), r.git.as_ref().map_or(0, |g| g.changed)));
        if root.is_none() {
            wt.on = false;
        }
        // Digits choose the agent (not while a worktree's name is typed).
        let n = presets.len();
        let before = *selected;
        ui.input(|i| {
            for (k, d) in [(Key::Num1, 0), (Key::Num2, 1), (Key::Num3, 2), (Key::Num4, 3), (Key::Num5, 4), (Key::Num6, 5), (Key::Num7, 6), (Key::Num8, 7), (Key::Num9, 8)] {
                if !wt.quick && d < n && i.key_pressed(k) && !naming {
                    *selected = d;
                }
            }
        });
        *selected = (*selected).min(n.saturating_sub(1));
        if *selected != before {
            *account = None;
            filter.clear();
            *session = 0;
            *models = Picker::default();
        }
        let chosen = presets.get(*selected).cloned();
        let agent = chosen.as_ref().and_then(|x| x.agent);
        // Pin the account while this dialog is open. A quota refresh must not silently
        // redirect a selected session or a model to another profile.
        let target = chosen.clone().and_then(|pr| self.model_target(pr, self.active, account.as_deref()).ok());
        if account.is_none() {
            *account = target.as_ref().and_then(|t| t.profile.as_ref()).map(|p| p.id.clone());
        }
        // The new worktree: what the repository has, a free name for the agent chosen, where
        // it starts from. Cache filesystem-probing name suggestion & validation across frames.
        let projects_len = self.projects.len();
        let facts_key = root
            .as_ref()
            .and_then(|r| self.worktree_facts(&r.2))
            .map(|f| (f.current.clone(), f.branches.len(), projects_len));
        let focus_name = wt.quick && !wt.typed && wt.name.is_empty();
        if let Some(r) = &root
            && !wt.typed
        {
            let stem = chosen.as_ref().map(|x| x.agent.map_or(x.name.clone(), |a| a.slug().to_string())).unwrap_or_default();
            let suggest_id = egui::Id::new("run-agent-wt-suggest");
            let suggest_key = (r.0, stem.clone(), facts_key.clone());
            let cached = ui.data(|d| {
                d.get_temp::<((tc_core::ProjectId, String, Option<(Option<String>, usize, usize)>), String)>(suggest_id)
                    .filter(|(k, _)| *k == suggest_key)
                    .map(|(_, v)| v)
            });
            wt.name = match cached {
                Some(name) => name,
                None => {
                    let name = self.suggest_worktree_name(r.0, &stem);
                    ui.data_mut(|d| d.insert_temp(suggest_id, (suggest_key, name.clone())));
                    name
                }
            };
        }
        let facts = root.as_ref().and_then(|r| self.worktree_facts(&r.2).cloned());
        let base = wt
            .base
            .clone()
            .or_else(|| {
                facts
                    .as_ref()
                    .and_then(|f| f.repo_config.as_ref()?.base.as_ref().filter(|b| f.branches.contains(*b)).cloned())
            })
            .or_else(|| facts_key.as_ref().and_then(|(c, _, _)| c.clone()))
            .unwrap_or_default();
        let problem = root.as_ref().and_then(|r| {
            let prob_id = egui::Id::new("run-agent-wt-problem");
            let prob_key = (r.0, wt.name.clone(), facts_key.clone());
            if let Some(cached) = ui.data(|d| {
                d.get_temp::<((tc_core::ProjectId, String, Option<(Option<String>, usize, usize)>), Option<String>)>(prob_id)
                    .filter(|(k, _)| *k == prob_key)
                    .map(|(_, v)| v)
            }) {
                return cached;
            }
            let res = self.worktree_name_problem(r.0, &wt.name);
            ui.data_mut(|d| d.insert_temp(prob_id, (prob_key, res.clone())));
            res
        });
        let wt_ready = problem.is_none() && facts.as_ref().is_some_and(|f| f.branches.contains(&base));
        if wt.quick {
            let (Some(r), Some(preset)) = (&root, &chosen) else { return false };
            if facts.as_ref().is_some_and(|f| f.branches.is_empty()) {
                body(ui, |ui| note(ui, t("A worktree starts from a commit. Review your files in Changes and make the first commit here.")));
                let (cancel, open) = footer(ui, None, t("Open Changes"), Confirm::Primary, true);
                if keep && !cancel && (open || enter) {
                    self.actions.push(Action::Commit);
                    return false;
                }
                return keep && !cancel;
            }
            if focus_name {
                ui.memory_mut(|m| m.request_focus(name_id));
                kit::select_text(ui.ctx(), name_id, 0, wt.name.chars().count());
            }
            let mut picked = None;
            body(ui, |ui| {
                let height = (ui.ctx().content_rect().height() - 200.0).max(130.0);
                egui::ScrollArea::vertical().max_height(height).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if self.worktree_box(ui, r.0, &r.1, r.3, wt, &base, facts.as_ref(), problem.as_deref(), name_id) {
                        self.pending_setup = Some(r.0);
                    }
                    let names: Vec<_> = presets.iter().map(|a| a.name.as_str()).collect();
                    picked = self.worktree_agent_row(ui, &names, *selected, account.as_deref(), agent);
                });
            });
            if let Some(i) = picked {
                *selected = i;
                *account = None;
                return keep;
            }
            let setup = self.worktree_setup_of(r.0);
            let mut create = false;
            let mut cancel = false;
            footer_left(ui, |ui| {
                if setup.copy.is_empty() && setup.run.is_empty() && hint_link(ui, t("Setup…")).clicked() {
                    self.pending_setup = Some(r.0);
                }
            }, |ui| {
                let ok = ui.add_enabled_ui(wt_ready, |ui| kit::button_keys(ui, kit::Kind::Primary, None, t("Create & run"), Some("↵"), false)).inner;
                #[cfg(debug_assertions)]
                crate::devtest::record("dialog-ok", ok.rect);
                create = ok.clicked();
                cancel = kit::secondary(ui, None, t("Cancel")).clicked();
            });
            if keep && !cancel && wt_ready && (create || (enter && !menu_open)) {
                self.actions.push(Action::NewWorktree {
                    preset: preset.id.clone(), name: wt.name.trim().to_owned(), base,
                    model: None, profile: account.clone(),
                });
                return false;
            }
            return keep && !cancel;
        }
        // Which presets' agents report no status (the "no hooks" beside their name).
        let ids: Vec<String> = presets.iter().map(|x| x.id.clone()).collect();
        let cache_id = egui::Id::new(NO_HOOKS_ID);
        let no_hooks: Vec<bool> = match ui.data(|d| d.get_temp::<Vec<(String, bool)>>(cache_id)) {
            Some(c) if c.iter().map(|(id, _)| id).eq(ids.iter()) => c.into_iter().map(|(_, b)| b).collect(),
            _ => {
                let list: Vec<(String, bool)> = presets
                    .iter()
                    .map(|x| (x.id.clone(), x.agent.is_some_and(|a| a != AgentKind::Custom && self.hooks_note(a) == t("no hooks"))))
                    .collect();
                ui.data_mut(|d| d.insert_temp(cache_id, list.clone()));
                list.into_iter().map(|(_, b)| b).collect()
            }
        };

        // The chosen agent's sessions: its earlier ones in this project when they can be listed,
        // else its last one when it has a command for that.
        enum Rows {
            Listing,
            Sessions(Vec<tc_agent::sessions::Session>),
            Last(String),
            Nothing,
        }
        let accounts: Vec<_> = self.effective_profiles().into_iter()
            .filter(|p| p.enabled && Some(p.agent) == agent && p.agent != AgentKind::Antigravity)
            .map(|p| p.id).collect();
        let mut next_account = None;
        let mut next_agent = None;
        let resume_cmd = chosen.as_ref().and_then(|x| x.resume.clone()).filter(|r| !r.trim().is_empty());
        // The selected account is the destination. Wait for all the enabled
        // Codex homes before assigning row numbers so late results cannot move
        // the selection to a different conversation.
        let mut sources = std::collections::HashMap::new();
        let rows = match (agent, project.as_ref(), target.as_ref()) {
            (Some(AgentKind::Codex), Some(x), Some(target)) if accounts.len() > 1 => {
                let mut history = Vec::new();
                let mut loading = false;
                for id in &accounts {
                    let Ok(origin) = self.model_target(target.preset.clone(), self.active, Some(id)) else { continue };
                    match self.sessions(AgentKind::Codex, &x.2, origin.config_roots()) {
                        Some(list) => history.extend(list.iter().cloned().map(|s| (s, id.clone()))),
                        None => loading = true,
                    }
                }
                if loading {
                    Rows::Listing
                } else {
                    // Prefer the latest copy. On a tie, use the local one.
                    history.sort_by_key(|(s, id)| (std::cmp::Reverse(s.updated), Some(id) != account.as_ref()));
                    Rows::Sessions(history.into_iter().filter_map(|(s, id)| {
                        if sources.contains_key(&s.id) { return None; }
                        sources.insert(s.id.clone(), id);
                        Some(s)
                    }).collect())
                }
            }
            (Some(a), Some(x), Some(target)) if tc_agent::sessions::listable(a) => match self.sessions(a, &x.2, target.config_roots()) {
                None => Rows::Listing,
                Some(list) => Rows::Sessions(list.to_vec()),
            },
            _ => match resume_cmd {
                Some(c) => Rows::Last(c),
                None => Rows::Nothing,
            },
        };
        let count = match &rows {
            Rows::Sessions(v) => v.len(),
            Rows::Last(_) => 1,
            _ => 0,
        };
        // ↑ ↓ choose the session.
        let sessions_shown = !wt.on;
        ui.input(|i| {
            if !sessions_shown || menu_open {
                return;
            }
            if i.key_pressed(Key::ArrowDown) {
                *session = (*session + 1) % (count + 1);
            }
            if i.key_pressed(Key::ArrowUp) {
                *session = (*session + count) % (count + 1);
            }
        });
        *session = (*session).min(count);
        if models.target.is_some() && models.target != target { *models = Picker::default(); }
        let new_command = |preset: &tc_core::agent::Preset| models.selection()
            .map_or_else(|| preset.command.clone(), |m| m.command(preset));

        let mut edit_setup = false;
        // What will be typed, exactly, and where.
        let command_line = chosen.as_ref().map(|preset| {
            let base_cmd = match (&rows, *session, wt.on) {
                (Rows::Sessions(v), k, false) if k > 0 => v
                    .get(k - 1)
                    .and_then(|s| agent.and_then(|a| tc_agent::sessions::resume_command(a, &preset.command, &s.id)))
                    .unwrap_or_else(|| preset.command.clone()),
                (Rows::Last(c), 1, false) => c.clone(),
                _ => new_command(preset),
            };
            let mut line = self.launch_command(preset, &base_cmd);
            if wt.on
                && let Some(r) = &root
            {
                let setup_run = self.worktree_setup_of(r.0).run;
                let setup_run = setup_run.trim();
                if !setup_run.is_empty() {
                    line = format!("{setup_run} && {line}");
                }
            }
            line
        });
        // A new session's line: its command with the values of its flags left out.
        let new_session_line = chosen
            .as_ref()
            .map(|x| self.launch_command(x, &new_command(x)).split(' ').map(|w| if w.trim_matches('"').starts_with('$') { "…" } else { w }).collect::<Vec<_>>().join(" "))
            .unwrap_or_default();

        let mut run = enter && !menu_open;
        // Reserve the same viewport for every preset. Only the two columns scroll,
        // leaving the command preview and footer in place as options change.
        let header_h = ui.min_rect().height();
        let footer_h = style::CONTROL_H + 24.0;
        let body_chrome = 10.0 + 12.0 + RUN_COMMAND_H + 18.0;
        let available = ui.ctx().content_rect().height() - 34.0 - header_h - body_chrome - footer_h;
        let column_h = available.clamp(100.0, 400.0);
        body(ui, |ui| {
            let inner_w = ui.available_width();
            let list_w = RUN_AGENT_LIST_W.min((inner_w * 0.32).round());
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing = vec2(20.0, 0.0);
                // ----- the agents, in an inset well -------------------------------------------
                egui::Frame::NONE.fill(p.inset).corner_radius(CornerRadius::same(10)).inner_margin(Margin::same(6)).show(ui, |ui| ui.vertical(|ui| {
                    ui.set_width(list_w - 12.0);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let presets_h = column_h - 12.0 - 36.0 - 2.0;
                    let list_scroll = egui::ScrollArea::vertical().id_salt("run-agent-presets")
                        .min_scrolled_height(presets_h).max_height(presets_h).auto_shrink([false, false]);
                    list_scroll.show(ui, |ui| {
                        ui.set_width(list_w - 12.0);
                        for (i, preset) in presets.iter().enumerate() {
                            let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 52.0), Sense::click());
                            #[cfg(debug_assertions)]
                            crate::devtest::record(format!("agent:{}", preset.id), rect);
                            let on = i == *selected;
                            if on && before != *selected { ui.scroll_to_rect(rect, None); }
                            let painter = ui.painter();
                            if on {
                                painter.rect_filled(rect.translate(vec2(0.0, 1.0)), CornerRadius::same(9), Color32::from_black_alpha(if dark { 64 } else { 18 }));
                                painter.rect(rect, CornerRadius::same(9), p.surface, Stroke::new(1.0, p.border), StrokeKind::Inside);
                            } else if resp.hovered() {
                                painter.rect_filled(rect, CornerRadius::same(9), p.hover);
                            }
                            let cy = rect.center().y;
                            let tile = Rect::from_center_size(pos2(rect.left() + 10.0 + 14.0, cy), vec2(28.0, 28.0));
                            paint_agent_avatar(painter, tile, preset.agent.filter(|a| *a != AgentKind::Custom), &p);
                            let x = tile.right() + 12.0;
                            let mut right = rect.right() - 10.0;
                            if i < 9 {
                                let key = (i + 1).to_string();
                                let kw = kit::kbd_width(painter, &key);
                                kit::paint_kbd_text(painter, pos2(right - kw, cy), &key, &p);
                                right -= kw + 12.0;
                            }
                            if list_w >= 240.0 && no_hooks.get(i).copied().unwrap_or(false) {
                                let g = painter.layout_no_wrap(t("no hooks").to_string(), FontId::proportional(style::SMALL), p.warn);
                                right -= g.size().x;
                                painter.galley(pos2(right, cy - g.size().y / 2.0), g, p.warn);
                                right -= 12.0;
                            }
                            let mut job = egui::text::LayoutJob::simple_singleline(preset.name.clone(), style::medium(style::BODY), p.text);
                            job.wrap = egui::text::TextWrapping::truncate_at_width((right - x).max(20.0));
                            let g = painter.layout_job(job);
                            painter.galley(pos2(x, cy - 17.0 + (18.0 - g.size().y) / 2.0), g, p.text);
                            let mut job = egui::text::LayoutJob::simple_singleline(preset.command.clone(), style::mono(style::DATA), p.text_faint);
                            job.wrap = egui::text::TextWrapping::truncate_at_width((right - x).max(20.0));
                            let g = painter.layout_job(job);
                            painter.galley(pos2(x, cy + 3.0 + (14.0 - g.size().y) / 2.0), g, p.text_faint);
                            if resp.hovered() {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            if resp.clicked() && *selected != i {
                                next_agent = Some(i);
                            }
                            if resp.double_clicked() {
                                run = true;
                            }
                        }
                    });
                    // Keep the shortcut to preset settings outside the scrolling list.
                    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::click());
                    if resp.hovered() {
                        ui.painter().rect_filled(rect, CornerRadius::same(9), p.hover);
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    let c = if resp.hovered() { p.text } else { p.text_muted };
                    ui.painter().text(pos2(rect.left() + 12.0 + 7.0, rect.center().y), Align2::CENTER_CENTER, icons::GEAR_SIX, style::icon_font(14.0), p.text_faint);
                    ui.painter().text(pos2(rect.left() + 12.0 + 14.0 + 8.0, rect.center().y), Align2::LEFT_CENTER, t("Settings → Agents"), FontId::proportional(style::SMALL), c);
                    if resp.clicked() {
                        self.actions.push(Action::Integrations);
                        keep = false;
                    }
                }));
                // ----- what to run --------------------------------------------------------------
                let w = inner_w - list_w - 20.0;
                let (options_rect, _) = ui.allocate_exact_size(vec2(w, column_h), Sense::hover());
                #[cfg(debug_assertions)]
                crate::devtest::record("run-options", options_rect);
                let mut options_ui = ui.new_child(egui::UiBuilder::new().max_rect(options_rect)
                    .layout(egui::Layout::top_down(egui::Align::Min)));
                let options_scroll = egui::ScrollArea::both().id_salt(("run-agent-options", *selected)).auto_shrink([false, false]);
                options_scroll.show(&mut options_ui, |ui| {
                    ui.set_width(w);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let mut first_row = true;
                    // A row: its label (96) at the left, the control and a note under it.
                    let mut option_row = |ui: &mut Ui, label: &str, add: &mut dyn FnMut(&mut Ui)| {
                        if !first_row {
                            let y = ui.cursor().top();
                            ui.painter().hline(ui.max_rect().x_range(), y + 0.5, Stroke::new(1.0, p.border));
                        }
                        first_row = false;
                        egui::Frame::NONE.inner_margin(Margin::symmetric(0, 10)).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal_top(|ui| {
                                ui.spacing_mut().item_spacing.x = 12.0;
                                let (r, _) = ui.allocate_exact_size(vec2(96.0, style::CONTROL_H), Sense::hover());
                                ui.painter().text(r.left_center(), Align2::LEFT_CENTER, label, FontId::proportional(style::SMALL), p.text_muted);
                                ui.vertical(|ui| {
                                    ui.set_width(ui.available_width());
                                    ui.spacing_mut().item_spacing.y = 6.0;
                                    add(ui);
                                });
                            });
                        });
                    };
                    // Where it works: the project's folder, or a new worktree (git projects).
                    if let Some(r) = &root {
                        option_row(ui, t("Work in"), &mut |ui: &mut Ui| {
                            let options = [kit::Seg::new(t("This folder"), "").icon(icons::FOLDER_SIMPLE), kit::Seg::new(t("New worktree"), "").icon(icons::GIT_FORK)];
                            let sw = kit::segmented_width(ui, &options);
                            let (sr, _) = ui.allocate_exact_size(vec2(sw, kit::SEGMENTED_H), Sense::hover());
                            #[cfg(debug_assertions)]
                            for (rect, name) in kit::segment_rects(sr, 2).into_iter().zip(["run-agent-this-folder", "run-agent-new-wt"]) {
                                crate::devtest::record(name, rect);
                            }
                            if let Some(i) = kit::segmented_in(ui, sr, egui::Id::new("run-agent-work-in"), &options, wt.on as usize) {
                                wt.on = i == 1;
                                if let Some(project) = self.project_mut(r.0) {
                                    project.new_worktree = wt.on;
                                }
                                self.mark_dirty();
                            }
                            if wt.on {
                                note(ui, t("A folder and a branch of its own, so agents in one repository don’t overwrite each other."));
                            }
                        });
                    }
                    // Preserve the row positions for single-account providers and resumed sessions.
                    let value = |ui: &mut Ui, text: &str| {
                        ui.horizontal(|ui| {
                            ui.set_height(style::CONTROL_H);
                            ui.add_space(10.0);
                            ui.add(egui::Label::new(RichText::new(text).size(style::BODY).color(p.text_muted))
                                .truncate()).on_hover_text(text);
                        });
                    };
                    option_row(ui, t("Account"), &mut |ui| {
                        if let Some(id) = account.as_deref() && accounts.len() > 1 {
                            let names: Vec<_> = accounts.iter().map(String::as_str).collect();
                            if let Some(i) = kit::select(ui, "run-account", id, &names, 186.0)
                                && accounts[i] != id
                            {
                                next_account = Some(accounts[i].clone());
                            }
                        } else {
                            value(ui, account.as_deref().unwrap_or_else(|| t("CLI default")));
                        }
                    });
                    option_row(ui, t("Model"), &mut |ui| {
                        if !wt.on && *session != 0 {
                            value(ui, t("Uses the resumed session’s settings"));
                        } else if agent.is_some_and(|a| a != AgentKind::Custom) && let Some(preset) = &chosen {
                            self.run_model_picker(ui, preset, models, account.as_deref(), Some(t("Preset default")));
                        } else {
                            value(ui, t("Preset default"));
                        }
                    });
                    if wt.on
                        && let Some(r) = &root
                    {
                        option_row(ui, t("Worktree"), &mut |ui: &mut Ui| {
                            ui.spacing_mut().item_spacing.y = 8.0;
                            edit_setup = self.worktree_box(ui, r.0, &r.1, r.3, wt, &base, facts.as_ref(), problem.as_deref(), name_id);
                        });
                    } else {
                        // The session: a new one, or one to continue.
                        option_row(ui, t("Session"), &mut |ui: &mut Ui| {
                            let label = match (&rows, *session) {
                                (Rows::Sessions(list), i) if i > 0 => list[i - 1].title.as_str(),
                                (Rows::Last(_), 1) => t("Last session"),
                                _ => t("New session"),
                            };
                            let width = ui.available_width();
                            let (rect, button) = ui.allocate_exact_size(vec2(width, style::CONTROL_H), Sense::click());
                            let button = button.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(label);
                            #[cfg(debug_assertions)]
                            crate::devtest::record("run-session", rect);
                            let painter = ui.painter_at(rect);
                            painter.rect(rect, 7, if button.hovered() { p.hover } else { p.surface },
                                Stroke::new(1.0, p.border_strong), egui::StrokeKind::Inside);
                            let mut job = egui::text::LayoutJob::simple_singleline(label.into(), style::medium(style::BODY), p.text);
                            job.wrap = egui::text::TextWrapping::truncate_at_width((width - 40.0).max(1.0));
                            let g = painter.layout_job(job);
                            painter.galley(pos2(rect.left() + 10.0, rect.center().y - g.size().y / 2.0), g, p.text);
                            painter.text(rect.right_center() - vec2(11.0, 0.0), Align2::RIGHT_CENTER, icons::CARET_DOWN, style::icon_font(12.0), p.text_muted);
                            if button.clicked() { filter.clear(); }
                            egui::Popup::menu(&button).width(width).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                                ui.ctx().move_to_top(ui.layer_id());
                                ui.set_width(width - 16.0);
                                kit::menu_body(ui);
                                let field = kit::filter_field(ui, egui::Id::new("run-session-filter"), filter,
                                    Some(icons::MAGNIFYING_GLASS), t("Search sessions, branches or IDs"), ui.available_width());
                                if button.clicked() || ui.memory(|m| m.focused().is_none()) { field.request_focus(); }
                                #[cfg(debug_assertions)]
                                crate::devtest::record("run-session-filter", field.rect);
                                let query = filter.trim().to_lowercase();
                                egui::ScrollArea::vertical().id_salt(("run-agent-sessions", &query, &account))
                                    .max_height(238.0).auto_shrink([false, true]).show(ui, |ui| {
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    // One row: a radio, two lines, and a pill at the right.
                                    let mut row = |ui: &mut Ui, index: usize, title: &str, sub: &str, pill: bool| {
                                        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 48.0), Sense::click());
                                        #[cfg(debug_assertions)]
                                        if ui.is_rect_visible(rect) {
                                            crate::devtest::record(format!("session:{index}"), rect);
                                            if let Rows::Sessions(list) = &rows && index > 0 {
                                                crate::devtest::record(format!("session-id:{}", list[index - 1].id), rect);
                                            }
                                        }
                                        let on = index == *session;
                                        let painter = ui.painter_at(rect);
                                        if on {
                                            painter.rect_filled(rect, CornerRadius::same(8), p.accent_tint);
                                        } else if resp.hovered() {
                                            painter.rect_filled(rect, CornerRadius::same(8), p.hover);
                                        }
                                        let cy = rect.center().y;
                                        // The radio (14).
                                        let rc = pos2(rect.left() + 12.0 + 7.0, cy);
                                        if on {
                                            painter.circle_filled(rc, 7.0, p.accent);
                                            painter.circle_filled(rc, 3.0, Color32::WHITE);
                                        } else {
                                            painter.circle_stroke(rc, 6.25, Stroke::new(1.5, p.border_heavy));
                                        }
                                        let x = rect.left() + 12.0 + 14.0 + 12.0;
                                        let mut right = rect.right() - 12.0;
                                        if pill {
                                            let text = t("Open in a pane");
                                            let w = kit::state_pill_width(&painter, tc_core::status::Status::Running, text);
                                            kit::paint_state_pill(&painter, pos2(right - w, cy), tc_core::status::Status::Running, text, &p, dark);
                                            right -= w + 12.0;
                                        }
                                        let font = if on { style::medium(style::BODY) } else { FontId::proportional(style::BODY) };
                                        let mut job = egui::text::LayoutJob::simple_singleline(title.to_string(), font, p.text);
                                        job.wrap = egui::text::TextWrapping::truncate_at_width((right - x).max(20.0));
                                        let g = painter.layout_job(job);
                                        painter.galley(pos2(x, cy - 17.0 + (18.0 - g.size().y) / 2.0), g, p.text);
                                        let mut job = egui::text::LayoutJob::simple_singleline(sub.to_string(), style::mono(style::DATA), p.text_faint);
                                        job.wrap = egui::text::TextWrapping::truncate_at_width((right - x).max(20.0));
                                        let g = painter.layout_job(job);
                                        painter.galley(pos2(x, cy + 3.0 + (14.0 - g.size().y) / 2.0), g, p.text_faint);
                                        if resp.hovered() && !on {
                                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                        }
                                        if resp.clicked() {
                                            *session = index;
                                            ui.close();
                                        }
                                    };
                                    row(ui, 0, t("New session"), &new_session_line, false);
                                    let quiet = |ui: &mut Ui, text: &str| {
                                        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
                                        ui.painter().text(pos2(r.left() + 12.0 + 14.0 + 12.0, r.center().y), Align2::LEFT_CENTER, text, FontId::proportional(style::SMALL), p.text_faint);
                                    };
                                    match &rows {
                                        Rows::Listing => quiet(ui, t("Looking for sessions…")),
                                        Rows::Sessions(v) if v.is_empty() => quiet(ui, t("No earlier sessions in this project.")),
                                        Rows::Sessions(v) => {
                                            let mut found = false;
                                            for (k, s) in v.iter().enumerate() {
                                                let source = sources.get(&s.id);
                                                if !query.is_empty() && !s.title.to_lowercase().contains(&query)
                                                    && !source.is_some_and(|id| id.to_lowercase().contains(&query))
                                                    && !s.id.to_lowercase().contains(&query)
                                                    && !s.branch.as_ref().is_some_and(|b| b.to_lowercase().contains(&query)) { continue; }
                                                found = true;
                                                let mut sub: Vec<_> = source.cloned().into_iter().collect();
                                                sub.push(tf("{} ago", &[&ago(s.updated)]));
                                                if let Some(b) = &s.branch {
                                                    sub.push(b.clone());
                                                }
                                                sub.push(s.id.chars().take(8).collect());
                                                // Already open in a pane: choosing it goes there.
                                                let open = self.panes.values().any(|x| x.agent_session.as_deref() == Some(s.id.as_str()));
                                                row(ui, k + 1, &s.title, &sub.join(" · "), open);
                                            }
                                            if !found { quiet(ui, t("No matching sessions.")); }
                                        }
                                        Rows::Last(cmd) => row(ui, 1, t("Last session"), cmd, false),
                                        Rows::Nothing => quiet(ui, t("This agent has no command that resumes a session.")),
                                    }
                                });
                            });
                        });
                        option_row(ui, t("Open in"), &mut |ui: &mut Ui| {
                            // "This tab": a shell at its prompt with nothing running or typed takes the agent.
                            let this_tip = if here { "" } else { t("No shell here is idle at its prompt") };
                            let options = [
                                kit::Seg::new(t("This tab"), this_tip).enabled(here),
                                kit::Seg::new(t("New tab"), ""),
                                kit::Seg::new(t("Split right"), ""),
                                kit::Seg::new(t("Split down"), ""),
                            ];
                            // Place 0 is this tab when its shell is idle, else a new tab; 3 is
                            // always a new tab.
                            let on = match *place {
                                0 if here => 0,
                                0 | 3 => 1,
                                1 => 2,
                                _ => 3,
                            };
                            match kit::segmented(ui, &options, on) {
                                Some(0) if here => *place = 0,
                                Some(1) => *place = 3,
                                Some(2) => *place = 1,
                                Some(3) => *place = 2,
                                _ => {}
                            }
                        });
                    }
                    option_row(ui, t("Permissions"), &mut |ui: &mut Ui| {
                        self.skip_prompts_row(ui, agent);
                    });
                    // How its status reaches TernaryCode.
                    let kind = agent.unwrap_or(AgentKind::Custom);
                    let hooks = self.hooks_note(kind);
                    let hooked = self.installed(kind).is_some()
                        || (matches!(kind, AgentKind::Claude | AgentKind::Codex)
                            && self.settings.integrations.get(kind.slug()).copied().unwrap_or_default() == tc_core::model::Integration::PerLaunch);
                    option_row(ui, t("Status"), &mut |ui: &mut Ui| {
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            let name = chosen.as_ref().map(|x| x.name.clone()).unwrap_or_default();
                            let (status, text, note_text) = if hooked {
                                let label = tf("Hooks · {}", &[hooks.trim_start_matches("hooks · ")]);
                                (Some(tc_core::status::Status::Done), label, tf("Needs input, Done and Failed come from {} itself.", &[&name]))
                            } else if kind == AgentKind::Custom {
                                (None, t("Custom").to_string(), t("The status comes from the terminal.").to_string())
                            } else {
                                (Some(tc_core::status::Status::Unknown), t("No hooks · shows “Active”").to_string(), t("Settings → Agents connects it.").to_string())
                            };
                            match status {
                                Some(s) => {
                                    let w = kit::state_pill_width(ui.painter(), s, &text);
                                    let (r, _) = ui.allocate_exact_size(vec2(w, kit::PILL_H), Sense::hover());
                                    kit::paint_state_pill(ui.painter(), r.left_center(), s, &text, &p, dark);
                                }
                                None => {
                                    kit::pill(ui, None, &text, p.text_muted, p.accent_soft);
                                }
                            }
                            ui.add(egui::Label::new(RichText::new(note_text).size(style::SMALL).color(p.text_faint).line_height(Some(20.0))).wrap());
                        });
                    });
                });
            });
            if let Some(line) = &command_line {
                let whereto = if wt.on {
                    t("a new tab of the new worktree").to_string()
                } else {
                    match (*place, here) {
                        (0, true) => t("this tab, its shell is idle").to_string(),
                        (0 | 3, _) => t("a new tab").to_string(),
                        (1, _) => t("a split at the right").to_string(),
                        _ => t("a split below").to_string(),
                    }
                };
                run_command_bar(ui, line, &whereto);
            }
        });
        if edit_setup && let Some(r) = &root {
            self.pending_setup = Some(r.0);
        }
        let name = chosen.as_ref().map(|x| x.name.clone()).unwrap_or_default();
        let digits = n.clamp(1, 9).to_string();
        let transfer = match (&rows, *session, account.as_ref()) {
            (Rows::Sessions(v), k, Some(dest)) if k > 0 && !wt.on =>
                sources.get(&v[k - 1].id).filter(|src| *src != dest).map(|src| (src, dest)),
            _ => None,
        };
        let (hint, label) = if wt.on {
            (tf("1–{} agent · ↵ create and run", &[&digits]), t("Create worktree and run").to_string())
        } else if let Some((src, dest)) = transfer {
            (tf("Resume this conversation from {} on {}.", &[src, dest]), t("Resume Codex").into())
        } else {
            (tf("1–{} agent · ↑↓ session · ↵ run", &[&digits]), if *session > 0 { tf("Resume {}", &[&name]) } else { tf("Run {}", &[&name]) })
        };
        let enabled = (!wt.on || wt_ready) && ((!wt.on && *session != 0) || models.pending.is_none());
        footer_with(ui, Some(&hint), |ui| {
            let r = ui.add_enabled_ui(enabled, |ui| kit::primary_keys_width(ui, &label, "↵", 196.0)).inner;
            #[cfg(debug_assertions)]
            crate::devtest::record("dialog-ok", r.rect);
            run |= r.clicked();
            if kit::secondary(ui, None, t("Cancel")).clicked() {
                keep = false;
            }
        });
        if next_agent.is_some() || next_account.is_some() {
            if let Some(i) = next_agent { *selected = i; }
            *options = crate::app::RunOptions { account: next_account, ..Default::default() };
            return keep;
        }
        if run && !enabled { return keep; }
        if run && wt.on {
            if wt_ready && let Some(preset) = &chosen {
                self.actions.push(Action::NewWorktree { preset: preset.id.clone(), name: wt.name.trim().to_string(), base, model: models.selection(), profile: account.clone() });
                keep = false;
            }
            return keep;
        }
        if run && let Some(preset) = &chosen {
            let launch = match (&rows, *session) {
                (_, 0) => models.selection().map_or(Launch::New, Launch::Model),
                (Rows::Sessions(v), k) => v.get(k - 1).map_or(Launch::New, |s| Launch::Session(s.id.clone())),
                (Rows::Last(_), _) => Launch::Last,
                _ => Launch::New,
            };
            let dispatch_place = if *place == 0 && self.idle_command_pane().is_none() && self.run_dialog_idle_pane().is_some() {
                4
            } else {
                *place
            };
            if let Some((source, dest)) = transfer && let Launch::Session(id) = &launch
                && !self.prepare_codex_resume(preset, id, source, dest)
            {
                return keep;
            }
            self.actions.push(Action::RunAgent(preset.id.clone(), launch, dispatch_place, account.clone()));
            keep = false;
        }
        keep
    }
}

/// Run Agent's agents' well.
const RUN_AGENT_LIST_W: f32 = 260.0;
const RUN_COMMAND_H: f32 = 36.0;

/// The bar under Run Agent's columns: what will be typed (`$ claude --settings …`) and where.
fn run_command_bar(ui: &mut Ui, line: &str, whereto: &str) {
    let p = style::pal(ui);
    let (bar, resp) = ui.allocate_exact_size(vec2(ui.available_width(), RUN_COMMAND_H), Sense::hover());
    #[cfg(debug_assertions)]
    crate::devtest::record("run-command", bar);
    let painter = ui.painter_at(bar);
    painter.rect_filled(bar, CornerRadius::same(8), p.inset);
    let cy = bar.center().y;
    let where_g = painter.layout_no_wrap(whereto.to_string(), FontId::proportional(style::SMALL), p.text_faint);
    let ww = where_g.size().x;
    painter.galley(pos2(bar.right() - 12.0 - ww, cy - where_g.size().y / 2.0), where_g, p.text_faint);
    // "$", the program bright, its flags quieter.
    let mut job = egui::text::LayoutJob::default();
    job.append("$", 0.0, egui::TextFormat::simple(style::mono(style::MONO), p.text_faint));
    let (program, rest) = line.split_once(' ').unwrap_or((line, ""));
    job.append(program, 8.0, egui::TextFormat::simple(style::mono(style::MONO), p.text));
    if !rest.is_empty() {
        job.append(rest, 8.0, egui::TextFormat::simple(style::mono(style::DATA), p.text_faint));
    }
    job.wrap = egui::text::TextWrapping::truncate_at_width((bar.width() - 24.0 - ww - 16.0).max(40.0));
    let g = painter.layout_job(job);
    painter.galley(pos2(bar.left() + 12.0, cy - g.size().y / 2.0), g, p.text);
    resp.on_hover_text(line);
}

/// How long ago, short: "just now", "5 min", "3 h", "2 d" (shown as "… ago").
pub(crate) fn ago(at: std::time::SystemTime) -> String {
    let s = std::time::SystemTime::now().duration_since(at).map(|d| d.as_secs()).unwrap_or(0);
    match s {
        0..60 => t("a moment").to_string(),
        60..3600 => tf("{} min", &[&(s / 60).to_string()]),
        3600..86400 => tf("{} h", &[&(s / 3600).to_string()]),
        _ => tf("{} d", &[&(s / 86400).to_string()]),
    }
}

impl App {
    /// Run Agent found no program for a preset: how to install it (Install in terminal types the
    /// command), or Run anyway (an alias or a function the check can't see).
    #[allow(clippy::too_many_arguments)]
    fn agent_missing_dialog(
        &mut self,
        ui: &mut Ui,
        preset: &str,
        launch: &crate::actions::Launch,
        place: Option<usize>,
        profile: Option<&str>,
        program: &str,
        npm: bool,
        enter: bool,
    ) -> bool {
        let p = style::pal(ui);
        begin(ui, W_FORM);
        let mut keep = true;
        let found = self.presets().into_iter().find(|x| x.id == preset);
        let name = found.as_ref().map_or_else(|| program.to_string(), |x| x.name.clone());
        let install = found.as_ref().and_then(|x| x.agent).and_then(tc_core::agent::install_command);
        let brew = if cfg!(target_os = "macos") {
            let brew_id = egui::Id::new("missing-tool-brew");
            let cached = ui.data(|d| {
                d.get_temp::<(std::time::Instant, bool)>(brew_id)
                    .filter(|(at, _)| at.elapsed() < std::time::Duration::from_secs(5))
                    .map(|(_, ok)| ok)
            });
            match cached {
                Some(ok) => ok,
                None => {
                    let ok = ["/opt/homebrew/bin/brew", "/usr/local/bin/brew"].iter().any(|b| std::path::Path::new(b).exists());
                    ui.data_mut(|d| d.insert_temp(brew_id, (std::time::Instant::now(), ok)));
                    ok
                }
            }
        } else {
            false
        };
        let node = if npm { tc_core::agent::node_install_command(brew) } else { None };
        // What Install in terminal types: Node.js first when npm is missing, else the agent.
        let now = if npm { node } else { install };
        if header(ui, icons::DOWNLOAD_SIMPLE, p.warn, &tf("{} isn’t installed", &[&name]), None) {
            keep = false;
        }
        let mut copied = None;
        body(ui, |ui| {
            let text = tf("TernaryCode starts “{}” from your PATH, and it isn’t there. Install it, then start the agent again — no restart needed.", &[program]);
            ui.add(egui::Label::new(RichText::new(text).size(style::SMALL).color(p.text_muted).line_height(Some(16.0))).wrap());
            if npm {
                let text = if node.is_some() {
                    t("It is installed with npm, which comes with Node.js: install Node.js first.")
                } else {
                    t("It is installed with npm, which comes with Node.js: install Node.js first, from nodejs.org.")
                };
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.label(RichText::new(icons::WARNING).font(style::icon_fill(14.0)).color(p.warn));
                    ui.add(egui::Label::new(RichText::new(text).size(style::SMALL).color(p.text).line_height(Some(16.0))).wrap());
                });
            }
            for command in [node, install].into_iter().flatten() {
                if command_box(ui, command) {
                    copied = Some(command);
                }
            }
        });
        if let Some(command) = copied {
            ui.ctx().copy_text(command.to_string());
            self.toast_ok(t("Install command copied.").into());
        }
        let mut install_now = false;
        let (mut anyway, mut cancel) = (false, false);
        footer_left(
            ui,
            |ui| {
                let r = hint_link(ui, t("Run anyway"));
                #[cfg(debug_assertions)]
                crate::devtest::record("dialog-anyway", r.rect);
                anyway = r.clicked();
            },
            |ui| {
                if now.is_some() {
                    let r = kit::button_keys(ui, kit::Kind::Primary, None, t("Install in terminal"), Some("↵"), false);
                    #[cfg(debug_assertions)]
                    crate::devtest::record("dialog-ok", r.rect);
                    install_now = r.clicked();
                }
                cancel = kit::secondary(ui, None, t("Cancel")).clicked();
            },
        );
        if cancel {
            keep = false;
        }
        if anyway {
            self.actions.push(Action::RunPresetAnyway(preset.to_string(), launch.clone(), place, profile.map(str::to_string)));
            keep = false;
        }
        if let Some(command) = now
            && (install_now || enter)
        {
            self.actions.push(Action::TypeInTerminal(command.to_string()));
            keep = false;
        }
        keep
    }
}

/// A command in an inset box with a copy button; true when it is clicked (to copy it).
fn command_box(ui: &mut Ui, command: &str) -> bool {
    let p = style::pal(ui);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::click());
    let resp = resp.on_hover_text(t("Copy"));
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    ui.painter().rect(rect, CornerRadius::same(8), p.inset, Stroke::new(1.0, p.border), StrokeKind::Inside);
    let cy = rect.center().y;
    let button = Rect::from_min_size(pos2(rect.right() - 6.0 - 24.0, cy - 12.0), vec2(24.0, 24.0));
    let mut job = egui::text::LayoutJob::default();
    job.append("$", 0.0, egui::TextFormat::simple(style::mono(style::MONO), p.text_faint));
    job.append(command, 8.0, egui::TextFormat::simple(style::mono(style::MONO), p.text));
    job.wrap = egui::text::TextWrapping::truncate_at_width((button.left() - 8.0 - rect.left() - 12.0).max(40.0));
    let g = ui.painter().layout_job(job);
    ui.painter().galley(pos2(rect.left() + 12.0, cy - g.size().y / 2.0), g, p.text);
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(button).id_salt(("command-copy", command)));
    let copy = kit::icon_button_ex(&mut child, icons::COPY, t("Copy"), false, 24.0);
    resp.clicked() || copy.clicked()
}
