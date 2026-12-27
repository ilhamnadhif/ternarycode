//! The worktree parts of the UI: Run Agent's new-worktree box, the worktree menu (the project
//! title, the sidebar, the palette), and the Merge, Remove and Setup dialogs.

use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Margin, RichText, Sense, Stroke, Ui, pos2, vec2};
use tc_core::ProjectId;
use tc_core::agent::AgentKind;
use tc_core::model::WorktreeSetup;

use super::dialogs::{self, W_FORM, W_LIST, ago, begin, body, field_label, footer, footer_left, header, hint, hint_link, mono_field};
use super::{icons, kit, style};
use crate::actions::Action;
use crate::app::App;
use crate::i18n::{t, tf};
use crate::worktree::{Facts, Form};

#[derive(Clone, Default)]
struct MergePreview {
    stat: (usize, u32, u32),
    warnings: Vec<String>,
    blocked: bool,
}

type MergeStatSlot = (String, std::sync::Arc<parking_lot::Mutex<Option<MergePreview>>>);

/// Width of the labels at the left of Run Agent's worktree box.
const LABEL_W: f32 = 64.0;

/// A line of a dialog's checks: an icon in its colour and what it says, wrapped (Small).
fn check(ui: &mut Ui, icon: &str, color: Color32, text: &str, muted: bool) {
    let p = style::pal(ui);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.label(RichText::new(icon).font(style::icon_font(14.0)).color(color));
        ui.add(egui::Label::new(RichText::new(text).size(style::SMALL).color(if muted { p.text_muted } else { p.text }).line_height(Some(16.0))).wrap());
    });
}

/// An inset well holding lines (a branch's state, programs to stop): padding 12, 8 apart.
fn well(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let p = style::pal(ui);
    egui::Frame::NONE
        .fill(p.inset)
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 8.0;
            add(ui);
        });
}

/// One line of a [`well`]: an icon (filled when `fill`) and Small text.
fn well_line(ui: &mut Ui, icon: &str, fill: bool, color: Color32, text: &str, text_color: Color32) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
    let font = if fill { style::icon_fill(14.0) } else { style::icon_font(14.0) };
    ui.painter().text(pos2(r.left() + 7.0, r.center().y), Align2::CENTER_CENTER, icon, font, color);
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), FontId::proportional(style::SMALL), text_color);
    job.wrap = egui::text::TextWrapping::truncate_at_width((r.width() - 22.0).max(20.0));
    let g = ui.painter().layout_job(job);
    ui.painter().galley(pos2(r.left() + 22.0, r.center().y - g.size().y / 2.0), g, text_color);
}

/// One line of text cut to `w` with "…" (a label in a row would grow to its whole length).
fn cut(ui: &mut Ui, text: &str, font: FontId, color: Color32, w: f32) -> egui::Response {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(w.max(20.0));
    let g = ui.painter().layout_job(job);
    let (r, resp) = ui.allocate_exact_size(vec2(g.size().x, 16.0), Sense::hover());
    ui.painter().galley(pos2(r.left(), r.center().y - g.size().y / 2.0), g, color);
    resp
}

/// A switch with its label after it (Body); quiet while off when `muted`.
fn switch_line(ui: &mut Ui, on: &mut bool, label: &str, muted: bool) {
    let p = style::pal(ui);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        kit::switch(ui, on);
        let c = if muted && !*on { p.text_faint } else { p.text };
        ui.label(RichText::new(label).size(style::BODY).color(c));
    });
}

impl App {
    pub(crate) fn clear_merge_preview(ctx: &egui::Context, id: ProjectId) {
        ctx.data_mut(|d| d.remove::<MergeStatSlot>(egui::Id::new(("merge-stat", id))));
    }

