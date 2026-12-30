//! Documents in the editor: one toolbar (where you are at the left; zoom, find, open in the
//! default app and show in the folder at the right), the document, and a status line. PDF
//! pages are pictures rendered for the zoom shown; Word and PowerPoint files are laid out once
//! for the width shown and only what is on screen is drawn; sheets are a grid with its header
//! row and row numbers kept in view.

use std::collections::HashSet;
use std::sync::Arc;

use eframe::egui::{self, Align2, Color32, CornerRadius, Galley, Pos2, Rect, Sense, Stroke, Ui, pos2, vec2};
use tc_core::ProjectId;
use tc_doc::office::{Block, Para, ParaStyle, Picture, Span};

use super::{icons, kit, style};
use crate::app::App;
use crate::docview::{Content, DocMatch, DocView, Fit, MAX_DOC_MATCHES, Pic, State};
use crate::i18n::{t, tf};

const BAR_H: f32 = 40.0;
const STATUS_H: f32 = 28.0;
const TABS_H: f32 = 36.0;
const CELL_BAR_H: f32 = 40.0;
/// The toolbar's small icon buttons.
const ICON_S: f32 = 24.0;
const ZOOMS: &[f32] = &[0.1, 0.25, 0.33, 0.5, 0.67, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0, 4.0, 5.0];

/// What a click in the document's toolbar asks of the app.
enum Ask {
    OpenDefault,
    Reveal,
    EditAsText,
}

impl App {
    /// The editor's active file is a document: its toolbar, the document and a status line (a
    /// workbook of several sheets: its sheets' tabs), the find bar over the document's corner.
    pub fn doc_panel(&mut self, ui: &mut Ui, project: ProjectId, body: Rect) {
        let ctx = ui.ctx().clone();
        let body = self.image_tools(ui, project, body);
        let p = style::pal(ui);
        let root = self.project(project).map(|x| x.path.clone()).unwrap_or_default();
        let allow_keys = !self.overlay_open() && !self.updater.dialog_open;
        let Some(view) = self
            .editors
            .get_mut(&project)
            .and_then(|e| e.file_mut())
            .and_then(|f| f.doc.as_deref_mut())
        else {
            return;
        };
        view.poll(&ctx);
        // A workbook of several sheets says what it is beside their tabs, at its foot.
        let sheets = matches!(&view.state, State::Ready(Content::Sheet(b)) if b.sheets.len() > 1);
        let stacked = body.width() < 440.0 && body.height() >= 200.0 && matches!(view.state, State::Ready(_));
        let bar = Rect::from_min_size(body.min, vec2(body.width(), if stacked { BAR_H+32.0 } else { BAR_H }));
        let status = Rect::from_min_max(pos2(body.left(), body.bottom() - if sheets { 0.0 } else { STATUS_H }), body.max);
        let content = Rect::from_min_max(pos2(body.left(), bar.bottom()), pos2(body.right(), status.top()));
        // A click in the document gives it the keyboard (a terminal takes the keyboard back
        // whenever nobody has it): ⌘F then searches here and ⌘W closes the document. Widgets
        // inside (a sheet's grid) take it from there.
        let doc_id = egui::Id::new(("doc-view", project));
        let doc_area = ui.interact(content, doc_id, Sense::click());
        if allow_keys && ui.input(|i| i.pointer.primary_pressed()) && ui.rect_contains_pointer(content) {
            doc_area.request_focus();
        }
        let doc_focused = doc_area.has_focus();
        if doc_focused && allow_keys {
            self.editor_seen = true;
            // ← → move through a deck's slides.
            if let State::Ready(Content::Slides(deck)) = &view.state {
                ui.memory_mut(|m| m.set_focus_lock_filter(doc_id, egui::EventFilter { horizontal_arrows: true, ..Default::default() }));
                let n = deck.slides.len();
                let (back, on) = ui.input_mut(|i| {
                    (
                        i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft),
                        i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight),
                    )
                });
                if n > 0 && (back || on) {
                    let at = view.slide.min(n - 1);
                    view.slide_jump = Some(if on { (at + 1).min(n - 1) } else { at.saturating_sub(1) });
                }
            }
        }
        #[cfg(debug_assertions)]
        crate::devtest::record("doc-body", content);
        let old_fit = view.fit;
        let old_zoom = view.zoom;
        let resized = view.viewport != content.size();
        view.viewport = content.size();
        let mut ask = None;
        let min_width = if stacked { 280.0 } else { 440.0 };
        if bar.width() < min_width {
            ui.scope_builder(egui::UiBuilder::new().max_rect(bar), |ui| {
                egui::ScrollArea::horizontal().id_salt(("doc-bar", project)).show(ui, |ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(min_width, bar.height()), Sense::hover());
                    toolbar(ui, view, r, &root, &mut ask);
                });
            });
        } else { toolbar(ui, view, bar, &root, &mut ask); }
        if !sheets {
            status_line(ui, view, status);
        }
        if view.find.is_some() {
            refresh_find(view);
            follow_sheet_match(view);
        }
        let mut sheet_focused = false;
        ui.scope_builder(egui::UiBuilder::new().max_rect(content), |ui| {
            ui.set_clip_rect(content);
            // Pinch or Ctrl+wheel over the document zooms it.
            if ui.rect_contains_pointer(content) {
                let z = ui.input(|i| i.zoom_delta());
                if (z - 1.0).abs() > 0.001 {
                    let min = zoom_floor(view);
                    view.zoom = (view.zoom * z).clamp(min.min(view.zoom), 5.0_f32.max(view.zoom));
                    view.fit = Fit::Manual;
                }
            }
            // Preserve the page when switching modes or resizing a split pane.
            // An explicit navigation request always wins over the old anchor.
            let mut zoom_center = None;
            if (resized && view.fit != Fit::Manual) || old_fit != view.fit || old_zoom != view.zoom {
                if let Some(pdf) = &mut view.pdf {
                    if pdf.jump.is_none() && view.fit == Fit::Manual {
                        zoom_center = pdf.center;
                    }
                    pdf.jump.get_or_insert(pdf.page);
                }
                if matches!(view.state, State::Ready(Content::Slides(_))) {
                    view.slide_jump.get_or_insert(view.slide);
                }
                if view.cell.is_some() { view.scroll_to_cell = true; }
            }
            match &view.state {
                State::Loading => loading(ui, content),
                State::Failed(e) => {
                    let e = e.clone();
                    failed(ui, content, &e, &mut ask);
                }
                State::Ready(Content::Pdf) => {
                    // Pages lie on the sunken colour.
                    ui.painter().rect_filled(content, CornerRadius::ZERO, p.inset);
                    pdf_body(ui, view, content, doc_focused, zoom_center);
                }
                State::Ready(Content::Text(_) | Content::Slides(_)) => rich_body(ui, view, content, &p),
                State::Ready(Content::Sheet(_)) => sheet_focused = sheet_body(ui, view, content, &p),
                State::Ready(Content::Image) => image_body(ui, view, content, &p, &mut self.gallery),
            }
        });
        if old_zoom != view.zoom || old_fit != view.fit { ctx.request_repaint(); }
        // The find bar floats at the document's top right (under a sheet's cell bar).
        if view.find.is_some() {
            let top = content.top() + 8.0 + if matches!(view.state, State::Ready(Content::Sheet(_))) { CELL_BAR_H } else { 0.0 };
            if find_bar(ui, view, content, top, project, allow_keys) {
                // The search field has the keyboard: the editor's keys (⌘W…) apply.
                self.editor_seen = true;
            }
        }
        let path = view.path.clone();
        if sheet_focused {
            self.editor_seen = true;
        }
        match ask {
            Some(Ask::OpenDefault) => crate::platform::reveal(&path),
            Some(Ask::Reveal) => crate::platform::reveal_in_folder(&path),
            Some(Ask::EditAsText) => {
                if let Ok(mut text) = crate::editor::load(&path)
                    && let Some(f) = self.editors.get_mut(&project).and_then(|e| e.file_mut())
                {
                    text.goto_line = None;
                    *f = text;
                }
            }
            None => {}
        }
    }
}

// ----- selecting text ------------------------------------------------------------------------

/// A PDF's text is selected (noted while it is drawn, cleared after each frame's actions).
const DOC_SELECTION: &str = "doc-selection";

fn set_doc_selection(ctx: &egui::Context) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(DOC_SELECTION), true));
}

/// Text is selected in a document (a PDF's, or a Word or PowerPoint file's): ⌘C copies it.
pub fn has_doc_selection(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(egui::Id::new(DOC_SELECTION))).unwrap_or(false)
        || ctx.plugin::<egui::text_selection::LabelSelectionState>().lock().has_selection()
}

/// Forgets last frame's note (the PDF notes it again while it is shown with a selection).
pub fn end_doc_selection_frame(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<bool>(egui::Id::new(DOC_SELECTION)));
}

// ----- toolbar and status line ---------------------------------------------------------------

