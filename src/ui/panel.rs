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
use crate::i18n::t;

/// Height of the panel's header (aligned with the terminal tab strip beside it).
pub const HEAD_H: f32 = 40.0;
/// The least the panel is wide, and the least the terminals keep beside it.
const MIN_W: f32 = 240.0;
const MIN_STAGE: f32 = 220.0;

/// What the right panel shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelTab {
    Outputs,
    References,
    Changes,
    Files,
    History,
    Services,
    Browser,
}

impl PanelTab {
    pub const ALL: [PanelTab; 6] = [PanelTab::Files, PanelTab::Changes, PanelTab::Outputs, PanelTab::History, PanelTab::Services, PanelTab::Browser];

    pub fn icon(self) -> &'static str {
        match self {
            PanelTab::Changes => icons::GIT_DIFF,
            PanelTab::Outputs => icons::PACKAGE,
            PanelTab::References => icons::FUNCTION,
            PanelTab::Files => icons::FOLDER_SIMPLE,
            PanelTab::History => icons::CLOCK_COUNTER_CLOCKWISE,
            PanelTab::Services => icons::LIGHTNING,
            PanelTab::Browser => icons::GLOBE_SIMPLE,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            PanelTab::Changes => t("Changes"),
            PanelTab::Outputs => t("Outputs"),
            PanelTab::References => t("References"),
            PanelTab::Files => t("Files"),
            PanelTab::History => t("History"),
            PanelTab::Services => t("Services"),
            PanelTab::Browser => t("Browser"),
        }
    }

    pub fn action(self) -> Action {
        match self {
            PanelTab::Changes => Action::Review,
            PanelTab::Outputs => Action::Outputs,
            PanelTab::References => Action::ReferencesPanel,
            PanelTab::Files => Action::ToggleEditor,
            PanelTab::History => Action::History,
            PanelTab::Services => Action::ShowServices,
            PanelTab::Browser => Action::ShowBrowser,
        }
    }
}

impl From<crate::project::RightRail> for PanelTab {
    fn from(r: crate::project::RightRail) -> Self {
        match r {
            crate::project::RightRail::Changes => PanelTab::Changes,
            crate::project::RightRail::Outputs => PanelTab::Outputs,
            crate::project::RightRail::References => PanelTab::References,
            crate::project::RightRail::Files => PanelTab::Files,
            crate::project::RightRail::History => PanelTab::History,
            crate::project::RightRail::Services => PanelTab::Services,
        }
    }
}

impl App {
    /// What the right panel of `project` shows now, if it is open: a slim contextual navigator
    /// rail (`Changes`, `Files`, `History`, `Services`) takes precedence before the `Browser`
    /// (which stays live behind it).
    pub fn panel_tab(&self, project: ProjectId) -> Option<PanelTab> {
        let panel = self.panel_of(project)?;
        if let Some(rail) = panel.rail {
            return Some(rail.into());
        }
        (panel.open && !panel.pages.is_empty()).then_some(PanelTab::Browser)
    }

    /// Whether the panel of `project` fills the body (the Center Stage out of view).
    pub fn panel_expanded(&self, project: ProjectId) -> bool {
        self.panel_tab(project).is_some() && self.panel_of(project).is_some_and(|p| p.max)
    }

