//! The sidebar (Slate): the places on top (Search, Inbox, Overview), then the projects in the
//! order the user chose (⌘1–9 never move), the selected one opening its sessions (its tabs) and
//! worktrees, and Settings cleanly at the foot. Typing in Search
//! filters the projects in place.

use eframe::egui::{self, Align2, CornerRadius, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

use super::{icons, kit, status, style};
use super::session_tree::Role;
use tc_core::PaneId;
use std::collections::{HashMap, HashSet};
use crate::actions::Action;
use crate::app::{App, Dialog};
use crate::i18n::{t, tf};
use tc_core::model::View;
use tc_core::status::Status;

/// Height of the project bar beside the title row (the Focus view's top bar).
pub const TOP_H: f32 = 44.0;
/// The title row (the window's buttons on macOS, Hide Sidebar).
const TITLE_H: f32 = 40.0;
/// A section's header ("Projects").
pub const SECTION_H: f32 = 28.0;
const PAD: f32 = 8.0;
const GAP: f32 = 10.0;
const NAV_H: f32 = 30.0;
const SEARCH_H: f32 = 30.0;
const PROJECT_H: f32 = 32.0;
const GROUP_H: f32 = 26.0;
const SESSION_H: f32 = 25.0;
const FOOT_H: f32 = 30.0;

/// Sidebar sizes derived from `settings.sidebar_font_size` (default 14 pt vs base 13 pt).
#[derive(Clone, Copy)]
struct SidebarScale {
    body: f32,
    small: f32,
    data: f32,
    label: f32,
    icon: f32,
    tile: f32,
    nav_h: f32,
    search_h: f32,
    project_h: f32,
    group_h: f32,
    session_h: f32,
    foot_h: f32,
}

impl SidebarScale {
    fn of(body: f32) -> Self {
        let s = (body / style::BODY).clamp(0.84, 1.45);
        Self {
            body,
            small: (style::SMALL * s).round(),
            data: (style::DATA * s).round(),
            label: (style::LABEL * s).round(),
            icon: (16.0 * s).round(),
            tile: (17.0 * s).round(),
            nav_h: (NAV_H * s).round(),
            search_h: (SEARCH_H * s).round(),
            project_h: (PROJECT_H * s).round(),
            group_h: (GROUP_H * s).round(),
            session_h: (SESSION_H * s).round(),
            foot_h: (FOOT_H * s).round(),
        }
    }
}

/// How long a project stays under Active after it went quiet (so it does not jump away just as
/// you reach for it). End-to-end checks can shorten this via `TERNARYCODE_ACTIVE_LINGER_MS`.
fn active_linger() -> std::time::Duration {
    #[cfg(debug_assertions)]
    if let Some(ms) = std::env::var("TERNARYCODE_ACTIVE_LINGER_MS").ok().and_then(|v| v.parse().ok()) {
        return std::time::Duration::from_millis(ms);
    }
    std::time::Duration::from_secs(30)
}

/// A line of the project list.
enum Line {
    /// A group's collapsible header (`true` = Active, `false` = Idle).
    Group(bool),
    /// A root project row.
    Project {
        idx: usize,
        marks: Vec<bool>,
        dim: bool,
        is_active: bool,
        /// Whether the root can disclose sessions or worktrees.
        expandable: bool,
        /// One of this project's worktrees is currently selected (not the root itself).
        parent_of_selected: bool,
    },
    /// A pane inside a tab of an expanded root project or worktree.
    Session {
        project: tc_core::ProjectId,
        tab: usize,
        pane: tc_core::PaneId,
        first_in_tab: bool,
        single_worker: bool,
        path: TreePath,
        expandable: bool,
    },

    /// A worktree under its project.
    Worktree {
        idx: usize,
        marks: Vec<bool>,
        path: TreePath,
        /// How many expandable sessions/panes belong to this worktree right now.
        session_count: usize,
        /// Whether its nested sessions are currently emitted right below it.
        children_expanded: bool,
        /// Whether this worktree has active/running/resumable panes.
        is_active: bool,
    },
}

/// What a session row shows.
pub(crate) struct SessionRow {
    pub(crate) title: String,
    role: Role,
    account: Option<String>,
    limited: bool,
    compact_notice: Option<&'static str>,
    manual: bool,
    agent: Option<tc_core::agent::AgentKind>,
    meta: String,
    status: Option<Status>,
    on: bool,
    checkout: Option<CheckoutMark>,
}

impl App {
    pub fn sidebar(&mut self, ui: &mut Ui) {
        let p = style::pal(ui);
        let sc = SidebarScale::of(self.settings.sidebar_font_size);
        let full = ui.max_rect();
        let inner_l = full.left() + PAD;
        let inner_r = full.right() - PAD;

        // ----- title row: the window's buttons, the drag area, Hide Sidebar -----------------
        let title = Rect::from_min_size(full.min, vec2(full.width(), TITLE_H));
        super::view::window_drag_area(ui, title, "sidebar-top");
        let toggle = Rect::from_center_size(pos2(full.right() - 6.0 - 13.0, title.center().y), vec2(26.0, 26.0));
        let r = ui
            .scope_builder(egui::UiBuilder::new().max_rect(toggle), |ui| {
                kit::icon_button_ex(ui, icons::SIDEBAR_SIMPLE, &kit::tip(t("Hide Sidebar"), Action::ToggleSidebar), false, 26.0)
            })
            .inner;
        #[cfg(debug_assertions)]
        crate::devtest::record("hide-sidebar", toggle);
        if r.clicked() {
            self.actions.push(Action::ToggleSidebar);
        }
        let mut y = title.bottom();

        // ----- Search: filters the projects here (⌘K searches everything) --------------------
        let search = Rect::from_min_size(pos2(inner_l, y), vec2(inner_r - inner_l, sc.search_h));
        let typing = self.sidebar_search(ui, search, sc);
        y = search.bottom() + GAP;
        let searching = typing || !self.project_filter.trim().is_empty();

        // ----- Inbox, Overview, Automations --------------------------------------------------
        if !searching {
            let waiting = self.inbox_count();
            let inbox = Rect::from_min_size(pos2(inner_l, y), vec2(inner_r - inner_l, sc.nav_h));
            let r = nav_item(ui, inbox, icons::TRAY, t("Inbox"), (waiting > 0).then_some(waiting), None, self.view == View::Inbox, sc, &p, 0);
            #[cfg(debug_assertions)]
            crate::devtest::record("nav:inbox", inbox);
            if r.on_hover_text(kit::tip(t("Everything that waits for you"), Action::ToggleAttention)).clicked() {
                self.actions.push(Action::ToggleAttention);
            }
            let overview = inbox.translate(vec2(0.0, sc.nav_h + 2.0));
            let keys = kit::keys(&Action::ToggleGrid);
            let r = nav_item(ui, overview, icons::SQUARES_FOUR, t("Overview"), None, keys, self.view == View::Grid && !self.attention_open, sc, &p, 0);
            #[cfg(debug_assertions)]
            crate::devtest::record("nav:overview", overview);
            if r.on_hover_text(t("Every project at once")).clicked() {
                self.actions.push(Action::SetView(if self.view == View::Grid { View::Focus } else { View::Grid }));
            }
            let automations = overview.translate(vec2(0.0, sc.nav_h + 2.0));
            let auto_running = self.running_automations_count();
            let auto_alerts = self.unreviewed_automation_alerts_count();
            let auto_keys = if auto_running > 0 { None } else { kit::keys(&Action::ToggleAutomations) };
            let auto_count = if auto_running == 0 && auto_alerts > 0 { Some(auto_alerts) } else { None };
            let r = nav_item(ui, automations, icons::CLOCK, t("Automations"), auto_count, auto_keys, self.view == View::Automations, sc, &p, auto_running);
            #[cfg(debug_assertions)]
            crate::devtest::record("nav:automations", automations);
            if r.on_hover_text(kit::tip(t("Scheduled background runs"), Action::ToggleAutomations)).clicked() {
                self.actions.push(Action::ToggleAutomations);
            }
            y = automations.bottom() + GAP;
        }

        // ----- foot: Settings only (while searching: the keys) ----------------------------------
        let bottom = full.bottom() - 10.0;
        let list_bottom = if searching {
            let hint = Rect::from_min_max(pos2(inner_l, bottom - 18.0), pos2(inner_r, bottom));
            ui.painter().text(pos2(hint.left() + 2.0, hint.center().y), Align2::LEFT_CENTER, t("↑↓ choose · ↵ open · esc clear"), egui::FontId::proportional(sc.small), p.text_faint);
            hint.top() - GAP
        } else {
            let foot = Rect::from_min_max(pos2(inner_l, bottom - sc.foot_h), pos2(inner_r, bottom));
            self.sidebar_footer(ui, foot, sc);
            foot.top() - GAP
        };

        // ----- projects ---------------------------------------------------------------------
        let list = Rect::from_min_max(pos2(full.left(), y.min(list_bottom)), pos2(full.right(), list_bottom.max(y)));
        ui.scope_builder(egui::UiBuilder::new().max_rect(list), |ui| {
            ui.set_clip_rect(list.intersect(ui.clip_rect()));
            self.project_list(ui, searching, sc)
        });
    }

    /// The search field at the top: a magnifier, what is typed (or "Search…" and ⌘K), × to
    /// empty it. While it has the keyboard ↑ ↓ choose a project, ↵ opens it, Esc empties it and
    /// lets go. Returns whether it has the keyboard.
    fn sidebar_search(&mut self, ui: &mut Ui, rect: Rect, sc: SidebarScale) -> bool {
        let p = style::pal(ui);
        let fid = egui::Id::new("project-filter");
        let typing = ui.memory(|m| m.has_focus(fid));
        #[cfg(debug_assertions)]
        crate::devtest::record("project-filter", rect);
        let found = std::mem::take(&mut self.project_filter_rows);
        let n = found.len();
        let mut sel = self.project_filter_sel.min(n.saturating_sub(1));
        let mut open = None;
        if typing && !self.overlay_open() {
            use egui::{Key, Modifiers};
            let (down, up, enter, esc) = ui.input_mut(|i| {
                (
                    i.consume_key(Modifiers::NONE, Key::ArrowDown),
                    i.consume_key(Modifiers::NONE, Key::ArrowUp),
                    i.consume_key(Modifiers::NONE, Key::Enter),
                    i.consume_key(Modifiers::NONE, Key::Escape),
                )
            });
            if down && n > 0 {
                sel = (sel + 1) % n;
                self.project_filter_reveal = true;
            }
            if up && n > 0 {
                sel = (sel + n - 1) % n;
                self.project_filter_reveal = true;
            }
            if enter && let Some(&id) = found.get(sel) {
                open = Some(id);
            }
            if esc || open.is_some() {
                self.project_filter.clear();
                sel = 0;
                ui.memory_mut(|m| m.surrender_focus(fid));
            }
        }
        let typing = ui.memory(|m| m.has_focus(fid));
        // The field: inset with the accent ring while typed into, else a quiet fill.
        let painter = ui.painter();
        if typing {
            painter.rect(rect.expand(3.0), CornerRadius::same(11), egui::Color32::TRANSPARENT, Stroke::new(3.0, style::soft(p.ring, 0.25)), StrokeKind::Inside);
            painter.rect(rect, CornerRadius::same(8), p.inset, Stroke::new(1.0, p.accent), StrokeKind::Inside);
        } else {
            painter.rect(rect, CornerRadius::same(8), p.hover, Stroke::new(1.0, p.border), StrokeKind::Inside);
        }
        painter.text(pos2(rect.left() + 10.0 + 7.0, rect.center().y), Align2::CENTER_CENTER, icons::MAGNIFYING_GLASS, style::icon_font((sc.icon - 2.0).max(12.0)), if typing { p.text_muted } else { p.text_faint });
        let text_rect = Rect::from_min_max(pos2(rect.left() + 10.0 + 14.0 + 8.0, rect.top()), pos2(rect.right() - 30.0, rect.bottom()));
        let mut text = self.project_filter.clone();
        let edit = ui
            .scope_builder(egui::UiBuilder::new().max_rect(text_rect), |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut text)
                        .id(fid)
                        .char_limit(1_024)
                        .frame(egui::Frame::NONE)
                        .font(egui::FontId::proportional(sc.body))
                        .text_color(p.text)
                        .desired_width(text_rect.width())
                        .vertical_align(egui::Align::Center)
                        .min_size(vec2(text_rect.width(), text_rect.height())),
                )
            })
            .inner;
        if edit.changed() {
            self.project_filter = text;
            sel = 0;
            self.project_filter_reveal = true;
        }
        if edit.has_focus() {
            ui.memory_mut(|m| m.set_focus_lock_filter(fid, egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, escape: true, ..Default::default() }));
        }
        if self.project_filter.is_empty() {
            let hint = ui.painter().text(pos2(text_rect.left(), rect.center().y), Align2::LEFT_CENTER, t("Search…"), egui::FontId::proportional(sc.body), p.text_faint);
            if !typing && let Some(k) = kit::keys(&Action::Palette)
                && hint.right() + kit::kbd_width(ui.painter(), k) + 12.0 <= rect.right() {
                let kw = kit::kbd_width(ui.painter(), k);
                kit::paint_kbd_text(ui.painter(), pos2(rect.right() - 6.0 - kw, rect.center().y), k, &p);
            }
        } else {
            let x = Rect::from_center_size(pos2(rect.right() - 8.0 - 9.0, rect.center().y), vec2(18.0, 18.0));
            let r = ui.interact(x, fid.with("clear"), Sense::click()).on_hover_text(t("Clear"));
            let c = if r.hovered() { p.text } else { p.text_faint };
            ui.painter().text(x.center(), Align2::CENTER_CENTER, icons::X_CIRCLE, style::icon_fill(14.0), c);
            if r.clicked() {
                self.project_filter.clear();
                sel = 0;
                ui.memory_mut(|m| m.request_focus(fid));
            }
        }
        self.project_filter_sel = sel;
        if let Some(id) = open {
            self.actions.push(Action::SelectProject(id));
        }
        ui.memory(|m| m.has_focus(fid))
    }

    /// Settings at the foot, ⌘, at its right.
    fn sidebar_footer(&mut self, ui: &mut Ui, rect: Rect, sc: SidebarScale) {
        let p = style::pal(ui);
        let label = t("Settings");
        let g = ui.painter().layout_no_wrap(label.to_string(), egui::FontId::proportional(sc.body), p.text_muted);
        let b = Rect::from_min_size(rect.min, vec2(8.0 + sc.icon + 10.0 + g.size().x + 8.0, sc.foot_h));
        let r = ui.interact(b, egui::Id::new("sidebar-settings"), Sense::click());
        #[cfg(debug_assertions)]
        crate::devtest::record("sidebar-settings", b);
        let painter = ui.painter();
        let hot = r.hovered();
        if hot {
            painter.rect_filled(b, CornerRadius::same(style::RADIUS_ROW), p.hover);
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let ink = if hot { p.text } else { p.text_muted };
        painter.text(pos2(b.left() + 8.0 + sc.icon / 2.0, b.center().y), Align2::CENTER_CENTER, icons::GEAR_SIX, style::icon_font(sc.icon), ink);
        painter.galley(pos2(b.left() + 8.0 + sc.icon + 10.0, b.center().y - g.size().y / 2.0), g, ink);
        if let Some(k) = kit::keys(&Action::Settings)
            && b.right() + painter.layout_no_wrap(k.into(), style::mono(sc.data), ink).size().x + 8.0 <= rect.right() {
            painter.text(pos2(rect.right() - 8.0, rect.center().y), Align2::RIGHT_CENTER, k, style::mono(sc.data), p.text_ghost);
        }
        if r.clicked() {
            self.actions.push(Action::Settings);
        }
    }

    /// The projects: "Projects", how many, Search and Add; then each project in its place, the
    /// selected one with its sessions and worktrees under it. While searching: what was found,
    /// the keyboard's row with ↵.
    fn project_list(&mut self, ui: &mut Ui, searching: bool, sc: SidebarScale) {
        let p = style::pal(ui);
        let dark = ui.visuals().dark_mode;
        let area = ui.max_rect();
        let total = self.projects.iter().filter(|x| !x.is_worktree()).count();
        let fid = egui::Id::new("project-filter");
        let typing = ui.memory(|m| m.has_focus(fid));

        // Header.
        let head = Rect::from_min_size(pos2(area.left() + PAD, area.top()), vec2(area.width() - 2.0 * PAD, SECTION_H));
        let g = kit::section_galley(ui.painter(), t("Projects"), p.text_faint);
        let gw = g.size().x;
        ui.painter().galley(pos2(head.left() + 8.0, head.center().y - g.size().y / 2.0), g, p.text_faint);
        if !searching {
            ui.painter().text(pos2(head.left() + 8.0 + gw + 6.0, head.center().y), Align2::LEFT_CENTER, total.to_string(), style::mono(style::DATA), p.text_ghost);
            if total > 0 {
                let add = Rect::from_center_size(pos2(head.right() - 6.0 - 11.0, head.center().y), vec2(22.0, 22.0));
                #[cfg(debug_assertions)]
                crate::devtest::record("add-project", add);
                let r = ui.scope_builder(egui::UiBuilder::new().max_rect(add), |ui| kit::icon_button_ex(ui, icons::PLUS, &kit::tip(t("Add Project…"), Action::AddProject), false, 22.0)).inner;
                if r.clicked() {
                    self.actions.push(Action::AddProject);
                }
            }
        }
        let list = Rect::from_min_max(pos2(area.left(), head.bottom() + 2.0), area.max);
        if total == 0 {
            self.no_projects_card(ui, Rect::from_min_size(pos2(area.left() + PAD, list.top() + 2.0), vec2(area.width() - 2.0 * PAD, 150.0)));
            self.project_filter_rows.clear();
            return;
        }

        // The lines: while searching, flat best-match results; otherwise grouped with Active
        // projects at the top and Idle projects below. While the pointer is over the list
        // nothing moves between groups so rows never jump under the cursor.
        let query = self.project_filter.trim().to_string();
        let filtering = !query.is_empty();
        let hold = ui.rect_contains_pointer(list) || typing;
        let active_ids = self.sidebar_active(hold);
        let now = std::time::Instant::now();
        let in_focus = !filtering && self.view == View::Focus && !self.attention_open;
        let mut lines: Vec<Line> = Vec::new();
        let mut counts = (0usize, 0usize);
        let mut summary = [0usize; 4];
        if filtering {
            let matches = self.project_matches();
            for (pos, &(i, dim)) in matches.iter().enumerate() {
                let pr = &self.projects[i];
                let marks = if dim { Vec::new() } else { super::palette::matched(&query, &pr.name) };
                if pr.is_worktree() {
                    let wt_active = self.project_activity(pr.id, now) == super::grid::Activity::Active;
                    let last = matches.get(pos + 1).is_none_or(|&(j, _)| self.projects[j].parent != pr.parent);
                    lines.push(Line::Worktree {
                        idx: i,
                        marks,
                        path: TreePath::default().child(last),
                        session_count: 0,
                        children_expanded: false,
                        is_active: wt_active,
                    });
                } else {
                    lines.push(Line::Project {
                        idx: i,
                        marks,
                        dim,
                        is_active: active_ids.contains(&pr.id),
                        expandable: false,
                        parent_of_selected: false,
                    });
                }
            }
        } else {
            let active_root = self.active.and_then(|id| self.root_project(id)).map(|x| x.id);
            let roots: Vec<usize> = self
                .projects
                .iter()
                .enumerate()
                .filter(|(_, x)| !x.is_worktree() || x.parent.and_then(|id| self.project(id)).is_none())
                .map(|(i, _)| i)
                .collect();
            let (active_roots, idle_roots): (Vec<usize>, Vec<usize>) =
                roots.into_iter().partition(|&i| active_ids.contains(&self.projects[i].id));
            self.sidebar_order = active_roots
                .iter()
                .chain(idle_roots.iter())
                .map(|&i| self.projects[i].id)
                .collect();
            counts = (active_roots.len(), idle_roots.len());
            if !active_roots.is_empty() {
                summary = self.group_summary(&active_ids);
            }
            let is_live_pane = |pane_id: tc_core::PaneId| -> bool {
                self.panes.get(&pane_id).is_some_and(|x| {
                    x.tracker.agent.is_some()
                        || x.branch.is_some()
                        || self.team.link(pane_id).is_some()
                        || self.team.children(pane_id).next().is_some()
                        || x.last_agent.is_some()
                        || x.resume.is_some()
                        || shows_status(x.tracker.status)
                        || matches!(x.tracker.fg, tc_core::status::Foreground::Program { .. })
                })
            };
            let collect_panes = |pr: &crate::project::Project| -> Vec<(usize, tc_core::PaneId, bool)> {
                let mut rows = Vec::new();
                for (k, tab) in pr.tabs.iter().enumerate() {
                    let tab_panes: Vec<tc_core::PaneId> = tab
                        .layout
                        .panes()
                        .into_iter()
                        .filter(|id| !self.browsers.contains_key(id))
                        .collect();
                    for (p_idx, pane_id) in tab_panes.into_iter().enumerate() {
                        rows.push((k, pane_id, p_idx == 0));
                    }
                }
                rows
            };
            let push_project = |lines: &mut Vec<Line>, i: usize, is_active: bool| {
                let pr = &self.projects[i];
                let root_selected = self.active == Some(pr.id);
                let in_subtree = active_root == Some(pr.id);
                // Expand ALL Active projects (so every running agent across every active project
                // or worktree is listed immediately), plus the currently selected subtree even when Idle.
                let want_expand = is_active || in_subtree;
                let parent_of_selected = in_focus && in_subtree && !root_selected;
                let wts: Vec<usize> = if want_expand {
                    self.projects
                        .iter()
                        .enumerate()
                        .filter(|(_, x)| x.parent == Some(pr.id))
                        .map(|(j, _)| j)
                        .collect()
                } else {
                    Vec::new()
                };
                let mut rows = if want_expand { collect_panes(pr) } else { Vec::new() };
                // When root itself isn't selected (either a worktree of this project is focused,
                // or another project is focused while this one is Active), list only root's live
                // / agent panes — hiding idle `zsh` noise above its worktrees.
                if want_expand && !root_selected {
                    let agent_rows: Vec<(usize, tc_core::PaneId, bool)> =
                        rows.iter().copied().filter(|(_, pane_id, _)| is_live_pane(*pane_id)).collect();
                    if !agent_rows.is_empty() {
                        rows = agent_rows;
                    } else if !wts.is_empty() {
                        rows.clear();
                    } else {
                        rows.truncate(1);
                    }
                }
                let expandable = want_expand && (!rows.is_empty() || !wts.is_empty());
                lines.push(Line::Project {
                    idx: i,
                    marks: Vec::new(),
                    dim: false,
                    is_active,
                    expandable,
                    parent_of_selected,
                });
                if !expandable || pr.folded {
                    return;
                }
                let project_path = TreePath::default();
                let worktree_count = wts.len();
                self.session_lines(lines, pr.id, rows, &project_path, worktree_count > 0);
                for (pos, j) in wts.into_iter().enumerate() {
                    let wt = &self.projects[j];
                    let wt_selected = self.active == Some(wt.id);
                    let wt_all_rows = collect_panes(wt);
                    let path = project_path.child(pos + 1 == worktree_count);
                    // Count all panes, including hidden shells and browser tabs. A shared
                    // checkout needs its own row even if only one session is active.
                    if let [(tab, pane, first_in_tab)] = wt_all_rows.as_slice()
                        && self.team.link(*pane).is_some() && !wt.missing && wt.worktree.is_some()
                        && wt.panes().len() == 1 && wt.panel.pages.is_empty()
                    {
                        lines.push(Line::Session {
                            project: wt.id, tab: *tab, pane: *pane, first_in_tab: *first_in_tab,
                            path, expandable: false, single_worker: true,
                        });
                        continue;
                    }
                    let wt_live_rows: Vec<(usize, tc_core::PaneId, bool)> =
                        wt_all_rows.iter().copied().filter(|(_, pid, _)| is_live_pane(*pid)).collect();
                    let wt_active = !wt_live_rows.is_empty()
                        || self.project_activity(wt.id, now) == super::grid::Activity::Active;
                    let wt_rows = if wt_selected {
                        wt_all_rows
                    } else if wt_active {
                        wt_live_rows
                    } else {
                        Vec::new()
                    };
                    let session_count = wt_rows.len();
                    let children_expanded = session_count > 0 && !wt.folded;
                    lines.push(Line::Worktree {
                        idx: j,
                        marks: Vec::new(),
                        path: path.clone(),
                        session_count,
                        children_expanded,
                        is_active: wt_active,
                    });
                    if children_expanded {
                        self.session_lines(lines, wt.id, wt_rows, &path, false);
                    }
                }
            };
            if !active_roots.is_empty() {
                lines.push(Line::Group(true));
                if !self.sidebar_folded.contains("active") {
                    for i in active_roots {
                        push_project(&mut lines, i, true);
                    }
                }
            }
            if !idle_roots.is_empty() {
                lines.push(Line::Group(false));
                if !self.sidebar_folded.contains("idle") {
                    for i in idle_roots {
                        push_project(&mut lines, i, false);
                    }
                }
            }
        }
        if filtering && lines.is_empty() {
            ui.painter().text(pos2(list.left() + PAD + 8.0, list.top() + 14.0), Align2::LEFT_CENTER, t("No matching projects."), egui::FontId::proportional(style::SMALL), p.text_faint);
            self.project_filter_rows.clear();
            return;
        }
        let sel = self.project_filter_sel;
        let reveal = std::mem::take(&mut self.project_filter_reveal);
        let top_indices: std::collections::HashMap<tc_core::ProjectId, usize> = self.top_order().into_iter().enumerate().map(|(idx, pid)| (pid, idx)).collect();
        let mut order = Vec::new();
        let mut pick: Option<Action> = None;
        let mut toggle_group: Option<&'static str> = None;
        let mut toggle_session = None;
        let mut toggle_project = None;
        ui.scope_builder(egui::UiBuilder::new().max_rect(list.shrink2(vec2(PAD, 0.0))), |ui| {
            egui::ScrollArea::vertical()
                .id_salt(if filtering { "project-list-found" } else { "project-list" })
                .auto_shrink([false, false])
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let mut found = 0usize;
                    let mut groups_seen = 0usize;
                    let cols = Columns::new(ui.available_width(), sc);
                    for line in &lines {
                        match line {
                            Line::Group(is_active) => {
                                if groups_seen > 0 {
                                    let (sep_r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 9.0), Sense::hover());
                                    if ui.is_rect_visible(sep_r) {
                                        ui.painter().hline(
                                            (sep_r.left() + 6.0)..=(sep_r.right() - 6.0),
                                            sep_r.center().y,
                                            Stroke::new(1.0, p.border),
                                        );
                                    }
                                }
                                groups_seen += 1;
                                let key = if *is_active { "active" } else { "idle" };
                                let folded = self.sidebar_folded.contains(key);
                                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), sc.group_h), Sense::click());
                                if ui.is_rect_visible(rect) {
                                    #[cfg(debug_assertions)]
                                    crate::devtest::record(format!("sidebar-group:{key}"), rect.intersect(ui.clip_rect()));
                                    let (label, count) = if *is_active { (t("Active"), counts.0) } else { (t("Idle"), counts.1) };
                                    let group_sum: &[(Status, usize)] = if *is_active {
                                        &[(Status::Running, summary[0]), (Status::NeedsInput, summary[3]), (Status::Done, summary[1]), (Status::Failed(1), summary[2])]
                                    } else {
                                        &[]
                                    };
                                    paint_group_head(ui, rect, label, count, folded, resp.hovered(), *is_active, group_sum, dark, sc, &p);
                                }
                                let resp = if *is_active {
                                    resp.on_hover_text(t("Only projects where something runs or waits, or an agent can be resumed"))
                                } else {
                                    resp
                                };
                                if resp.clicked() {
                                    toggle_group = Some(key);
                                }
                            }
                            Line::Project { idx, marks, dim, is_active, expandable, parent_of_selected } => {
                                let pr = &self.projects[*idx];
                                let id = pr.id;
                                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), sc.project_h), Sense::click());
                                let chosen = typing && !dim && found == sel;
                                if !dim {
                                    found += 1;
                                    order.push(id);
                                }
                                if chosen && reveal {
                                    ui.scroll_to_rect(rect, None);
                                }
                                if !ui.is_rect_visible(rect) {
                                    continue;
                                }
                                #[cfg(debug_assertions)]
                                crate::devtest::record(format!("project:{}", pr.name), rect.intersect(ui.clip_rect()));
                                let selected = in_focus && self.active == Some(id);
                                let row = self.project_row(pr, &p);
                                let mut fold_clicked = false;
                                if *expandable {
                                    let fold = Rect::from_min_size(rect.min, vec2(cols.slot, rect.height()));
                                    if !pr.folded {
                                        ui.painter().vline(cols.project_rail(rect), (rect.center().y+9.0)..=(rect.bottom()+1.0),
                                            Stroke::new(1.0, p.border_strong));
                                    }
                                    let hit = fold_button(ui, fold, ui.id().with(("project-fold", id)), !pr.folded,
                                        pr.folded && (selected || *parent_of_selected), &p);
                                    #[cfg(debug_assertions)]
                                    crate::devtest::record(format!("project-fold:{id}"), fold);
                                    fold_clicked = hit.clicked();
                                }
                                paint_project_row(
                                    ui,
                                    cols.root(rect),
                                    &row,
                                    marks,
                                    selected,
                                    *parent_of_selected,
                                    *expandable && !pr.folded,
                                    resp.hovered() || chosen,
                                    *is_active,
                                    *dim,
                                    chosen,
                                    dark,
                                    sc,
                                    &p,
                                );
                                if fold_clicked {
                                    toggle_project = Some(id);
                                } else if resp.clicked() {
                                    pick = Some(Action::SelectProject(id));
                                }
                                let index = top_indices.get(&id).copied().unwrap_or(usize::MAX);
                                let resp = resp.on_hover_ui(|ui| self.project_tooltip(ui, id, index));
                                resp.context_menu(|ui| self.project_menu(ui, id));
                            }
                            Line::Worktree { idx, marks, path, session_count, children_expanded, is_active } => {
                                let pr = &self.projects[*idx];
                                let id = pr.id;
                                let height = sc.session_h + 4.0;
                                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
                                let chosen = typing && found == sel;
                                found += 1;
                                order.push(id);
                                if chosen && reveal {
                                    ui.scroll_to_rect(rect, None);
                                }
                                if !ui.is_rect_visible(rect) {
                                    continue;
                                }
                                #[cfg(debug_assertions)]
                                crate::devtest::record(format!("project:{}", pr.name), rect.intersect(ui.clip_rect()));
                                let body = cols.guides(ui, rect, path, &p);
                                let caret_clicked = if *session_count > 0 {
                                    let fold = Rect::from_min_max(pos2(body.left()-cols.slot, body.top()), body.left_bottom());
                                    #[cfg(debug_assertions)]
                                    crate::devtest::record(format!("wt-fold:{}", pr.name), fold);
                                    fold_button(ui, fold, ui.id().with(("wt-fold", id)), *children_expanded, false, &p).clicked()
                                } else { false };
                                let row_hovered = resp.hovered() || chosen;
                                let selected = in_focus && self.active == Some(id);
                                let st = self.project_status(pr).map(|(s, _)| s).filter(|s| shows_status(*s));
                                let asks = pr
                                    .panes()
                                    .iter()
                                    .filter_map(|pid| self.panes.get(pid))
                                    .filter(|pane| pane.tracker.status == Status::NeedsInput)
                                    .count();
                                let (branch, changed, ahead, merged) = pr
                                    .git
                                    .as_ref()
                                    .map_or((String::new(), 0, 0, false), |g| (g.branch.clone(), g.changed, g.ahead, g.merged));
                                let info = WorktreeRowInfo {
                                    name: &pr.name,
                                    branch: &branch,
                                    branch_prefix: &self.settings.worktrees.prefix,
                                    marks,
                                    status: st,
                                    asks,
                                    changed,
                                    ahead,
                                    merged,
                                    missing: pr.missing,
                                    selected,
                                    hovered: row_hovered,
                                    is_active: *is_active,
                                    session_count: *session_count,
                                    children_expanded: *children_expanded,
                                };
                                paint_worktree_row(ui, body, cols, &info, dark, sc, &p);
                                if caret_clicked {
                                    toggle_project = Some(id);
                                } else if resp.clicked() {
                                    pick = Some(Action::SelectProject(id));
                                }
                                let resp = resp.on_hover_ui(|ui| self.worktree_tooltip(ui, id, true));
                                resp.context_menu(|ui| self.worktree_menu(ui, id));
                            }
                            Line::Session { project, tab, pane, first_in_tab, path, expandable, single_worker } => {
                                let _ = first_in_tab;
                                let terminal = self.session_role(*pane) == Role::Terminal;
                                let detail = !self.settings.compact_sessions && !terminal;
                                let row_h = if detail { (sc.session_h + sc.data).max(32.0) } else if terminal { sc.session_h } else { sc.session_h + 2.0 };
                                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), row_h), Sense::click());
                                if !ui.is_rect_visible(rect) {
                                    continue;
                                }
                                #[cfg(debug_assertions)]
                                {
                                    let vis = rect.intersect(ui.clip_rect());
                                    if *first_in_tab {
                                        crate::devtest::record(format!("session:{project}:{tab}"), vis);
                                    }
                                    crate::devtest::record(format!("session-pane:{pane}"), vis);
                                }
                                let Some(mut s) = self.session_row(*project, *tab, *pane) else { continue };
                                if *single_worker && let Some(wt) = self.project(*project) {
                                    s.checkout = Some(CheckoutMark::from_git(wt.git.as_deref()));
                                    #[cfg(debug_assertions)]
                                    {
                                        crate::devtest::record(format!("project:{}", wt.name), rect);
                                        crate::devtest::record(format!("worker-row:{pane}"), rect);
                                    }
                                }
                                let parent = self.session_parent(*pane).or_else(|| {
                                    self.team.link(*pane).map(|link| link.parent).filter(|id| self.panes.contains_key(id))
                                });
                                let body = cols.guides(ui, rect, path, &p);
                                paint_session_row(ui, body, &s, resp.hovered(), detail, cols, &p);
                                let mut fold_clicked = false;
                                if *expandable {
                                    let fold = Rect::from_center_size(body.left_center()-vec2(cols.slot/2.0,0.0), vec2(cols.slot,24.0));
                                    let folded = self.sidebar_folded.contains(&format!("session:{pane}"));
                                    let contains_active = folded && self.session_ancestor_of_current(*pane);
                                    let hit = fold_button(ui, fold, ui.id().with(("session-fold", pane)), !folded, contains_active, &p);
                                    #[cfg(debug_assertions)]
                                    crate::devtest::record(format!("session-fold:{pane}"), fold);
                                    fold_clicked = hit.clicked();
                                }
                                let resp = resp.on_hover_ui(|ui| {
                                    ui.label(&s.title);
                                    ui.colored_label(s.role.color(&p), s.role.label());
                                    if s.compact_notice.is_some() { ui.label(&s.meta); }
                                    if let Some(status) = s.status { ui.label(super::status::text(status)); }
                                    if let Some(source) = parent {
                                        ui.label(tf("From {}", &[&self.session_name(source)]));
                                    } else if s.role == Role::Branch {
                                        ui.label(t("Source session closed"));
                                    }
                                    if self.team.link(*pane).is_none() && let Some(acct) = &s.account { ui.label(acct); }
                                    if let Some(link) = self.team.link(*pane) {
                                        let account = self.panes.get(pane).and_then(|p| p.active_profile.as_deref());
                                        let provider = self.panes.get(pane).filter(|_| link.provider == tc_core::agent::AgentKind::Custom)
                                            .and_then(|p| p.preset.as_deref()).unwrap_or(link.provider.label());
                                        ui.label(account.map_or_else(|| provider.into(), |a| format!("{provider} / {a}")));
                                        let model = link.model.as_deref().unwrap_or(t("Preset default"));
                                        let requested = link.effort.as_deref().map_or_else(|| model.to_string(), |e| format!("{model} / {e}"));
                                        ui.label(tf("Requested: {}", &[&requested]));
                                        if let Some(actual) = self.team.observed_model(*pane) {
                                            let ink = if self.team.model_mismatch(*pane) { p.warn } else { p.text };
                                            ui.colored_label(ink, tf("Reported by CLI: {}", &[actual]));
                                        }
                                    }
                                    if *single_worker {
                                        ui.separator();
                                        self.worktree_tooltip(ui, *project, false);
                                    }
                                });
                                if fold_clicked {
                                    toggle_session = Some(*pane);
                                } else if resp.clicked() {
                                    pick = Some(Action::FocusPane(*pane));
                                }
                                resp.context_menu(|ui| {
                                    kit::menu_body(ui);
                                    ui.set_width(250.0);
                                    if s.role == Role::Session && self.chats.contains_key(pane) {
                                        let available = self.can_branch_chat(*pane);
                                        let branch = ui.add_enabled_ui(available, |ui| {
                                            kit::menu_item(ui, Some(icons::GIT_BRANCH), t("New branch session"), None, false)
                                        }).inner;
                                        #[cfg(debug_assertions)]
                                        crate::devtest::record("session-new-branch", branch.rect);
                                        if !available {
                                            let reason = match self.chats[pane].turn_state {
                                                tc_chat::TurnState::Connecting => t("Waiting for the agent to connect."),
                                                tc_chat::TurnState::Idle => t("Send a message to start this session."),
                                                tc_chat::TurnState::WaitingApproval => t("Resolve the pending approval first."),
                                                tc_chat::TurnState::WaitingQuestion => t("Answer the pending question first."),
                                                tc_chat::TurnState::Running => t("Available when this turn finishes."),
                                            };
                                            ui.horizontal_top(|ui| {
                                                ui.add_space(32.0);
                                                ui.add(egui::Label::new(egui::RichText::new(reason).size(12.0).color(p.text_muted)).wrap());
                                            });
                                            ui.add_space(5.0);
                                            #[cfg(debug_assertions)]
                                            crate::devtest::record("session-branch-unavailable", branch.rect);
                                        }
                                        if available && branch.clicked() {
                                            pick = Some(Action::ChatBranch(*pane));
                                            ui.close();
                                        }
                                    }
                                    if let Some(parent) = parent
                                        && kit::menu_item(ui, Some(icons::ARROW_LEFT), if s.role == Role::Branch { t("Go to source session") } else { t("Go to parent session") }, None, false).clicked()
                                    {
                                        pick = Some(Action::FocusPane(parent));
                                        ui.close();
                                    }
                                    // Keep controls for older, tabbed terminal workers.
                                    if let Some(link) = self.team.link(*pane)
                                        && self.team.read_only(*pane) && let Some(child) = self.panes.get(pane)
                                    {
                                        let question = self.team.message_question(*pane).map(|(key, _)| key.to_owned());
                                        let label = if question.is_some() { t("Answer question") } else { t("Send task") };
                                        if (question.is_some() || self.team.can_assign(child))
                                            && kit::menu_item(ui, Some(icons::ARROW_RIGHT), label, None, false).clicked()
                                        {
                                            self.dialog = Some(Dialog::WorkerMessage {
                                                parent: link.parent, child: *pane, generation: child.generation, question,
                                                text: String::new(), error: String::new(),
                                            });
                                            ui.close();
                                        }
                                    }
                                    if s.role == Role::Child && kit::menu_item(ui, Some(icons::X), t("Close child session"), None, false).clicked() {
                                        self.dialog = Some(Dialog::ConfirmClosePane(*pane, s.title.clone()));
                                        ui.close();
                                    }
                                    if *single_worker {
                                        kit::menu_sep(ui);
                                        self.worktree_menu(ui, *project);
                                    }
                                });
                            }
                        }
                    }
                });
        });
        self.project_filter_rows = order;
        if let Some(key) = toggle_group {
            if !self.sidebar_folded.remove(key) {
                self.sidebar_folded.insert(key.to_string());
            }
            self.mark_dirty();
        }
        if let Some(id) = toggle_session {
            let key = format!("session:{id}");
            if !self.sidebar_folded.remove(&key) { self.sidebar_folded.insert(key); }
            self.mark_dirty();
        }
        if let Some(id) = toggle_project {
            if let Some(pr) = self.project_mut(id) {
                pr.folded = !pr.folded;
            }
            self.mark_dirty();
        }
        if let Some(a) = pick {
            if self.attention_open {
                self.attention_open = false;
            }
            self.actions.push(a);
        }
    }

    /// Root projects currently under the sidebar's Active group: something runs, waits, or can be
    /// resumed in them or their worktrees now (the Grid's rule), or did less than `active_linger`
    /// ago. Companion also refreshes this when the desktop sidebar is hidden.
    pub(crate) fn refresh_active_projects(&mut self) {
        use super::grid::Activity;
        let now = std::time::Instant::now();
        let linger = active_linger();
        let mut wake: Option<std::time::Duration> = None;
        for k in 0..self.projects.len() {
            let pr = &self.projects[k];
            let top = pr.parent.filter(|x| self.project(*x).is_some()).unwrap_or(pr.id);
            match self.project_activity(pr.id, now) {
                Activity::Active => {
                    self.sidebar_active_until.insert(top, now + linger);
                }
                Activity::Soon(d) => wake = Some(wake.map_or(d, |w| w.min(d))),
                Activity::Idle => {}
            }
        }
        let projects = &self.projects;
        self.sidebar_active_until
            .retain(|id, until| *until > now && projects.iter().any(|p| p.id == *id && !p.is_worktree()));
        if let Some(d) = self.sidebar_active_until.values().map(|u| *u - now).min() {
            wake = Some(wake.map_or(d, |w| w.min(d)));
        }
        if let Some(d) = wake {
            self.ctx.request_repaint_after(d);
        }
    }

    // Freeze grouping during pointing and search only on the desktop.
    fn sidebar_active(&mut self, hold: bool) -> std::collections::HashSet<tc_core::ProjectId> {
        self.refresh_active_projects();
        let live: std::collections::HashSet<tc_core::ProjectId> = self.sidebar_active_until.keys().copied().collect();
        if hold {
            self.sidebar_hold.get_or_insert(live).clone()
        } else {
            self.sidebar_hold = None;
            live
        }
    }

    /// How many Active projects are, at their most pressing: running, done, failed, waiting
    /// for the user (in that order). Quiet/lingering projects contribute nothing.
    fn group_summary(&self, ids: &std::collections::HashSet<tc_core::ProjectId>) -> [usize; 4] {
        let mut out = [0; 4];
        for &id in ids {
            let mut rank: Option<usize> = None;
            for pid in std::iter::once(id).chain(self.worktrees_of(id)) {
                let Some(pr) = self.project(pid) else { continue };
                for pane in pr.panes().iter().filter_map(|x| self.panes.get(x)) {
                    let cand = match pane.tracker.status {
                        Status::NeedsInput => Some(3),
                        Status::Failed(_) if pane.tracker.wants_attention() => Some(2),
                        Status::Done | Status::CommandDone if pane.tracker.wants_attention() => Some(1),
                        Status::Running => Some(0),
                        _ => None,
                    };
                    if let Some(r) = cand {
                        rank = Some(rank.map_or(r, |cur| cur.max(r)));
                    }
                }
            }
            if let Some(r) = rank {
                out[r] += 1;
            }
        }
        out
    }

    /// A pane inside a project's tab as a sidebar session row: who works there, its title/task,
    /// how long it has been at it (or the port its server listens on), and its own live status.
    pub(crate) fn session_row(&self, project: tc_core::ProjectId, k: usize, pane_id: tc_core::PaneId) -> Option<SessionRow> {
        let pr = self.project(project)?;
        let tab = pr.tabs.get(k)?;
        let pane = self.panes.get(&pane_id);
        let single_in_tab = tab
            .layout
            .panes()
            .into_iter()
            .filter(|id| !self.browsers.contains_key(id))
            .count()
            == 1;
        let pane_title = |p: &crate::pane::Pane| -> String {
            if p.mode == tc_core::model::PaneMode::Chat {
                return self.leaf_label(pane_id);
            }
            if p.title.is_none()
                && p.tracker.agent.is_none()
                && !matches!(p.tracker.fg, tc_core::status::Foreground::Program { .. })
                && let Some(a) = p.resume.as_ref().map(|(a, _)| *a).or(p.last_agent)
            {
                return a.label().to_string();
            }
            p.name()
        };
        let title = if single_in_tab {
            tab.title
                .clone()
                .unwrap_or_else(|| pane.map(pane_title).unwrap_or_else(|| self.leaf_label(pane_id)))
        } else {
            pane.map(pane_title).unwrap_or_else(|| self.leaf_label(pane_id))
        };
        let link = self.team.link(pane_id);
        let mut status = pane.map(|x| x.tracker.status).filter(|s| shows_status(*s));
        let state = self.team.state(pane_id);
        let limited = state == Some("rate_limited")
            || pane.is_some_and(|p| p.rate_limit.as_ref().is_some_and(|b| b.auto_switched_to.is_none()));
        if let Some(state) = state {
            status = match state {
                "blocked" | "needs_input" | "rate_limited" | "asking_parent" | "unreported" => Some(Status::NeedsInput),
                "failed" => Some(Status::Failed(1)),
                "done" => Some(Status::Done),
                "working" | "starting" | "verifying" => Some(Status::Running),
                _ => status,
            };
        }
        let server = pane.and_then(|p| p.live_servers().min_by_key(|s| s.port).map(|s| s.url.as_str()));
        let n = self.team.children(pane_id).filter(|&id| !self.team.inline(id)).count();
        let manual = link.is_some() && !self.team.read_only(pane_id);
        // Keep the full notice in Detail and the tooltip, even on a narrow sidebar.
        let notice = match state {
            _ if limited => Some((t("Limit"), t("Limit"))),
            Some(phase @ ("blocked" | "verifying" | "paused" | "queued" | "retrying" | "interrupted" | "budget")) => {
                let label = super::session_tree::worker_status(phase);
                Some((label, label))
            }
            Some("unreported") => Some((t("No report"), t("No report"))),
            Some("asking_parent") => Some((t("Asking parent"), t("Asking"))),
            _ if self.team.model_mismatch(pane_id) => {
                status = Some(Status::NeedsInput);
                Some((t("Model mismatch"), t("Mismatch")))
            }
            _ if manual => Some((t("Manual"), t("Manual"))),
            _ => None,
        };
        let meta = match (server, pane) {
            _ if let Some((full, _)) = notice => full.into(),
            _ if n > 0 => crate::i18n::count(n, t("1 agent"), t("{} agents")),
            _ if let Some(l) = link => {
                let name = self.team.observed_model(pane_id).or(l.model.as_deref()).unwrap_or(l.provider.label());
                let short = name.strip_prefix("gemini-").or_else(|| name.strip_prefix("claude-")).unwrap_or(name);
                l.effort.as_deref().map_or_else(|| short.into(), |e| format!("{short} {e}"))
            }
            (Some(url), _) => super::focus::server_label(url).rsplit_once(':').map_or_else(|| super::focus::server_label(url).to_string(), |(_, port)| format!(":{port}")),
            (None, Some(x)) if let Some(id) = self.distinct_account(x) => id.to_string(),
            (None, Some(x)) if x.tracker.agent.is_some() && !matches!(x.tracker.status, Status::Idle | Status::Unknown | Status::Ended) => short_age(x.tracker.since.elapsed().as_secs()),
            _ => String::new(),
        };
        Some(SessionRow {
            title,
            role: self.session_role(pane_id),
            checkout: None,
            account: pane.and_then(|p| p.active_profile.clone()),
            limited,
            manual,
            compact_notice: notice.map(|(_, short)| short),
            agent: self.pane_avatar(pane_id),
            meta,
            status,
            on: self.view == View::Focus && self.active == Some(project) && pr.active_tab == k && tab.focused == pane_id && !self.attention_open,
        })
    }

    pub(super) fn distinct_account<'a>(&self, pane: &'a crate::pane::Pane) -> Option<&'a str> {
        let id = pane.active_profile.as_deref()?;
        let agent = pane.tracker.agent.or(pane.last_agent)?;
        self.settings.profiles.iter().any(|p| p.agent == agent && p.id != id).then_some(id)
    }

    /// No projects yet: a dashed card with Add project.
    fn no_projects_card(&mut self, ui: &mut Ui, rect: Rect) {
        let p = style::pal(ui);
        let painter = ui.painter();
        kit::dashed_rect(painter, rect, 10.0, p.border_strong);
        let cx = rect.center().x;
        let mut y = rect.top() + 24.0;
        painter.text(pos2(cx, y + 10.0), Align2::CENTER_CENTER, icons::FOLDER_SIMPLE_PLUS, style::icon_font(20.0), p.text_faint);
        y += 20.0 + 8.0;
        painter.text(pos2(cx, y + 9.0), Align2::CENTER_CENTER, t("No projects yet"), style::medium(style::BODY), p.text);
        y += 18.0 + 8.0;
        let mut job = egui::text::LayoutJob::simple(t("Drop a folder here, or add one.").to_string(), egui::FontId::proportional(style::SMALL), p.text_muted, 180.0);
        job.halign = egui::Align::Center;
        let g = painter.layout_job(job);
        let gh = g.size().y;
        painter.galley(pos2(cx, y), g, p.text_muted);
        y += gh + 8.0;
        let keys = kit::keys(&Action::AddProject);
        let w = kit::button_width(ui, None, t("Add project"), keys, true);
        let b = Rect::from_min_size(pos2(cx - w / 2.0, y), vec2(w, kit::BUTTON_S));
        let r = ui.scope_builder(egui::UiBuilder::new().max_rect(b), |ui| kit::button_keys(ui, kit::Kind::Secondary, None, t("Add project"), keys, true)).inner;
        #[cfg(debug_assertions)]
        crate::devtest::record("add-project-card", r.rect);
        if r.clicked() {
            self.actions.push(Action::AddProject);
        }
    }

    /// The rows of the project list (indexes into `projects`, and whether a row is only there
    /// for a worktree found under it, dimmed). While the search is empty: every project, each
    /// followed by its worktrees unless they are folded away. While it holds letters: the
    /// projects whose name (or a worktree's) holds them in order, best first, each followed by
    /// its worktrees found.
    fn project_matches(&self) -> Vec<(usize, bool)> {
        let query = self.project_filter.trim();
        let top = |p: &crate::project::Project| p.parent.is_none_or(|x| self.project(x).is_none());
        if query.is_empty() {
            return self
                .projects
                .iter()
                .enumerate()
                .filter(|(_, p)| top(p) || !p.parent.and_then(|x| self.project(x)).is_some_and(|x| x.folded))
                .map(|(i, _)| (i, false))
                .collect();
        }
        let score = |i: usize| super::palette::score(query, &self.projects[i].name);
        let kids = |id: tc_core::ProjectId| self.projects.iter().enumerate().filter(move |(_, k)| k.parent == Some(id)).map(|(k, _)| k);
        let mut groups: Vec<(usize, i32, bool)> = Vec::new();
        for (i, pr) in self.projects.iter().enumerate().filter(|(_, p)| top(p)) {
            let own = score(i);
            let best = own.into_iter().chain(kids(pr.id).filter_map(score)).max();
            if let Some(b) = best {
                groups.push((i, b, own.is_some()));
            }
        }
        groups.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        let mut out = Vec::new();
        for (i, _, own) in groups {
            out.push((i, !own));
            out.extend(kids(self.projects[i].id).filter(|k| score(*k).is_some()).map(|k| (k, false)));
        }
        out
    }

    /// A project's tooltip: where it is and what kind, its branch, and each pane's status with
    /// where that came from.
    fn project_tooltip(&self, ui: &mut Ui, id: u64, index: usize) {
        let p = style::pal(ui);
        let Some(pr) = self.project(id) else { return };
        ui.set_max_width(320.0);
        ui.spacing_mut().item_spacing.y = 4.0;
        ui.label(egui::RichText::new(&pr.name).font(style::semibold(12.5)).color(p.text));
        let mut place = crate::paths::contract_tilde(&pr.path);
        if !pr.kind.label().is_empty() {
            place = format!("{place} · {}", pr.kind.label());
        }
        ui.label(egui::RichText::new(place).size(style::SMALL).color(p.text_muted));
        if let Some(g) = &pr.git {
            ui.label(egui::RichText::new(format!("{} {}", icons::GIT_BRANCH, branch_text(g))).size(style::SMALL).color(p.text));
        }
        for pane in pr.panes().iter().filter_map(|x| self.panes.get(x)) {
            let s = pane.tracker.status;
            let quiet = matches!(s, Status::Idle | Status::Unknown | Status::Ended);
            let (icon, c) = if quiet { (icons::TERMINAL, p.text_faint) } else { (status::icon(s), status::color(s, &p)) };
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(egui::RichText::new(icon).font(style::icon_font(12.0)).color(c));
                ui.label(egui::RichText::new(format!("{} · {}", pane.label(), status::text(s))).size(style::SMALL).color(p.text));
            });
            if pane.tracker.source != tc_core::status::Source::None && !quiet {
                ui.label(
                    egui::RichText::new(crate::i18n::tf("from {}, {} ago", &[&status::source(pane.tracker.source), &status::age(pane.tracker.since)]))
                        .size(style::SMALL)
                        .color(p.text_faint),
                );
            }
        }
        let asleep = pr.panes().iter().all(|x| self.panes.get(x).is_none_or(crate::pane::Pane::dormant));
        if asleep {
            ui.label(egui::RichText::new(t("Shell not started yet (starts when the project is shown)")).size(style::SMALL).color(p.text_faint));
        }
        let keys = kit::keys(&Action::SelectProjectIndex(index)).map(|k| format!("{k} · ")).unwrap_or_default();
        ui.label(egui::RichText::new(format!("{keys}{}", t("Right-click for more"))).size(style::SMALL).color(p.text_faint));
    }

    /// A worktree's tooltip: full branch (since the row deduplicates `tc/<name>`), base branch,
    /// path, ahead/changed/merged state, and each pane's status.
    fn worktree_tooltip(&self, ui: &mut Ui, id: u64, list_sessions: bool) {
        let p = style::pal(ui);
        let Some(pr) = self.project(id) else { return };
        ui.set_max_width(320.0);
        ui.spacing_mut().item_spacing.y = 4.0;
        ui.label(egui::RichText::new(&pr.name).font(style::semibold(12.5)).color(p.text));
        ui.label(egui::RichText::new(crate::paths::contract_tilde(&pr.path)).size(style::SMALL).color(p.text_muted));
        if pr.missing {
            ui.label(egui::RichText::new(t("Folder not found")).size(style::SMALL).color(p.err));
        } else if let Some(g) = &pr.git {
            let mut line = format!("{} {}", icons::GIT_BRANCH, branch_text(g));
            if let Some(wt) = &pr.worktree
                && !wt.base.is_empty()
            {
                line = format!("{line} · {}", tf("from {}", &[&wt.base]));
            }
            if g.merged {
                line = format!("{line} · {}", t("Merged"));
            } else if g.ahead > 0 {
                line = format!("{line} · ↑{}", g.ahead);
            }
            ui.label(egui::RichText::new(line).size(style::SMALL).color(p.text));
        }
        if !list_sessions { return; }
        for pane in pr.panes().iter().filter_map(|x| self.panes.get(x)) {
            let s = pane.tracker.status;
            let quiet = matches!(s, Status::Idle | Status::Unknown | Status::Ended);
            let (icon, c) = if quiet { (icons::TERMINAL, p.text_faint) } else { (status::icon(s), status::color(s, &p)) };
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(egui::RichText::new(icon).font(style::icon_font(12.0)).color(c));
                ui.label(egui::RichText::new(format!("{} · {}", pane.label(), status::text(s))).size(style::SMALL).color(p.text));
            });
        }
        ui.label(egui::RichText::new(t("Right-click for more")).size(style::SMALL).color(p.text_faint));
    }

    pub(super) fn project_menu(&mut self, ui: &mut Ui, id: u64) {
        kit::menu_body(ui);
        ui.set_width(250.0);
        let terminal = kit::menu_item(ui, Some(icons::TERMINAL_WINDOW), t("New terminal"), None, false);
        #[cfg(debug_assertions)]
        crate::devtest::record("project-new-terminal", terminal.rect);
        if terminal.clicked() {
            self.actions.push(Action::SelectProject(id));
            self.actions.push(Action::NewTab);
            ui.close();
        }
        if self.project(id).is_some_and(|x| x.git.is_some() && !x.missing) {
            let worktree = kit::menu_item(ui, Some(icons::GIT_FORK), t("New Worktree…"), None, false);
            #[cfg(debug_assertions)]
            crate::devtest::record("project-new-worktree", worktree.rect);
            if worktree.clicked() {
                self.actions.push(Action::PickWorktree(id));
                ui.close();
            }
        } else if let Some(project) = self.project(id).filter(|p| !p.missing && p.worktree.is_none()) {
            let can_init = crate::project::can_init_git(&project.path);
            let (icon, label) = if can_init { (icons::GIT_BRANCH, t("Initialize Git…")) }
                else { (icons::FOLDER_OPEN, t("Choose project folder…")) };
            let button = kit::menu_item(ui, Some(icon), label, None, false);
            #[cfg(debug_assertions)]
            crate::devtest::record(if can_init { "project-init-git" } else { "project-choose-folder" }, button.rect);
            if button.clicked() {
                self.actions.push(if can_init { Action::InitGit(id) } else { Action::AddProject });
                ui.close();
            }
        }
        kit::menu_sep(ui);
        let reveal = if cfg!(target_os = "macos") {
            t("Show in Finder")
        } else {
            t("Show in Folder")
        };
        if kit::menu_item(ui, Some(icons::FOLDER_OPEN), reveal, None, false).clicked() {
            self.actions.push(Action::RevealProject(id));
            ui.close();
        }
        if kit::menu_item(ui, Some(icons::COPY), t("Copy Path"), None, false).clicked() {
            if let Some(path) = self.project(id).map(|x| x.path.to_string_lossy().into_owned()) {
                ui.ctx().copy_text(path);
            }
            ui.close();
        }
        kit::menu_sep(ui);
        let in_active = self.is_sidebar_active(id);
        let group: Vec<tc_core::ProjectId> = self.top_order().into_iter().filter(|pid| self.is_sidebar_active(*pid) == in_active).collect();
        let at = group.iter().position(|x| *x == id);
        let first = at == Some(0);
        let last = at.is_some_and(|i| i + 1 == group.len());
        if ui.add_enabled_ui(!first, |ui| kit::menu_item(ui, Some(icons::ARROW_UP), t("Move Up"), kit::keys(&Action::MoveProject(id, true)), false)).inner.clicked() {
            self.actions.push(Action::MoveProject(id, true));
            ui.close();
        }
        if ui.add_enabled_ui(!last, |ui| kit::menu_item(ui, Some(icons::ARROW_DOWN), t("Move Down"), kit::keys(&Action::MoveProject(id, false)), false)).inner.clicked() {
            self.actions.push(Action::MoveProject(id, false));
            ui.close();
        }
        kit::menu_sep(ui);
        if kit::menu_item(ui, Some(icons::TRASH), t("Remove from Workspace"), None, true).clicked() {
            self.actions.push(Action::RemoveProject(id));
            ui.close();
        }
    }
}

