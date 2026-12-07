//! The right panel of the Focus view (Slate): one place beside the terminals for Changes,
//! Files, History and the Browser, switched from the project bar above, with a quiet header
//! holding the active view's title, Expand (⇧⌘E) and Close.
//! Terminals stay the stage; the panel never pushes them into a drawer. It is as wide as the
//! project's panel share (dragged at its left edge), or fills the body when expanded.

use eframe::egui::{self, Align2, CornerRadius, Rect, Sense, Stroke, Ui, pos2, vec2};
use tc_core::ProjectId;

use super::{icons, kit, style};
use crate::actions::Action;
use crate::app::App;
use crate::i18n::{t, tf};

/// Height of the panel's header (aligned with the terminal tab strip beside it).
pub const HEAD_H: f32 = 40.0;
/// The least the panel is wide, and the least the terminals keep beside it.
const MIN_W: f32 = 240.0;
const MIN_STAGE: f32 = 180.0;
/// The least Files is wide when its file tree is shown beside the editor.
const FILES_MIN_W: f32 = 320.0;

/// What the right panel shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelTab {
    Changes,
    Files,
    History,
    Services,
    Browser,
}

impl PanelTab {
    pub const ALL: [PanelTab; 5] = [PanelTab::Changes, PanelTab::Files, PanelTab::History, PanelTab::Services, PanelTab::Browser];

    pub fn icon(self) -> &'static str {
        match self {
            PanelTab::Changes => icons::GIT_DIFF,
            PanelTab::Files => icons::FOLDER_SIMPLE,
            PanelTab::History => icons::CLOCK_COUNTER_CLOCKWISE,
            PanelTab::Services => icons::PLUGS,
            PanelTab::Browser => icons::GLOBE_SIMPLE,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            PanelTab::Changes => t("Changes"),
            PanelTab::Files => t("Files"),
            PanelTab::History => t("History"),
            PanelTab::Services => t("Services"),
            PanelTab::Browser => t("Browser"),
        }
    }

    pub fn action(self) -> Action {
        match self {
            PanelTab::Changes => Action::Review,
            PanelTab::Files => Action::ToggleEditor,
            PanelTab::History => Action::History,
            PanelTab::Services => Action::ShowServices,
            PanelTab::Browser => Action::ShowBrowser,
        }
    }
}

impl App {
    /// What the right panel of `project` shows now, if it is open: Changes, then History, then
    /// Files take the place before the Browser (which waits behind them).
    pub fn panel_tab(&self, project: ProjectId) -> Option<PanelTab> {
        if self.review.as_ref().is_some_and(|r| r.project == project && !r.expanded) {
            return Some(PanelTab::Changes);
        }
        if self.history.as_ref().is_some_and(|h| h.project == project) {
            return Some(PanelTab::History);
        }
        if self.services_view == Some(project) {
            return Some(PanelTab::Services);
        }
        if self.editors.get(&project).is_some_and(|e| e.visible) {
            return Some(PanelTab::Files);
        }
        self.panel_of(project).filter(|p| p.open && !p.pages.is_empty()).map(|_| PanelTab::Browser)
    }

    /// Whether the panel of `project` fills the body (the terminals out of view).
    pub fn panel_expanded(&self, project: ProjectId) -> bool {
        self.panel_tab(project).is_some() && self.panel_of(project).is_some_and(|p| p.max)
    }

    /// Shows `tab` in the panel of the project in view, or closes the right panel completely when
    /// `tab` is already selected and `toggle` is true.
    pub fn switch_panel(&mut self, tab: PanelTab, toggle: bool) {
        let Some(pid) = self.active else { return };
        if toggle && self.panel_tab(pid) == Some(tab) {
            self.close_panel(pid);
            return;
        }
        if tab != PanelTab::Browser {
            self.release_page_keyboard();
        }
        match tab {
            PanelTab::Browser => {
                self.open_browser_panel(pid, false);
            }
            PanelTab::Files => {
                self.review = None;
                self.history = None;
                self.services_view = None;
                self.ensure_editor_for_project(pid, 0.0);
                if let Some(e) = self.editors.get_mut(&pid) {
                    e.visible = true;
                }
                self.show_focus();
            }
            PanelTab::Changes => {
                if self.panel_tab(pid) != Some(PanelTab::Changes) {
                    self.history = None;
                    self.services_view = None;
                    self.open_review(None);
                }
            }
            PanelTab::History => {
                if self.panel_tab(pid) != Some(PanelTab::History) {
                    self.services_view = None;
                    self.open_history();
                }
            }
            PanelTab::Services => {
                if self.panel_tab(pid) != Some(PanelTab::Services) {
                    self.open_services();
                }
            }
        }
        self.mark_dirty();
    }

