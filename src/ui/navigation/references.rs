//! Reference picker and the matching list in the References panel.
use std::collections::HashSet;
use std::path::Path;

use eframe::egui::{self, Align2, Key, Modifiers, Rect, Sense, Stroke, Ui, vec2};

use super::{Kind, Location, Results, is_test};
use crate::actions::Action;
use crate::i18n::{count, t, tf};
use crate::ui::{icons, kit, style};

const ROW: f32 = 32.0;

#[derive(Default)]
pub(super) struct List {
    collapsed: HashSet<usize>,
    selected: usize,
    view: View,
    valid: bool,
}

#[derive(Default)]
struct View {
    rows: Vec<Row>,
    files: usize,
    hits: usize,
}

enum Row {
    File(usize, usize),
    Hit(usize),
}

// Indices refer to the sorted, immutable result set, even when a filter hides earlier files.
fn filtered(root: &Path, res: &Results) -> View {
    let query = res.query.trim().to_lowercase();
    let mut view = View::default();
    let rows = &mut view.rows;
    let mut start = 0;
    for group in res.items.chunk_by(|a, b| a.path == b.path) {
        let first = start;
        start += group.len();
        let path = group[0].path.strip_prefix(root).unwrap_or(&group[0].path);
        if res.filter != 0 && is_test(path) != (res.filter == 2) { continue; }
        let all = query.is_empty() || path.to_string_lossy().to_lowercase().contains(&query);
        let closed = res.list.collapsed.contains(&first);
        let header = rows.len();
        let mut hits = 0;
        for (i, item) in group.iter().enumerate() {
            if !all && !item.label.to_lowercase().contains(&query) { continue; }
            if hits == 0 { rows.push(Row::File(first, 0)); }
            hits += 1;
            if !closed { rows.push(Row::Hit(first + i)); }
        }
        if hits > 0 {
            rows[header] = Row::File(first, hits);
            view.files += 1;
            view.hits += hits;
        }
    }
    view
}

fn refresh(root: &Path, res: &mut Results) {
    if !res.list.valid {
        res.list.view = filtered(root, res);
        res.list.valid = true;
    }
}

pub(super) fn popup(ctx: &egui::Context, root: &Path, res: &mut Results, open: &mut bool) -> Option<(Action, bool)> {
    let screen = ctx.content_rect().shrink(10.0);
    let p = style::palette(ctx.global_style().visuals.dark_mode);
    refresh(root, res);
    let view = &res.list.view;
    let (total, files) = (view.hits, view.files);
    let height = 146.0 + ROW * view.rows.len().clamp(3, 11) as f32;
    let extent = vec2(724.0, height).min(screen.size());
    let mut pos = ctx.pointer_hover_pos().unwrap_or(screen.center());
    pos.x -= 48.0;
    pos.y += if pos.y + extent.y + 24.0 > screen.bottom() && pos.y > screen.center().y {
        -extent.y - 22.0
    } else { 22.0 };
    let frame = egui::Frame::NONE.fill(p.overlay).stroke(Stroke::new(1.0, p.border_strong))
        .corner_radius(style::RADIUS_LG).shadow(ctx.global_style().visuals.popup_shadow)
        .inner_margin(egui::Margin::symmetric(12, 8));
    let window = egui::Window::new(res.req.kind.label()).id(egui::Id::new("reference-picker"))
        .title_bar(false).frame(frame).default_pos(pos).default_size(extent)
        .min_size(vec2(320.0, 226.0).min(screen.size())).max_size(screen.size())
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 0.0);
            let hits = if res.req.kind == Kind::Text {
                count(total, t("1 text match"), t("{} text matches"))
            } else { count(total, t("1 reference"), t("{} references")) };
            let summary = tf("{}  ·  {}", &[&hits, &count(files, t("1 file"), t("{} files"))]);
            ui.horizontal(|ui| {
                ui.set_height(36.0);
                let (tile, _) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::hover());
                ui.painter().rect_filled(tile, 8, p.accent_tint);
                ui.painter().text(tile.center(), Align2::CENTER_CENTER, icons::FUNCTION, style::icon_font(18.0), p.accent_text);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if kit::icon_button_ex(ui, icons::X, t("Close"), false, 26.0).clicked() { *open = false; }
                    ui.label(egui::RichText::new(summary).font(style::medium(style::SMALL)).color(p.text_muted));
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(egui::Label::new(egui::RichText::new(&res.req.name)
                            .font(style::mono_semibold(15.0)).color(p.text)).truncate()).on_hover_text(&res.req.name);
                    });
                });
            });
            ui.add_space(8.0);
            let jump = rows(ui, root, res);
            let hints = [("↑↓", t("Navigate")), ("↵", t("Open in tab")), ("⇧↵", t("Open to side")), ("esc", t("Close"))];
            let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
            ui.painter().hline(bar.x_range(), bar.top(), Stroke::new(1.0, p.border));
            let hints = if kit::hints_width(ui.painter(), &hints) <= bar.width() { &hints[..] } else { &hints[..2] };
            let w = kit::paint_hints(ui.painter(), bar.left_center() + vec2(4.0, 3.0), hints, &p);
            // Keep the destination visible when its group header has scrolled away.
            if res.list.view.rows.len() as f32 * ROW > ui.max_rect().height() - 130.0
                && let Some(item) = res.items.get(res.list.selected)
                && res.list.view.rows.iter().any(|row| matches!(row, Row::Hit(i) if *i == res.list.selected))
            {
                let file = item.path.file_name().unwrap_or_default().to_string_lossy();
                let label = format!("{file}:{}", item.line + 1);
                let g = ui.painter().layout_no_wrap(label, style::mono(style::LABEL), p.text_muted);
                if g.size().x + w + 28.0 < bar.width() {
                    ui.painter().galley(bar.right_center() - vec2(g.size().x + 8.0, g.size().y / 2.0 - 3.0), g, p.text_muted);
                }
            }
            jump
        })?;
    if window.response.clicked_elsewhere() { *open = false; }
    else if !*open {
        ctx.memory_mut(|m| m.request_focus(egui::Id::new(("editor-text", &res.req.path))));
    }
    window.inner.flatten()
}