/// What something waiting says or what happened: the agent's question (or its last words when
/// it finished), else its status.
/// The second line of a waiting row in the queue, short: what is asked ("Bash · flutter test"),
/// or what happened ("Finished", "go test ./... · exit 1").
pub fn attention_short(pane: &crate::pane::Pane) -> String {
    let s = pane.tracker.status;
    match s {
        Status::NeedsInput => pane.tracker.message.clone().map(|m| m.replacen(": ", " · ", 1)).unwrap_or_else(|| status::text(s)),
        Status::Done => match &pane.tracker.message {
            Some(m) => format!("{} · {m}", t("Finished")),
            None => t("Finished").to_string(),
        },
        Status::Failed(_) if matches!(pane.tracker.source, tc_core::status::Source::Hook(_)) => attention_what(pane),
        Status::Failed(code) => format!("{} · {}", pane.label(), crate::i18n::tf("exit {}", &[&code.to_string()])),
        Status::CommandDone => format!("{} · {}", pane.label(), t("finished")),
        _ => status::text(s),
    }
}

pub fn attention_what(pane: &crate::pane::Pane) -> String {
    let s = pane.tracker.status;
    match s {
        Status::NeedsInput | Status::Done | Status::Failed(_) => pane.tracker.message.clone().unwrap_or_else(|| status::text(s)),
        _ => status::text(s),
    }
}