    /// Run Agent's "Skip permission prompts": the agent's own flag, remembered per agent.
    pub(super) fn skip_prompts_row(&mut self, ui: &mut Ui, agent: Option<AgentKind>) {
        let p = style::pal(ui);
        let flag = agent.and_then(tc_agent::sessions::skip_permissions_flag);
        let mut skip = agent.is_some_and(|a| self.skips_permissions(a)) && flag.is_some();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            let r = ui.add_enabled_ui(flag.is_some(), |ui| kit::switch(ui, &mut skip)).inner;
            #[cfg(debug_assertions)]
            if ui.is_rect_visible(r.rect) { crate::devtest::record("skip-permissions", r.rect); }
            if r.on_hover_text(t("The agent runs every tool without asking you.")).changed()
                && let Some(a) = agent
            {
                self.set_skips_permissions(a, skip);
            }
            ui.label(RichText::new(t("Skip permission prompts")).size(style::BODY).color(if flag.is_some() { p.text } else { p.text_faint }));
        });
        match flag {
            Some(f) if skip => {
                ui.label(RichText::new(tf("Adds {}: the agent runs every tool without asking you.", &[f])).size(style::SMALL).color(p.warn));
            }
            None => {
                ui.label(RichText::new(t("This agent has no option for this.")).size(style::SMALL).color(p.text_faint));
            }
            _ => {}
        }
    }

    pub(super) fn worktree_agent_row(&self, ui: &mut Ui, names: &[&str], selected: usize, account: Option<&str>, agent: Option<AgentKind>) -> Option<usize> {
        let p = style::pal(ui);
        let mut next = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            let (r, _) = ui.allocate_exact_size(vec2(LABEL_W, 30.0), Sense::hover());
            ui.painter().text(r.left_center(), Align2::LEFT_CENTER, t("Agent"), FontId::proportional(style::SMALL), p.text_muted);
            next = kit::select(ui, "worktree-agent", names[selected], names, 150.0);
            let bypass = agent.is_some_and(|a| self.default_chat_mode_for(a).is_some());
            let mut info = account.unwrap_or(t("Default account")).to_owned();
            if bypass { info = format!("{info} · {}", t("Bypass")); }
            let w = ui.available_width();
            cut(ui, &info, FontId::proportional(style::SMALL), if bypass { p.warn } else { p.text_muted }, w)
                .on_hover_text(if bypass { t("The agent runs every tool without asking you.") } else { t("Uses saved Run Agent settings.") });
        });
        next
    }

    /// Run Agent's new worktree: its name (and so its branch), the branch it starts from, its
    /// folder, the project's setup (Edit… opens it), and a notice on changes not committed in
    /// the project (they stay there). Returns whether Edit… was clicked.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn worktree_box(
        &mut self,
        ui: &mut Ui,
        root: ProjectId,
        root_name: &str,
        changed: usize,
        wt: &mut Form,
        base: &str,
        facts: Option<&Facts>,
        problem: Option<&str>,
        name_id: egui::Id,
    ) -> bool {
        let p = style::pal(ui);
        let mut edit = false;
        let folder = self.project(root).map(|r| crate::paths::contract_tilde(&self.worktree_dir(r, wt.name.trim()))).unwrap_or_default();
        let branch = self.worktree_branch(&wt.name);
        let config = self.worktree_setup_of(root);
        let setup = crate::worktree::setup_summary(&config);
        let width = ui.available_width();
        let frame = if wt.quick { egui::Frame::NONE } else {
            egui::Frame::NONE.fill(p.surface).stroke(Stroke::new(1.0, p.border))
                .corner_radius(CornerRadius::same(10)).inner_margin(Margin::same(13))
        };
        frame
            .show(ui, |ui| {
                let inner = ui.available_width();
                ui.set_width(inner);
                ui.spacing_mut().item_spacing.y = 10.0;
                let label = |ui: &mut Ui, text: &str, h: f32| {
                    let (r, _) = ui.allocate_exact_size(vec2(LABEL_W, h), Sense::hover());
                    ui.painter().text(r.left_center(), Align2::LEFT_CENTER, text, FontId::proportional(style::SMALL), p.text_muted);
                };
                let quiet = |ui: &mut Ui, text: &str, w: f32| cut(ui, text, style::mono(style::DATA), p.text_faint, w);
                // The name, and the branch it makes (or why it can't be).
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    label(ui, t("Name"), 30.0);
                    let mut name = wt.name.clone();
                    let field_w = if wt.quick { inner - LABEL_W - 10.0 } else { 200.0f32.min(inner - LABEL_W - 10.0) };
                    let r = kit::field(ui, name_id, &mut name, None, "", field_w, false);
                    #[cfg(debug_assertions)]
                    crate::devtest::record("worktree-name", r.rect);
                    if r.changed() {
                        wt.name = name.replace(char::is_whitespace, "-");
                        wt.typed = true;
                    }
                    if wt.quick { return; }
                    let rest = ui.available_width();
                    match problem {
                        Some(why) => {
                            ui.add(egui::Label::new(RichText::new(why).size(style::SMALL).color(p.err)).truncate());
                        }
                        None => {
                            quiet(ui, &tf("branch {}", &[&branch]), rest);
                        }
                    }
                });
                if wt.quick && let Some(why) = problem {
                    ui.horizontal(|ui| {
                        ui.add_space(LABEL_W + 10.0);
                        ui.add(egui::Label::new(RichText::new(why).size(style::SMALL).color(p.err)).wrap());
                    });
                }
                // The branch it starts from.
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    label(ui, t("From"), 30.0);
                    let branches = facts.map(|f| f.branches.clone()).unwrap_or_default();
                    let names: Vec<&str> = branches.iter().map(String::as_str).collect();
                    if names.is_empty() && facts.is_some() {
                        ui.label(RichText::new(t("Make a first commit in Changes.")).size(style::SMALL).color(p.warn));
                        return;
                    }
                    if let Some(i) = kit::select(ui, "worktree-base", base, &names, if wt.quick { 150.0 } else { 140.0 }) {
                        wt.base = branches.get(i).cloned();
                    }
                    if wt.quick && facts.is_some() {
                        let rest = ui.available_width();
                        quiet(ui, &format!("→ {branch}"), rest).on_hover_text(format!("{branch}\n{folder}"));
                        return;
                    }
                    let note = match facts.and_then(|f| f.last.get(base)) {
                        Some((short, time)) => {
                            let at = std::time::UNIX_EPOCH + std::time::Duration::from_secs((*time).max(0) as u64);
                            tf("last commit {} · {}", &[short, &tf("{} ago", &[&ago(at)])])
                        }
                        None if facts.is_none() => t("Reading the branches…").to_string(),
                        None => String::new(),
                    };
                    let rest = ui.available_width();
                    quiet(ui, &note, rest);
                });
                // Where it goes.
                if !wt.quick {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        label(ui, t("Folder"), 16.0);
                        quiet(ui, &folder, inner - LABEL_W - 10.0).on_hover_text(&folder);
                    });
                }
                // An empty setup only needs a link in the compact footer.
                if wt.quick && config.copy.is_empty() && config.run.is_empty() { return; }
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    label(ui, t("Setup"), 16.0);
                    let link_w = ui.painter().layout_no_wrap(t("Edit…").to_string(), style::medium(style::SMALL), Color32::PLACEHOLDER).size().x;
                    cut(ui, &setup, FontId::proportional(style::SMALL), p.text_muted, inner - LABEL_W - 20.0 - link_w).on_hover_text(&setup);
                    let link = ui.add(egui::Label::new(RichText::new(t("Edit…")).font(style::medium(style::SMALL)).color(p.accent_text)).sense(Sense::click()));
                    #[cfg(debug_assertions)]
                    crate::devtest::record("worktree-setup-edit", link.rect);
                    if link.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(t("What a new worktree of this project gets")).clicked() {
                        edit = true;
                    }
                });
            });
        // Strict SHA-256 trust gate for `.ternarycode.toml` `[worktree].setup`: never auto-run until approved.
        if let Some((cmd, hash)) = self.untrusted_repo_setup(root) {
            let dark = ui.visuals().dark_mode;
            let mut trust_now = false;
            egui::Frame::new()
                .fill(style::tint(p.warn, dark))
                .stroke(Stroke::new(1.0, p.warn))
                .corner_radius(CornerRadius::same(style::RADIUS))
                .inner_margin(Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.set_width((width - 24.0).max(120.0));
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(icons::SHIELD_WARNING).font(style::icon_font(14.0)).color(p.warn));
                            ui.label(RichText::new(t("Untrusted setup command in .ternarycode.toml")).font(style::medium(style::SMALL)).color(p.text));
                        });
                        ui.add_space(2.0);
                        ui.label(RichText::new(&cmd).font(style::mono(style::DATA)).color(p.text_muted));
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            let btn = kit::button_ex(ui, kit::Kind::Primary, Some(icons::SHIELD_CHECK), t("Trust & run setup"), true);
                            #[cfg(debug_assertions)]
                            crate::devtest::record("worktree-trust-setup", btn.rect);
                            if btn.clicked() {
                                trust_now = true;
                            }
                            ui.label(RichText::new(t("Skipped until you trust this command.")).size(style::SMALL).color(p.text_faint));
                        });
                    });
                });
            if trust_now {
                self.trust_repo_worktree_setup(root, hash);
            }
        } else if facts.and_then(|f| f.repo_config.as_ref()).is_some()
            && self.project(root).is_some_and(|proj| proj.worktree_setup.is_none())
        {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(RichText::new(icons::SHIELD_CHECK).font(style::icon_font(13.0)).color(p.ok));
                ui.label(RichText::new(t("Configured from .ternarycode.toml")).size(style::SMALL).color(p.text_faint));
            });
        }
        // Changes not committed in the project stay there.
        if changed > 0 && wt.quick {
            check(ui, icons::INFO, p.text_muted, &tf("Uncommitted changes stay in {}.", &[root_name]), true);
        } else if changed > 0 {
            let changes = crate::i18n::count(changed, t("1 uncommitted change"), t("{} uncommitted changes"));
            let title = tf("{} has {}", &[root_name, &changes]);
            let body = tf("They stay there: the worktree starts from {}’s last commit.", &[base]);
            kit::notice(ui, width, kit::Tone::Input, Some(icons::WARNING), &title, Some(&body), None, None, false);
        }
        edit
    }

    /// A worktree's menu: Review against its base, Merge, its path, its project, Remove. On its
    /// title in the project header, its row in the sidebar (right-click) and its Grid tile.
    pub fn worktree_menu(&mut self, ui: &mut Ui, id: ProjectId) {
        kit::menu_body(ui);
        let Some(w) = self.project(id) else { return };
        let Some(wt) = w.worktree.clone() else { return };
        let (missing, parent) = (w.missing, w.parent);
        let parent_name = parent.and_then(|x| self.project(x)).map(|x| x.name.clone()).unwrap_or_default();
        kit::menu_header(ui, &tf("Worktree · {}", &[&wt.branch]));
        if missing {
            if kit::menu_item(ui, Some(icons::TRASH), t("Remove from List"), None, true).clicked() {
                self.actions.push(Action::RemoveWorktreeNow(id, false));
                ui.close();
            }
            return;
        }
        if kit::menu_item(ui, Some(icons::GIT_MERGE), &tf("Merge into {}…", &[&wt.base]), None, false).clicked() {
            self.actions.push(Action::MergeWorktree(id));
            ui.close();
        }
        kit::menu_sep(ui);
        if kit::menu_item(ui, Some(icons::COPY), t("Copy Path"), None, false).clicked() {
            if let Some(path) = self.project(id).map(|x| x.path.to_string_lossy().into_owned()) {
                ui.ctx().copy_text(path);
            }
            ui.close();
        }
        let reveal = if cfg!(target_os = "macos") { t("Show in Finder") } else { t("Show in Folder") };
        if kit::menu_item(ui, Some(icons::FOLDER_OPEN), reveal, None, false).clicked() {
            self.actions.push(Action::RevealProject(id));
            ui.close();
        }
        if let Some(parent) = parent
            && kit::menu_item(ui, Some(icons::FOLDER_SIMPLE), &tf("Open {}", &[&parent_name]), None, false).clicked()
        {
            self.actions.push(Action::SelectProject(parent));
            ui.close();
        }
        kit::menu_sep(ui);
        if kit::menu_item(ui, Some(icons::TRASH), t("Remove Worktree…"), None, true).clicked() {
            self.actions.push(Action::RemoveWorktree(id));
            ui.close();
        }
    }

    /// Merging a worktree's branch: shows commits ahead, highlights uncommitted files with an
    /// optional 1-click Commit & Merge flow, blocks pointless empty merges, offers Remove Worktree
    /// when already merged, and previews the exact `git merge` command run in the parent project.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn merge_worktree_dialog(
        &mut self,
        ui: &mut Ui,
        id: ProjectId,
        test: &mut crate::worktree::TestOptions,
        commit_first: &mut Option<bool>,
        message: &mut String,
        message_init: &mut bool,
        committing: &mut bool,
        error: &mut Option<String>,
        enter: bool,
    ) -> bool {
        let p = style::pal(ui);
        let Some(w) = self.project(id) else { return false };
        let Some(wt) = w.worktree.clone() else { return false };
        let (name, git) = (w.name.clone(), w.git.clone());
        let parent = self.merge_destination(id);
        let parent_name = parent.map(|r| r.name.clone()).unwrap_or_default();
        let parent_git = parent.and_then(|r| r.git.clone());
        let path = w.path.clone();
        let dirty = self.worktree_dirty_files(id);
        let has_dirty = !dirty.is_empty();
        let (ahead, merged) = git.as_ref().map_or((0, false), |g| (g.ahead, g.merged));
        let already_merged = merged && ahead == 0 && !has_dirty;
        let nothing_to_merge = !merged && ahead == 0 && !has_dirty;
        let mut commit_on = has_dirty && commit_first.unwrap_or(ahead == 0);
        if has_dirty && !*message_init {
            *message = self.default_merge_commit_message(id);
            *message_init = true;
        }
        let mut keep = true;
        let testing = self.testing_merges.contains(&id);
        begin(ui, W_FORM);
        let sub = if already_merged {
            tf("All commits from {} are already in {}.", &[&wt.branch, &wt.base])
        } else if nothing_to_merge {
            tf("Make or commit changes in {} before merging into {}.", &[&name, &wt.base])
        } else if test.enabled {
            t("Test the combined commit in a temporary checkout. Merge only if the checks pass and both branches are unchanged.").into()
        } else if commit_on {
            tf("Commits your changes in {}, then runs git merge in a new tab of {}.", &[&name, &parent_name])
        } else {
            tf("TernaryCode types the command in a new tab of {}, so you see git and any conflict.", &[&parent_name])
        };
        if header(ui, icons::GIT_MERGE, p.accent, &tf("Merge {} into {}", &[&name, &wt.base]), Some(&sub)) {
            keep = false;
        }
        // What the merge brings: commits, files, lines (loaded asynchronously on dialog open).

        let stat_id = egui::Id::new(("merge-stat", id));
        let stat_slot = match ui.data(|d| d.get_temp::<MergeStatSlot>(stat_id)).filter(|(b, _)| b == &wt.base) {
            Some((_, slot)) => slot,
            None => {
                let slot = std::sync::Arc::new(parking_lot::Mutex::new(None));
                ui.data_mut(|d| d.insert_temp(stat_id, (wt.base.clone(), slot.clone())));
                let slot_bg = slot.clone();
                let path = path.clone();
                let destination = parent.map(|p| p.path.clone());
                let base = wt.base.clone();
                let ctx = ui.ctx().clone();
                let siblings: Vec<_> = self.projects.iter().filter(|p| p.id != id && p.parent == w.parent && p.worktree.is_some() && !p.missing)
                    .map(|p| (p.name.clone(), p.path.clone())).collect();
                self.rt.spawn_blocking(move || {
                    use tc_git::worktree as git;
                    let mut preview = MergePreview { stat: git::diff_stat(&path, &base, "HEAD").unwrap_or_default(), ..Default::default() };
                    let base = format!("refs/heads/{base}");
                    let touched = git::touched(&path, &base);
                    for (name, other) in std::iter::once((base.clone(), None)).chain(siblings.into_iter().map(|(n,d)| (n,Some(d)))) {
                        let rev = other.as_ref().and_then(|d| git::head(d)).unwrap_or_else(|| base.clone());
                        if other.is_some() && git::is_ancestor(&path, &rev, &base)
                            && other.as_ref().is_some_and(|d| git::dirty_files(d).is_ok_and(|paths| paths.is_empty())) { continue; }
                        let name = name.strip_prefix("refs/heads/").unwrap_or(&name);
                        let target = if other.is_none() { destination.as_deref() } else { None };
                        let conflicts = git::merge_conflicts(&path, &rev, "HEAD", target);
                        if other.is_none() { preview.blocked = !conflicts.as_ref().is_ok_and(|paths| paths.is_empty()); }
                        let message = match conflicts {
                            Ok(paths) if !paths.is_empty() => Some(tf("Merge conflict with {} · {}", &[name, &paths.join(", ")])),
                            Err(e) => Some(tf("Merge check failed for {} · {}", &[name, &e])),
                            _ => other.and_then(|dir| {
                                let theirs = git::touched(&dir, &base).ok()?;
                                let mut shared: Vec<_> = touched.as_ref().ok()?.intersection(&theirs).cloned().collect();
                                shared.sort();
                                (!shared.is_empty()).then(|| tf("Files also edited in {} · {}", &[name, &shared.join(", ")]))
                            }),
                        };
                        if let Some(message) = message { preview.warnings.push(message); }
                    }
                    *slot_bg.lock() = Some(preview);
                    ctx.request_repaint();
                });
                slot
            }
        };
        let preview = stat_slot.lock().clone();
        let stat = preview.as_ref().map(|s| s.stat).unwrap_or_default();
        body(ui, |ui| {
            let full = ui.available_width();
            if let Some(info) = &preview {
                if !info.warnings.is_empty() {
                    egui::ScrollArea::vertical().id_salt(("merge-conflicts",id)).max_height(92.0).show(ui, |ui| {
                        for warning in &info.warnings { check(ui, icons::WARNING, p.warn, warning, false); }
                    });
                }
            } else { ui.label(t("Checking worktrees…")); }
            let files = git.as_ref().map_or(0, |g| g.branch_files.max(stat.0));
            if ahead > 0 {
                // "2 commits · 3 files · +81 −2" and its share.
                let (rect, _) = ui.allocate_exact_size(vec2(full, 16.0), Sense::hover());
                let painter = ui.painter();
                let text = format!(
                    "{} · {} · +{} −{}",
                    crate::i18n::count(ahead, t("1 commit"), t("{} commits")),
                    crate::i18n::count(files, t("1 file"), t("{} files")),
                    stat.1,
                    stat.2
                );
                let g = painter.layout_no_wrap(text, style::mono(style::DATA), p.text_muted);
                let gw = g.size().x;
                painter.galley(pos2(rect.left(), rect.center().y - g.size().y / 2.0), g, p.text_muted);
                super::review::paint_share(painter, pos2(rect.left() + gw + 10.0, rect.center().y), stat.1, stat.2, &p);
            } else if already_merged {
                kit::notice(
                    ui,
                    full,
                    kit::Tone::Done,
                    Some(icons::CHECK_CIRCLE),
                    &tf("{} is merged into {}", &[&wt.branch, &wt.base]),
                    Some(t("Nothing left to merge. You can safely remove this worktree.")),
                    None,
                    None,
                    false,
                );
            } else if nothing_to_merge {
                well(ui, |ui| {
                    well_line(ui, icons::INFO, false, p.text_faint, &tf("{} has no commits or uncommitted changes yet.", &[&wt.branch]), p.text_muted);
                });
            }

            if has_dirty {
                let dirty_title = if dirty.len() == 1 {
                    tf("1 uncommitted file in {}", &[&name])
                } else {
                    tf("{} uncommitted files in {}", &[&dirty.len().to_string(), &name])
                };
                if ahead == 0 {
                    kit::notice(
                        ui,
                        full,
                        kit::Tone::Input,
                        Some(icons::WARNING),
                        &dirty_title,
                        Some(t("git merge only merges commits — commit them first to merge.")),
                        None,
                        None,
                        false,
                    );
                }
                // Compact list of uncommitted files in the worktree (up to 4 shown).
                well(ui, |ui| {
                    let inner_w = ui.available_width();
                    if ahead > 0 {
                        ui.label(RichText::new(&dirty_title).font(style::medium(style::SMALL)).color(p.text));
                    }
                    for f in dirty.iter().take(4) {
                        let change = git.as_ref().and_then(|g| g.changes.get(&path.join(f)).copied());
                        let (letter, color) = change.map_or(("M", p.accent_text), |c| (c.letter(), super::explorer_ui::change_color(c, &p)));
                        let (r, _) = ui.allocate_exact_size(vec2(inner_w, 18.0), Sense::hover());
                        let painter = ui.painter();
                        let lg = painter.layout_no_wrap(letter.to_string(), style::mono_semibold(style::DATA), color);
                        let x = r.left() + lg.size().x + 8.0;
                        painter.galley(pos2(r.left(), r.center().y - lg.size().y / 2.0), lg, color);
                        let mut job = egui::text::LayoutJob::simple_singleline(f.clone(), style::mono(style::DATA), p.text_muted);
                        job.wrap = egui::text::TextWrapping::truncate_at_width((r.right() - x).max(20.0));
                        let fg = painter.layout_job(job);
                        painter.galley(pos2(x, r.center().y - fg.size().y / 2.0), fg, p.text_muted);
                    }
                    if dirty.len() > 4 {
                        let more = tf("{} more", &[&(dirty.len() - 4).to_string()]);
                        ui.label(RichText::new(more).size(style::SMALL).color(p.text_faint));
                    }
                });
                let prev = commit_on;
                ui.add_enabled_ui(!*committing, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        let _sw = kit::switch(ui, &mut commit_on);
                        #[cfg(debug_assertions)]
                        crate::devtest::record("merge-commit-toggle", _sw.rect);
                        ui.label(RichText::new(tf("Commit changes in {} before merging", &[&name])).size(style::BODY).color(p.text));
                    });
                });
                if commit_on != prev {
                    *commit_first = Some(commit_on);
                    *error = None;
                }
                if commit_on {
                    field_label(ui, t("Commit message"));
                    let msg_id = egui::Id::new(("merge-commit-msg", id));
                    let resp = ui
                        .add_enabled_ui(!*committing, |ui| kit::field(ui, msg_id, message, None, t("Describe your changes…"), full, false))
                        .inner;
                    #[cfg(debug_assertions)]
                    crate::devtest::record("merge-commit-msg", resp.rect);
                    if resp.changed() {
                        *error = None;
                    }
                    if let Some(err) = error.as_ref() {
                        let clipped = match err.char_indices().nth(600) {
                            Some((cut, _)) => format!("{}…", &err[..cut]),
                            None => err.clone(),
                        };
                        kit::notice(ui, full, kit::Tone::Failed, Some(icons::X_CIRCLE), t("Commit failed"), Some(&clipped), None, None, false);
                    }
                } else if ahead > 0 {
                    let note = if dirty.len() == 1 {
                        tf("1 uncommitted file in {} stays there and will not be merged.", &[&name])
                    } else {
                        tf("{} uncommitted files in {} stay there and will not be merged.", &[&dirty.len().to_string(), &name])
                    };
                    check(ui, icons::INFO, p.text_faint, &note, true);
                }
            }

            if !already_merged && !nothing_to_merge {
                ui.add_space(5.0);
                let _toggle = ui.checkbox(&mut test.enabled,t("Test before merging"));
                #[cfg(debug_assertions)]
                crate::devtest::record("merge-test-toggle",_toggle.rect);
                if test.enabled {
                    ui.add_space(5.0);
                    let _field = ui.add(egui::TextEdit::singleline(&mut test.command)
                        .desired_width(full).font(egui::TextStyle::Monospace).hint_text(t("Test command, e.g. cargo test --locked")));
                    #[cfg(debug_assertions)]
                    crate::devtest::record("merge-test-command",_field.rect);
                    hint(ui, t("Runs local code with your permissions. Only test trusted changes."));
                    if has_dirty { hint(ui,t("Commit the worktree first to test its exact contents.")); }
                    if self.can_clean_worker(id) {
                        let _clean = ui.checkbox(&mut test.cleanup,t("Remove clean agent checkout after success · keep branch"));
                        #[cfg(debug_assertions)]
                        crate::devtest::record("merge-test-cleanup",_clean.rect);
                    } else { test.cleanup = false; }
                }
            }
            if (ahead > 0 || commit_on) && !test.enabled {
                // The command it types once ready to merge.
                let cmd = format!("$ git merge --no-ff --no-edit --no-overwrite-ignore {}", wt.branch);
                let (r, resp) = ui.allocate_exact_size(vec2(full, 36.0), Sense::hover());
                ui.painter().rect_filled(r, CornerRadius::same(8), p.inset);
                let mut job = egui::text::LayoutJob::simple_singleline(cmd.clone(), style::mono(style::MONO), p.text);
                job.wrap = egui::text::TextWrapping::truncate_at_width(r.width() - 24.0);
                let g = ui.painter().layout_job(job);
                ui.painter().galley(pos2(r.left() + 12.0, r.center().y - g.size().y / 2.0), g, p.text);
                resp.on_hover_text(cmd);
                if let Some(b) = parent_git.as_ref().map(|g| g.branch.clone())
                    && b != wt.base
                {
                    let title = tf("{} is on {}, not {}", &[&parent_name, &b, &wt.base]);
                    kit::notice(ui, full, kit::Tone::Input, Some(icons::WARNING), &title, Some(&tf("The merge goes into {}.", &[&b])), None, None, false);
                }
                let parent_changed = parent_git.as_ref().map_or(0, |g| g.changed);
                if parent_changed > 0 {
                    let changes = crate::i18n::count(parent_changed, t("1 uncommitted change"), t("{} uncommitted changes"));
                    let title = tf("{} has {}", &[&parent_name, &changes]);
                    kit::notice(ui, full, kit::Tone::Input, Some(icons::WARNING), &title, Some(t("git stops if the merge touches them.")), None, None, false);
                }
            }
        });
        let blocked = preview.as_ref().is_some_and(|p| p.blocked);
        let can_merge = !testing && !blocked && preview.is_some() && if test.enabled {
            !has_dirty && ahead > 0 && !test.command.trim().is_empty() && !*committing
        } else if commit_on {
            !message.trim().is_empty() && !*committing
        } else {
            ahead > 0 && !*committing
        };
        let mut ok = false;
        let mut review = false;
        footer_left(
            ui,
            |ui| {
                if has_dirty && !*committing {
                    let r = hint_link(ui, t("Review first"));
                    #[cfg(debug_assertions)]
                    crate::devtest::record("merge-review-first", r.rect);
                    review = r.clicked();
                } else if test.enabled {
                    hint(ui, t("Checks run for up to 15 minutes"));
                } else if ahead > 0 {
                    hint(ui, &tf("Opens a new tab in {}", &[&parent_name]));
                } else {
                    dialogs::esc_hint(ui);
                }
            },
            |ui| {
                if already_merged {
                    let r = kit::button_keys(ui, kit::Kind::Primary, Some(icons::TRASH), t("Remove Worktree…"), Some("↵"), false);
                    #[cfg(debug_assertions)]
                    crate::devtest::record("dialog-ok", r.rect);
                    ok = r.clicked();
                } else {
                    let label = if testing { t("Testing…") } else if blocked { t("Resolve conflicts first") }
                    else if test.enabled { t("Test & Merge") } else if *committing {
                        t("Committing…")
                    } else if commit_on {
                        t("Commit & Merge")
                    } else if nothing_to_merge {
                        t("Nothing to merge")
                    } else {
                        t("Merge in terminal")
                    };
                    let r = ui
                        .add_enabled_ui(can_merge, |ui| kit::button_keys(ui, kit::Kind::Primary, None, label, (can_merge && !test.enabled).then_some("↵"), false))
                        .inner;
                    #[cfg(debug_assertions)]
                    {
                        crate::devtest::record("dialog-ok", r.rect);
                        if blocked { crate::devtest::record("merge-blocked", r.rect); }
                    }
                    ok = r.clicked() && can_merge;
                }
                if kit::secondary(ui, None, t("Cancel")).clicked() {
                    keep = false;
                }
            },
        );
        if review {
            Self::clear_merge_preview(ui.ctx(), id);
            self.actions.push(Action::SelectProject(id));
            self.actions.push(Action::Review);
            return false;
        }
        if already_merged && (ok || enter) {
            Self::clear_merge_preview(ui.ctx(), id);
            self.actions.push(Action::RemoveWorktree(id));
            return false;
        }
        if can_merge && (ok || (enter && !test.enabled)) {
            if test.enabled {
                self.test_and_merge(id, test);
                keep = false;
            } else if commit_on {
                *committing = true;
                *error = None;
                self.actions.push(Action::CommitAndMergeWorktree(id, message.trim().to_string()));
            } else {
                Self::clear_merge_preview(ui.ctx(), id);
                self.actions.push(Action::MergeWorktreeNow(id));
                keep = false;
            }
        }
        if !keep {
            Self::clear_merge_preview(ui.ctx(), id);
        }
        keep
    }

    /// Removing a worktree. With nothing to lose (its branch merged or without commits, nothing
    /// uncommitted): its folder goes, and its branch too unless kept. Else what would be lost is
    /// named first, and its branch is kept unless chosen otherwise.
    pub(super) fn remove_worktree_dialog(&mut self, ui: &mut Ui, id: ProjectId, branch: &mut Option<bool>) -> bool {
        let p = style::pal(ui);
        let Some(w) = self.project(id) else { return false };
        let Some(wt) = w.worktree.clone() else { return false };
        let name = w.name.clone();
        let w_path = w.path.clone();
        let place = crate::paths::contract_tilde(&w.path);
        let (merged, ahead) = w.git.as_ref().map_or((false, 0), |g| (g.merged, g.ahead));
        let uncommitted = self.worktree_dirty_files(id);
        let running: Vec<String> = w.panes().iter().filter_map(|x| self.panes.get(x)).filter_map(crate::pane::Pane::busy_with).collect();
        let unmerged = ahead > 0 && !merged;
        let safe = uncommitted.is_empty() && !unmerged;
        begin(ui, W_LIST);
        // Until the user flips it, the switch follows what git says now (its numbers may come
        // after the dialog opened): a branch with commits not merged is kept.
        let mut choice = branch.unwrap_or(merged);
        let delete = &mut choice;
        let mut keep = true;
        let (mut remove, mut review) = (false, false);
        let title = tf("Remove the worktree {}?", &[&name]);
        if safe {
            if header(ui, icons::TRASH, p.err, &title, Some(&tf("Its folder is deleted: {}", &[&place]))) {
                keep = false;
            }
            body(ui, |ui| {
                well(ui, |ui| {
                    if merged {
                        well_line(ui, icons::CHECK_CIRCLE, true, p.ok, &tf("{} is merged into {}", &[&wt.branch, &wt.base]), p.text);
                    } else {
                        well_line(ui, icons::INFO, false, p.text_faint, &tf("Keeping branch {}", &[&wt.branch]), p.text);
                    }
                    for r in &running {
                        well_line(ui, icons::STOP, false, p.text_faint, &tf("{} · it is stopped", &[r]), p.text_muted);
                    }
                });
                if merged { switch_line(ui, delete, &tf("Delete the branch {} too", &[&wt.branch]), false); }
            });
            let (cancel, ok) = footer(ui, None, t("Remove worktree"), dialogs::Confirm::Danger, true);
            remove = ok;
            if cancel {
                keep = false;
            }
        } else {
            let sub = tf("{} has work that is not in {}. The branch is kept, so you can merge it later.", &[&wt.branch, &wt.base]);
            if header(ui, icons::TRASH, p.err, &title, Some(&sub)) {
                keep = false;
            }
            // Its commits not merged (loaded asynchronously when the dialog opens).
            type RemoveCommitsSlot = (String, std::sync::Arc<parking_lot::Mutex<Option<Vec<(String, String)>>>>);
            let commits_id = egui::Id::new(("remove-commits", id));
            let commits_slot = match ui.data(|d| d.get_temp::<RemoveCommitsSlot>(commits_id)).filter(|(b, _)| b == &wt.base) {
                Some((_, slot)) => slot,
                None => {
                    let slot = std::sync::Arc::new(parking_lot::Mutex::new(None));
                    ui.data_mut(|d| d.insert_temp(commits_id, (wt.base.clone(), slot.clone())));
                    let slot_bg = slot.clone();
                    let w_path_bg = w_path.clone();
                    let base_bg = wt.base.clone();
                    let ctx = ui.ctx().clone();
                    self.rt.spawn_blocking(move || {
                        let c: Vec<(String, String)> = tc_git::worktree::merge_base(&w_path_bg, &base_bg, "HEAD")
                            .and_then(|fork| tc_git::worktree::commits(&w_path_bg, &fork, "HEAD"))
                            .map(|cs| cs.into_iter().map(|c| (c.short, c.subject)).collect())
                            .unwrap_or_default();
                        *slot_bg.lock() = Some(c);
                        ctx.request_repaint();
                    });
                    slot
                }
            };
            let commits: Vec<(String, String)> = commits_slot.lock().clone().unwrap_or_default();
            let git_changes = self.project(id).and_then(|x| x.git.clone());
            let max_list_h = (ui.ctx().content_rect().height() - 300.0).clamp(160.0, 380.0);
            body(ui, |ui| {
                // What would be lost or left behind, in one scrollable well so short windows never
                // clip the footer.
                egui::ScrollArea::vertical().id_salt(("remove-wt-scroll", id)).max_height(max_list_h).auto_shrink([false, true]).show(ui, |ui| {
                    well(ui, |ui| {
                        let full = ui.available_width();
                        let mut first = true;
                        let section = |ui: &mut Ui, text: &str, first: &mut bool| {
                            if !*first {
                                let (r, _) = ui.allocate_exact_size(vec2(full, 1.0), Sense::hover());
                                ui.painter().hline(r.x_range(), r.center().y, Stroke::new(1.0, p.border));
                            }
                            *first = false;
                            ui.label(RichText::new(text).font(style::medium(style::SMALL)).color(p.text));
                        };
                        // A line: a mark (a commit, a change's letter) and its text.
                        let line = |ui: &mut Ui, mark: (&str, Color32), text: &str, mono: bool| {
                            let (r, _) = ui.allocate_exact_size(vec2(full, 18.0), Sense::hover());
                            let painter = ui.painter();
                            let mut x = r.left();
                            if !mark.0.is_empty() {
                                let font = if mono { style::mono_semibold(style::DATA) } else { style::mono(style::DATA) };
                                let g = painter.layout_no_wrap(mark.0.to_string(), font, mark.1);
                                x += g.size().x + 8.0;
                                painter.galley(pos2(r.left(), r.center().y - g.size().y / 2.0), g, mark.1);
                            }
                            let font = if mono { style::mono(style::DATA) } else { FontId::proportional(style::SMALL) };
                            let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), font, p.text_muted);
                            job.wrap = egui::text::TextWrapping::truncate_at_width((r.right() - x).max(20.0));
                            let g = painter.layout_job(job);
                            painter.galley(pos2(x, r.center().y - g.size().y / 2.0), g, p.text_muted);
                        };
                        if unmerged {
                            section(ui, &crate::i18n::count(ahead, t("1 commit to merge"), t("{} commits to merge")), &mut first);
                            for (short, subject) in commits.iter().take(5) {
                                line(ui, (short, p.accent_text), subject, false);
                            }
                            if commits.len() > 5 {
                                line(ui, ("", p.text_faint), &tf("{} more", &[&(commits.len() - 5).to_string()]), false);
                            }
                        }
                        if !uncommitted.is_empty() {
                            section(ui, &crate::i18n::count(uncommitted.len(), t("1 file is not committed"), t("{} files are not committed")), &mut first);
                            for f in uncommitted.iter().take(5) {
                                let change = git_changes.as_ref().and_then(|g| g.changes.get(&w_path.join(f)).copied());
                                let (letter, color) = change.map_or(("M", p.accent_text), |c| (c.letter(), super::explorer_ui::change_color(c, &p)));
                                line(ui, (letter, color), f, true);
                            }
                            if uncommitted.len() > 5 {
                                line(ui, ("", p.text_faint), &tf("{} more", &[&(uncommitted.len() - 5).to_string()]), false);
                            }
                        }
                        if !running.is_empty() {
                            section(ui, t("Stopped"), &mut first);
                            for r in &running {
                                line(ui, ("", p.text_faint), r, false);
                            }
                        }
                    });
                });
                if merged { switch_line(ui, delete, &tf("Delete the branch {} too", &[&wt.branch]), true); }
            });
            footer_left(
                ui,
                |ui| {
                    review = hint_link(ui, t("Review first")).clicked();
                },
                |ui| {
                    let r = kit::button_ex(ui, kit::Kind::Danger, None, t("Remove anyway"), false);
                    #[cfg(debug_assertions)]
                    crate::devtest::record("dialog-ok", r.rect);
                    remove = r.clicked();
                    if kit::secondary(ui, None, t("Cancel")).clicked() {
                        keep = false;
                    }
                },
            );
            if !keep || remove || review {
                ui.data_mut(|d| d.remove::<RemoveCommitsSlot>(commits_id));
            }
        }
        if choice != branch.unwrap_or(merged) {
            *branch = Some(choice);
        }
        if remove {
            self.actions.push(Action::RemoveWorktreeNow(id, choice));
            keep = false;
        }
        if review {
            self.actions.push(Action::SelectProject(id));
            self.actions.push(Action::Review);
            keep = false;
        }
        keep
    }

    /// What a new worktree of a project gets: files git ignores copied from it (chips; the
    /// ignored names at its top can be added with a click), and a command run in it first.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn worktree_setup_dialog(
        &mut self,
        ui: &mut Ui,
        id: ProjectId,
        copy: &mut Vec<String>,
        adding: &mut Option<String>,
        run: &mut String,
        fresh: &mut bool,
        enter: bool,
    ) -> bool {
        let p = style::pal(ui);
        let Some(w) = self.project(id) else { return false };
        let (name, path) = (w.name.clone(), w.path.clone());
        let facts = self.worktree_facts(&path).cloned();
        let ignored = facts.as_ref().map(|f| f.ignored.clone()).unwrap_or_default();
        // Never set for this project: its defaults, once the repository is read.
        if *fresh && facts.is_some() {
            *fresh = false;
            if copy.is_empty() {
                *copy = self.worktree_setup_of(id).copy;
            }
        }
        let mut keep = true;
        begin(ui, W_FORM);
        if header(ui, icons::GIT_FORK, p.accent, &tf("Worktree setup · {}", &[&name]), Some(t("A new worktree starts from a commit: files git ignores are not in it."))) {
            keep = false;
        }
        let add_id = egui::Id::new("worktree-setup-add");
        let mut typing = false;
        body(ui, |ui| {
            field_label(ui, &tf("Copy from {}", &[&name]));
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                let mut gone = None;
                for (i, item) in copy.iter().enumerate() {
                    let g = ui.painter().layout_no_wrap(item.clone(), style::mono(style::DATA), p.text);
                    let (r, _) = ui.allocate_exact_size(vec2(8.0 + g.size().x + 6.0 + 10.0 + 8.0, 24.0), Sense::hover());
                    ui.painter().rect_filled(r, CornerRadius::same(style::RADIUS), p.subtle);
                    ui.painter().galley(pos2(r.left() + 8.0, r.center().y - g.size().y / 2.0), g, p.text);
                    let x = egui::Rect::from_center_size(pos2(r.right() - 8.0 - 5.0, r.center().y), vec2(14.0, 14.0));
                    let xr = ui.interact(x, egui::Id::new(("setup-chip", i)), Sense::click()).on_hover_text(t("Don’t copy it"));
                    ui.painter().text(x.center(), Align2::CENTER_CENTER, icons::X, style::icon_font(10.0), if xr.hovered() { p.text } else { p.text_faint });
                    if xr.clicked() {
                        gone = Some(i);
                    }
                }
                if let Some(i) = gone {
                    copy.remove(i);
                }
                match adding {
                    Some(text) => {
                        let r = kit::field(ui, add_id, text, None, ".env.local", 140.0, true);
                        typing = r.has_focus() || r.lost_focus();
                        if !r.has_focus() && !r.lost_focus() && text.is_empty() {
                            r.request_focus();
                        }
                        if r.lost_focus() {
                            let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
                            if !esc {
                                let item = text.trim().to_string();
                                if !item.is_empty() && !copy.contains(&item) {
                                    copy.push(item);
                                }
                            }
                            *adding = None;
                        }
                    }
                    None => {
                        if kit::button_ex(ui, kit::Kind::Ghost, Some(icons::PLUS), t("Add…"), true).clicked() {
                            *adding = Some(String::new());
                        }
                    }
                }
            });
            // What git ignores here: a click adds it.
            let others: Vec<&String> = ignored.iter().filter(|n| !copy.contains(n)).collect();
            if !others.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(6.0, 2.0);
                    ui.label(RichText::new(t("Ignored here:")).size(style::SMALL).color(p.text_faint));
                    for (i, n) in others.iter().enumerate() {
                        if i > 0 {
                            ui.label(RichText::new("·").font(style::mono(style::DATA)).color(p.text_faint));
                        }
                        let r = ui.add(egui::Label::new(RichText::new(n.as_str()).font(style::mono(style::DATA)).color(p.accent_text)).sense(Sense::click()));
                        if r.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(t("Copy it into new worktrees")).clicked() {
                            copy.push((*n).clone());
                        }
                    }
                });
            }
            field_label(ui, t("Then run, in the new worktree"));
            let w = ui.available_width();
            mono_field(ui, egui::Id::new("worktree-setup-run"), run, "npm install", w);
            ui.add(
                egui::Label::new(
                    RichText::new(t("Runs in the worktree’s first tab before the agent starts; you see its output. Saved in TernaryCode for this project, not in the repository."))
                        .size(style::SMALL)
                        .color(p.text_faint)
                        .line_height(Some(16.0)),
                )
                .wrap(),
            );
        });
        let mut save = enter && !typing;
        let (cancel, ok) = footer(ui, None, t("Save"), dialogs::Confirm::Primary, true);
        save |= ok;
        if cancel {
            keep = false;
        }
        if save {
            let setup = WorktreeSetup { copy: copy.clone(), run: run.trim().to_string() };
            self.actions.push(Action::SetWorktreeSetup(id, setup));
            keep = false;
        }
        keep
    }
}