fn toolbar(ui: &mut Ui, res: &mut Results) -> bool {
    let id = ui.make_persistent_id(("reference-filter", res.req.seq));
    let options = [kit::Seg::new(t("All"), ""), kit::Seg::new(t("Production"), ""), kit::Seg::new(t("Tests"), "")];
    let w = ui.available_width();
    let stacked = w < 440.0;
    let mut changed = false;
    let mut controls = |ui: &mut Ui| {
        let width = if stacked { w } else { w - 248.0 };
        let field = kit::filter_field(ui, id, &mut res.query, Some(icons::MAGNIFYING_GLASS), t("Filter files and code"), width);
        if res.req.popup && !ui.input(|i| i.pointer.any_down() || i.pointer.any_released()) {
            field.request_focus();
            ui.memory_mut(|m| m.set_focus_lock_filter(id, egui::EventFilter {
                vertical_arrows: true, horizontal_arrows: true, escape: true, ..Default::default()
            }));
        }
        changed = field.changed();
        if stacked { ui.add_space(6.0); }
        let (rect, r) = ui.allocate_exact_size(vec2(if stacked { w } else { 240.0 }, 28.0), Sense::hover());
        if let Some(scope) = kit::segmented_in(ui, rect, r.id, &options, res.filter) {
            res.filter = scope;
            changed = true;
        }
    };
    if stacked { controls(ui); } else { ui.horizontal(controls); }
    ui.add_space(10.0);
    changed
}

pub(super) fn rows(ui: &mut Ui, root: &Path, res: &mut Results) -> Option<(Action, bool)> {
    let popup = res.req.popup;
    let p = style::pal(ui);
    let (up, down, split, open) = ui.input_mut(|i| (
        popup && i.consume_key(Modifiers::NONE, Key::ArrowUp),
        popup && i.consume_key(Modifiers::NONE, Key::ArrowDown),
        // egui also matches Shift+Enter against plain Enter. Consume the specific binding first.
        popup && i.consume_key(Modifiers::SHIFT, Key::Enter),
        popup && i.consume_key(Modifiers::NONE, Key::Enter),
    ));
    let changed = toolbar(ui, res);
    if changed { res.list = List::default(); ui.ctx().request_repaint(); }
    if popup && res.req.kind == Kind::Text {
        ui.colored_label(p.warn, t("Server unavailable. Names may refer to different symbols."));
    }
    if res.limited { ui.colored_label(p.warn, t("Partial results: search limit reached.")); }
    refresh(root, res);
    let rows = &res.list.view.rows;
    let height = (ui.available_height() - if popup { 34.0 } else { 0.0 }).max(ROW);
    if rows.is_empty() {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        let msg = if res.items.is_empty() { t("No references found.") } else { t("No matches for these filters.") };
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, msg, style::medium(style::BODY), p.text_muted);
        return None;
    }

    let mut selected = rows.iter().position(|r| matches!(r, Row::Hit(i) if *i == res.list.selected))
        .or_else(|| rows.iter().position(|r| matches!(r, Row::Hit(_))));
    if let Some(index) = selected {
        let mut hits = rows.iter().enumerate().filter(|(_, r)| matches!(r, Row::Hit(_)));
        if down { selected = hits.find(|(i, _)| *i > index).map(|(i, _)| i).or(selected); }
        if up { selected = hits.rev().find(|(i, _)| *i < index).map(|(i, _)| i).or(selected); }
    }
    if let Some(Row::Hit(i)) = selected.map(|n| &rows[n]) {
        res.list.selected = *i;
        if open || split { return Some(jump(&res.items[*i], split)); }
    }
    let mut area = egui::ScrollArea::vertical().id_salt(("references", res.req.seq))
        .max_height(height).min_scrolled_height(ROW).auto_shrink([false, false]);
    if changed { area = area.vertical_scroll_offset(0.0); }
    let mut chosen = None;
    let mut toggled = false;
    kit::show_rows(area, ui, ROW, rows.len(), |ui, range| {
        if (up || down) && let Some(n) = selected {
            let y = ui.max_rect().top() + (n as f32 - range.start as f32) * ROW;
            ui.scroll_to_rect(Rect::from_x_y_ranges(ui.max_rect().x_range(), y..=y + ROW), None);
        }
        for n in range {
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
            if !ui.is_rect_visible(rect) { continue; }
            match rows[n] {
                Row::File(first, count) => {
                    let path = &res.items[first].path;
                    let closed = res.list.collapsed.contains(&first);
                    if file_row(ui, rect, path.strip_prefix(root).unwrap_or(path), count, closed) {
                        toggled = true;
                        if closed { res.list.collapsed.remove(&first); } else { res.list.collapsed.insert(first); }
                    }
                }
                Row::Hit(i) => {
                    let item = &res.items[i];
                    if let Some(side) = hit_row(ui, rect, item, &res.req.name, popup, popup && Some(n) == selected) {
                        chosen = Some(jump(item, side));
                    }
                }
            }
        }
    });
    if toggled { res.list.valid = false; }
    chosen
}