/// What a project's sidebar row shows.
pub struct ProjectRow {
    pub name: String,
    /// What happens there (none when every shell idles).
    pub status: Option<Status>,
    /// Panes with something not seen yet.
    pub waiting: usize,
    /// Panes whose agent asks the user something (the count the row shows).
    pub asks: usize,
    /// No shell started yet.
    pub asleep: bool,
    /// Branch and how many files changed.
    pub branch: Option<(String, usize)>,
    /// How many worktrees are listed under it.
    pub worktrees: usize,
}

/// "2m", "14m", "1h", "3d".
fn short_age(secs: u64) -> String {
    match secs {
        0..60 => format!("{secs}s"),
        60..3600 => format!("{}m", secs / 60),
        3600..86400 => format!("{}h", secs / 3600),
        _ => format!("{}d", secs / 86400),
    }
}

/// The statuses a row shows a glyph for (quiet ones show nothing).
fn shows_status(s: Status) -> bool {
    !matches!(s, Status::Idle | Status::Unknown | Status::Ended)
}

/// Selected item highlight in the sidebar: clean borderless tinted glass + subtle left accent pill.
fn selected_row(painter: &egui::Painter, rect: Rect, radius: u8, p: &style::Palette, dark: bool) {
    let fill = style::over(p.surface, p.accent, if dark { 0.16 } else { 0.09 });
    painter.rect_filled(rect, CornerRadius::same(radius), fill);
    let bar_h = (rect.height() - 10.0).clamp(10.0, 14.0);
    let bar = Rect::from_min_size(pos2(rect.left() + 1.5, rect.center().y - bar_h * 0.5), vec2(2.5, bar_h));
    painter.rect_filled(bar, CornerRadius::same(2), p.accent_text);
}