/// The document's toolbar (40): at the left what moves through it (a PDF's pages, a deck's
/// slides: ↑, the number, "of N", ↓) or where it is (its path); at the right − 100% +, find,
/// open in the default app and show in the folder (and Open as Text for a CSV).
fn toolbar(ui: &mut Ui, view: &mut DocView, rect: Rect, root: &std::path::Path, ask: &mut Option<Ask>) {
    let p = style::pal(ui);
    ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, p.border));
    let stacked = rect.height() > BAR_H;
    #[cfg(debug_assertions)]
    if stacked { crate::devtest::record("doc-stacked", rect); }
    let rect = Rect::from_min_size(rect.min, vec2(rect.width(), BAR_H));
    let inner = rect.shrink2(vec2(10.0, 0.0));
    let cy = inner.center().y;
    // What the arrows at the left move through: a PDF's pages, or a deck's slides.
    let slides = match &view.state {
        State::Ready(Content::Slides(deck)) => deck.slides.len(),
        _ => 0,
    };
    let pages = view
        .pdf
        .as_ref()
        .map(|p| (p.page, p.pages.len()))
        .or((slides > 0).then_some((view.slide.min(slides.saturating_sub(1)), slides)))
        .filter(|(_, n)| *n > 0);
    // Right side first, from the right edge.
    let mut right = inner.right();
    let mut button = |ui: &mut Ui, icon: &str, tip: &str| {
        let r = Rect::from_min_max(pos2(right - ICON_S, cy - ICON_S / 2.0), pos2(right, cy + ICON_S / 2.0));
        right = r.left() - 6.0;
        ui.scope_builder(egui::UiBuilder::new().max_rect(r), |ui| kit::icon_button_ex(ui, icon, tip, false, ICON_S)).inner.clicked()
    };
    if matches!(view.state, State::Failed(_)) {
        if button(ui, icons::LINK_SIMPLE, t("Copy Path")) {
            ui.ctx().copy_text(view.path.display().to_string());
        }
    } else {
        if button(ui, icons::FOLDER_OPEN, reveal_label()) {
            *ask = Some(Ask::Reveal);
        }
        if button(ui, icons::ARROW_SQUARE_OUT, t("Open in default app")) {
            *ask = Some(Ask::OpenDefault);
        }
    }
    let ready = matches!(view.state, State::Ready(_));
    let searchable = ready && !matches!(view.state, State::Ready(Content::Image));
    if searchable && button(ui, icons::MAGNIFYING_GLASS, &format!("{}   {}", t("Find"), kit::keys(&crate::actions::Action::Find).unwrap_or(""))) {
        view.open_find();
    }
    if ready {
        let min = zoom_floor(view);
        let (edge, y) = if stacked { (inner.right(), rect.bottom()+13.0) } else { (right,cy) };
        let (left, manual) = zoom_controls(ui, &mut view.zoom, edge, y, min, 5.0);
        if manual { view.fit = Fit::Manual; }
        let compact = inner.width() < if stacked { 275.0 } else { 520.0 };
        let start = fit_controls(ui, view, left - 6.0, y, compact);
        if !stacked { right = start; }
    }
    if view.kind == tc_doc::Kind::Csv {
        let narrow = inner.width() < 420.0;
        let w = if narrow { ICON_S } else { kit::button_width(ui, Some(icons::CODE), t("Open as text"), None, true) };
        let r = Rect::from_min_max(pos2(right - w, cy - 12.0), pos2(right, cy + 12.0));
        right = r.left() - 6.0;
        let clicked = ui
            .scope_builder(egui::UiBuilder::new().max_rect(r), |ui| {
                if narrow {
                    kit::icon_button_ex(ui, icons::CODE, t("Open as text"), false, ICON_S).clicked()
                } else {
                    kit::button_ex(ui, kit::Kind::Ghost, Some(icons::CODE), t("Open as text"), true).clicked()
                }
            })
            .inner;
        if clicked {
            *ask = Some(Ask::EditAsText);
        }
    }
    let left = Rect::from_min_max(pos2(inner.left(), rect.top()), pos2((right - 8.0).max(inner.left()), rect.bottom() - 1.0));
    ui.scope_builder(egui::UiBuilder::new().max_rect(left).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
        ui.set_clip_rect(left.intersect(ui.clip_rect()));
        ui.spacing_mut().item_spacing.x = 6.0;
        if let Some((page, n)) = pages {
            let deck = view.pdf.is_none();
            let jump = |view: &mut DocView, to: usize| match view.pdf.as_mut() {
                Some(pdf) => pdf.jump = Some(to),
                None => view.slide_jump = Some(to),
            };
            let (prev, next) = if deck { (t("Previous Slide"), t("Next Slide")) } else { (t("Previous Page"), t("Next Page")) };
            let mut prev_clicked = false;
            if kit::icon_button_ex(ui, icons::CARET_UP, prev, false, ICON_S).clicked() {
                jump(view, page.saturating_sub(1));
                prev_clicked = true;
            }
            // The number can be typed (Enter goes there, Esc leaves it).
            let id = egui::Id::new(("doc-page", view.path.clone()));
            let focused_id = id.with("was-focused");
            let edited_id = id.with("edited");
            let focused = ui.ctx().memory(|m| m.has_focus(id));
            let was_focused = ui.data(|d| d.get_temp::<bool>(focused_id)).unwrap_or(false);
            let mut edited = ui.data(|d| d.get_temp::<bool>(edited_id)).unwrap_or(false);
            let mut text: String = ui.data(|d| d.get_temp::<String>(id)).filter(|_| focused || was_focused).unwrap_or_else(|| (page + 1).to_string());
            let (well, _) = ui.allocate_exact_size(vec2(32.0, 24.0), Sense::hover());
            ui.painter().rect(well, CornerRadius::same(5), p.inset, Stroke::new(1.0, if focused { p.accent } else { Color32::TRANSPARENT }), egui::StrokeKind::Inside);
            let r = ui
                .scope_builder(egui::UiBuilder::new().max_rect(well.shrink2(vec2(3.0, 2.0))), |ui| {
                    ui.add_sized(
                        well.shrink2(vec2(3.0, 2.0)).size(),
                        egui::TextEdit::singleline(&mut text)
                            .id(id)
                            .char_limit(16)
                            .frame(egui::Frame::NONE)
                            .margin(egui::Margin::ZERO)
                            .font(style::mono(style::DATA))
                            .horizontal_align(egui::Align::Center)
                            .vertical_align(egui::Align::Center),
                    )
                })
                .inner;
            if r.changed() {
                edited = true;
            }
            // Read focus BEFORE taking `ui.data_mut` — calling `r.has_focus()` inside `data_mut`
            // re-enters `egui::ContextImpl`'s non-reentrant `RwLock::write` and deadlocks the app!
            let now_focused = r.has_focus();
            let lost = r.lost_focus();
            let commit = lost && edited && !prev_clicked && !ui.input(|i| i.key_pressed(egui::Key::Escape));
            if !now_focused {
                edited = false;
            }
            ui.data_mut(|d| {
                d.insert_temp(id, text.clone());
                d.insert_temp(focused_id, now_focused);
                d.insert_temp(edited_id, edited);
            });
            if commit && let Ok(n_typed) = text.trim().parse::<usize>() {
                jump(view, n_typed.clamp(1, n) - 1);
            }
            ui.label(egui::RichText::new(tf("of {}", &[&n.to_string()])).size(style::SMALL).color(p.text_faint));
            let next = kit::icon_button_ex(ui, icons::CARET_DOWN, next, false, ICON_S);
            #[cfg(debug_assertions)]
            crate::devtest::record("doc-next", next.rect);
            if next.clicked() {
                jump(view, (page + 1).min(n - 1));
            }
        } else {
            // The crumb's own room at its left lines its text up with the toolbar's edge; its
            // own line under it falls outside (the toolbar's is there).
            let cell = Rect::from_min_size(ui.cursor().min, vec2(left.width(), rect.height() - 1.0));
            let crumb = Rect::from_min_max(pos2(inner.left() - 12.0, rect.top()), pos2(cell.right(), rect.bottom() + 1.0));
            super::editor_ui::paint_crumb(ui, crumb, root, &view.path, &p);
            ui.allocate_rect(cell, Sense::hover());
        }
    });
}

fn reveal_label() -> &'static str {
    if cfg!(target_os = "macos") { t("Show in Finder") } else { t("Show in Folder") }
}

fn zoom_floor(view: &DocView) -> f32 {
    match view.state {
        State::Ready(Content::Pdf | Content::Image) => 0.1,
        _ => 0.5,
    }
}

fn fit_controls(ui: &mut Ui, view: &mut DocView, mut right: f32, cy: f32, compact: bool) -> f32 {
    let toggle = matches!(view.state, State::Ready(Content::Text(_)));
    let mut option = |mode: Fit, label: &str, icon: &str, tip: &str| {
        let selected = view.fit == mode && (mode != Fit::Manual || view.zoom == 1.0);
        let w = if compact { ICON_S } else { kit::button_width(ui, None, label, None, true) };
        let r = Rect::from_min_size(pos2(right-w, cy-12.0), vec2(w,24.0));
        right = r.left()-4.0;
        let response = ui.scope_builder(egui::UiBuilder::new().max_rect(r), |ui| {
            if compact { kit::icon_button_ex(ui, icon, tip, selected, ICON_S) }
            else { kit::button_full(ui, kit::Kind::Ghost, None, label, true, selected).on_hover_text(tip) }
        }).inner;
        #[cfg(debug_assertions)]
        crate::devtest::record(match mode { Fit::Page => "doc-fit-page", Fit::Width => "doc-fit-width", Fit::Manual => "doc-actual" }, response.rect);
        if response.clicked() && (!selected || toggle) {
            view.fit = if selected { Fit::Manual } else { mode };
            view.zoom = 1.0;
        }
    };
    match &view.state {
        State::Ready(Content::Pdf | Content::Slides(_)) => {
            option(Fit::Width, t("Fit width"), icons::ARROWS_HORIZONTAL, t("Fit width"));
            let label = if view.pdf.is_some() { t("Fit page") } else { t("Fit slide") };
            option(Fit::Page, label, icons::ARROWS_IN, label);
        }
        State::Ready(Content::Sheet(_)) => {
            option(Fit::Width, t("Fit columns"), icons::COLUMNS, t("Fit columns down to 67% to keep cells readable"));
        }
        State::Ready(Content::Text(_)) => {
            option(Fit::Width, t("Full width"), icons::ARROWS_HORIZONTAL, t("Use the full reading width"));
        }
        State::Ready(Content::Image) => {
            option(Fit::Manual, t("1:1"), icons::SCAN, t("Actual pixels"));
            option(Fit::Page, t("Fit image"), icons::ARROWS_IN, t("Fit image"));
        }
        _ => {}
    }
    right
}

/// Shared by document, source and structured previews. The center resets even
/// when the effective scale is already 100% and auto fit is active.
pub(super) fn zoom_controls(ui: &mut Ui, zoom: &mut f32, right: f32, cy: f32, min: f32, max: f32) -> (f32, bool) {
    let p = style::pal(ui);
    let pct = format!("{:.0}%", *zoom * 100.0);
    let g = ui.painter().layout_no_wrap(pct, style::mono(style::DATA), p.text_muted);
    const B: f32 = 20.0;
    let w = 2.0 + B + 4.0 + g.size().x.max(34.0) + 4.0 + B + 2.0;
    let rect = Rect::from_min_max(pos2(right - w, cy - 12.0), pos2(right, cy + 12.0));
    ui.painter().rect_stroke(rect, CornerRadius::same(style::RADIUS_ROW), Stroke::new(1.0, p.border_strong), egui::StrokeKind::Inside);
    let minus = Rect::from_center_size(pos2(rect.left() + 2.0 + B / 2.0, cy), vec2(B, B));
    let plus = Rect::from_center_size(pos2(rect.right() - 2.0 - B / 2.0, cy), vec2(B, B));
    let mid = Rect::from_min_max(pos2(minus.right() + 2.0, rect.top()), pos2(plus.left() - 2.0, rect.bottom()));
    let before = *zoom;
    let mut button = |ui: &mut Ui, r: Rect, icon: &str, tip: &str, value: Option<f32>| {
        let clicked = ui.scope_builder(egui::UiBuilder::new().max_rect(r), |ui| {
            if value.is_none() { ui.disable(); }
            kit::icon_button_ex(ui, icon, tip, false, B)
        }).inner.clicked();
        if clicked && let Some(z) = value { *zoom = z; }
    };
    button(ui, minus, icons::MAGNIFYING_GLASS_MINUS, t("Zoom out"), ZOOMS.iter().rev().copied().find(|z| *z >= min && *z < before - 0.001));
    button(ui, plus, icons::MAGNIFYING_GLASS_PLUS, t("Zoom in"), ZOOMS.iter().copied().find(|z| *z <= max && *z > before + 0.001));
    let resp = ui.interact(mid, ui.id().with("reset-zoom"), Sense::click());
    #[cfg(debug_assertions)]
    {
        crate::devtest::record("zoom-reset", mid);
        crate::devtest::record("zoom-in", plus);
        crate::devtest::record("zoom-out", minus);
        crate::devtest::record(format!("zoom-pct:{:.0}", before * 100.0), rect);
    }
    if resp.hovered() { ui.painter().rect_filled(mid, CornerRadius::same(4), p.hover); }
    ui.painter().galley(mid.center() - g.size()/2.0, g, p.text_muted);
    let reset = resp.on_hover_text(t("Reset zoom to 100%")).clicked();
    if reset { *zoom = 1.0; }
    (rect.left(), reset || *zoom != before)
}

/// What the document is ("PDF · 12 pages · 1.4 MB"; an image's format too).
fn summary(ui: &Ui, view: &DocView) -> String {
    let mut s = if matches!(&view.state, State::Failed(e) if e.contains("binary")) {
        t("Binary file").to_string()
    } else {
        view.summary()
    };
    if (matches!(view.state, State::Ready(Content::Image)) || view.kind == tc_doc::Kind::Unsupported)
        && let Some(ext) = view.path.extension()
    {
        let ext = ext.to_string_lossy().to_uppercase();
        if !ext.is_empty() {
            s = format!("{s} · .{ext}");
        }
    }
    // Its size, read once while it is shown (again after a reload). Caching `Option<u64>` ensures
    // a missing or renamed file does not hit `std::fs::metadata` synchronously on every frame.
    let id = egui::Id::new(("doc-size", view.path.clone()));
    if matches!(view.state, State::Loading) {
        ui.data_mut(|d| d.remove::<Option<u64>>(id));
        return s;
    }
    let size = match ui.data(|d| d.get_temp::<Option<u64>>(id)) {
        Some(cached) => cached,
        None => {
            let n = std::fs::metadata(&view.path).ok().map(|m| m.len());
            ui.data_mut(|d| d.insert_temp(id, n));
            n
        }
    };
    match size {
        Some(n) => format!("{s} · {}", super::update_ui::human_size(n)),
        None => s,
    }
}

