//! The sidebar and the session manager share relationship semantics. Only Team owns workers.
use std::collections::{HashMap, HashSet};

use eframe::egui::{self, Color32, Ui};
use tc_core::PaneId;

use super::{dialogs, icons, kit, style};
use crate::app::{App, Dialog};
use crate::actions::Action;
use crate::i18n::{t, tf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Role { Session, Child, Branch, Subagent, Worktree, Terminal }

impl Role {
    pub fn label(self) -> &'static str {
        match self {
            Self::Session => t("Session"),
            Self::Child => t("Child Session"),
            Self::Branch => t("Branch Session"),
            Self::Subagent => t("Subagent"),
            Self::Worktree => t("Worktree"),
            Self::Terminal => t("Terminal"),
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Session => icons::CHAT_CENTERED_TEXT,
            Self::Child => icons::ARROW_ELBOW_DOWN_RIGHT,
            Self::Branch => icons::GIT_BRANCH,
            Self::Subagent => icons::SPARKLE,
            Self::Worktree => icons::GIT_FORK,
            Self::Terminal => icons::TERMINAL,
        }
    }

    pub fn color(self, p: &style::Palette) -> Color32 {
        match self {
            Self::Session => p.accent_text,
            Self::Terminal => p.text_muted,
            Self::Worktree => p.folder,
            Self::Child if p.is_dark() => Color32::from_rgb(115, 217, 194),
            Self::Child => Color32::from_rgb(12, 115, 94),
            Self::Branch if p.is_dark() => Color32::from_rgb(240, 178, 120),
            Self::Branch => Color32::from_rgb(158, 82, 15),
            Self::Subagent if p.is_dark() => Color32::from_rgb(193, 162, 255),
            Self::Subagent => Color32::from_rgb(117, 66, 183),
        }
    }
}