/// A place at the top (Inbox, Overview): its icon, its name, a count of what waits, its keys.
#[allow(clippy::too_many_arguments)]
fn nav_item(ui: &mut Ui, rect: Rect, icon: &str, label: &str, count: Option<usize>, keys: Option<&str>, on: bool, sc: SidebarScale, p: &style::Palette, running: usize) -> egui::Response {
    let r = ui.interact(rect, egui::Id::new(("nav", label)), Sense::click());
    let painter = ui.painter();
    if on {
        selected_row(painter, rect, style::RADIUS_ROW, p, ui.visuals().dark_mode);
    } else if r.hovered() {
        painter.rect_filled(rect, CornerRadius::same(style::RADIUS_ROW), p.hover);
    }
    if r.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let ink = if on || r.hovered() { p.text } else { p.text_muted };
    let cy = rect.center().y;
    painter.text(pos2(rect.left() + 8.0 + sc.icon / 2.0, cy), Align2::CENTER_CENTER, icon, style::icon_font(sc.icon), ink);
    let mut right = rect.right() - 8.0;
    if running > 0 {
        let text = format!("● {running}");
        right -= kit::pill_width(painter, None, &text);
        kit::paint_pill(painter, pos2(right, cy), None, &text, p.info, style::tint(p.info, ui.visuals().dark_mode));
        right -= 6.0;
    } else if let Some(n) = count {
        right -= count_pill(painter, pos2(right, cy), n, p, ui.visuals().dark_mode) + 6.0;
    } else if let Some(k) = keys
        && painter.layout_no_wrap(k.into(), style::mono(sc.data), ink).size().x + sc.icon + 72.0 <= rect.width() {
        let kg = painter.layout_no_wrap(k.to_string(), style::mono(sc.data), p.text_faint);
        let kw = kg.size().x;
        painter.galley(pos2(right - kw, cy - kg.size().y / 2.0), kg, p.text_faint);
        right -= kw + 6.0;
    }
    let lx = rect.left() + 8.0 + sc.icon + 10.0;
    let font = if on { style::medium(sc.body) } else { egui::FontId::proportional(sc.body) };
    let mut lj = egui::text::LayoutJob::simple_singleline(label.to_string(), font, ink);
    lj.wrap = egui::text::TextWrapping::truncate_at_width((right - lx).max(20.0));
    let lg = painter.layout_job(lj);
    painter.galley(pos2(lx, cy - lg.size().y / 2.0), lg, ink);
    r
}