fn jump(item: &Location, split: bool) -> (Action, bool) {
    (Action::GotoLocation(item.path.clone(), item.line, item.col), split)
}

fn file_row(ui: &mut Ui, rect: Rect, path: &Path, count: usize, closed: bool) -> bool {
    let p = style::pal(ui);
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let r = ui.interact(rect, ui.id().with(("group", path)), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(path.display().to_string());
    let painter = ui.painter();
    painter.rect_filled(rect.shrink2(vec2(0.0, 1.0)), 6, if r.hovered() { p.subtle } else { p.hover });
    let left = rect.left_center();
    painter.text(left + vec2(14.0, 0.0), Align2::CENTER_CENTER,
        if closed { icons::CARET_RIGHT } else { icons::CARET_DOWN }, style::icon_font(12.0), p.text_muted);
    icons::paint_entry_icon(painter, left + vec2(35.0, 0.0), 17.0, &name, false, false, false, false, &p);
    let badge = painter.layout_no_wrap(count.to_string(), style::mono_semibold(style::LABEL), p.text_muted);
    let size = vec2(badge.size().x + 14.0, 18.0);
    let pill = Rect::from_center_size(rect.right_center() - vec2(10.0 + size.x / 2.0, 0.0), size);
    painter.rect_filled(pill, 9, p.subtle);
    painter.galley(pill.center() - badge.size() / 2.0, badge, p.text_muted);
    let mut job = egui::text::LayoutJob::default();
    job.append(&name, 0.0, egui::TextFormat::simple(style::semibold(style::BODY), p.text));
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        job.append(&dir.to_string_lossy(), 10.0, egui::TextFormat::simple(style::medium(style::SMALL), p.text_muted));
    }
    paint_line(ui, job, left + vec2(50.0, 0.0), pill.left() - 8.0);
    r.clicked()
}

fn paint_line(ui: &Ui, mut job: egui::text::LayoutJob, start: egui::Pos2, end: f32) {
    if start.x >= end { return; }
    job.wrap = egui::text::TextWrapping::truncate_at_width(end - start.x);
    let g = ui.painter().layout_job(job);
    ui.painter().galley(start - vec2(0.0, g.size().y * 0.5), g, style::pal(ui).text);
}