    /// Closes the panel of `project` (its pages keep running).
    pub fn close_panel(&mut self, project: ProjectId) {
        self.hide_drawer(project);
        self.hide_panel(project);
        if let Some(panel) = self.panel_mut(project) {
            panel.max = false;
        }
        self.focus_request = self.current_pane();
        self.mark_dirty();
    }

    /// ⇧⌘E: the panel fills the body, or goes back beside the terminals.
    pub fn toggle_panel_expanded(&mut self) {
        let Some(pid) = self.active else { return };
        if self.panel_tab(pid).is_none() {
            self.switch_panel(PanelTab::Changes, false);
        }
        if let Some(panel) = self.panel_mut(pid) {
            panel.max = !panel.max;
        }
        self.mark_dirty();
    }

    /// Splits the Focus body into the terminals' stage and the panel (None when closed); the
    /// stage is None when the panel fills the body.
    pub fn panel_split(&self, project: ProjectId, body: Rect) -> (Option<Rect>, Option<(Rect, PanelTab)>) {
        let Some(tab) = self.panel_tab(project) else { return (Some(body), None) };
        if self.panel_expanded(project) || self.zen_mode {
            return if self.zen_mode { (Some(body), None) } else { (None, Some((body, tab))) };
        }
        let share = self.panel_of(project).map_or(crate::project::PANEL_SHARE, |p| p.share()).clamp(0.15, 0.88);
        let least = if tab == PanelTab::Files && !self.settings.files_hidden { FILES_MIN_W } else { MIN_W };
        let least = least.min(body.width() * 0.5);
        let max_w = (body.width() - MIN_STAGE - style::GAP).max(least);
        let w = (body.width() * share).clamp(least, max_w).round();
        let panel = Rect::from_min_max(pos2(body.right() - w, body.top()), body.max);
        let stage = Rect::from_min_max(body.min, pos2(panel.left() - style::GAP, body.bottom()));
        (Some(stage), Some((panel, tab)))
    }

    /// The panel in `rect`: its header, then what `tab` shows. Browser puts its page tabs in the
    /// header row itself (with Expand and Close at the right) so the panel never stacks two chrome
    /// bars above the address bar.
    pub fn right_panel(&mut self, ui: &mut Ui, project: ProjectId, rect: Rect, tab: PanelTab) {
        let p = style::pal(ui);
        super::focus::paint_sheet(ui.painter(), rect, &p, super::focus::SheetLook::Plain);
        #[cfg(debug_assertions)]
        crate::devtest::record("panel", rect);
        if tab == PanelTab::Browser {
            let body = Rect::from_min_max(pos2(rect.left() + 1.0, rect.top() + 1.0), pos2(rect.right() - 1.0, rect.bottom() - 1.0));
            let strip = Rect::from_min_size(body.min, vec2(body.width(), super::browser_panel::TABS_H));
            let right_left = self.panel_head_controls(ui, project, strip, 640.0);
            if self.panel_tab(project) != Some(PanelTab::Browser) {
                return;
            }
            let reserve = (strip.right() - right_left).max(0.0);
            self.browser_panel_body(ui, project, body, reserve);
            return;
        }
        let head = Rect::from_min_size(rect.min, vec2(rect.width(), HEAD_H));
        self.panel_head(ui, project, head, tab);
        let body = Rect::from_min_max(pos2(rect.left() + 1.0, head.bottom()), pos2(rect.right() - 1.0, rect.bottom() - 1.0));
        ui.painter().hline(body.x_range(), body.top() + 0.5, Stroke::new(1.0, p.border));
        let body = Rect::from_min_max(pos2(body.left(), body.top() + 1.0), body.max);
        // The tab may have changed in the header: draw what is current now.
        let Some(tab) = self.panel_tab(project) else { return };
        ui.scope_builder(egui::UiBuilder::new().max_rect(body), |ui| {
            ui.set_clip_rect(body.intersect(ui.clip_rect()));
            match tab {
                PanelTab::Changes => self.review_drawer(ui),
                PanelTab::History => self.history_drawer(ui),
                PanelTab::Services => self.services_drawer(ui, project),
                PanelTab::Files => {
                    let root = self.project(project).map(|x| x.path.clone()).unwrap_or_default();
                    self.code_drawer(ui, project, root);
                }
                PanelTab::Browser => {}
            }
        });
        // Filling the window: Esc puts any expanded right panel back beside the terminals
        // when no text field, dialog, or inner panel key-focus owns Escape.
        if self.panel_expanded(project)
            && !ui.ctx().egui_wants_keyboard_input()
            && self.terminals_take_keys()
            && self.browser_focus.is_none()
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
            && let Some(panel) = self.panel_mut(project)
        {
            panel.max = false;
            self.mark_dirty();
        }
    }

