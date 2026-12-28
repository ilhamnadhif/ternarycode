//! Session links shared by chat and the sidebar. Only Team owns workers.
use std::collections::{HashMap, HashSet};

use eframe::egui::{self, Color32, Ui};
use tc_core::PaneId;

use super::{icons, kit, style};
use crate::app::App;
use crate::actions::Action;
use crate::i18n::t;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Role { Session, Child, Branch, Terminal }

impl Role {
    pub fn label(self) -> &'static str {
        match self {
            Self::Session => t("Session"),
            Self::Child => t("Child Session"),
            Self::Branch => t("Branch Session"),
            Self::Terminal => t("Terminal"),
        }
    }

    pub fn color(self, p: &style::Palette) -> Color32 {
        match self {
            Self::Session => p.accent_text,
            Self::Terminal => p.text_muted,
            Self::Child if p.is_dark() => Color32::from_rgb(115, 217, 194),
            Self::Child => Color32::from_rgb(12, 115, 94),
            Self::Branch if p.is_dark() => Color32::from_rgb(240, 178, 120),
            Self::Branch => Color32::from_rgb(158, 82, 15),
        }
    }
}

pub(super) fn worker_status(state: &str) -> &'static str {
    match state {
        "verifying" => t("Verifying"),
        "budget" => t("Budget reached"),
        "queued" => t("Queued"),
        "paused" => t("Paused"),
        "retrying" => t("Retrying"),
        "interrupted" => t("Interrupted"),
        "asking_parent" => t("Asking parent"),
        "unreported" => t("No report"),
        "rate_limited" => t("Rate limited"),
        "needs_input" => t("Needs input"),
        "working" => t("Running"),
        "blocked" => t("Blocked"),
        "failed" => t("Failed"),
        "starting" => t("Starting"),
        "done" => t("Done"),
        "ready" => t("Ready"),
        "restored" => t("Restored"),
        "switching" => t("Switching account"),
        "exited" => t("Ended"),
        "active" => t("Active"),
        _ => t("Unknown"),
    }
}

impl App {
    pub(crate) fn session_parent(&self, id: PaneId) -> Option<PaneId> {
        let pane = self.panes.get(&id)?;
        let parent = self.team.link(id).map(|w| w.parent).or_else(|| pane.branch?.source)?;
        (parent != id && self.panes.get(&parent)?.project == pane.project).then_some(parent)
    }

    /// Foreground detection is used for status, never to rebrand a shell tab.
    pub(crate) fn pane_avatar(&self, id: PaneId) -> Option<tc_core::agent::AgentKind> {
        if let Some(link) = self.team.link(id) { return Some(link.provider); }
        let pane = self.panes.get(&id)?;
        if pane.mode.is_terminal() { return None; }
        self.chats.get(&id).map(|c| c.agent).or(pane.tracker.agent).or(pane.last_agent)
    }

    pub(super) fn session_role(&self, id: PaneId) -> Role {
        if self.team.link(id).is_some() { Role::Child }
        else if self.panes.get(&id).is_some_and(|pane| pane.branch.is_some()) { Role::Branch }
        else if self.pane_avatar(id).is_some() {
            Role::Session
        } else { Role::Terminal }
    }

    pub(crate) fn restore_branch_links(&mut self, project: &crate::project::Project) {
        let ids = project.panes();
        let parents: HashMap<_, _> = ids.iter().filter_map(|&id| Some((id, self.session_parent(id)?))).collect();
        // A detached legacy branch cannot become the root of another branch.
        let branches: HashSet<_> = ids.iter().copied()
            .filter(|id| self.panes.get(id).is_some_and(|p| p.branch.is_some())).collect();
        for id in ids {
            if let Some(origin) = self.panes.get_mut(&id).and_then(|p| p.branch.as_mut()) {
                origin.source = valid_parent(id, &parents).filter(|root| !branches.contains(root));
            }
        }
    }

    pub(crate) fn detach_branch_links(&mut self, source: PaneId) {
        self.sidebar_folded.remove(&format!("session:{source}"));
        for (&id, pane) in &mut self.panes {
            if id == source {
                pane.branch = None;
            } else if let Some(origin) = &mut pane.branch && origin.source == Some(source) {
                origin.source = None;
            }
        }
    }