/// The amber count of what waits, ending at `right_center`; returns its width.
fn count_pill(painter: &egui::Painter, right_center: egui::Pos2, n: usize, p: &style::Palette, dark: bool) -> f32 {
    let g = painter.layout_no_wrap(n.to_string(), style::mono_semibold(style::DATA), p.warn);
    let w = (g.size().x + 10.0).max(18.0);
    let rect = Rect::from_min_size(pos2(right_center.x - w, right_center.y - 9.0), vec2(w, 18.0));
    painter.rect_filled(rect, CornerRadius::same(9), style::tint(p.warn, dark));
    painter.galley(rect.center() - g.size() / 2.0, g, p.warn);
    w
}

/// A group's collapsible header line (`Active` / `Idle`): caret, name, count, and (for Active)
/// clean tinted status pills on the right (`● 1 running`, `● 1 waiting`, …).
#[allow(clippy::too_many_arguments)]
fn paint_group_head(
    ui: &Ui,
    rect: Rect,
    label: &str,
    count: usize,
    folded: bool,
    hovered: bool,
    is_active: bool,
    summary: &[(Status, usize)],
    dark: bool,
    sc: SidebarScale,
    p: &style::Palette,
) {
    let painter = ui.painter();
    if hovered {
        painter.rect_filled(rect, CornerRadius::same(6), p.hover);
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let cy = rect.center().y;
    let caret = if folded { icons::CARET_RIGHT } else { icons::CARET_DOWN };
    painter.text(pos2(rect.left() + 10.0, cy), Align2::CENTER_CENTER, caret, style::icon_font((sc.label - 1.5).max(9.0)), p.text_ghost);
    let label_c = if is_active { p.text_muted } else { p.text_faint };
    let g = painter.layout_no_wrap(label.to_string(), style::medium(sc.label), label_c);
    let gw = g.size().x;
    painter.galley(pos2(rect.left() + 20.0, cy - g.size().y / 2.0), g, label_c);
    let count_g = painter.layout_no_wrap(count.to_string(), style::mono(sc.data), p.text_ghost);
    let left_end = rect.left() + 20.0 + gw + 6.0 + count_g.size().x + 8.0;
    painter.galley(pos2(rect.left() + 20.0 + gw + 6.0, cy - count_g.size().y / 2.0), count_g, p.text_ghost);

    let mut x = rect.right() - 6.0;
    let pill_font = style::mono((sc.data - 0.5).max(9.5));
    for (s, n) in summary.iter().rev().filter(|s| s.1 > 0) {
        let color = status::color(*s, p);
        let text = match *s {
            Status::Running => tf("{} running", &[&n.to_string()]),
            Status::NeedsInput => tf("{} waiting", &[&n.to_string()]),
            Status::Done | Status::CommandDone => tf("{} finished", &[&n.to_string()]),
            Status::Failed(_) => format!("{n} {}", t("failed")),
            _ => n.to_string(),
        };
        let tg = painter.layout_no_wrap(text, pill_font.clone(), color);
        let pw = 7.0 + 5.5 + 5.0 + tg.size().x + 7.0;
        if x - pw < left_end {
            break;
        }
        let pill = Rect::from_min_size(pos2(x - pw, cy - 9.0), vec2(pw, 18.0));
        painter.rect_filled(pill, CornerRadius::same(9), style::tint(color, dark));
        let dot_c = pos2(pill.left() + 9.5, cy);
        if *s == Status::Running {
            painter.circle_filled(dot_c, 4.2, style::soft(color, 0.22));
        }
        painter.circle_filled(dot_c, 2.5, color);
        painter.galley(pos2(pill.left() + 17.0, cy - tg.size().y / 2.0), tg, color);
        x -= pw + 5.0;
    }
}

/// A project's row (Conductor × macOS): frameless sculpted metallic folder aligned on the nav-icon
/// grid, micro-dot status on the folder corner, hover/selected branch hint pill, subtle worktree
/// count badge, and live status (suppressed on expanded headers to avoid duplicate spinners).
#[allow(clippy::too_many_arguments)]
fn paint_project_row(
    ui: &Ui,
    rect: Rect,
    row: &ProjectRow,
    marks: &[bool],
    selected: bool,
    parent_of_selected: bool,
    expanded: bool,
    hovered: bool,
    is_active: bool,
    dim: bool,
    chosen: bool,
    dark: bool,
    sc: SidebarScale,
    p: &style::Palette,
) {
    let painter = ui.painter();
    if selected && !expanded {
        selected_row(painter, rect, style::RADIUS_ROW, p, dark);
    } else if hovered {
        painter.rect_filled(rect, CornerRadius::same(style::RADIUS_ROW), p.hover);
    }
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let cy = rect.center().y;
    let icon_cx = rect.left() + 5.0 + sc.icon / 2.0;
    let tile = Rect::from_center_size(pos2(icon_cx, cy), vec2(sc.tile, sc.tile));
    let tone = if selected || parent_of_selected {
        kit::FolderTone::Selected
    } else if hovered {
        kit::FolderTone::Hover
    } else if is_active {
        kit::FolderTone::Active
    } else {
        kit::FolderTone::Idle
    };
    kit::paint_project_folder(painter, tile, tone, dark);

    // The keyboard hint replaces the status glyph on a search result.
    if chosen && !dim && !expanded
        && let Some(st) = row.status.filter(|s| {
            matches!(s, Status::Running | Status::NeedsInput | Status::Failed(_))
                || (matches!(s, Status::Done | Status::CommandDone) && row.waiting > 0)
        })
    {
        let dot_at = tile.right_bottom() + vec2(1.0, 0.0);
        painter.circle_filled(dot_at, 2.3, status::color(st, p));
    }

    let x = icon_cx + sc.icon / 2.0 + 8.0;
    let mut right = rect.right() - 8.0;
    if chosen {
        let kw = kit::kbd_width(painter, "↵");
        kit::paint_kbd_text(painter, pos2(right - kw, cy), "↵", p);
        right -= kw + 8.0;
    } else if !dim {
        // Expanded sessions already show their own status.
        if !expanded {
            if let Some(s) = row.status.filter(|s| shows_status(*s)) {
                let gs = (sc.icon - 2.0).max(12.0);
                status::paint_glyph(painter, pos2(right - gs / 2.0, cy), s, p, gs);
                right -= gs + 8.0;
            } else if row.asleep {
                painter.circle_filled(pos2(right - 3.0, cy), 2.5, p.text_ghost);
                right -= 6.0 + 8.0;
            }
            if row.asks > 0 {
                right -= count_pill(painter, pos2(right, cy), row.asks, p, dark) + 8.0;
            }
        }
        if (expanded || hovered || selected)
            && let Some((branch, _)) = &row.branch
            && !branch.is_empty() && right-x > 100.0
        {
            let max = ((right-x)*0.36).clamp(32.0, 78.0);
            let mut job = egui::text::LayoutJob::simple_singleline(branch.clone(), style::mono((sc.data-1.0).max(10.0)), p.text_muted);
            job.wrap = egui::text::TextWrapping::truncate_at_width(max);
            let g = painter.layout_job(job);
            right -= g.size().x;
            painter.galley(pos2(right,cy-g.size().y/2.0), g, p.text_muted);
            painter.text(pos2(right-10.0,cy), Align2::CENTER_CENTER, icons::GIT_BRANCH, style::icon_font(13.0), p.text_muted);
            right -= 23.0;
        } else if row.worktrees > 0 && right - x > 92.0 {
            let num_g = painter.layout_no_wrap(row.worktrees.to_string(), style::mono((sc.data - 0.5).max(9.5)), p.text_faint);
            let pw = 5.0 + 10.0 + 3.0 + num_g.size().x + 5.0;
            let pill = Rect::from_min_size(pos2(right - pw, cy - 8.0), vec2(pw, 16.0));
            painter.rect_filled(pill, CornerRadius::same(4), p.hover);
            painter.text(pos2(pill.left() + 5.0 + 5.0, cy), Align2::CENTER_CENTER, icons::GIT_FORK, style::icon_font(10.0), p.text_faint);
            painter.galley(pos2(pill.left() + 18.0, cy - num_g.size().y / 2.0), num_g, p.text_faint);
            right -= pw + 6.0;
        }
    }
    let ink = if dim { p.text_faint } else if selected || parent_of_selected || hovered { p.text } else { p.text_muted };
    let font = if selected || expanded { style::semibold(sc.body) } else { egui::FontId::proportional(sc.body) };
    let mut job = name_job(&row.name, marks, font, ink, p);
    job.wrap = egui::text::TextWrapping::truncate_at_width((right - x).max(16.0));
    let g = painter.layout_job(job);
    painter.galley(pos2(x, cy - g.size().y / 2.0), g, ink);
}

/// Conductor-style rounded L-elbow tree guide (`└` for the last child, `├` for earlier children).
fn paint_tree_elbow(painter: &egui::Painter, rect: Rect, rail_x: f32, end_x: f32, is_last: bool, color: egui::Color32) {
    let stroke = Stroke::new(1.0, color);
    let cy = rect.center().y;
    let r = 5.0_f32.min((end_x - rail_x).max(2.0));
    let elbow = vec![
        pos2(rail_x, rect.top() - 1.0),
        pos2(rail_x, cy - r),
        pos2(rail_x + r * 0.25, cy - r * 0.45),
        pos2(rail_x + r * 0.55, cy - r * 0.15),
        pos2(rail_x + r, cy),
        pos2(end_x, cy),
    ];
    painter.add(egui::Shape::line(elbow, stroke));
    if !is_last {
        painter.vline(rail_x, (cy - r)..=(rect.bottom() + 1.0), stroke);
    }
}

/// Returns true when a worktree's git branch name is redundant with its sidebar display name
/// (e.g. `tc/update-readme-2` vs `update-readme-2`), so the sidebar can give full width to the name.
fn branch_is_redundant(branch: &str, name: &str, prefix: &str) -> bool {
    if branch.is_empty() || branch == name {
        return true;
    }
    if !prefix.is_empty() && branch.strip_prefix(prefix) == Some(name) {
        return true;
    }
    branch.rsplit_once('/').is_some_and(|(_, tail)| tail == name)
}

/// Display data for a worktree row in the sidebar.
struct WorktreeRowInfo<'a> {
    name: &'a str,
    branch: &'a str,
    branch_prefix: &'a str,
    marks: &'a [bool],
    status: Option<Status>,
    asks: usize,
    changed: usize,
    ahead: usize,
    merged: bool,
    missing: bool,
    selected: bool,
    hovered: bool,
    is_active: bool,
    session_count: usize,
    children_expanded: bool,
}