/// The status line (28): what the document is in the data font; for a sheet, how to see a
/// cell's whole text, and a warning when it was cut short.
fn status_line(ui: &mut Ui, view: &DocView, rect: Rect) {
    let p = style::pal(ui);
    ui.painter().hline(rect.x_range(), rect.top() + 0.5, Stroke::new(1.0, p.border));
    let mut sum_job = egui::text::LayoutJob::simple_singleline(summary(ui, view), style::mono(style::DATA), p.text_faint);
    sum_job.wrap = egui::text::TextWrapping::truncate_at_width((rect.width() - 24.0).max(20.0));
    let sum_g = ui.painter().layout_job(sum_job);
    let summary = Rect::from_min_size(pos2(rect.left() + 12.0, rect.center().y - sum_g.size().y / 2.0), sum_g.size());
    ui.painter().galley(summary.min, sum_g, p.text_faint);
    // A sheet: how to see a cell's whole text, at the right.
    let hint = matches!(view.state, State::Ready(Content::Sheet(_))).then(|| t("Click a cell to see all of its text."));
    let hint_w = hint.map_or(0.0, |h| {
        let g = ui.painter().layout_no_wrap(h.to_string(), egui::FontId::proportional(style::LABEL), p.text_faint);
        let w = g.size().x;
        if rect.width() - summary.width() - 60.0 > w {
            ui.painter().galley(pos2(rect.right() - 12.0 - w, rect.center().y - g.size().y / 2.0), g, p.text_faint);
            w + 12.0
        } else {
            0.0
        }
    });
    if let Some(w) = truncated(view) {
        paint_truncated(ui, &w, summary.right() + 12.0, rect.right() - 12.0 - hint_w, rect.center().y);
    }
}

/// A sheet cut short (too many cells, or a CSV record that could not be read) would look
/// complete otherwise: the warning, when it was.
fn truncated(view: &DocView) -> Option<String> {
    let State::Ready(Content::Sheet(b)) = &view.state else { return None };
    let s = b.sheets.get(view.sheet).filter(|s| s.truncated)?;
    Some(format!("{}  {}", icons::WARNING, tf("Only the first {} rows are shown.", &[&s.rows.to_string()])))
}

fn paint_truncated(ui: &Ui, text: &str, left: f32, right: f32, cy: f32) {
    let p = style::pal(ui);
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), egui::FontId::proportional(style::LABEL), p.warn);
    job.wrap = egui::text::TextWrapping::truncate_at_width((right - left).max(0.0));
    let g = ui.painter().layout_job(job);
    ui.painter().galley(pos2(left, cy - g.size().y / 2.0), g, p.warn);
}

fn loading(ui: &mut Ui, rect: Rect) {
    let p = style::pal(ui);
    let c = rect.center();
    super::status::paint_spinner(ui.painter(), c - vec2(0.0, 14.0), 20.0, p.text_faint);
    ui.painter().text(c + vec2(0.0, 14.0), Align2::CENTER_CENTER, t("Opening…"), egui::FontId::proportional(style::SMALL), p.text_muted);
}

fn failed(ui: &mut Ui, rect: Rect, error: &str, ask: &mut Option<Ask>) {
    // The reader's reason, as a title and a sentence a person would write.
    let (icon, title, body) = match error {
        e if e.contains("binary") => (
            icons::FILE,
            t("This binary file cannot be displayed"),
            t("Open this file in its default app or show it in its folder.").to_string(),
        ),
        e if e.to_ascii_lowercase().contains("password") || e.to_ascii_lowercase().contains("encrypted") => (
            icons::LOCK_SIMPLE, t("This document is password-protected"), t("Open it in its default app to enter the password.").to_string(),
        ),
        e if e.contains("too big") => (icons::FILE, t("This file is too big to show here"), e.to_string()),
        e if e.contains("cannot be shown here") => (icons::FILE, t("This format can’t be shown here"), t("Supported: PDF, Word, PowerPoint, Excel, ODS, CSV/TSV and images.").to_string()),
        e if e.contains("no pages") => (icons::FILE, t("This PDF has no pages"), String::new()),
        e if e.contains("no sheets") => (icons::FILE, t("This workbook has no sheets"), String::new()),
        e => (icons::FILE, t("This document cannot be shown"), {
            let mut c = e.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        }),
    };
    ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
        kit::empty_state(ui, icon, title, &body, |ui| {
            let width = kit::button_width(ui, Some(icons::ARROW_SQUARE_OUT), t("Open in default app"), None, true)
                + kit::button_width(ui, Some(icons::FOLDER_OPEN), reveal_label(), None, true) + 8.0;
            let layout = if width <= ui.available_width() {
                egui::Layout::left_to_right(egui::Align::Center)
            } else {
                egui::Layout::top_down(egui::Align::Center)
            };
            ui.allocate_ui_with_layout(vec2(width.min(ui.available_width()), kit::BUTTON_S), layout, |ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
                if kit::button_ex(ui, kit::Kind::Secondary, Some(icons::ARROW_SQUARE_OUT), t("Open in default app"), true).clicked() {
                    *ask = Some(Ask::OpenDefault);
                }
                if kit::button_ex(ui, kit::Kind::Ghost, Some(icons::FOLDER_OPEN), reveal_label(), true).clicked() {
                    *ask = Some(Ask::Reveal);
                }
            });
        });
    });
}

// ----- search ---------------------------------------------------------------------------------

/// The find bar, floating at the top right of `content` (its top at `top`), as the pages' and
/// the terminals'. Returns whether its field has the keyboard.
fn find_bar(ui: &mut Ui, view: &mut DocView, content: Rect, top: f32, project: ProjectId, allow_keys: bool) -> bool {
    let p = style::pal(ui);
    let Some(f) = view.find.as_mut() else { return false };
    let id = egui::Id::new(("doc-find", project));
    let n = f.matches.len();
    let more = if n >= MAX_DOC_MATCHES { "+" } else { "" };
    let (info, color) = if f.query.trim().is_empty() {
        (String::new(), p.text_muted)
    } else if n == 0 && f.searching {
        (t("Searching…").to_string(), p.text_muted)
    } else if n == 0 {
        (t("No results").to_string(), p.err)
    } else {
        match f.current {
            Some(c) => (tf("{} of {}", &[&(c + 1).to_string(), &format!("{n}{more}")]), p.text_muted),
            None => (tf("{} results", &[&format!("{n}{more}")]), p.text_muted),
        }
    };
    let focus = std::mem::take(&mut f.focus);
    let max_w = (content.width() - 16.0).max(120.0);
    let w = super::browser_ui::find_card_width(ui, &info, 140.0).min(max_w);
    let at = pos2((content.right() - 8.0 - w).max(content.left() + 8.0), top);
    let out = super::browser_ui::find_card(
        ui,
        at,
        max_w,
        super::browser_ui::FindCard { id, query: &mut f.query, hint: t("Find in document"), count: info, count_color: color, field_w: 140.0, focus, shadow: true },
        allow_keys,
    );
    #[cfg(debug_assertions)]
    crate::devtest::record("doc-find", out.field);
    if let Some(step) = out.step {
        f.step(step > 0);
    }
    if out.close {
        view.find = None;
        ui.memory_mut(|m| m.surrender_focus(id));
        return false;
    }
    out.focused
}