fn hit_row(ui: &mut Ui, rect: Rect, item: &Location, symbol: &str, _popup: bool, selected: bool) -> Option<bool> {
    let p = style::pal(ui);
    let side = Rect::from_center_size(rect.right_center() - vec2(20.0, 0.0), vec2(26.0, 26.0));
    let id = ui.id().with((&item.path, item.line, item.col));
    let row = ui.interact(rect.with_max_x(side.left()), id, Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let split = ui.interact(side, id.with("split"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(t("Open to Side"));
    #[cfg(debug_assertions)]
    {
        let key = if _popup { "peek-usage" } else { "usage" };
        crate::devtest::record(format!("{key}:{}", item.line + 1), row.rect);
        crate::devtest::record(format!("{key}-side:{}", item.line + 1), side);
    }
    let painter = ui.painter();
    let active = row.hovered() || split.hovered();
    if selected || active {
        painter.rect_filled(rect.shrink2(vec2(0.0, 1.0)), 6, if selected { p.accent_tint } else { p.hover });
    }
    if selected {
        painter.rect_filled(Rect::from_center_size(rect.left_center() + vec2(2.0, 0.0), vec2(3.0, 18.0)), 2, p.accent);
    }
    if split.hovered() { painter.rect_filled(side, 5, p.subtle); }
    painter.text(side.center(), Align2::CENTER_CENTER, icons::COLUMNS, style::icon_font(15.0),
        if active || selected { p.text } else { p.text_faint });
    let number = (item.line + 1).to_string();
    let gutter = 50.0_f32.max(18.0 + number.len() as f32 * 7.0);
    let left = rect.left_center();
    painter.text(left + vec2(gutter - 10.0, 0.0), Align2::RIGHT_CENTER, number, style::mono(style::SMALL),
        if selected { p.accent_text } else { p.text_muted });
    painter.vline(left.x + gutter, rect.shrink(7.0).y_range(), Stroke::new(1.0, p.border));
    let start = left + vec2(gutter + 12.0, 0.0);
    let end = side.left() - 6.0;
    let syntax = crate::editor::syntax_for(&item.path);
    let code = |job: &mut egui::text::LayoutJob, text: &str| {
        for (color, token) in crate::editor::line_colors(text, &syntax, p.is_dark(), p.text).iter() {
            job.append(token, 0.0, egui::TextFormat::simple(style::mono(style::BODY), *color));
        }
    };
    let mut job = egui::text::LayoutJob::default();
    let (before, after) = item.label.split_at(item.offset);
    if !symbol.is_empty() && let Some(rest) = after.strip_prefix(symbol) {
        // Leave room for the actual reference even on long, deeply nested lines.
        let keep = ((end - start.x).max(0.0) / 8.0) as usize;
        let keep = (keep / 2).min(keep.saturating_sub(symbol.chars().count() + 3));
        let before = before.trim_start();
        if let Some((end, c)) = before.char_indices().rev().nth(keep) {
            job.append("…", 0.0, egui::TextFormat::simple(style::mono(style::BODY), p.text_muted));
            code(&mut job, &before[end + c.len_utf8()..]);
        } else { code(&mut job, before); }
        let mut highlight = egui::TextFormat::simple(style::mono_semibold(style::BODY), p.accent_text);
        highlight.background = p.accent_tint;
        job.append(symbol, 0.0, highlight);
        code(&mut job, rest.trim_end());
    } else { code(&mut job, item.label.trim()); }
    paint_line(ui, job, start, end);
    if split.clicked() { return Some(true); }
    if row.clicked() { return Some(false); }
    row.on_hover_ui(|ui| { ui.strong(t("Open in editor tab")); ui.monospace(&item.detail); });
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::{Navigation, line_item};
    use tc_lsp::pos::LineIndex;

    #[test]
    fn highlights_the_requested_occurrence_even_on_long_unicode_lines() {
        let source = format!("{} Route(0); Route(1)", "α".repeat(300));
        let col = source[..source.rfind("Route").unwrap()].chars().count();
        let item = line_item(Path::new("main.go"), &source, &LineIndex::new(&source), 0, col);
        assert_eq!(&item.label[item.offset..], "Route(1)");
        assert_eq!(item.col, col);
        assert!(item.label.chars().count() <= 240);
    }

    #[test]
    fn filtering_and_folding_preserve_file_counts_and_jump_targets() {
        let root = Path::new("project");
        let req = Navigation::default().begin(1, root.join("routes.go"), 0, 0, "Route".into(), Kind::References, true);
        let item = |file: &str, text: &str| line_item(&root.join(file), text, &LineIndex::new(text), 0, 0);
        let mut res = Results::new(req, vec![item("app.go", "Route(1)"), item("app_test.go", "Route(2)")], false);
        res.list.collapsed.insert(0);
        let all = filtered(root, &res);
        assert_eq!((all.hits, all.files), (2, 2));
        assert!(matches!(&all.rows[..], [Row::File(0, 1), Row::File(1, 1), Row::Hit(1)]));
        res.filter = 2;
        res.query = "TEST.GO".into();
        assert!(matches!(&filtered(root, &res).rows[..], [Row::File(1, 1), Row::Hit(1)]));
        res.query = "route(1)".into();
        assert!(filtered(root, &res).rows.is_empty());
        res.filter = 1;
        res.list.collapsed.clear();
        assert!(matches!(&filtered(root, &res).rows[..], [Row::File(0, 1), Row::Hit(0)]));
    }
}