    /// Shows `tab` in the right panel of the project in view, or closes the right panel completely
    /// when `tab` is already selected and `toggle` is true.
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
                self.exit_zen_mode();
                self.ensure_editor_for_project(pid, 0.0);
                if let Some(e) = self.editors.get_mut(&pid) {
                    e.visible = true;
                }
                if let Some(p) = self.project_mut(pid) {
                    p.panel.rail = Some(crate::project::RightRail::Files);
                    // Drop ephemeral Diff/History/Logs preview tab when switching to Files.
                    p.clear_stage_tools();
                }
                self.show_focus();
            }
            PanelTab::Changes => {
                self.open_review(None);
            }
            PanelTab::History => {
                self.open_history();
            }
            PanelTab::Outputs | PanelTab::References => {
                self.exit_zen_mode();
                if tab == PanelTab::Outputs { self.collect_mentions(pid); }
                if let Some(p) = self.project_mut(pid) {
                    p.panel.rail = Some(if tab == PanelTab::Outputs {
                        crate::project::RightRail::Outputs
                    } else {
                        crate::project::RightRail::References
                    });
                }
                self.show_focus();
            }
            PanelTab::Services => {
                self.open_services();
            }
        }
        self.mark_dirty();
    }

    /// Closes the right panel of `project` (its browser pages and open code files stay alive;
    /// ephemeral Diff/History/Logs preview tabs auto-close when their panel closes).
    pub fn close_panel(&mut self, project: ProjectId) {
        let closing_tool_rail = matches!(
            self.panel_of(project).and_then(|p| p.rail),
            Some(
                crate::project::RightRail::Changes
                    | crate::project::RightRail::History
                    | crate::project::RightRail::Services
            )
        );
        self.hide_drawer(project);
        self.hide_panel(project);
        if let Some(p) = self.project_mut(project) {
            p.panel.max = false;
            if closing_tool_rail {
                p.clear_stage_tools();
            }
        }
        if self.project(project).is_some_and(|p| p.stage_view == crate::project::StageView::Terminal) {
            self.focus_request = self.current_pane();
        }
        self.mark_dirty();
    }

    /// ⇧⌘E: the panel fills the body, or goes back beside the Center Stage.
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

    /// Splits the Focus body into the unified Center Stage and the contextual right panel (`None`
    /// when closed). Slim navigator rails (`Files`, `Changes`, `History`, `Services`) keep their
    /// own pixel width (`rail_px`), separate from the wide `Browser` share (`width`).
    pub fn panel_split(&self, project: ProjectId, body: Rect) -> (Option<Rect>, Option<(Rect, PanelTab)>) {
        let Some(tab) = self.panel_tab(project) else { return (Some(body), None) };
        if self.panel_expanded(project) || self.zen_mode {
            return if self.zen_mode { (Some(body), None) } else { (None, Some((body, tab))) };
        }
        let w = if tab == PanelTab::Browser {
            let share = self.panel_of(project).map_or(crate::project::PANEL_SHARE, |p| p.share()).clamp(0.15, 0.88);
            let least = MIN_W.min(body.width() * 0.5);
            let max_w = (body.width() - MIN_STAGE - style::GAP).max(least);
            (body.width() * share).clamp(least, max_w).round()
        } else {
            let rail = self.panel_of(project).map_or(crate::project::PANEL_RAIL_W, |p| p.rail_px());
            let least = crate::project::PANEL_RAIL_MIN.min(body.width() * 0.45);
            let max_w = (body.width() - MIN_STAGE - style::GAP)
                .min(crate::project::PANEL_RAIL_MAX)
                .max(least);
            rail.clamp(least, max_w).round()
        };
        let panel = Rect::from_min_max(pos2(body.right() - w, body.top()), body.max);
        let stage = Rect::from_min_max(body.min, pos2(panel.left() - style::GAP, body.bottom()));
        (Some(stage), Some((panel, tab)))
    }

    /// The panel in `rect`: its header, then what `tab` shows. Browser puts its page tabs in the
    /// header row itself (with Expand and Close at the right) so the panel never stacks two chrome
    /// bars above the address bar.
    pub fn right_panel(&mut self, ui: &mut Ui, project: ProjectId, rect: Rect, tab: PanelTab) {
        let p = style::pal(ui);
        if tab == PanelTab::Browser {
            let opaque = style::opaque_palette(ui.visuals().dark_mode);
            super::focus::paint_sheet_fill(ui.painter(), rect, opaque.canvas, &p, super::focus::SheetLook::Plain);
        } else {
            super::focus::paint_sheet(ui.painter(), rect, &p, super::focus::SheetLook::Plain);
        }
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
        let expanded = self.panel_expanded(project);
        ui.scope_builder(egui::UiBuilder::new().max_rect(body), |ui| {
            ui.set_clip_rect(body.intersect(ui.clip_rect()));
            match tab {
                PanelTab::Outputs => self.outputs_panel(ui, project),
                PanelTab::References => self.references_panel(ui, project),
                PanelTab::Changes => {
                    if expanded {
                        self.review_drawer(ui);
                    } else {
                        self.review_navigator(ui);
                    }
                }
                PanelTab::History => {
                    if expanded {
                        self.history_drawer(ui);
                    } else {
                        self.history_navigator(ui);
                    }
                }
                PanelTab::Services => {
                    if expanded {
                        self.services_drawer(ui, project);
                    } else {
                        self.services_navigator(ui, project);
                    }
                }
                PanelTab::Files => {
                    let root = self.project(project).map(|x| x.path.clone()).unwrap_or_default();
                    if expanded {
                        self.code_drawer(ui, project, root);
                    } else {
                        #[cfg(debug_assertions)]
                        crate::devtest::record("files-column", body);
                        self.files_column(ui, body);
                    }
                }
                PanelTab::Browser => {}
            }
        });
        // Filling the window: Esc puts any expanded right panel back beside the Center Stage
        // when no text field, dialog, or inner panel key-focus owns Escape.
        if self.panel_expanded(project)
            && !ui.ctx().egui_wants_keyboard_input()
            && self.browser_focus.is_none()
            && !self.overlay_open()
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
    /// note while it fills the body, Expand / Back beside the terminals, and Close.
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

    /// The edge between the Center Stage and the right panel, dragged to size it (double-click
    /// resets the Browser share to 50/50 or the slim navigator width to `PANEL_RAIL_W`).
    /// Returns `true` when the panel width changed on this frame so callers can re-split before
    /// painting both sides (zero 1-frame drag lag).
    pub fn panel_resize_edge(&mut self, ui: &mut Ui, project: ProjectId, panel_rect: Rect, body: Rect) -> bool {
        let p = style::pal(ui);
        let is_browser = self.panel_tab(project) == Some(PanelTab::Browser);
        let mid = panel_rect.left() - style::GAP / 2.0;
        let grab = Rect::from_min_max(pos2(mid - super::focus::DIVIDER_GRAB, body.top()), pos2(mid + super::focus::DIVIDER_GRAB, body.bottom()));
        let r = ui.interact(grab, egui::Id::new(("panel-edge", project)), Sense::click_and_drag());
        #[cfg(debug_assertions)]
        crate::devtest::record("panel-edge", grab);
        let mut changed = false;
        if r.dragged() {
            self.divider_dragging = true;
        }
        if r.double_clicked()
            && let Some(panel) = self.panel_mut(project)
        {
            if is_browser {
                panel.width = crate::project::PANEL_SHARE;
            } else {
                panel.rail_width = crate::project::PANEL_RAIL_W;
            }
            changed = true;
            self.mark_dirty();
        } else if r.dragged()
            && let Some(pos) = r.interact_pointer_pos()
            && let Some(panel) = self.panel_mut(project)
        {
            if is_browser {
                let next = ((body.right() - pos.x) / body.width().max(1.0)).clamp(0.15, 0.88);
                if (panel.width - next).abs() > 1e-4 {
                    panel.width = next;
                    changed = true;
                }
            } else {
                let max_w = (body.width() - MIN_STAGE - style::GAP)
                    .clamp(crate::project::PANEL_RAIL_MIN, crate::project::PANEL_RAIL_MAX);
                let next = (body.right() - pos.x).clamp(crate::project::PANEL_RAIL_MIN, max_w).round();
                if (panel.rail_width - next).abs() > 0.5 {
                    panel.rail_width = next;
                    changed = true;
                }
            }
        }
        if r.hovered() || r.dragged() {
            let draw_mid = if changed {
                self.panel_split(project, body)
                    .1
                    .map_or(mid, |(pr, _)| pr.left() - style::GAP / 2.0)
            } else {
                mid
            };
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            ui.painter().rect_filled(Rect::from_center_size(pos2(draw_mid, body.center().y), vec2(2.0, body.height() - 16.0)), CornerRadius::same(1), p.accent);
        }
        if changed {
            ui.ctx().request_repaint();
        }
        if r.drag_stopped() {
            self.mark_dirty();
        }
        changed
    }
}