    /// Right-side panel header controls (expanded hint, Expand / Back beside the terminals, Close),
    /// returning the leftmost x they occupy.
    fn panel_head_controls(&mut self, ui: &mut Ui, project: ProjectId, rect: Rect, hint_min_w: f32) -> f32 {
        let p = style::pal(ui);
        let expanded = self.panel_expanded(project);
        let inner = Rect::from_min_max(pos2(rect.left() + 8.0, rect.top()), pos2(rect.right() - 8.0, rect.bottom()));
        ui.scope_builder(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::right_to_left(egui::Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let close = kit::icon_button_ex(ui, icons::X, t("Close Panel"), false, 24.0);
            #[cfg(debug_assertions)]
            crate::devtest::record("panel-close", close.rect);
            if close.clicked() {
                self.close_panel(project);
            }
            let (icon, tip) = if expanded {
                (icons::ARROWS_IN_SIMPLE, t("Back beside the terminals"))
            } else {
                (icons::ARROWS_OUT_SIMPLE, t("Expand"))
            };
            let ex = kit::icon_button_ex(ui, icon, &kit::tip(tip, Action::TogglePanelExpanded), false, 24.0);
            #[cfg(debug_assertions)]
            crate::devtest::record("panel-expand", ex.rect);
            if ex.clicked() {
                self.actions.push(Action::TogglePanelExpanded);
            }
            if expanded && rect.width() > hint_min_w {
                let keys = kit::keys(&Action::TogglePanelExpanded).unwrap_or_default();
                ui.label(egui::RichText::new(format!("{keys} {}", t("back beside the terminals"))).font(egui::FontId::proportional(style::SMALL)).color(p.text_faint));
            }
            ui.min_rect().left()
        })
        .inner
    }