/// Worktrees occupy the same column as root sessions.
fn paint_worktree_row(ui: &Ui, body: Rect, cols: Columns, w: &WorktreeRowInfo<'_>, dark: bool, sc: SidebarScale, p: &style::Palette) {
    let painter = &ui.painter_at(body);
    if w.selected && !w.children_expanded {
        selected_row(painter, body, 7, p, dark);
    } else if w.hovered {
        painter.rect_filled(body, 7, p.hover);
    }
    if w.hovered { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
    let cy = body.center().y;
    let av = cols.avatar(body);
    let ink = if w.missing { p.err } else if w.merged { p.ok } else if w.selected { p.accent_text } else { p.text_muted };
    painter.text(av.center(), Align2::CENTER_CENTER, icons::GIT_FORK, style::icon_font(cols.icon), ink);
    let x = av.right()+cols.gap;
    let mut right = body.right()-cols.pad;

    // When collapsed (folded or idle), show status glyph, asks count, and folded session count.
    if !w.children_expanded {
        if let Some(s) = w.status {
            status::paint_glyph(painter, pos2(right - 6.0, cy), s, p, 12.0);
            right -= 12.0 + 6.0;
        }
        if w.asks > 0 {
            right -= count_pill(painter, pos2(right, cy), w.asks, p, dark) + 6.0;
        }
        if w.session_count > 0 && right - x > 142.0 {
            let cg = painter.layout_no_wrap(w.session_count.to_string(), style::mono((sc.data - 0.5).max(9.5)), p.text_faint);
            let cw = (cg.size().x + 8.0).max(16.0);
            let pill = Rect::from_min_size(pos2(right - cw, cy - 8.0), vec2(cw, 16.0));
            painter.rect_filled(pill, CornerRadius::same(4), p.hover);
            painter.galley(pill.center() - cg.size() / 2.0, cg, p.text_faint);
            right -= cw + 5.0;
        }
    }

    // Highest-priority compact worktree metadata pill (only if enough room stays for the name).
    let meta_pill: Option<(String, egui::Color32, egui::Color32, f32)> = if w.missing {
        Some((t("missing").to_string(), style::tint(p.err, dark), p.err, 64.0))
    } else if w.merged {
        Some((t("merged").to_string(), style::tint(p.ok, dark), p.ok, 64.0))
    } else if w.changed > 0 {
        Some((tf("{} chg", &[&w.changed.to_string()]), style::tint(p.accent, dark), p.accent_text, 64.0))
    } else if w.ahead > 0 {
        Some((format!("↑{}", w.ahead), p.hover, p.text_faint, 48.0))
    } else if !branch_is_redundant(w.branch, w.name, w.branch_prefix) {
        Some((w.branch.to_string(), p.hover, p.text_faint, 60.0))
    } else {
        None
    };
    if let Some((text, bg_c, fg_c, max_w)) = meta_pill {
        let mut pjob = egui::text::LayoutJob::simple_singleline(text, style::mono((sc.data - 0.5).max(9.5)), fg_c);
        pjob.wrap = egui::text::TextWrapping::truncate_at_width(max_w);
        let pg = painter.layout_job(pjob);
        let pw = pg.size().x + 8.0;
        if right - pw - 6.0 - x >= 56.0 {
            let pill = Rect::from_min_size(pos2(right - pw, cy - 8.0), vec2(pw, 16.0));
            painter.rect_filled(pill, CornerRadius::same(4), bg_c);
            painter.galley(pos2(pill.left() + 4.0, cy - pg.size().y / 2.0), pg, fg_c);
            right -= pw + 6.0;
        }
    }

    let ink = if w.missing {
        p.text_faint
    } else if w.selected || w.hovered || w.is_active {
        p.text
    } else {
        p.text_muted
    };
    let font = style::semibold(cols.title);
    let mut job = name_job(w.name, w.marks, font, ink, p);
    if w.missing {
        for sec in &mut job.sections {
            sec.format.strikethrough = Stroke::new(1.0, p.text_faint);
        }
    }
    job.wrap = egui::text::TextWrapping::truncate_at_width((right - x).max(16.0));
    let g = painter.layout_job(job);
    painter.galley(pos2(x, cy - g.size().y / 2.0), g, ink);
}

#[path = "sidebar_sessions.rs"]
mod sessions;
use sessions::{CheckoutMark, Columns, TreePath, fold_button, paint_session_row};
/// A name with the letters the search found set in the accent (medium).
fn name_job(name: &str, marks: &[bool], font: egui::FontId, color: egui::Color32, p: &style::Palette) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    if marks.is_empty() {
        job.append(name, 0.0, egui::TextFormat::simple(font, color));
        return job;
    }
    let found = style::medium(font.size);
    for (k, ch) in name.chars().enumerate() {
        let on = marks.get(k).copied().unwrap_or(false);
        let f = if on { egui::TextFormat::simple(found.clone(), p.accent_text) } else { egui::TextFormat::simple(font.clone(), color) };
        job.append(&ch.to_string(), 0.0, f);
    }
    job
}