    pub(super) fn session_name(&self, id: PaneId) -> String {
        let Some(pane) = self.panes.get(&id) else { return t("Unavailable").into() };
        self.project(pane.project).and_then(|pr| pr.tab_of(id))
            .and_then(|tab| self.session_row(pane.project, tab, id)).map_or_else(|| pane.name(), |row| row.title)
    }
}

fn valid_parent(id: PaneId, parents: &HashMap<PaneId, PaneId>) -> Option<PaneId> {
    let mut seen = HashSet::new();
    let mut cursor = id;
    while let Some(&next) = parents.get(&cursor) {
        if !seen.insert(cursor) { return None; }
        cursor = next;
    }
    (cursor != id).then_some(cursor)
}

impl App {
    pub(super) fn worker_bar(&mut self, ui: &mut Ui, id: PaneId, rect: egui::Rect) {
        let Some(parent) = self.team.link(id).map(|w| w.parent) else { return };
        let locked = self.team.read_only(id);
        let p = style::pal(ui);
        let idle = matches!(self.team.state(id), Some("queued" | "retrying"));
        let paused = self.team.state(id) == Some("paused");
        let label = if idle { t("Pause task") } else if paused { t("Resume task") } else if locked { t("Take control") } else { t("Return control") };
        let icon = if idle { icons::CLOCK } else if paused { icons::PLAY } else if locked { icons::HAND } else { icons::ARROW_U_UP_LEFT };
        ui.painter().rect_filled(rect, 7, p.subtle);
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect.shrink2(egui::vec2(5.0, 0.0)))
            .layout(egui::Layout::right_to_left(egui::Align::Center)), |ui| {
            ui.set_clip_rect(rect.intersect(ui.clip_rect()));
            if !self.team.budget_hit(id) {
                let toggle = if rect.width() < 210.0 {
                    kit::icon_button_ex(ui, icon, label, !locked, 25.0)
                } else {
                    kit::button_ex(ui, kit::Kind::Secondary, Some(icon), label, true)
                };
                #[cfg(debug_assertions)]
                crate::devtest::record(format!("worker-control:{id}"), toggle.rect);
                if toggle.clicked() {
                    if idle { self.pause_worker_job(id); } else if paused { self.resume_worker_job(id); } else { self.toggle_child_control(id); }
                }
            }
            let back = kit::icon_button_ex(ui, icons::ARROW_LEFT, t("Go to parent session"), false, 25.0);
            #[cfg(debug_assertions)]
            crate::devtest::record(format!("worker-parent:{id}"), back.rect);
            if back.clicked() { self.actions.push(Action::FocusPane(parent)); }
            let r = ui.available_rect_before_wrap();
            let caption = if locked { t("Managed by parent") } else { t("Manual control") };
            let color = Role::Child.color(&p);
            let x = r.left()+9.0;
            if r.width() > 22.0 {
                ui.painter().text(egui::pos2(x,r.center().y), egui::Align2::CENTER_CENTER,
                    if locked { icons::LOCK_SIMPLE } else { icons::KEYBOARD }, style::icon_font(14.0), color);
            }
            if r.width() > 90.0 {
                let ws = self.worker_workspace_info(id);
                let location = ws.as_ref().map(|w| w.branch.as_deref().unwrap_or(w.label)).unwrap_or(Role::Child.label());
                let text = format!("{} · {} · {}", caption, location, self.session_name(parent));
                let mut job = egui::text::LayoutJob::simple_singleline(text, style::medium(12.0), p.text_muted);
                job.wrap = egui::text::TextWrapping::truncate_at_width(r.width()-24.0);
                let g = ui.painter().layout_job(job);
                ui.painter().galley(egui::pos2(x+12.0,r.center().y-g.size().y/2.0), g, p.text_muted);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_branches_flatten_to_root_and_cycles_are_detached() {
        let parents = HashMap::from([(8, 3), (3, 1), (4, 4), (9, 7), (7, 9), (12, 9)]);
        assert_eq!(valid_parent(8, &parents), Some(1));
        assert_eq!(valid_parent(3, &parents), Some(1));
        for id in [1, 4, 7, 9, 12] { assert_eq!(valid_parent(id, &parents), None); }
    }
}