    /// The header: the active panel's title (with its count when relevant), then at the right a
    /// note while it fills the body, Expand / Back beside the terminals, and Close. When viewing
    /// `Files`, shows live git changes info and a quick button right beside the title to jump
    /// straight to the `Changes` tab.
    fn panel_head(&mut self, ui: &mut Ui, project: ProjectId, rect: Rect, tab: PanelTab) {
        let p = style::pal(ui);
        let git = self.project(project).and_then(|x| x.git.clone());
        let changed = git.as_ref().map_or(0, |g| g.changed);
        let inner = Rect::from_min_max(pos2(rect.left() + 8.0, rect.top()), pos2(rect.right() - 8.0, rect.bottom()));
        // Right side first.
        let right_left = self.panel_head_controls(ui, project, rect, 520.0);
        let title_rect = Rect::from_min_max(inner.min, pos2((right_left - 8.0).max(inner.left()), inner.bottom()));
        let clip = title_rect.intersect(ui.clip_rect());
        let cy = title_rect.center().y;
        let mut x = title_rect.left() + 6.0;
        {
            let painter = ui.painter().with_clip_rect(clip);
            painter.text(pos2(x + 7.0, cy), Align2::CENTER_CENTER, tab.icon(), style::icon_font(14.0), p.text_muted);
            x += 14.0 + 7.0;
            let g = painter.layout_no_wrap(tab.label().to_string(), style::medium(style::BODY), p.text);
            let gw = g.size().x;
            painter.galley(pos2(x, cy - g.size().y / 2.0), g, p.text);
            x += gw;
            if tab == PanelTab::Changes && changed > 0 {
                painter.text(pos2(x + 7.0, cy), Align2::LEFT_CENTER, changed.to_string(), style::mono(style::DATA), p.text_faint);
            } else if tab == PanelTab::Services {
                let running = self.running_services_count(project);
                if running > 0 {
                    painter.text(pos2(x + 7.0, cy), Align2::LEFT_CENTER, format!("{running} running"), style::mono(style::DATA), p.ok);
                }
            }
        }
        // Beside the Files title: live changes summary + quick button that jumps straight to Changes.
        if tab == PanelTab::Files {
            const COMPACT_W: f32 = 8.0 + 13.0 + 8.0;
            let mut open_changes = false;
            let avail_right = title_rect.right();
            if x + 20.0 + COMPACT_W <= avail_right {
                let sep_x = x + 10.0;
                ui.painter()
                    .with_clip_rect(clip)
                    .vline(sep_x, (cy - 7.0)..=(cy + 7.0), Stroke::new(1.0, p.border));
                let mut cx = sep_x + 10.0;

                // Measure the Changes jump button first so we always reserve space for it.
                let btn_label = t("Changes");
                let btn_g = ui.painter().layout_no_wrap(btn_label.to_string(), style::medium(style::SMALL), p.text);
                let btn_w = 8.0 + 13.0 + 5.0 + btn_g.size().x + 4.0 + 10.0 + 8.0;

                // Changes info pill / muted status (shown whenever room allows alongside the button).
                if changed > 0 {
                    let info_text = tf("{} changed", &[&changed.to_string()]);
                    let info_g = ui.painter().layout_no_wrap(info_text, style::mono(style::DATA), p.accent_text);
                    let info_w = 7.0 + 5.0 + 5.0 + info_g.size().x + 8.0;
                    if cx + info_w + 6.0 + btn_w <= avail_right {
                        let pill = Rect::from_min_size(pos2(cx, cy - 10.5), vec2(info_w, 21.0));
                        let resp = ui.interact(pill, egui::Id::new(("files-head-changes-info", project)), Sense::click());
                        #[cfg(debug_assertions)]
                        crate::devtest::record("files-head-changes-info", pill);
                        let fill = if resp.hovered() { p.accent_soft } else { p.accent_tint };
                        let painter = ui.painter().with_clip_rect(clip);
                        painter.rect_filled(pill, CornerRadius::same(6), fill);
                        painter.circle_filled(pos2(pill.left() + 9.5, cy), 2.5, p.accent_text);
                        painter.galley(pos2(pill.left() + 17.0, cy - info_g.size().y / 2.0), info_g, p.accent_text);
                        if resp.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        let resp = resp.on_hover_ui(|ui| {
                            ui.label(changes_breakdown(git.as_deref(), changed));
                        });
                        if resp.clicked() {
                            open_changes = true;
                        }
                        cx = pill.right() + 6.0;
                    }
                } else if git.is_some() {
                    let clean_g = ui.painter().layout_no_wrap(t("No changes").to_string(), style::mono(style::DATA), p.text_faint);
                    let clean_w = clean_g.size().x;
                    if cx + clean_w + 8.0 + btn_w <= avail_right {
                        ui.painter()
                            .with_clip_rect(clip)
                            .galley(pos2(cx, cy - clean_g.size().y / 2.0), clean_g, p.text_faint);
                        cx += clean_w + 8.0;
                    }
                }

                // Clickable button to switch directly to the Changes tab.
                let (use_full, w) = if cx + btn_w <= avail_right {
                    (true, btn_w)
                } else if cx + COMPACT_W <= avail_right {
                    (false, COMPACT_W)
                } else {
                    (false, 0.0)
                };
                if w > 0.0 {
                    let btn = Rect::from_min_size(pos2(cx, cy - 11.5), vec2(w, 23.0));
                    let resp = ui.interact(btn, egui::Id::new(("files-head-changes", project)), Sense::click());
                    #[cfg(debug_assertions)]
                    crate::devtest::record("files-head-changes", btn);
                    let hot = resp.hovered();
                    let fill = if hot { p.subtle } else { p.hover };
                    let stroke = if hot { p.border_strong } else { p.border };
                    let ink = if hot { p.text } else { p.text_muted };
                    let painter = ui.painter().with_clip_rect(clip);
                    painter.rect(btn, CornerRadius::same(6), fill, Stroke::new(1.0, stroke), egui::StrokeKind::Inside);
                    painter.text(
                        pos2(btn.left() + 8.0 + 6.5, cy),
                        Align2::CENTER_CENTER,
                        icons::GIT_DIFF,
                        style::icon_font(13.0),
                        if changed > 0 && !hot { p.accent_text } else { ink },
                    );
                    if use_full {
                        let tx = btn.left() + 8.0 + 13.0 + 5.0;
                        let tw = btn_g.size().x;
                        painter.galley(pos2(tx, cy - btn_g.size().y / 2.0), btn_g, ink);
                        painter.text(
                            pos2(tx + tw + 4.0 + 5.0, cy),
                            Align2::CENTER_CENTER,
                            icons::CARET_RIGHT,
                            style::icon_font(10.0),
                            if hot { p.text_muted } else { p.text_faint },
                        );
                    }
                    if hot {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    let resp = resp.on_hover_ui(|ui| {
                        let tip = if changed > 0 {
                            tf("Open Changes ({} changed)", &[&changed.to_string()])
                        } else {
                            t("Open Changes").to_string()
                        };
                        ui.label(tip);
                    });
                    if resp.clicked() {
                        open_changes = true;
                    }
                }
            }
            if open_changes {
                self.switch_panel(PanelTab::Changes, false);
            }
        }
    }

    /// The edge between the terminals and the panel, dragged to size it (double-click resets to 50/50).
    pub fn panel_resize_edge(&mut self, ui: &mut Ui, project: ProjectId, panel: Rect, body: Rect) {
        let p = style::pal(ui);
        let mid = panel.left() - style::GAP / 2.0;
        let grab = Rect::from_min_max(pos2(mid - super::focus::DIVIDER_GRAB, body.top()), pos2(mid + super::focus::DIVIDER_GRAB, body.bottom()));
        let r = ui.interact(grab, egui::Id::new(("panel-edge", project)), Sense::click_and_drag());
        #[cfg(debug_assertions)]
        crate::devtest::record("panel-edge", grab);
        if r.hovered() || r.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            ui.painter().rect_filled(Rect::from_center_size(pos2(mid, body.center().y), vec2(2.0, body.height() - 16.0)), CornerRadius::same(1), p.accent);
        }
        if r.double_clicked()
            && let Some(panel) = self.panel_mut(project)
        {
            panel.width = crate::project::PANEL_SHARE;
            self.mark_dirty();
        } else if r.dragged()
            && let Some(pos) = r.interact_pointer_pos()
            && let Some(panel) = self.panel_mut(project)
        {
            panel.width = ((body.right() - pos.x) / body.width().max(1.0)).clamp(0.15, 0.88);
        }
        if r.drag_stopped() {
            self.mark_dirty();
        }
    }
}