/// Where a project lives, short: its parent folder (`~/Developments`), or its last two names
/// (`…/RUST/tools`).
#[cfg(test)]
fn folder_line(path: &std::path::Path) -> String {
    let parent = path.parent().unwrap_or(path);
    let short = crate::paths::contract_tilde(parent);
    let parts: Vec<&str> = short.split('/').filter(|s| !s.is_empty()).collect();
    if parts.len() <= 2 {
        short
    } else {
        format!("…/{}", parts[parts.len() - 2..].join("/"))
    }
}

impl App {
    pub fn project_row(&self, pr: &crate::project::Project, p: &style::Palette) -> ProjectRow {
        let _ = p;
        let panes = pr.panes();
        let mut waiting = 0usize;
        let mut asks = 0usize;
        let mut asleep = true;
        for id in &panes {
            if let Some(pane) = self.panes.get(id) {
                if pane.tracker.wants_attention() {
                    waiting += 1;
                }
                if pane.tracker.status == Status::NeedsInput {
                    asks += 1;
                }
                if !pane.dormant() {
                    asleep = false;
                }
            }
        }
        let status = self.project_status(pr).map(|(s, _)| s);
        let worktrees: Vec<&crate::project::Project> = self.projects.iter().filter(|x| x.parent == Some(pr.id)).collect();
        let mut row = ProjectRow {
            name: pr.name.clone(),
            status,
            waiting,
            asks,
            asleep,
            branch: pr.git.as_ref().map(|g| (g.branch.clone(), g.changed)),
            worktrees: worktrees.len(),
        };
        // When a project's worktrees are not currently expanded under it (folded or unselected Idle),
        // roll up their waiting count and most urgent status onto the parent project row.
        let active_root = self.active.and_then(|id| self.root_project(id)).map(|x| x.id);
        let expanded = !pr.folded && (active_root == Some(pr.id) || self.is_sidebar_active(pr.id));
        if !worktrees.is_empty() && !expanded {
            for w in worktrees {
                let kid = self.project_row(w, p);
                row.waiting += kid.waiting;
                row.asks += kid.asks;
                if !kid.asleep {
                    row.asleep = false;
                }
                let rank = |s: Option<Status>| s.and_then(Status::priority).unwrap_or(u8::MAX);
                if rank(kid.status) < rank(row.status) {
                    row.status = kid.status;
                }
            }
        }
        row
    }
}

/// "main · 3 changed".
pub fn branch_text(g: &crate::project::GitInfo) -> String {
    if g.changed > 0 {
        crate::i18n::tf("{} · {} changed", &[&g.branch, &g.changed.to_string()])
    } else {
        g.branch.clone()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_project_line_is_short() {
        let home = crate::paths::home_dir();
        assert_eq!(super::folder_line(&home.join("Developments/webapp")), "~/Developments");
        assert_eq!(super::folder_line(&home.join("Developments/RUST/tools/x")), "…/RUST/tools");
    }

    #[test]
    fn worktree_branch_deduplication_matches_prefixes_and_tails() {
        assert!(super::branch_is_redundant("", "update-readme-2", "tc/"));
        assert!(super::branch_is_redundant("update-readme-2", "update-readme-2", "tc/"));
        assert!(super::branch_is_redundant("tc/update-readme-2", "update-readme-2", "tc/"));
        assert!(super::branch_is_redundant("feature/update-readme-2", "update-readme-2", "tc/"));
        assert!(!super::branch_is_redundant("rel/v2", "hotfix-v2", "tc/"));
        assert!(!super::branch_is_redundant("main", "feat", "tc/"));
    }
}