/// Finds the query again when it or the document changed (more of a PDF's text read, another
/// layout). Typing jumps to the first match.
fn refresh_find(view: &mut DocView) {
    if matches!(view.state, State::Loading) {
        if let Some(f) = view.find.as_mut() {
            f.searching = !f.query.trim().is_empty();
        }
        return;
    }
    let stamp = match &view.state {
        State::Ready(Content::Pdf) => view.pdf.as_ref().map_or(0, |p| p.text.iter().filter(|t| t.is_some()).count() as u64) + 1,
        // No layout yet (let go while the tab was not shown, made again below): the matches
        // stay as they are, so coming back keeps the current one.
        State::Ready(Content::Text(_) | Content::Slides(_)) => match view.layout.as_ref() {
            Some(l) => l.items.len() as u64 + 1,
            None => return,
        },
        State::Ready(Content::Sheet(_)) => 1,
        _ => 2,
    };
    let Some(f) = view.find.as_mut() else { return };
    let query = f.query.trim().to_lowercase();
    let key = (query.clone(), stamp);
    if f.key.as_ref() == Some(&key) {
        return;
    }
    let new_query = f.key.as_ref().is_none_or(|(q, _)| *q != query);
    f.key = Some(key);
    f.searching = false;
    if new_query {
        f.searched_pages = 0;
    }
    // Incremental PDF search: when query is unchanged and new pages' text arrived, scan ONLY the
    // newly ready pages instead of rescanning all earlier pages O(N²) on the UI thread.
    if !new_query
        && !query.is_empty()
        && let State::Ready(Content::Pdf) = &view.state
        && let Some(pdf) = &view.pdf
    {
        f.searching = pdf.text.iter().any(Option::is_none);
        let had = f.matches.len();
        while f.searched_pages < pdf.text.len() {
            let Some(text) = pdf.text[f.searched_pages].as_ref() else { break };
            if f.matches.len() < MAX_DOC_MATCHES {
                for rects in text.find(&query) {
                    f.matches.push(DocMatch::Pdf { page: f.searched_pages, rects });
                    if f.matches.len() >= MAX_DOC_MATCHES {
                        break;
                    }
                }
            }
            f.searched_pages += 1;
        }
        if had == 0 && !f.matches.is_empty() {
            f.current = None;
            f.step(true);
        }
        return;
    }
    let mut found = Vec::new();
    if !query.is_empty() {
        match &view.state {
            State::Ready(Content::Pdf) => {
                if let Some(pdf) = &view.pdf {
                    f.searching = pdf.text.iter().any(Option::is_none);
                    let mut scanned = 0usize;
                    'pages: for (page, text) in pdf.text.iter().enumerate() {
                        let Some(text) = text.as_ref() else { break };
                        for rects in text.find(&query) {
                            found.push(DocMatch::Pdf { page, rects });
                            if found.len() >= MAX_DOC_MATCHES {
                                scanned = page + 1;
                                break 'pages;
                            }
                        }
                        scanned = page + 1;
                    }
                    f.searched_pages = scanned;
                }
            }
            State::Ready(Content::Text(_) | Content::Slides(_)) => {
                if let Some(layout) = &view.layout {
                    let q: Vec<char> = query.chars().collect();
                    for (item, it) in layout.items.iter().enumerate() {
                        let Item::Text { galley, .. } = it else { continue };
                        let text: Vec<char> = galley.text().chars().map(|c| c.to_lowercase().next().unwrap_or(c)).collect();
                        let mut i = 0;
                        while i + q.len() <= text.len() && found.len() < MAX_DOC_MATCHES {
                            if text[i..i + q.len()] == q[..] {
                                found.push(DocMatch::Text { item, start: i, end: i + q.len() });
                                i += q.len();
                            } else {
                                i += 1;
                            }
                        }
                    }
                }
            }
            State::Ready(Content::Sheet(book)) => {
                let ascii = query.is_ascii();
                let q_bytes = query.as_bytes();
                'sheets: for (sheet, s) in book.sheets.iter().enumerate() {
                    for row in 0..s.rows {
                        for col in 0..s.cols {
                            let cell = s.cell(row, col);
                            if matches!(cell, tc_doc::sheet::Cell::Empty) {
                                continue;
                            }
                            let text = cell.text();
                            let hit = if ascii {
                                contains_ascii_ci(text.as_bytes(), q_bytes)
                            } else {
                                text.to_lowercase().contains(&query)
                            };
                            if hit {
                                found.push(DocMatch::Cell { sheet, row, col });
                                if found.len() >= MAX_DOC_MATCHES {
                                    break 'sheets;
                                }
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    let had = f.matches.len();
    f.matches = found;
    if new_query || had == 0 {
        f.current = None;
        if !f.matches.is_empty() {
            f.step(true);
        }
    } else if let Some(c) = f.current {
        f.current = Some(c.min(f.matches.len().saturating_sub(1)));
    }
}

/// Allocation-free ASCII case-insensitive substring check (`needle` must already be lowercase ASCII).
fn contains_ascii_ci(hay: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() {
        return true;
    }
    if hay.len() < needle.len() {
        return false;
    }
    hay.windows(needle.len()).any(|w| w.iter().zip(needle).all(|(a, b)| a.to_ascii_lowercase() == *b))
}

/// A sheet's search moves the selected cell to the current match (and its sheet).
fn follow_sheet_match(view: &mut DocView) {
    let Some(f) = view.find.as_mut() else { return };
    if f.jump
        && let Some(DocMatch::Cell { sheet, row, col }) = f.current.and_then(|c| f.matches.get(c)).cloned()
    {
        f.jump = false;
        view.sheet = sheet;
        view.cell = Some((row, col));
        view.scroll_to_cell = true;
    }
}

/// The boxes of chars `start..end` of a laid-out text, one per row, relative to its origin.
fn char_boxes(galley: &Galley, start: usize, end: usize) -> Vec<Rect> {
    let mut out: Vec<Rect> = Vec::new();
    for i in start..end {
        let a = galley.pos_from_cursor(egui::text::CCursor::new(i));
        let b = galley.pos_from_cursor(egui::text::CCursor::new(i + 1));
        // The next char may start the next row: this one then ends at its row's end.
        let r = if (b.min.y - a.min.y).abs() < 0.5 {
            Rect::from_min_max(a.min, pos2(b.min.x, a.max.y))
        } else {
            Rect::from_min_max(a.min, pos2(a.min.x + a.height() * 0.5, a.max.y))
        };
        match out.last_mut() {
            Some(l) if (l.min.y - r.min.y).abs() < 0.5 => *l = l.union(r),
            _ => out.push(r),
        }
    }
    out
}

/// Highlight colours: every match, and the current one, as the editor's (the warn colour at
/// 22% and 55%: readable on white pages and on both themes).
fn match_colors(dark: bool) -> (Color32, Color32) {
    let p = style::palette(dark);
    (style::soft(p.warn, 0.22), style::soft(p.warn, 0.55))
}

// ----- PDF -----------------------------------------------------------------------------------

/// A render scale rounded to quarter steps of a doubling, so small zoom or size changes keep
/// the pages already rendered.
fn quantize(scale: f32) -> f32 {
    let steps = (scale.max(0.05).log2() * 4.0).round();
    2f32.powf(steps / 4.0)
}

fn pdf_scale(fit: Fit, manual: f32, size: egui::Vec2, page: (f32, f32)) -> f32 {
    let width = (size.x - 50.0).max(1.0) / page.0.max(1.0);
    match fit {
        Fit::Manual => manual,
        Fit::Width => width,
        Fit::Page => width.min((size.y - 40.0).max(1.0) / page.1.max(1.0)),
    }.clamp(1e-5, 5.0)
}

fn pdf_body(ui: &mut Ui, view: &mut DocView, rect: Rect, doc_focused: bool, zoom_center: Option<[f32; 2]>) {
    let p = style::pal(ui);
    let Some(pdf) = view.pdf.as_mut() else { return };
    if pdf.pages.is_empty() {
        return;
    }
    let margin = 20.0;
    let gap = 16.0;
    let whole = view.fit == Fit::Page;
    let scales: Vec<_> = pdf.pages.iter().map(|&size| pdf_scale(view.fit, view.zoom, rect.size(), size)).collect();
    let mut tops = Vec::with_capacity(pdf.pages.len());
    let mut y = margin;
    let mut max_w = 0.0_f32;
    for ((w,h), k) in pdf.pages.iter().zip(&scales) {
        max_w = max_w.max(w*k);
        tops.push(y);
        // Equal slots keep a short landscape page centered between portrait pages.
        y += if whole { rect.height().max(1.0) } else { h*k + gap };
    }
    let total = vec2(max_w + margin * 2.0, if whole { y-margin } else { y-gap+margin });
    // White pages faded into the sheet's colour at the edges would look soiled.
    ui.spacing_mut().scroll.fade.strength = 0.0;
    let mut area = egui::ScrollArea::both()
        .id_salt(("pdf", view.path.clone()))
        .auto_shrink([false, false]);
    if let Some(j) = pdf.jump.take()
        && let Some(top) = tops.get(j)
    {
        if let Some([x, y]) = zoom_center {
            let left = (total.x - pdf.pages[j].0 * scales[j]) / 2.0;
            area = area.horizontal_scroll_offset((left + x * scales[j] - rect.width()/2.0).max(0.0))
                .vertical_scroll_offset((top + y * scales[j] - rect.height()/2.0).max(0.0));
        } else {
            area = area.vertical_scroll_offset(top - margin);
        }
    }
    // The search's current match, a third down the view.
    let find_jump = view.find.as_mut().filter(|f| f.jump).and_then(|f| {
        f.jump = false;
        match f.matches.get(f.current?)? {
            DocMatch::Pdf { page, rects } => Some((*page, *rects.first()?)),
            _ => None,
        }
    });
    if let Some((page, hit)) = find_jump
        && let Some(top) = tops.get(page)
    {
        let (w,h) = pdf.pages[page];
        let y = hit[1].clamp(0.0, h);
        let x = hit[0].clamp(0.0, w);
        let left = (total.x - w * scales[page]) / 2.0;
        area = area.horizontal_scroll_offset((left + x * scales[page] - rect.width()/4.0).max(0.0));
        let offset = if whole { top - margin } else { (top + y * scales[page] - rect.height() / 3.0).max(top - margin) };
        area = area.vertical_scroll_offset(offset.max(0.0));
    }
    let (all, current) = match_colors(ui.visuals().dark_mode);
    let current_match = view.find.as_ref().and_then(|f| f.current);
    let page_matches: Vec<(usize, Vec<[f32; 4]>, bool)> = view
        .find
        .as_ref()
        .map(|f| {
            f.matches
                .iter()
                .enumerate()
                .filter_map(|(i, m)| match m {
                    DocMatch::Pdf { page, rects } => Some((*page, rects.clone(), Some(i) == current_match)),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();
    let Some(pdf) = view.pdf.as_mut() else { return };
    let ppp = ui.ctx().pixels_per_point();
    let pages = pdf.pages.clone();
    let sel_fill = ui.visuals().selection.bg_fill.gamma_multiply(0.45);
    area.show_viewport(ui, |ui, vp| {
        let (r, resp) = ui.allocate_exact_size(vec2(total.x.max(vp.width()), total.y), Sense::click_and_drag());
        let o = r.min;
        let page_rect = |i: usize| {
            let size = vec2(pages[i].0, pages[i].1) * scales[i];
            let pad = if whole { (rect.height()-size.y)/2.0 - margin } else { 0.0 };
            Rect::from_min_size(pos2(o.x + (r.width() - size.x)/2.0, o.y + tops[i] + pad), size)
        };
        // A point of the view as a page and a point on it (in points), clamped to the page.
        let page_at = |pos: Pos2| -> (usize, [f32; 2]) {
            let i = tops.partition_point(|&t| o.y + t <= pos.y).saturating_sub(1);
            let pr = page_rect(i);
            let q = (pos.clamp(pr.min, pr.max) - pr.min) / scales[i];
            (i, [q.x, q.y])
        };
        // Find visible pages in O(log N) so 500+ page PDFs stay fast on every scroll frame.
        let vis_start = tops
            .partition_point(|&t| t <= vp.min.y)
            .saturating_sub(1);
        let vis_end = tops.partition_point(|&t| t <= vp.max.y);
        let visible: Vec<usize> = (vis_start..vis_end)
            .filter(|&i| page_rect(i).intersects(ui.clip_rect()))
            .collect();
        // Selecting text: drag over it, double-click a word, click elsewhere to clear.
        if let Some(h) = resp.hover_pos()
            && visible.iter().any(|&i| page_rect(i).contains(h))
        {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
        }
        if resp.drag_started() || resp.double_clicked() {
            view.want_text();
        }
        if let (Some(&first), Some(&last)) = (visible.first(), visible.last()) {
            // The pages shown, and one either side so scrolling finds them ready.
            for (i, k) in scales.iter().enumerate().take(last+2).skip(first.saturating_sub(1)) {
                view.want_page(i, quantize(k * ppp));
            }
            view.keep_pages(first.saturating_sub(2)..(last + 3).min(pages.len()));
        }
        let Some(pdf) = view.pdf.as_mut() else { return };
        pdf.page = if vp.min.y <= 1.0 {
            0
        } else if vp.max.y >= total.y - 1.0 {
            pages.len().saturating_sub(1)
        } else {
            let mid = vp.center().y + if whole { margin } else { 0.0 };
            tops.partition_point(|&t| t <= mid).saturating_sub(1)
        };
        let (middle, point) = page_at(o + vp.center().to_vec2());
        pdf.center = (middle == pdf.page).then_some(point);
        view.zoom = scales[pdf.page];
        if resp.drag_started()
            && let Some(at) = ui.input(|i| i.pointer.press_origin())
        {
            let at = page_at(at);
            pdf.word = None;
            pdf.sel = Some((at, at));
        } else if resp.dragged()
            && let Some(pos) = resp.interact_pointer_pos()
            && let Some((_, head)) = pdf.sel.as_mut()
        {
            *head = page_at(pos);
        }
        if resp.double_clicked()
            && let Some(pos) = resp.interact_pointer_pos()
        {
            pdf.word = Some(page_at(pos));
            pdf.sel = None;
        } else if resp.clicked() {
            pdf.word = None;
            pdf.sel = None;
        }
        if let Some((page, pt)) = pdf.word && pdf.text[page].is_some() {
            pdf.word = None;
            pdf.select_word(page, pt);
        }
        let selection = pdf.selection();
        // Only advertise PDF selection / handle ⌘C when the document actually owns keyboard focus,
        // so a lingering PDF selection never hijacks Terminal ⌘C or toolbar text-field copy.
        if doc_focused && !selection.is_empty() {
            set_doc_selection(ui.ctx());
            if ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy))) {
                ui.ctx().copy_text(pdf.selected_text());
            }
        }
        let painter = ui.painter();
        for i in visible {
            let k = scales[i];
            let page = page_rect(i);
            #[cfg(debug_assertions)]
            if i == pdf.page && rect.expand(1.0).contains_rect(page) {
                crate::devtest::record("doc-whole-page", page);
            }
            painter.add(egui::epaint::Shadow { offset: [0, 2], blur: 6, spread: 0, color: Color32::from_black_alpha(64) }.as_shape(page, CornerRadius::ZERO));
            painter.rect_filled(page, CornerRadius::ZERO, Color32::WHITE);
            match pdf.textures.get(&i) {
                Some((_, tex)) => {
                    painter.image(tex.id(), page, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                }
                None if pdf.failed.contains(&i) => {
                    let at = page.intersect(ui.clip_rect()).center();
                    painter.text(at, Align2::CENTER_CENTER, t("Render failed. Click to retry."), style::medium(style::SMALL), p.err);
                    if resp.clicked() && resp.interact_pointer_pos().is_some_and(|q| page.contains(q)) {
                        pdf.retry(i);
                        ui.ctx().request_repaint();
                    }
                }
                None => {
                    painter.text(page.center(), Align2::CENTER_CENTER, tf("Page {}", &[&(i + 1).to_string()]), egui::FontId::proportional(style::SMALL), p.text_faint);
                }
            }
            let painter = ui.painter_at(page);
            for (_, rects, is_current) in page_matches.iter().filter(|(pg, _, _)| *pg == i) {
                for r in rects {
                    let hr = Rect::from_min_max(page.min + vec2(r[0] * k, r[1] * k), page.min + vec2(r[2] * k, r[3] * k)).expand(1.0);
                    #[cfg(debug_assertions)]
                    if *is_current && page.contains_rect(hr) && rect.contains_rect(hr) {
                        crate::devtest::record("doc-visible-match", hr);
                    }
                    painter.rect_filled(hr, CornerRadius::same(2), if *is_current { current } else { all });
                }
            }
            for (_, a, b) in selection.iter().filter(|(pg, _, _)| *pg == i) {
                let Some(text) = pdf.text.get(i).and_then(|t| t.as_ref()) else { continue };
                for r in text.boxes_between(*a, *b) {
                    let hr = Rect::from_min_max(page.min + vec2(r[0] * k, r[1] * k), page.min + vec2(r[2] * k, r[3] * k));
                    painter.rect_filled(hr, CornerRadius::ZERO, sel_fill);
                }
            }
        }
    });
}

// ----- Word and PowerPoint -------------------------------------------------------------------

/// A Word or PowerPoint file laid out for one width, zoom and theme.
pub struct Layout {
    key: (u32, u32, bool, Fit, u32),
    zoom: f32,
    items: Vec<Item>,
    height: f32,
    /// A deck: where each slide starts (its "Slide N" label).
    slides: Vec<f32>,
}

enum Item {
    Text { rect: Rect, galley: Arc<Galley> },
    Picture { rect: Rect, ix: usize },
    Fill { rect: Rect, color: Color32, radius: u8, stroke: Stroke },
    Line { rect: Rect, stroke: Stroke },
}

impl Item {
    fn rect(&self) -> Rect {
        match self {
            Item::Text { rect, .. } | Item::Picture { rect, .. } | Item::Fill { rect, .. } | Item::Line { rect, .. } => *rect,
        }
    }
}

struct Builder<'a> {
    ui: &'a Ui,
    p: style::Palette,
    zoom: f32,
    pictures: &'a [Picture],
    items: Vec<Item>,
}

/// How a paragraph style reads: size (before zoom), bold, colour, italic, monospace.
fn style_of(s: ParaStyle, p: &style::Palette, base: f32) -> (f32, bool, Color32, bool, bool) {
    match s {
        ParaStyle::Title => (base * 1.9, true, p.text, false, false),
        ParaStyle::Subtitle => (base * 1.3, false, p.text_muted, false, false),
        ParaStyle::Heading(1) => (base * 1.6, true, p.text, false, false),
        ParaStyle::Heading(2) => (base * 1.35, true, p.text, false, false),
        ParaStyle::Heading(3) => (base * 1.18, true, p.text, false, false),
        ParaStyle::Heading(_) => (base * 1.05, true, p.text, false, false),
        ParaStyle::Quote => (base, false, p.text_muted, false, false),
        ParaStyle::Code => (base * 0.9, false, p.text, false, true),
        ParaStyle::Normal => (base, false, p.text, false, false),
    }
}

/// A colour from the file, when it reads on this theme (black text on a dark theme does not).
fn usable(c: [u8; 3], dark: bool) -> Option<Color32> {
    let luma = 0.299 * c[0] as f32 + 0.587 * c[1] as f32 + 0.114 * c[2] as f32;
    let spread = c.iter().max().copied().unwrap_or(0) as i32 - c.iter().min().copied().unwrap_or(0) as i32;
    // Greys are the document's text colour: ours stands in for them.
    if spread < 40 {
        return None;
    }
    if dark && luma < 70.0 || !dark && luma > 200.0 {
        return None;
    }
    Some(Color32::from_rgb(c[0], c[1], c[2]))
}

/// Truncates `s` to at most `max_chars` Unicode scalar values, appending `"…"` if cut.
fn truncate_chars(s: &str, max_chars: usize) -> std::borrow::Cow<'_, str> {
    if s.len() <= max_chars {
        return std::borrow::Cow::Borrowed(s);
    }
    match s.char_indices().nth(max_chars) {
        Some((idx, _)) => std::borrow::Cow::Owned(format!("{}…", &s[..idx])),
        None => std::borrow::Cow::Borrowed(s),
    }
}

impl Builder<'_> {
    fn job(&self, para: &Para, base: f32, wrap: f32) -> egui::text::LayoutJob {
        const MAX_PARA_CHARS: usize = 32_000;
        let dark = self.ui.visuals().dark_mode;
        let (size, bold_all, color, italic_all, mono_all) = style_of(para.style, &self.p, base);
        let mut job = egui::text::LayoutJob::default();
        let mut emitted = 0usize;
        for span in &para.spans {
            if emitted >= MAX_PARA_CHARS {
                job.append("…", 0.0, egui::TextFormat::simple(egui::FontId::proportional(size), self.p.text_faint));
                break;
            }
            match span {
                Span::Text { text, bold, italic, underline, strike, code, link, size: run_size, color: run_color } => {
                    let sz = match (para.style, run_size) {
                        (ParaStyle::Normal, Some(pt)) if pt.is_finite() && *pt > 0.0 => (pt * 1.25 * self.zoom).clamp(9.0 * self.zoom, 40.0 * self.zoom),
                        _ => size,
                    };
                    let font = if *code || mono_all {
                        egui::FontId::monospace(sz * 0.92)
                    } else if *bold || bold_all {
                        style::semibold(sz)
                    } else {
                        egui::FontId::proportional(sz)
                    };
                    let c = if *link {
                        self.p.accent_text
                    } else {
                        run_color.and_then(|c| usable(c, dark)).unwrap_or(color)
                    };
                    let line = Stroke::new(1.0, c);
                    let remaining = MAX_PARA_CHARS.saturating_sub(emitted);
                    let piece = truncate_chars(text, remaining);
                    emitted += piece.chars().count();
                    job.append(
                        &piece,
                        0.0,
                        egui::TextFormat {
                            font_id: font,
                            color: c,
                            italics: *italic || italic_all,
                            underline: if *underline || *link { line } else { Stroke::NONE },
                            strikethrough: if *strike { line } else { Stroke::NONE },
                            ..Default::default()
                        },
                    );
                }
                Span::Tab => {
                    emitted += 4;
                    job.append("    ", 0.0, egui::TextFormat::simple(egui::FontId::proportional(size), color));
                }
                Span::Break => {
                    emitted += 1;
                    job.append("\n", 0.0, egui::TextFormat::simple(egui::FontId::proportional(size), color));
                }
                Span::Image(..) => {}
            }
        }
        job.wrap.max_width = wrap.max(20.0);
        job.halign = match para.align {
            tc_doc::office::Align::Center => egui::Align::Center,
            tc_doc::office::Align::Right => egui::Align::RIGHT,
            _ => egui::Align::LEFT,
        };
        job
    }

    /// Lays out a paragraph at `x` (width `w`) from `y`; returns the y after it.
    fn para(&mut self, para: &Para, x: f32, w: f32, mut y: f32, base: f32) -> f32 {
        let z = self.zoom;
        let (before, after) = match para.style {
            ParaStyle::Title => (6.0, 10.0),
            ParaStyle::Heading(1) => (18.0, 8.0),
            ParaStyle::Heading(_) => (14.0, 6.0),
            _ => (0.0, 8.0),
        };
        y += before * z;
        let mut x = x;
        let mut w = w;
        if let Some(list) = &para.list {
            let indent = (22.0 * z * (list.level.min(8) as f32 + 1.0)).min((w - 40.0).max(0.0));
            let mark = self.ui.painter().layout_no_wrap(truncate_chars(&list.mark, 64).into_owned(), egui::FontId::proportional(base), self.p.text_faint);
            let mr = Rect::from_min_size(pos2(x + indent - mark.size().x - 6.0 * z, y), mark.size());
            self.items.push(Item::Text { rect: mr, galley: mark });
            x += indent;
            w = (w - indent).max(20.0);
        }
        if para.style == ParaStyle::Quote {
            self.items.push(Item::Fill { rect: Rect::from_min_size(pos2(x, y), vec2(3.0 * z, 1.0)), color: self.p.border_heavy, radius: 1, stroke: Stroke::NONE });
            x += 14.0 * z;
            w -= 14.0 * z;
        }
        let has_text = para.spans.iter().any(|s| matches!(s, Span::Text { text, .. } if !text.trim().is_empty()) || matches!(s, Span::Tab | Span::Break));
        let start = y;
        if has_text {
            let job = self.job(para, base, w);
            let galley = self.ui.painter().layout_job(job);
            let size = galley.size();
            let gx = match para.align {
                tc_doc::office::Align::Center => x + w / 2.0,
                tc_doc::office::Align::Right => x + w,
                _ => x,
            };
            if para.style == ParaStyle::Code {
                self.items.push(Item::Fill {
                    rect: Rect::from_min_size(pos2(x - 8.0 * z, y - 4.0 * z), vec2(w + 16.0 * z, size.y + 8.0 * z)),
                    color: self.p.subtle,
                    radius: 4,
                    stroke: Stroke::NONE,
                });
            }
            self.items.push(Item::Text { rect: Rect::from_min_size(pos2(gx, y), size), galley });
            y += size.y;
        } else if !para.spans.iter().any(|s| matches!(s, Span::Image(..))) {
            // An empty paragraph: a blank line.
            y += base * 0.9;
        }
        for span in &para.spans {
            if let Span::Image(ix, size_pt) = span
                && let Some(pic) = self.pictures.get(*ix)
            {
                let base_w = size_pt
                    .filter(|s| s.0.is_finite() && s.0 > 0.0)
                    .map_or(pic.width as f32 * 0.75, |s| s.0 * 1.33);
                let natural = (base_w * z).clamp(8.0, 4096.0);
                let pw = natural.min(w.max(8.0)).max(8.0);
                let ph = (pw * pic.height as f32 / pic.width.max(1) as f32).clamp(8.0, (pw * 4.0).max(8.0));
                let px = match para.align {
                    tc_doc::office::Align::Center => x + (w - pw) / 2.0,
                    tc_doc::office::Align::Right => x + w - pw,
                    _ => x,
                };
                y += 4.0 * z;
                self.items.push(Item::Picture { rect: Rect::from_min_size(pos2(px, y), vec2(pw, ph)), ix: *ix });
                y += ph + 4.0 * z;
            }
        }
        if para.style == ParaStyle::Quote
            && let Some(Item::Fill { rect, .. }) = self.items.iter_mut().rev().find(|i| matches!(i, Item::Fill { radius: 1, .. }))
        {
            rect.max.y = rect.min.y + (y - start).max(4.0);
        }
        y + after * z
    }

    fn table(&mut self, rows: &[Vec<Vec<Para>>], x: f32, w: f32, mut y: f32, base: f32) -> f32 {
        let z = self.zoom;
        let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
        if cols == 0 {
            return y;
        }
        let pad = 8.0 * z;
        // Columns as wide as their text wants, shrunk together when the table is too wide.
        let mut natural = vec![40.0 * z; cols];
        for row in rows {
            for (c, cell) in row.iter().enumerate() {
                for para in cell {
                    let sample = truncate_chars(&para.text(), 200).into_owned();
                    let g = self.ui.painter().layout_no_wrap(sample, egui::FontId::proportional(base), self.p.text);
                    natural[c] = natural[c].max((g.size().x + pad * 2.0).min(w * 0.7));
                }
            }
        }
        let sum: f32 = natural.iter().sum();
        let widths: Vec<f32> = if sum <= w { natural } else { natural.iter().map(|n| (n / sum * w).max(48.0 * z)).collect() };
        let table_w: f32 = widths.iter().sum();
        let top = y;
        let stroke = Stroke::new(1.0, self.p.border_strong);
        for (ri, row) in rows.iter().enumerate() {
            let mut heights = Vec::new();
            let mut cell_items = Vec::new();
            let mut cx = x;
            for (c, width) in widths.iter().enumerate() {
                let mut cy = y + pad;
                let saved = std::mem::take(&mut self.items);
                if let Some(cell) = row.get(c) {
                    for para in cell {
                        cy = self.para(para, cx + pad, (width - pad * 2.0).max(20.0), cy, base) - 6.0 * z;
                    }
                }
                cell_items.extend(std::mem::replace(&mut self.items, saved));
                heights.push(cy - y + pad);
                cx += width;
            }
            let row_h = heights.iter().copied().fold(base * 1.6, f32::max);
            if ri == 0 {
                self.items.push(Item::Fill { rect: Rect::from_min_size(pos2(x, y), vec2(table_w, row_h)), color: self.p.subtle, radius: 0, stroke: Stroke::NONE });
            }
            self.items.extend(cell_items);
            y += row_h;
            self.items.push(Item::Line { rect: Rect::from_min_max(pos2(x, y), pos2(x + table_w, y)), stroke });
        }
        // Column lines and the frame.
        let mut cx = x;
        for width in &widths[..widths.len() - 1] {
            cx += width;
            self.items.push(Item::Line { rect: Rect::from_min_max(pos2(cx, top), pos2(cx, y)), stroke });
        }
        self.items.push(Item::Fill { rect: Rect::from_min_max(pos2(x, top), pos2(x + table_w, y)), color: Color32::TRANSPARENT, radius: 0, stroke });
        y + 12.0 * z
    }

    fn blocks(&mut self, blocks: &[Block], x: f32, w: f32, mut y: f32, base: f32) -> f32 {
        for b in blocks {
            y = match b {
                Block::Para(para) => self.para(para, x, w, y, base),
                Block::Table(rows) => self.table(rows, x, w, y, base),
                Block::PageBreak => {
                    let ly = y + 10.0 * self.zoom;
                    self.items.push(Item::Line { rect: Rect::from_min_max(pos2(x, ly), pos2(x + w, ly)), stroke: Stroke::new(1.0, self.p.border) });
                    ly + 14.0 * self.zoom
                }
            };
        }
        y
    }
}

fn build_layout(ui: &Ui, content: &Content, width: f32, zoom: f32, key: (u32, u32, bool, Fit, u32)) -> Layout {
    let p = style::pal(ui);
    let margin = 28.0;
    match content {
        Content::Text(doc) => {
            let available = (width - margin * 2.0).max(100.0);
            let col = if key.3 == Fit::Width { available } else { available.min(760.0 * zoom.max(0.6)) };
            let x = ((width - col) / 2.0).max(margin);
            let mut b = Builder { ui, p, zoom, pictures: &doc.images, items: Vec::new() };
            let y = b.blocks(&doc.blocks, x, col, margin, 14.5 * zoom);
            Layout { key, zoom, items: b.items, height: y + margin, slides: Vec::new() }
        }
        Content::Slides(deck) => {
            let card_w = 900.0 * zoom;
            let x = ((width - card_w) / 2.0).max(margin);
            // Text sized for the card, as on the slide.
            let s = card_w / 900.0;
            let mut b = Builder { ui, p, zoom: s, pictures: &deck.images, items: Vec::new() };
            let mut y = margin;
            let mut slides = Vec::with_capacity(deck.slides.len());
            for (i, slide) in deck.slides.iter().enumerate() {
                slides.push(y);
                let label = ui.painter().layout_no_wrap(tf("Slide {}", &[&(i + 1).to_string()]), egui::FontId::proportional(style::SMALL), p.text_faint);
                b.items.push(Item::Text { rect: Rect::from_min_size(pos2(x, y), label.size()), galley: label });
                y += 20.0;
                let card_top = y;
                let card_index = b.items.len();
                b.items.push(Item::Fill { rect: Rect::NOTHING, color: p.surface, radius: 8, stroke: Stroke::new(1.0, p.border) });
                let pad = 36.0 * s;
                let mut cy = card_top + pad;
                if let Some(title) = &slide.title {
                    let g = ui.painter().layout(truncate_chars(title, 2_048).into_owned(), style::semibold(30.0 * s), p.text, card_w - pad * 2.0);
                    b.items.push(Item::Text { rect: Rect::from_min_size(pos2(x + pad, cy), g.size()), galley: g });
                    cy += b.items.last().map_or(0.0, |i| i.rect().height()) + 18.0 * s;
                }
                cy = b.blocks(&slide.blocks, x + pad, card_w - pad * 2.0, cy, 19.0 * s);
                let aspect = if deck.aspect.is_finite() { deck.aspect.clamp(0.3, 4.0) } else { 16.0 / 9.0 };
                let h = (card_w / aspect).max(cy - card_top + pad);
                if let Item::Fill { rect, .. } = &mut b.items[card_index] {
                    *rect = Rect::from_min_size(pos2(x, card_top), vec2(card_w, h));
                }
                y = card_top + h + 28.0;
            }
            Layout { key, zoom, items: b.items, height: y + margin, slides }
        }
        _ => Layout { key, zoom, items: Vec::new(), height: 0.0, slides: Vec::new() },
    }
}

fn rich_body(ui: &mut Ui, view: &mut DocView, rect: Rect, p: &style::Palette) {
    let width = (((rect.width() - 10.0) / 8.0).floor() * 8.0).max(80.0);
    if let State::Ready(Content::Slides(deck)) = &view.state && view.fit != Fit::Manual {
        let available = (width - 56.0).max(1.0);
        let aspect = if deck.aspect.is_finite() { deck.aspect.clamp(0.3, 4.0) } else { 16.0 / 9.0 };
        let w = if view.fit == Fit::Page { available.min((rect.height()-76.0) * aspect) } else { available };
        view.zoom = (w / 900.0).clamp(0.1, 5.0);
    }
    let height = if view.fit == Fit::Page { rect.height().to_bits() } else { 0 };
    let key = (width.to_bits(), view.zoom.to_bits(), ui.visuals().dark_mode, view.fit, height);
    let dragging = ui.ctx().input(|i| i.pointer.any_down());
    // Defer full DOCX/PPTX re-layout while actively dragging a divider; rebuild immediately on release.
    if view.layout.as_ref().is_none_or(|l| l.key != key)
        && (!dragging || view.layout.is_none())
        && let State::Ready(content) = &view.state
    {
        let mut layout = build_layout(ui, content, width, view.zoom, key);
        // Imported decks may have flowing content taller than the slide aspect.
        // Bound the correction to one additional layout per viewport change.
        if view.fit == Fit::Page && !layout.slides.is_empty() {
            let tallest = layout.slides.iter().enumerate().map(|(i, top)| {
                layout.slides.get(i+1).copied().unwrap_or(layout.height-28.0) - top - 48.0
            }).fold(1.0, f32::max);
            let available = (rect.height()-76.0).max(1.0);
            if tallest > available + 1.0 {
                let corrected = (view.zoom * available / tallest).max(0.1);
                layout = build_layout(ui, content, width, corrected, key);
                view.zoom = corrected;
            }
        }
        view.layout = Some(layout);
        if view.find.is_some() {
            ui.ctx().request_repaint();
        }
    }
    if view.fit == Fit::Page && let Some(layout) = &view.layout {
        view.zoom = layout.zoom;
    }
    let ctx = ui.ctx().clone();
    let mut wanted = Vec::new();
    let mut shown = HashSet::new();
    let (all, current) = match_colors(ui.visuals().dark_mode);
    let cur = view.find.as_ref().and_then(|f| f.current);
    let text_matches: Vec<(usize, usize, usize, bool)> = view
        .find
        .as_ref()
        .map(|f| {
            f.matches
                .iter()
                .enumerate()
                .filter_map(|(i, m)| match m {
                    DocMatch::Text { item, start, end } => Some((*item, *start, *end, Some(i) == cur)),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();
    let mut area = egui::ScrollArea::both().id_salt(("doc", &view.path)).auto_shrink([false, false]);
    // The search's current match, a third down the view.
    if let Some(f) = view.find.as_mut().filter(|f| f.jump)
        && let Some(DocMatch::Text { item, start, .. }) = f.current.and_then(|c| f.matches.get(c)).cloned()
        && let Some(Item::Text { rect: ir, galley }) = view.layout.as_ref().and_then(|l| l.items.get(item))
    {
        f.jump = false;
        let pos = ir.min + galley.pos_from_cursor(egui::text::CCursor::new(start)).min.to_vec2();
        area = area.scroll_offset((pos.to_vec2() - rect.size() / 3.0).max(egui::Vec2::ZERO));
    }
    // A slide asked for (the toolbar's arrows or number, ← →): its top a little below the view's.
    if let Some(j) = view.slide_jump.take()
        && let Some(top) = view.layout.as_ref().and_then(|l| l.slides.get(j))
    {
        area = area.vertical_scroll_offset((top - 12.0).max(0.0));
    }
    area.show_viewport(ui, |ui, vp| {
            let Some(layout) = view.layout.as_ref() else { return };
            let w = layout.items.iter().map(|i| i.rect().right() + 12.0).fold(vp.width(), f32::max);
            let (r, _) = ui.allocate_exact_size(vec2(w, layout.height), Sense::hover());
            let o = r.min.to_vec2();
            if !layout.slides.is_empty() {
                // Anchor cleanly at scroll top/bottom so first & last slides are always reachable.
                view.slide = if vp.min.y <= 1.0 {
                    0
                } else if vp.max.y >= layout.height - 1.0 {
                    layout.slides.len().saturating_sub(1)
                } else {
                    let probe = (vp.height() / 3.0).min(120.0);
                    let at = vp.min.y + probe;
                    layout.slides.iter().rposition(|top| *top <= at).unwrap_or(0)
                };
            }
            let painter = ui.painter();
            for (ix, item) in layout.items.iter().enumerate() {
                let ir = item.rect();
                if ir.max.y < vp.min.y || ir.min.y > vp.max.y {
                    continue;
                }
                match item {
                    Item::Text { rect, galley } => {
                        for (_, start, end, is_current) in text_matches.iter().filter(|m| m.0 == ix) {
                            for b in char_boxes(galley, *start, *end) {
                                painter.rect_filled(b.translate(rect.min.to_vec2() + o).expand(1.0), CornerRadius::same(2), if *is_current { current } else { all });
                            }
                        }
                        // Selectable (drag across paragraphs, double-click a word); ⌘C copies it.
                        let pos = rect.min + o;
                        let resp = ui.interact(galley.rect.translate(pos.to_vec2()), ui.id().with(("doc-text", ix)), Sense::click_and_drag());
                        if resp.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
                        }
                        egui::text_selection::LabelSelectionState::label_text_selection(ui, &resp, pos, galley.clone(), p.text, Stroke::NONE);
                    }
                    Item::Fill { rect, color, radius, stroke } => {
                        painter.rect(rect.translate(o), CornerRadius::same(*radius), *color, *stroke, egui::StrokeKind::Inside);
                    }
                    Item::Line { rect, stroke } => {
                        painter.line_segment([rect.min + o, rect.max + o], *stroke);
                    }
                    Item::Picture { rect, ix } => {
                        let pr = rect.translate(o);
                        shown.insert(*ix);
                        match view.pictures.get(ix) {
                            Some(Pic::Ready(tex)) => {
                                painter.image(tex.id(), pr, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                            }
                            other => {
                                if other.is_none() {
                                    wanted.push(*ix);
                                }
                                painter.rect_filled(pr, CornerRadius::same(4), p.subtle);
                                painter.text(pr.center(), Align2::CENTER_CENTER, icons::IMAGE, style::icon_font(18.0), p.text_faint);
                            }
                        }
                    }
                }
            }
        });
    for ix in wanted {
        view.want_picture(ix, &ctx);
    }
    view.keep_pictures(&shown);
}

// ----- sheets --------------------------------------------------------------------------------

fn cell_name(sheet: &tc_doc::sheet::Sheet, row: usize, col: usize) -> String {
    format!(
        "{}{}",
        tc_doc::sheet::column_name(sheet.origin.1 + col as u32),
        sheet.origin.0 as usize + row + 1
    )
}

fn sheet_body(ui: &mut Ui, view: &mut DocView, rect: Rect, p: &style::Palette) -> bool {
    let about = summary(ui, view);
    let cut_short = truncated(view);
    let State::Ready(Content::Sheet(book)) = &view.state else { return false };
    let multi = book.sheets.len() > 1;
    let names: Vec<String> = book.sheets.iter().map(|s| s.name.clone()).collect();
    let tabs = Rect::from_min_max(pos2(rect.left(), rect.bottom() - TABS_H), rect.max);
    let grid_rect = Rect::from_min_max(pos2(rect.left(), rect.top() + CELL_BAR_H), if multi { pos2(rect.right(), tabs.top()) } else { rect.max });
    let bar = Rect::from_min_max(rect.min, pos2(rect.right(), rect.top() + CELL_BAR_H));
    let Some(sheet) = book.sheets.get(view.sheet) else { return false };
    let last_row = sheet.origin.0 as usize + sheet.rows;
    let number_width = (last_row.max(1).to_string().len() as f32 * style::DATA * 0.62 + 20.0).max(36.0);
    let col_width = |w: &u16| (*w as f32 * style::DATA * 0.62 + 18.0).clamp(46.0, 380.0);
    if view.fit == Fit::Width {
        let total = 16.0 + number_width + sheet.widths.iter().map(col_width).sum::<f32>();
        // Leave room for the scroll bar and fractional column rounding.
        view.zoom = ((grid_rect.width() - 12.0 - sheet.widths.len() as f32 * 0.5) / total).clamp(0.67, 1.25);
    }
    let z = view.zoom;
    let fs = style::DATA * z;
    let row_h = (26.0 * z).round().max(12.0);
    let widths: Vec<f32> = sheet.widths.iter().map(|w| (col_width(w) * z).round()).collect();
    let mut xs = Vec::with_capacity(widths.len() + 1);
    let mut acc = 0.0;
    xs.push(0.0);
    for w in &widths {
        acc += w;
        xs.push(acc);
    }
    let rn_w = (number_width * z).round();
    let head_h = (24.0 * z).round().max(12.0);
    let font = style::mono(fs);
    // The header row (the sheet's first) stays in view under the column letters.
    let sticky = if sheet.rows > 1 { row_h } else { 0.0 };

    // The selected cell: its name in a well, its whole text, what it is in words (its column's
    // header, the column's first values); Copy at the right.
    ui.painter().hline(bar.x_range(), bar.bottom() - 0.5, Stroke::new(1.0, p.border));
    let cy = bar.center().y;
    let name = view.cell.map_or_else(|| "—".to_string(), |(r, c)| cell_name(sheet, r, c));
    let ng = ui.painter().layout_no_wrap(name, style::mono(style::DATA), p.text);
    let nr = Rect::from_min_size(pos2(bar.left() + 10.0, cy - 12.0), vec2((ng.size().x + 14.0).max(44.0), 24.0));
    ui.painter().rect_filled(nr, CornerRadius::same(5), p.inset);
    ui.painter().galley(pos2(nr.center().x - ng.size().x / 2.0, nr.center().y - ng.size().y / 2.0), ng, p.text);
    if let Some((r, c)) = view.cell {
        let cell = sheet.cell(r, c);
        // What kind of value it is, on the name.
        ui.interact(nr, egui::Id::new("doc-cell-name"), Sense::hover()).on_hover_text(cell.kind_label());
        let copy = Rect::from_min_max(pos2(bar.right() - 10.0 - ICON_S, cy - ICON_S / 2.0), pos2(bar.right() - 10.0, cy + ICON_S / 2.0));
        let copied = ui.scope_builder(egui::UiBuilder::new().max_rect(copy), |ui| kit::icon_button_ex(ui, icons::COPY, t("Copy"), false, ICON_S)).inner;
        if copied.clicked() {
            ui.ctx().copy_text(cell.text().to_string());
        }
        // The column's header, and its first values under it.
        let first_line = |x: &str| truncate_chars(x.lines().next().unwrap_or("").trim(), 128).into_owned();
        let header = if r > 0 && sticky > 0.0 { first_line(sheet.cell(0, c).text()) } else { String::new() };
        let firsts: Vec<String> = (if sticky > 0.0 { 1 } else { 0 }..sheet.rows.min(200)).map(|row| first_line(sheet.cell(row, c).text())).filter(|x| !x.is_empty()).take(3).collect();
        let mut context = Vec::new();
        if !header.is_empty() {
            context.push(header);
        }
        if !firsts.is_empty() {
            context.push(tf("first values {}", &[&firsts.join(", ")]));
        }
        let text = truncate_chars(cell.text(), 512).replace('\n', " ⏎ ");
        let room = (copy.left() - 10.0 - (nr.right() + 10.0)).max(10.0);
        let mut job = egui::text::LayoutJob::default();
        job.append(&text, 0.0, egui::TextFormat::simple(style::mono(style::MONO), p.text));
        if !context.is_empty() {
            job.append(&context.join(" · "), 10.0, egui::TextFormat::simple(egui::FontId::proportional(style::SMALL), p.text_faint));
        }
        job.wrap = egui::text::TextWrapping::truncate_at_width(room);
        let g = ui.painter().layout_job(job);
        ui.painter().galley(pos2(nr.right() + 10.0, cy - g.size().y / 2.0), g, p.text);
    }
    let mut select = None;
    let mut keys_moved = None;
    let mut focused = false;
    if let Some(e) = &sheet.error {
        ui.painter().text(grid_rect.center(), Align2::CENTER_CENTER, e, egui::FontId::proportional(style::BODY), p.err);
    } else {
    // The grid has a margin round it (8 at 100%), its gutters lit, the cells on the sheet.
    let pad = (8.0 * z).round();
    let total = vec2(pad + rn_w + acc + pad, pad + head_h + sheet.rows as f32 * row_h + pad);
    ui.scope_builder(egui::UiBuilder::new().max_rect(grid_rect), |ui| {
        ui.set_clip_rect(grid_rect);
        let salt = ("sheet", view.path.clone(), view.sheet);
        let mut area = egui::ScrollArea::both().id_salt(&salt).auto_shrink([false, false]);
        if std::mem::take(&mut view.scroll_to_cell) {
            // Each sheet scrolls on its own: from this one's offset, not that of the sheet shown
            // last (a match on another sheet may have just switched to this one).
            let id = ui.make_persistent_id(egui::IdSalt::new(&salt));
            view.sheet_scroll = egui::scroll_area::State::load(ui.ctx(), id).map_or(egui::Vec2::ZERO, |s| s.offset);
            if let Some(target) = scroll_target(view.cell, view.sheet_scroll, &xs, row_h, head_h + pad, sticky, rn_w + pad, grid_rect) {
                area = area.scroll_offset(target);
            }
        }
        area.show_viewport(ui, |ui, vp| {
            let (r, resp) = ui.allocate_exact_size(total.max(vp.size()), Sense::click());
            // The grid's origin: its top-left corner inside the margin.
            let o = r.min + vec2(pad, pad);
            let painter = ui.painter();
            let row1 = (((vp.max.y - pad) / row_h).ceil().max(0.0) as usize).min(sheet.rows);
            // The offset is clamped only at the frame's end: zoomed out at the bottom of a long
            // sheet, the view can start below the last row for a frame.
            let row0 = ((((vp.min.y - pad - head_h) / row_h).floor().max(0.0)) as usize).min(row1);
            let col1 = xs.partition_point(|x| *x < vp.max.x - pad - rn_w).min(widths.len());
            let col0 = xs.partition_point(|x| *x <= vp.min.x - pad - rn_w).saturating_sub(1).min(col1);
            let (all, current) = match_colors(ui.visuals().dark_mode);
            let cur = view.find.as_ref().and_then(|f| f.current);
            let hits: std::collections::HashMap<(usize, usize), bool> = view
                .find
                .as_ref()
                .map(|f| {
                    f.matches
                        .iter()
                        .enumerate()
                        .filter_map(|(i, m)| match m {
                            DocMatch::Cell { sheet, row, col } if *sheet == view.sheet => Some(((*row, *col), Some(i) == cur)),
                            _ => None,
                        })
                        .collect()
                })
                .unwrap_or_default();
            // What stays in view: the column letters at the view's top, the row numbers at its
            // left (inside the margin while the grid is not scrolled past it).
            let top = (r.min.y + vp.min.y).max(o.y);
            let left = (r.min.x + vp.min.x).max(o.x);
            // One row's cells at `y`: a find's match, the text (numbers at the right; the header
            // row in the strong small font).
            let paint_cells = |row: usize, y: f32| {
                let header = row == 0 && sticky > 0.0;
                for col in col0..col1 {
                    let cr = Rect::from_min_size(pos2(o.x + rn_w + xs[col], y), vec2(widths[col], row_h));
                    if let Some(is_current) = hits.get(&(row, col)) {
                        painter.rect_filled(cr.shrink(1.0), CornerRadius::ZERO, if *is_current { current } else { all });
                    }
                    let cell = sheet.cell(row, col);
                    let text = cell.text();
                    if text.is_empty() {
                        continue;
                    }
                    let (color, right) = match cell {
                        _ if header => (p.text, false),
                        tc_doc::sheet::Cell::Number(_) => (p.text_muted, true),
                        tc_doc::sheet::Cell::Bool(_) => (p.accent_text, false),
                        tc_doc::sheet::Cell::Error(_) => (p.err, false),
                        _ => (p.text_muted, false),
                    };
                    let f = if header { style::medium(style::SMALL * z) } else { font.clone() };
                    let first_line = truncate_chars(text.lines().next().unwrap_or(""), 256).into_owned();
                    let mut job = egui::text::LayoutJob::simple_singleline(first_line, f, color);
                    job.wrap = egui::text::TextWrapping::truncate_at_width((cr.width() - 16.0 * z).max(4.0));
                    let g = painter.layout_job(job);
                    let gx = if right { cr.right() - 8.0 * z - g.size().x } else { cr.left() + 8.0 * z };
                    painter.galley(pos2(gx, cr.center().y - g.size().y / 2.0), g, color);
                }
            };
            let first = if sticky > 0.0 { row0.max(1) } else { row0 };
            for row in first..row1 {
                paint_cells(row, o.y + head_h + row as f32 * row_h);
            }
            // The selected cell: the accent's tint, ringed in it.
            let selected = |painter: &egui::Painter, row: usize, y: f32| {
                if let Some((sr, sc)) = view.cell
                    && sr == row
                    && sc < widths.len()
                {
                    let cr = Rect::from_min_size(pos2(o.x + rn_w + xs[sc], y), vec2(widths[sc], row_h));
                    painter.rect_filled(cr, CornerRadius::ZERO, p.accent_tint);
                    painter.rect_stroke(cr, CornerRadius::ZERO, Stroke::new(2.0, p.accent), egui::StrokeKind::Inside);
                }
            };
            if let Some((sr, _)) = view.cell
                && (sticky == 0.0 || sr > 0)
            {
                let y = o.y + head_h + sr as f32 * row_h;
                selected(painter, sr, y);
            }
            let cells_x = o.x + rn_w + xs[col0]..=o.x + rn_w + xs[col1];
            // The header row, kept under the column letters.
            let sticky_y = top + head_h;
            if sticky > 0.0 {
                let band = Rect::from_x_y_ranges(cells_x.clone(), sticky_y..=sticky_y + row_h);
                painter.rect_filled(band, CornerRadius::ZERO, p.canvas);
                if view.cell.is_some_and(|(sr, _)| sr == 0) {
                    selected(painter, 0, sticky_y);
                }
                paint_cells(0, sticky_y);
                if sticky_y > o.y + head_h + 0.5 {
                    painter.hline(band.x_range(), band.bottom() - 0.5, Stroke::new(1.0, p.border));
                }
            }
            if let Some((sr, sc)) = view.cell
                && sc < widths.len()
                && (sticky == 0.0 || sr > 0)
            {
                // The selected cell's text again over its tint.
                let y = o.y + head_h + sr as f32 * row_h;
                if y >= sticky_y + sticky - 0.5 {
                    let cr = Rect::from_min_size(pos2(o.x + rn_w + xs[sc], y), vec2(widths[sc], row_h));
                    let right = matches!(sheet.cell(sr, sc), tc_doc::sheet::Cell::Number(_));
                    let first_line = truncate_chars(sheet.cell(sr, sc).text().lines().next().unwrap_or(""), 256).into_owned();
                    let mut job = egui::text::LayoutJob::simple_singleline(first_line, font.clone(), p.text);
                    job.wrap = egui::text::TextWrapping::truncate_at_width((cr.width() - 16.0 * z).max(4.0));
                    let g = painter.layout_job(job);
                    let gx = if right { cr.right() - 8.0 * z - g.size().x } else { cr.left() + 8.0 * z };
                    painter.galley(pos2(gx, cr.center().y - g.size().y / 2.0), g, p.text);
                }
            }
            // The column letters and the row numbers stay in view: lit blocks a point apart.
            let lit = |painter: &egui::Painter, r: Rect, on: bool| {
                painter.rect_filled(r, CornerRadius::ZERO, p.canvas);
                painter.rect_filled(r, CornerRadius::ZERO, if on { p.accent_tint } else { p.hover });
            };
            let head_y = top;
            painter.rect_filled(Rect::from_min_size(pos2(o.x + rn_w + xs[col0], head_y), vec2(xs[col1] - xs[col0], head_h + 1.0)), CornerRadius::ZERO, p.canvas);
            for col in col0..col1 {
                let cr = Rect::from_min_size(pos2(o.x + rn_w + xs[col] + 1.0, head_y), vec2(widths[col] - 1.0, head_h));
                let on = view.cell.is_some_and(|(_, c)| c == col);
                lit(painter, cr, on);
                painter.text(cr.center(), Align2::CENTER_CENTER, tc_doc::sheet::column_name(sheet.origin.1 + col as u32), style::mono(style::DATA * z), if on { p.accent_text } else { p.text_faint });
            }
            let number = |painter: &egui::Painter, row: usize, y: f32| {
                let rr = Rect::from_min_size(pos2(left, y + 1.0), vec2(rn_w, row_h - 1.0));
                let on = view.cell.is_some_and(|(r, _)| r == row);
                lit(painter, rr, on);
                painter.text(rr.center(), Align2::CENTER_CENTER, (sheet.origin.0 as usize + row + 1).to_string(), style::mono(style::DATA * z), if on { p.accent_text } else { p.text_faint });
            };
            painter.rect_filled(Rect::from_min_size(pos2(left, o.y + head_h + row0 as f32 * row_h), vec2(rn_w + 1.0, (row1 - row0) as f32 * row_h)), CornerRadius::ZERO, p.canvas);
            for row in first..row1 {
                let y = o.y + head_h + row as f32 * row_h;
                if y + row_h < top + head_h + sticky {
                    continue;
                }
                number(painter, row, y);
            }
            if sticky > 0.0 {
                number(painter, 0, sticky_y);
            }
            // The corner over the row numbers.
            lit(painter, Rect::from_min_size(pos2(left, head_y), vec2(rn_w, head_h)), false);
            // A click picks the cell under it (ignoring clicks on the column letters or row numbers).
            if resp.clicked()
                && let Some(pos) = resp.interact_pointer_pos()
            {
                let (x, y) = (pos.x - o.x - rn_w, pos.y - o.y - head_h);
                // On the header row kept in view: that row.
                let on_sticky = sticky > 0.0 && pos.y >= sticky_y && pos.y < sticky_y + row_h;
                if pos.x >= left + rn_w && pos.y >= top + head_h && x >= 0.0 && y >= 0.0 {
                    let row = if on_sticky { 0 } else { (y / row_h) as usize };
                    let col = xs.partition_point(|v| *v <= x).saturating_sub(1);
                    if row < sheet.rows && col < widths.len() {
                        select = Some((row, col));
                    }
                }
                resp.request_focus();
            }
            // ⌘C (the menu asks for egui's copy): the selected cell's text.
            if resp.has_focus()
                && let Some((r, c)) = view.cell
                && ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy)))
            {
                ui.ctx().copy_text(sheet.cell(r, c).text().to_string());
            }
            if resp.has_focus() {
                ui.memory_mut(|m| {
                    m.set_focus_lock_filter(resp.id, egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() });
                });
                focused = true;
                let (rows, cols) = (sheet.rows, widths.len());
                let moved = ui.input_mut(|i| {
                    let mut d = (0i64, 0i64);
                    for (k, dd) in [(egui::Key::ArrowUp, (-1, 0)), (egui::Key::ArrowDown, (1, 0)), (egui::Key::ArrowLeft, (0, -1)), (egui::Key::ArrowRight, (0, 1))] {
                        if i.consume_key(egui::Modifiers::NONE, k) {
                            d = dd;
                        }
                    }
                    d
                });
                if moved != (0, 0) && rows > 0 && cols > 0 {
                    let (r, c) = view.cell.unwrap_or((0, 0));
                    let nr = (r as i64 + moved.0).clamp(0, rows as i64 - 1) as usize;
                    let nc = (c as i64 + moved.1).clamp(0, cols as i64 - 1) as usize;
                    keys_moved = Some((nr, nc));
                }
            }
        });
    });
    }
    if let Some(cell) = select {
        view.cell = Some(cell);
    }
    if let Some(cell) = keys_moved {
        view.cell = Some(cell);
        view.scroll_to_cell = true;
    }
    if multi {
        // The sheets' tabs, what the workbook is at the right.
        ui.painter().hline(tabs.x_range(), tabs.top() + 0.5, Stroke::new(1.0, p.border));
        let g = ui.painter().layout_no_wrap(about, style::mono(style::DATA), p.text_faint);
        let about_w = g.size().x.min(tabs.width() * 0.5);
        let about_left = tabs.right() - 12.0 - about_w;
        let about_y = tabs.center().y - g.size().y / 2.0;
        ui.painter().with_clip_rect(Rect::from_min_max(pos2(about_left, tabs.top()), tabs.max)).galley(pos2(about_left, about_y), g, p.text_faint);
        let mut strip_right = about_left - 12.0;
        if let Some(w) = &cut_short {
            let wg = ui.painter().layout_no_wrap(w.clone(), egui::FontId::proportional(style::LABEL), p.warn);
            let ww = wg.size().x.min((strip_right - tabs.left()) * 0.5);
            paint_truncated(ui, w, strip_right - ww, strip_right, tabs.center().y);
            strip_right -= ww + 12.0;
        }
        let strip = Rect::from_min_max(pos2(tabs.left() + 8.0, tabs.top() + 1.0), pos2(strip_right.max(tabs.left() + 40.0), tabs.bottom()));
        let mut pick = None;
        ui.scope_builder(egui::UiBuilder::new().max_rect(strip), |ui| {
            ui.set_clip_rect(strip.intersect(ui.clip_rect()));
            egui::ScrollArea::horizontal()
                .id_salt(("sheet-tabs", view.path.clone()))
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .show(ui, |ui| {
                    ui.horizontal_centered(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        for (i, name) in names.iter().enumerate() {
                            let w = super::browser_ui::segment_width(ui, Some(icons::TABLE), name).min(220.0);
                            let (r, _) = ui.allocate_exact_size(vec2(w, 24.0), Sense::hover());
                            if super::browser_ui::segment(ui, r, egui::Id::new(("sheet-tab", view.path.clone(), i)), Some(icons::TABLE), name, i == view.sheet).clicked() {
                                pick = Some(i);
                            }
                        }
                    });
                });
        });
        if let Some(i) = pick
            && i != view.sheet
        {
            view.sheet = i;
            view.cell = None;
        }
    }
    focused
}

/// Where to scroll (from `at`) so the cell the arrows moved to is in view.
/// `sticky`: the height of the header row kept in view (row 0, never scrolled to).
#[allow(clippy::too_many_arguments)]
fn scroll_target(cell: Option<(usize, usize)>, at: egui::Vec2, xs: &[f32], row_h: f32, head_h: f32, sticky: f32, rn_w: f32, area: Rect) -> Option<egui::Vec2> {
    let (r, c) = cell?;
    let (x0, x1) = (xs.get(c).copied()?, xs.get(c + 1).copied()?);
    let (y0, y1) = ((r as f32 * row_h - sticky).max(0.0), (r + 1) as f32 * row_h);
    let (vw, vh) = (area.width() - rn_w - 12.0, area.height() - head_h - 12.0);
    let mut out = at;
    if x0 < at.x {
        out.x = x0;
    } else if x1 > at.x + vw {
        out.x = x1 - vw;
    }
    if r == 0 && sticky > 0.0 {
        // The header row is always in view.
    } else if y0 < at.y {
        out.y = y0;
    } else if y1 > at.y + vh {
        out.y = y1 - vh;
    }
    (out != at).then_some(out)
}

// ----- images --------------------------------------------------------------------------------

fn image_body(ui: &mut Ui, view: &mut DocView, rect: Rect, p: &style::Palette, gallery: &mut super::media::Gallery) {
    let Some((iw, ih)) = view.image_size else { return };
    let Some(Pic::Ready(tex)) = view.pictures.get(&0) else { return };
    let ppp = ui.ctx().pixels_per_point();
    let margin = 24.0;
    let natural = vec2(iw as f32 / ppp, ih as f32 / ppp);
    if view.fit == Fit::Page {
        view.zoom = ((rect.width()-2.0*margin).max(1.0) / natural.x.max(1.0))
            .min((rect.height()-2.0*margin).max(1.0) / natural.y.max(1.0)).min(1.0);
    }
    let size = natural * view.zoom;
    let size = vec2(size.x.max(1.0), size.y.max(1.0));
    let tex = tex.id();
    egui::ScrollArea::both()
        .id_salt(("image", view.path.clone()))
        .auto_shrink([false, false])
        .show_viewport(ui, |ui, vp| {
            let total = vec2(size.x + margin * 2.0, size.y + margin * 2.0).max(vp.size());
            let (r, _) = ui.allocate_exact_size(total, Sense::hover());
            let img = Rect::from_center_size(r.center(), size);
            // A single GPU-tiled 2×2 checkerboard texture shows through transparent parts
            // (1 quad instead of up to 18,432 individual rect shapes per frame, zero overflow).
            let cell = 10.0;
            let painter = ui.painter_at(img);
            let dark = ui.visuals().dark_mode;
            let checker = checkerboard_texture(ui.ctx(), dark);
            let uv_max = pos2(img.width() / (cell * 2.0), img.height() / (cell * 2.0));
            painter.image(checker.id(), img, Rect::from_min_max(pos2(0.0, 0.0), uv_max), Color32::WHITE);
            painter.image(tex, img, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
            gallery.overlay(ui, img);
            ui.painter().rect_stroke(img, CornerRadius::ZERO, Stroke::new(1.0, p.border), egui::StrokeKind::Outside);
        });
}

/// Cached 2×2 repeating checkerboard texture (dark or light) for image transparency.
fn checkerboard_texture(ctx: &egui::Context, dark: bool) -> egui::TextureHandle {
    let id = egui::Id::new(("doc-checkerboard", dark));
    if let Some(tex) = ctx.data(|d| d.get_temp::<egui::TextureHandle>(id)) {
        return tex;
    }
    let a = Color32::from_gray(if dark { 60 } else { 235 });
    let b = Color32::from_gray(if dark { 75 } else { 215 });
    let image = egui::ColorImage { size: [2, 2], source_size: vec2(2.0, 2.0), pixels: vec![b, a, a, b] };
    let opts = egui::TextureOptions {
        magnification: egui::TextureFilter::Nearest,
        minification: egui::TextureFilter::Nearest,
        wrap_mode: egui::TextureWrapMode::Repeat,
        mipmap_mode: None,
    };
    let tex = ctx.load_texture(if dark { "doc-checker-dark" } else { "doc-checker-light" }, image, opts);
    ctx.data_mut(|d| d.insert_temp(id, tex.clone()));
    tex
}

/// What kind of value a cell holds, for the cell bar.
trait KindLabel {
    fn kind_label(&self) -> &'static str;
}

impl KindLabel for tc_doc::sheet::Cell {
    fn kind_label(&self) -> &'static str {
        use tc_doc::sheet::Cell;
        match self {
            Cell::Empty => t("Empty"),
            Cell::Text(_) => t("Text"),
            Cell::Number(_) => t("Number"),
            Cell::Bool(_) => t("True or false"),
            Cell::Error(_) => t("Error"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_pdf_pages_fit_each_viewport_without_distortion() {
        for size in [vec2(340.0, 690.0), vec2(1130.0, 800.0), vec2(900.0, 230.0)] {
            for page in [(612.0, 792.0), (792.0, 612.0), (595.0, 3600.0)] {
                let k = pdf_scale(Fit::Page, 3.0, size, page);
                assert!(k > 0.0 && k.is_finite());
                let dx = size.x - 50.0 - k*page.0;
                let dy = size.y - 40.0 - k*page.1;
                assert!(dx >= -0.001 && dy >= -0.001 && dx.min(dy) < 0.001);
                let width = pdf_scale(Fit::Width, 0.3, size, page);
                assert!((width*page.0 - size.x + 50.0).abs() < 0.001);
                assert_eq!(pdf_scale(Fit::Manual, 1.25, size, page), 1.25);
            }
        }
        assert!(pdf_scale(Fit::Page, 1.0, vec2(0.0, 0.0), (0.0, 0.0)).is_finite());
    }
}