/// Concise tooltip breakdown of working-tree changes for the Files header pill.
fn changes_breakdown(git: Option<&crate::project::GitInfo>, changed: usize) -> String {
    use crate::project::Change;
    let Some(g) = git.filter(|g| g.changes.len() == changed) else {
        return tf("Open Changes ({} changed)", &[&changed.to_string()]);
    };
    let (mut modified, mut added, mut deleted, mut renamed) = (0usize, 0usize, 0usize, 0usize);
    for ch in g.changes.values() {
        match ch {
            Change::Modified | Change::Conflict => modified += 1,
            Change::Added | Change::Untracked => added += 1,
            Change::Deleted => deleted += 1,
            Change::Renamed => renamed += 1,
        }
    }
    let mut parts = Vec::new();
    if modified > 0 {
        parts.push(format!("{modified} {}", t("modified")));
    }
    if added > 0 {
        parts.push(format!("{added} {}", t("added")));
    }
    if deleted > 0 {
        parts.push(format!("{deleted} {}", t("deleted")));
    }
    if renamed > 0 {
        parts.push(format!("{renamed} {}", t("renamed")));
    }
    if parts.is_empty() {
        tf("Open Changes ({} changed)", &[&changed.to_string()])
    } else {
        format!("{} · {}", parts.join(" · "), t("Open Changes"))
    }
}