pub(super) fn worker_status(state: &str) -> &'static str {
    match state {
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

    pub(super) fn session_role(&self, id: PaneId) -> Role {
        if self.team.link(id).is_some() { Role::Child }
        else if self.panes.get(&id).is_some_and(|pane| pane.branch.is_some()) { Role::Branch }
        else if self.chats.contains_key(&id) || self.panes.get(&id).is_some_and(|p| p.tracker.agent.or(p.last_agent).is_some()) {
            Role::Session
        } else { Role::Terminal }
    }

    pub(crate) fn restore_branch_links(&mut self, project: &crate::project::Project) {
        let ids = project.panes();
        let parents: HashMap<_, _> = ids.iter().filter_map(|&id| Some((id, self.session_parent(id)?))).collect();
        for id in ids {
            if let Some(origin) = self.panes.get_mut(&id).and_then(|p| p.branch.as_mut()) {
                origin.source = valid_parent(id, &parents);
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

    pub(super) fn subagent_summary(&self, id: PaneId) -> Option<(usize, usize)> {
        let agents = &self.chats.get(&id)?.subagents;
        (!agents.is_empty()).then(|| (agents.values().filter(|a| a.completed()).count(), agents.len()))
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
    parents.get(&id).copied()
}

impl App {
    pub(super) fn worker_bar(&mut self, ui: &mut Ui, id: PaneId, rect: egui::Rect) {
        let Some(parent) = self.session_parent(id) else { return };
        let locked = self.team.read_only(id);
        let p = style::pal(ui);
        let label = if locked { t("Take control") } else { t("Return control") };
        let icon = if locked { icons::HAND } else { icons::ARROW_U_UP_LEFT };
        ui.painter().rect_filled(rect, 7, p.subtle);
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect.shrink2(egui::vec2(5.0, 0.0)))
            .layout(egui::Layout::right_to_left(egui::Align::Center)), |ui| {
            ui.set_clip_rect(rect.intersect(ui.clip_rect()));
            let toggle = if rect.width() < 210.0 {
                kit::icon_button_ex(ui, icon, label, !locked, 25.0)
            } else {
                kit::button_ex(ui, kit::Kind::Secondary, Some(icon), label, true)
            };
            #[cfg(debug_assertions)]
            crate::devtest::record(format!("worker-control:{id}"), toggle.rect);
            if toggle.clicked() { self.toggle_child_control(id); }
            let back = kit::icon_button_ex(ui, icons::ARROW_LEFT, t("Go to parent session"), false, 25.0);
            #[cfg(debug_assertions)]
            crate::devtest::record(format!("worker-parent:{id}"), back.rect);
            if back.clicked() { self.actions.push(Action::FocusPane(parent)); }
            let r = ui.available_rect_before_wrap();
            let caption = if locked { t("Read only") } else { t("Manual control") };
            let color = Role::Child.color(&p);
            let x = r.left()+9.0;
            if r.width() > 22.0 {
                ui.painter().text(egui::pos2(x,r.center().y), egui::Align2::CENTER_CENTER,
                    if locked { icons::LOCK_SIMPLE } else { icons::KEYBOARD }, style::icon_font(14.0), color);
            }
            if r.width() > 90.0 {
                let text = format!("{} · {} · {}", caption, Role::Child.label(), self.session_name(parent));
                let mut job = egui::text::LayoutJob::simple_singleline(text, style::medium(12.0), p.text_muted);
                job.wrap = egui::text::TextWrapping::truncate_at_width(r.width()-24.0);
                let g = ui.painter().layout_job(job);
                ui.painter().galley(egui::pos2(x+12.0,r.center().y-g.size().y/2.0), g, p.text_muted);
            }
        });
    }

    pub(super) fn session_tree_dialog(&mut self, ui: &mut Ui, id: PaneId) -> bool {
        let Some(owner) = self.panes.get(&id) else { return false };
        let project = owner.project;
        let live = owner.is_live();
        let parent = self.session_parent(id);
        let role = self.session_role(id);
        let p = style::pal(ui);
        let Some(pr) = self.project(project) else { return false };
        let members: Vec<_> = pr.panes().into_iter().filter(|&child| self.session_parent(child) == Some(id)).collect();
        let folder = crate::paths::contract_tilde(&pr.path);
        let location = if pr.is_worktree() { format!("{} · {}", Role::Worktree.label(), pr.name) } else { pr.name.clone() };
        let trees: Vec<_> = self.projects.iter().filter(|wt| wt.parent == Some(project))
            .map(|wt| {
                let mut label = wt.name.clone();
                if let Some(git) = &wt.git {
                    if !git.branch.is_empty() && git.branch != wt.name { label.push_str(&format!("  ·  {}", git.branch)); }
                    if git.changed > 0 { label.push_str(&tf("  ·  {} changed", &[&git.changed.to_string()])); }
                }
                (wt.id, label, wt.missing, crate::paths::contract_tilde(&wt.path))
            }).collect();
        let native = owner.mode == tc_core::model::PaneMode::Chat;
        let fork = native && self.chats.get(&id).is_some_and(|c| c.has_turns && !c.turn_state.is_busy());
        let git = native && self.root_project(project).and_then(|r| r.git.as_ref()).is_some_and(|g| !g.branch.is_empty());
        let mut keep = true;
        dialogs::begin(ui, 570.0);
        if dialogs::header(ui, icons::TREE_STRUCTURE, p.accent_text, t("Session tree"), Some(&self.session_name(id))) {
            return false;
        }
        dialogs::body(ui, |ui| {
            egui::ScrollArea::vertical().id_salt(("tree", id)).max_height((ui.ctx().content_rect().height()-190.0).max(110.0))
                .auto_shrink([false,true]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 9.0;
                ui.horizontal_wrapped(|ui| {
                    let color = role.color(&p);
                    kit::pill(ui, Some(role.icon()), role.label(), color, style::tint(color, p.is_dark()));
                    ui.add(egui::Label::new(egui::RichText::new(location).color(p.text_muted)).truncate())
                        .on_hover_text(folder);
                    if let Some(source) = parent {
                        let label = if role == Role::Child { t("Go to parent session") } else { t("Go to source session") };
                        if kit::button_ex(ui, kit::Kind::Ghost, Some(icons::ARROW_LEFT), label, true)
                            .on_hover_text(self.session_name(source)).clicked() {
                            self.actions.push(Action::FocusPane(source));
                            keep = false;
                        }
                    } else if role == Role::Branch { ui.weak(t("Source session closed")); }
                    if role == Role::Child {
                        let control = if self.team.read_only(id) { t("Take control") } else { t("Return control") };
                        if kit::button_ex(ui, kit::Kind::Secondary, None, control, true).clicked() {
                            self.toggle_child_control(id);
                        }
                    }
                });
                if let Some((done, total)) = self.subagent_summary(id) {
                    ui.separator();
                    ui.colored_label(Role::Subagent.color(&p), tf("Provider subagents · {} / {} completed",
                        &[&done.to_string(), &total.to_string()]));
                    ui.weak(t("Last reported by the provider. Send instructions in the main chat."));
                    for (key, agent) in &self.chats[&id].subagents {
                        ui.push_id(key, |ui| {
                            let task = agent.task.as_deref().filter(|v| !v.is_empty()).unwrap_or(key);
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new(agent.label()).color(p.text_muted).small());
                                ui.add(egui::Label::new(task).truncate()).on_hover_text(task);
                            });
                            if let Some(message) = &agent.message {
                                ui.collapsing(t("Last message"), |ui| { ui.label(message); });
                            }
                        });
                    }
                }
                if members.is_empty() && self.subagent_summary(id).is_none() && trees.is_empty() && role != Role::Child {
                    ui.weak(t("Branches, delegated sessions and provider subagents will appear here."));
                }
                for child in members {
                    let kind = self.session_role(child);
                    let name = self.session_name(child);
                    ui.separator();
                    ui.push_id(child, |ui| {
                        ui.horizontal(|ui| {
                            let color = kind.color(&p);
                            kit::pill(ui, Some(kind.icon()), kind.label(), color, style::tint(color, p.is_dark()));
                            ui.add(egui::Label::new(egui::RichText::new(&name).strong()).truncate()).on_hover_text(&name);
                        });
                        if let Some(pane) = self.panes.get(&child) {
                            let mut meta = Vec::new();
                            if let Some(agent) = pane.tracker.agent.or(pane.last_agent) { meta.push(agent.label().to_string()); }
                            if let Some(a) = &pane.active_profile { meta.push(a.clone()); }
                            if let Some(reported) = self.team.observed_model(child) {
                                meta.push(reported.to_string());
                            } else if let Some(requested) = self.team.link(child).and_then(|link| link.model.as_deref()) {
                                meta.push(tf("Requested: {}", &[requested]));
                            }
                            if let Some(status) = self.team.state(child) { meta.push(worker_status(status).into()); }
                            else { meta.push(super::status::text(pane.tracker.status)); }
                            if kind == Role::Child && !self.team.read_only(child) { meta.push(t("Manual control").into()); }
                            ui.weak(meta.join("  ·  "));
                        }
                        if self.team.model_mismatch(child) {
                            ui.colored_label(p.warn, t("Model mismatch"));
                        }
                        if let Some(report) = self.team.report(child) {
                            ui.collapsing(t("Last report"), |ui| { ui.label(report); });
                        }
                        if let Some((_, question)) = self.team.message_question(child) { ui.label(question); }
                        ui.horizontal_wrapped(|ui| {
                            let open = kit::button_ex(ui, kit::Kind::Secondary, Some(icons::ARROW_RIGHT), t("Open"), true);
                            #[cfg(debug_assertions)]
                            crate::devtest::record(format!("tree-open:{child}"), open.rect);
                            if open.clicked() {
                                self.actions.push(Action::FocusPane(child));
                                keep = false;
                            }
                            if kind == Role::Child {
                                let question = self.team.message_question(child).map(|(key, _)| key.to_owned());
                                let pane = &self.panes[&child];
                                if live && self.team.read_only(child) && (question.is_some() || self.team.can_assign(pane)) {
                                    let label = if question.is_some() { t("Answer question") } else { t("Send task") };
                                    let send = kit::button_ex(ui, kit::Kind::Ghost, None, label, true);
                                    #[cfg(debug_assertions)]
                                    crate::devtest::record(format!("tree-message:{child}"), send.rect);
                                    if send.clicked() {
                                        self.dialog = Some(Dialog::WorkerMessage {
                                            parent: id, child, generation: pane.generation, question,
                                            text: String::new(), error: String::new(),
                                        });
                                    }
                                }
                                if kit::button_ex(ui, kit::Kind::Ghost, Some(icons::X), t("Close child session"), true).clicked() {
                                    self.dialog = Some(Dialog::ConfirmClosePane(child, name));
                                }
                            }
                        });
                    });
                }
                if !trees.is_empty() {
                    ui.separator();
                    ui.weak(t("Project worktrees"));
                    for (wt, name, missing, path) in trees {
                        ui.horizontal(|ui| {
                            if !missing && kit::button_ex(ui, kit::Kind::Secondary, Some(icons::GIT_FORK), t("Open"), true).clicked() {
                                self.actions.push(Action::SelectProject(wt));
                                keep = false;
                            }
                            if missing { ui.colored_label(p.warn, t("missing")); }
                            ui.add(egui::Label::new(name).truncate()).on_hover_text(path);
                        });
                    }
                }
            });
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                if role != Role::Child && live && self.active == Some(project)
                    && kit::button_ex(ui, kit::Kind::Secondary, Some(Role::Child.icon()), t("Delegate to agent"), true).clicked()
                {
                    self.delegate_session(id);
                }
                if fork && kit::button_ex(ui, kit::Kind::Ghost, Some(Role::Branch.icon()), t("Branch with context"), true).clicked() {
                    self.actions.push(Action::ChatBranch(id));
                    keep = false;
                }
                if git && kit::button_ex(ui, kit::Kind::Ghost, Some(Role::Worktree.icon()), t("New worktree…"), true).clicked() {
                    self.actions.push(Action::ChatWorktree(id));
                    keep = false;
                }
            });
        });
        keep
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_sources_are_independent_of_tab_order_and_cycles_are_detached() {
        let parents = HashMap::from([(8, 3), (3, 1), (4, 4), (9, 7), (7, 9), (12, 9)]);
        assert_eq!(valid_parent(8, &parents), Some(3));
        assert_eq!(valid_parent(3, &parents), Some(1));
        for id in [1, 4, 7, 9, 12] { assert_eq!(valid_parent(id, &parents), None); }
    }
}
