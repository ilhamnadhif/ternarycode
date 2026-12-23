//! Browser profiles: logins, cookies and site data of their own. Default is the store pages used
//! before profiles existed; the user makes others (Settings → Browser, the profile chip in a
//! browser's toolbar, a project's menu). One of them is Global: every project uses it unless the
//! project picks its own; a worktree uses its project's. Everything that opens a page in a
//! project uses the project's profile: the user, its agents, sign-in pop-ups (they share the
//! page's store), links from its terminals.
//!
//! A page's web view is built in its project's profile (`Browser::store`); when that changes
//! (another choice, Global changed, the profile deleted) its view is let go and built again at
//! the same address (`reconcile_web_stores`).

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use eframe::egui::{self, Align2, Color32, CornerRadius, Sense, Stroke, Ui, pos2, vec2};
use tc_core::model::{WEB_DEFAULT, WebProfile, web_profile_of};
use tc_core::{PaneId, ProjectId};

use crate::actions::Action;
use crate::app::{App, Dialog};
use crate::i18n::{t, tf};
use crate::ui::{icons, kit, style};

/// How many profiles colours there are (`WebProfile::color`); 0 is Default's grey.
pub const COLORS: u8 = 7;

// The compact and named buttons share the same avatar and caret positions.
const CHIP_INSET: f32 = 4.0;
const CHIP_AVATAR: f32 = 16.0;
const CHIP_GAP: f32 = 6.0;
const CHIP_CARET: f32 = 12.0;
const CHIP_WIDTH: f32 = CHIP_INSET + CHIP_AVATAR + CHIP_GAP + CHIP_CARET + 6.0;

/// A profile's colour: 0 grey (Default's), then blue, green, amber, red, purple, cyan.
pub fn color(i: u8, p: &style::Palette, dark: bool) -> Color32 {
    match i % COLORS {
        1 => p.info,
        2 => p.ok,
        3 => p.warn,
        4 => p.err,
        5 => {
            if dark {
                Color32::from_rgb(0xb1, 0x8c, 0xf5)
            } else {
                Color32::from_rgb(0x6b, 0x45, 0xc2)
            }
        }
        6 => p.cooldown,
        _ => p.folder,
    }
}

/// A profile's mark: a disc in its colour with its name's first letter.
pub fn paint_avatar(painter: &egui::Painter, center: egui::Pos2, radius: f32, name: &str, fill: Color32, dark: bool) {
    painter.circle_filled(center, radius, fill);
    let letter: String = name.trim().chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
    let ink = if dark { Color32::from_rgb(0x0d, 0x0d, 0x0f) } else { Color32::WHITE };
    painter.text(center, Align2::CENTER_CENTER, letter, style::semibold((radius * 1.05).round().max(8.0)), ink);
}

/// 16 bytes no other profile has (a new profile's id).
fn random_bytes() -> [u8; 16] {
    use std::hash::{BuildHasher, Hasher};
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let mut out = [0u8; 16];
    for (i, chunk) in out.chunks_mut(8).enumerate() {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u128(now);
        h.write_u64(N.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
        h.write_usize(i);
        chunk.copy_from_slice(&h.finish().to_le_bytes());
    }
    out
}

/// A name as a profile keeps it: one line, 40 characters at most.
fn clean_name(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(40).collect()
}

/// What the agent of a page hears when the page is built again in another profile.
const SWITCHED: &str = "The page loaded again in another browser profile: the user switched this project's browser profile in TernaryCode (its logins and cookies are another account's now). Call browser_snapshot to see the page as it is now.";

/// How often deleting a profile's data is tried while the engine still holds it.
const SWEEP_EVERY: Duration = Duration::from_secs(5);

impl App {
    /// The browser profile chosen for a project's pages (a worktree: its project's choice).
    pub fn web_choice(&self, project: ProjectId) -> Option<String> {
        let p = self.project(project)?;
        let owner = p.parent.and_then(|x| self.project(x)).unwrap_or(p);
        owner.web_profile.clone()
    }

    /// The profile a project's pages are kept in now: none for Default (always where profiles
    /// can't be had, `browser::profiles_supported`).
    pub fn web_store_of(&self, project: ProjectId) -> Option<String> {
        if !crate::browser::profiles_supported() {
            return None;
        }
        let choice = self.web_choice(project);
        web_profile_of(choice.as_deref(), self.settings.web_profile.as_deref(), &self.settings.web_profiles).map(|p| p.id.clone())
    }

    /// Every project's profile now (`web_store_of`), for a frame's pages.
    pub fn web_stores(&self) -> HashMap<ProjectId, Option<String>> {
        self.projects.iter().map(|p| (p.id, self.web_store_of(p.id))).collect()
    }

    /// A profile's name (`store` none: Default's).
    pub fn web_profile_name(&self, store: Option<&str>) -> String {
        match store {
            None => self.settings.web_default_name.clone().filter(|n| !n.trim().is_empty()).unwrap_or_else(|| t("Default").to_string()),
            Some(id) => self.settings.web_profiles.iter().find(|p| p.id == id).map_or_else(|| t("Default").to_string(), |p| p.name.clone()),
        }
    }

    /// A profile's colour index (`store` none: Default's grey).
    pub fn web_profile_color(&self, store: Option<&str>) -> u8 {
        store.and_then(|id| self.settings.web_profiles.iter().find(|p| p.id == id)).map_or(0, |p| p.color)
    }

    /// The Global profile (none: Default), as it is used (a Global that is gone: Default).
    pub fn global_web_store(&self) -> Option<String> {
        web_profile_of(None, self.settings.web_profile.as_deref(), &self.settings.web_profiles).map(|p| p.id.clone())
    }

    /// A profile by its name as a store (`Some(None)`: "default", Default; none: no such
    /// profile).
    pub fn web_store_named(&self, name: &str) -> Option<Option<String>> {
        if name.eq_ignore_ascii_case(WEB_DEFAULT) {
            return Some(None);
        }
        self.settings.web_profiles.iter().find(|p| p.name == name).map(|p| Some(p.id.clone()))
    }

    /// Whether the browser shows its profile chip: profiles can be had here and the user made one.
    pub fn web_profiles_shown(&self) -> bool {
        crate::browser::profiles_supported() && !self.settings.web_profiles.is_empty()
    }

    /// The projects (not worktrees) whose pages use `store` now, by name.
    pub fn projects_on_store(&self, store: Option<&str>) -> Vec<(ProjectId, String)> {
        self.projects.iter().filter(|p| p.parent.is_none() && self.web_store_of(p.id).as_deref() == store).map(|p| (p.id, p.name.clone())).collect()
    }

    /// Pages whose web view is in another profile than their project's now are let go (their
    /// pop-ups close, an agent acting in them hears why), to be built again in the right one
    /// where they show. Each frame, before the pages are laid.
    pub(crate) fn reconcile_web_stores(&mut self, stores: &HashMap<ProjectId, Option<String>>) {
        let stale: Vec<PaneId> = self
            .browsers
            .values()
            .filter(|b| (b.view.is_some() || b.build_failed) && b.store != stores.get(&b.project).cloned().flatten())
            .map(|b| b.id)
            .collect();
        for id in stale {
            crate::browser_popup::close_of(id);
            self.end_browser_jobs_on(id, SWITCHED);
            if let Some(b) = self.browsers.get_mut(&id) {
                b.build_failed = false;
                b.sleep();
            }
        }
    }

    /// Deleted profiles' data still on disk goes once none of their pages is up (the first try
    /// when the app starts, before any page); what went is forgotten.
    pub(crate) fn sweep_web_stores(&mut self, ctx: &egui::Context, now: Instant) {
        // What went, and what no engine was ever handed (a file edited by hand).
        let removed = crate::browser::removed_stores();
        let before = self.settings.web_profiles_doomed.len();
        self.settings.web_profiles_doomed.retain(|d| !removed.contains(d) && WebProfile::valid_id(d));
        if self.settings.web_profiles_doomed.len() != before {
            self.settings_changed();
        }
        if self.settings.web_profiles_doomed.is_empty() {
            self.web_sweep.started = true;
            return;
        }
        let starting = !self.web_sweep.started;
        // Soon at first (the engine lets go of a store a moment after its pages), then slower.
        let every = if self.web_sweep.tries < 6 { Duration::from_secs(1) } else { SWEEP_EVERY };
        let left = self.web_sweep.at.map_or(Duration::ZERO, |at| every.saturating_sub(now.duration_since(at)));
        // A few tries a run; the rest when the app starts again.
        if self.web_sweep.tries >= 30 {
            return;
        }
        if !starting && !left.is_zero() {
            // The next try comes even while nothing else draws.
            ctx.request_repaint_after(left);
            return;
        }
        ctx.request_repaint_after(every);
        self.web_sweep.started = true;
        self.web_sweep.at = Some(now);
        self.web_sweep.tries += 1;
        let live: HashSet<String> = self.browsers.values().filter(|b| b.view.is_some()).filter_map(|b| b.store.clone()).collect();
        for id in self.settings.web_profiles_doomed.clone() {
            if !live.contains(&id) && WebProfile::valid_id(&id) {
                crate::browser::remove_store(&id, starting);
            }
        }
    }

    pub(crate) fn switch_web_profile(&mut self, owner: Option<ProjectId>, choice: Option<String>, confirmed: bool) {
        if !confirmed {
            let mut pages = Vec::new();
            for b in self.browsers.values().filter(|b| b.view.is_some()) {
                let Some(project) = self.project(b.project) else { continue };
                let root = project.parent.and_then(|id| self.project(id)).unwrap_or(project);
                if owner.is_some_and(|id| root.id != id) { continue; }
                let (local, global) = if owner.is_some() {
                    (choice.as_deref(), self.settings.web_profile.as_deref())
                } else {
                    (root.web_profile.as_deref(), choice.as_deref())
                };
                let next = web_profile_of(local, global, &self.settings.web_profiles).map(|p| p.id.as_str());
                if b.store.as_deref() != next && (b.busy() || b.driven() || b.ask.is_some() || crate::browser_popup::popup_of(b.id).is_some()) {
                    pages.push((format!("{} · {}", project.name, b.label()), format!("#{}", b.id)));
                }
            }
            if !pages.is_empty() {
                pages.sort();
                self.open_web_dialog(Dialog::ConfirmSwitchWebProfile { owner, choice, pages });
                return;
            }
        }
        if let Some(owner) = owner {
            let before = self.web_store_of(owner);
            let Some(p) = self.project_mut(owner) else { return };
            p.web_profile = choice;
            self.mark_dirty();
            let after = self.web_store_of(owner);
            if before != after {
                let name = self.project(owner).map(|p| p.name.clone()).unwrap_or_default();
                self.toast_ok(tf("{}'s pages use {} now", &[&name, &self.web_profile_name(after.as_deref())]));
            }
        } else if self.settings.web_profile != choice {
            self.settings.web_profile = choice;
            self.settings_changed();
        }
    }

    /// Carries out a browser profile action.
    pub(crate) fn web_profile_action(&mut self, action: Action) {
        match action {
            Action::SetWebProfile(project, choice) => {
                let Some(p) = self.project(project) else { return };
                // A worktree's pages use its project's: the choice is its project's.
                let owner = p.parent.filter(|x| self.project(*x).is_some()).unwrap_or(project);
                let choice = choice.filter(|c| c == WEB_DEFAULT || self.settings.web_profiles.iter().any(|w| w.id == *c));
                self.switch_web_profile(Some(owner), choice, false);
            }
            Action::SetGlobalWebProfile(store) => {
                let store = store.filter(|id| self.settings.web_profiles.iter().any(|w| w.id == *id));
                self.switch_web_profile(None, store, false);
            }
            Action::NewWebProfile(project) => {
                let used: HashSet<u8> = self.settings.web_profiles.iter().map(|p| p.color).collect();
                let color = (1..COLORS).find(|c| !used.contains(c)).unwrap_or(1 + (self.settings.web_profiles.len() as u8 % (COLORS - 1)));
                let project = project.and_then(|id| self.project(id)).map(|p| p.parent.filter(|x| self.project(*x).is_some()).unwrap_or(p.id));
                self.open_web_dialog(Dialog::WebProfile { editing: None, name: String::new(), color, project, use_it: project.is_some() });
            }
            Action::EditWebProfile(store) => {
                let name = self.web_profile_name(store.as_deref());
                let color = self.web_profile_color(store.as_deref());
                self.open_web_dialog(Dialog::WebProfile { editing: Some(store), name, color, project: None, use_it: false });
            }
            Action::CreateWebProfile { name, color, project } => {
                let name = clean_name(&name);
                if name.is_empty() || !crate::browser::profiles_supported() {
                    return;
                }
                let id = WebProfile::new_id(random_bytes());
                self.settings.web_profiles.push(WebProfile { id: id.clone(), name: name.clone(), color: color % COLORS });
                self.settings_changed();
                match project {
                    Some(project) => self.web_profile_action(Action::SetWebProfile(project, Some(id))),
                    None => self.toast_ok(tf("Browser profile {} was made", &[&name])),
                }
            }
            Action::SaveWebProfile { store, name, color } => {
                let name = clean_name(&name);
                if name.is_empty() {
                    return;
                }
                match store {
                    None => self.settings.web_default_name = (name != t("Default")).then_some(name),
                    Some(id) => {
                        if let Some(p) = self.settings.web_profiles.iter_mut().find(|p| p.id == id) {
                            p.name = name;
                            p.color = color % COLORS;
                        }
                    }
                }
                self.settings_changed();
            }
            Action::ClearWebProfile(store) => self.open_web_dialog(Dialog::ConfirmClearBrowsing(store)),
            Action::ClearWebProfileNow(store) => {
                let views: Vec<&crate::browser::View> = self.browsers.values().filter(|b| b.store == store).filter_map(|b| b.view.as_ref()).collect();
                crate::browser::clear_data(store.as_deref(), &views);
                let text = if self.settings.web_profiles.is_empty() || !crate::browser::profiles_supported() {
                    t("Requested clearing logins, cookies and history.").to_string()
                } else {
                    tf("Requested clearing logins, cookies and history for {}.", &[&self.web_profile_name(store.as_deref())])
                };
                self.toast_ok(text);
            }
            Action::DeleteWebProfile(id) => {
                if self.settings.web_profiles.iter().any(|p| p.id == id) {
                    self.open_web_dialog(Dialog::ConfirmDeleteWebProfile(id));
                }
            }
            Action::DeleteWebProfileNow(id) => {
                let Some(at) = self.settings.web_profiles.iter().position(|p| p.id == id) else { return };
                let gone = self.settings.web_profiles.remove(at);
                if self.settings.web_profile.as_deref() == Some(id.as_str()) {
                    self.settings.web_profile = None;
                }
                for p in &mut self.projects {
                    if p.web_profile.as_deref() == Some(id.as_str()) {
                        p.web_profile = None;
                    }
                }
                // Its logins go now (its pages are built again elsewhere next frame); its folder
                // once the engine lets go of it (`sweep_web_stores`).
                crate::browser::forget_store(&id);
                if WebProfile::valid_id(&id) && !self.settings.web_profiles_doomed.contains(&id) {
                    self.settings.web_profiles_doomed.push(id);
                }
                // Tried soon again (its pages are let go first, next frame).
                self.web_sweep.at = Some(Instant::now());
                self.web_sweep.tries = 0;
                self.settings_changed();
                self.toast_ok(tf("Browser profile {} was deleted", &[&gone.name]));
            }
            Action::ManageWebProfiles => self.open_settings_at(crate::ui::settings::SettingsPage::Browser),
            _ => {}
        }
    }

    /// Opens a browser profile dialog; over Settings, Settings comes back after it.
    fn open_web_dialog(&mut self, dialog: Dialog) {
        if let Some(open @ Dialog::Settings(_)) = self.dialog.take() {
            self.dialog_back = Some(open);
        }
        self.monitor_popover = false;
        self.attention_open = false;
        self.palette = None;
        self.dialog = Some(dialog);
    }

    /// The list of profiles for a project's pages (the profile chip's menu, its submenu in the
    /// project's menu): Global, each profile, then New and Manage.
    pub fn web_profile_menu(&mut self, ui: &mut Ui, project: ProjectId, title: bool) {
        kit::menu_body(ui);
        ui.set_min_width(260.0);
        let Some(p) = self.project(project) else { return };
        let owner = p.parent.and_then(|x| self.project(x)).unwrap_or(p);
        let (owner_id, owner_name) = (owner.id, owner.name.clone());
        if title {
            kit::menu_header(ui, &tf("{}'s pages use", &[&owner_name]));
        }
        let choice = self.web_choice(owner_id).filter(|c| c == WEB_DEFAULT || self.settings.web_profiles.iter().any(|w| w.id == *c));
        let dark = ui.visuals().dark_mode;
        let pal = style::pal(ui);
        let global = self.global_web_store();
        let global_line = tf("{} for now", &[&self.web_profile_name(global.as_deref())]);
        if profile_row(ui, Mark::Globe, t("Global"), Some(&global_line), None, choice.is_none(), "web-profile-item:global").clicked() {
            self.actions.push(Action::SetWebProfile(owner_id, None));
            ui.close();
        }
        kit::menu_sep(ui);
        let mut rows: Vec<(Option<String>, String, u8)> = vec![(None, self.web_profile_name(None), 0)];
        rows.extend(self.settings.web_profiles.iter().map(|w| (Some(w.id.clone()), w.name.clone(), w.color)));
        for (store, name, c) in rows {
            let n = self.projects_on_store(store.as_deref()).len();
            let count = crate::i18n::count(n, "1 project", "{} projects");
            let count = if n == 0 { t("not used").to_string() } else { count };
            let picked = match (&choice, &store) {
                (Some(c), None) => c == WEB_DEFAULT,
                (Some(c), Some(id)) => c == id,
                _ => false,
            };
            let key = format!("web-profile-item:{}", store.as_deref().unwrap_or(WEB_DEFAULT));
            if profile_row(ui, Mark::Avatar(color(c, &pal, dark)), &name, None, Some(&count), picked, &key).clicked() {
                self.actions.push(Action::SetWebProfile(owner_id, Some(store.unwrap_or_else(|| WEB_DEFAULT.to_string()))));
                ui.close();
            }
        }
        kit::menu_sep(ui);
        if kit::menu_item(ui, Some(icons::PLUS), t("New Profile…"), None, false).clicked() {
            self.actions.push(Action::NewWebProfile(Some(owner_id)));
            ui.close();
        }
        if kit::menu_item(ui, Some(icons::GEAR_SIX), t("Manage Profiles…"), None, false).clicked() {
            self.actions.push(Action::ManageWebProfiles);
            ui.close();
        }
    }

    /// The profile chip in a browser's toolbar at `r`: the profile's mark and (`full`) its name;
    /// a click lists the profiles. `id`: the page.
    pub fn web_profile_chip(&mut self, ui: &mut Ui, id: PaneId, r: egui::Rect, full: bool) {
        let Some(project) = self.browsers.get(&id).map(|b| b.project) else { return };
        let store = self.web_store_of(project);
        let name = self.web_profile_name(store.as_deref());
        let c = self.web_profile_color(store.as_deref());
        let resp = ui.interact(r, egui::Id::new(("browser-profile", id)), Sense::click());
        #[cfg(debug_assertions)]
        crate::devtest::record(format!("browser-profile:{id}"), r);
        let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&resp));
        let p = style::pal(ui);
        let dark = ui.visuals().dark_mode;
        let painter = ui.painter();
        let (fill, border, ink) = if open || resp.has_focus() {
            (p.accent_soft, p.accent, p.accent_text)
        } else if resp.hovered() {
            (p.hover, p.border_strong, p.text)
        } else {
            (p.surface, p.border, p.text_muted)
        };
        painter.rect(r, CornerRadius::same(style::RADIUS), fill, Stroke::new(1.0, border), egui::StrokeKind::Inside);
        let cy = r.center().y;
        let avatar = egui::Rect::from_min_size(pos2(r.left() + CHIP_INSET, cy - CHIP_AVATAR / 2.0), egui::Vec2::splat(CHIP_AVATAR));
        let tint = if c == 0 { p.accent_text } else { color(c, &p, dark) };
        painter.rect_filled(avatar, CornerRadius::same(5), style::tint(tint, dark));
        let letter = name.trim().chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
        painter.text(avatar.center(), Align2::CENTER_CENTER, letter, style::semibold(10.5), tint);
        let caret_x = r.right() - 6.0 - CHIP_CARET / 2.0;
        if full {
            let mut job = egui::text::LayoutJob::simple_singleline(name.clone(), style::medium(12.5), p.text);
            job.wrap = egui::text::TextWrapping::truncate_at_width((r.width() - CHIP_WIDTH - CHIP_GAP).max(1.0));
            let g = painter.layout_job(job);
            painter.galley(pos2(avatar.right() + CHIP_GAP, cy - g.size().y / 2.0), g, p.text);
        }
        let caret = if open { icons::CARET_UP } else { icons::CARET_DOWN };
        painter.text(pos2(caret_x, cy), Align2::CENTER_CENTER, caret, style::icon_font(CHIP_CARET), ink);
        let resp = kit::browser_toolbar_tip(resp.on_hover_cursor(egui::CursorIcon::PointingHand), &tf("Browser profile: {}", &[&name]));
        egui::Popup::menu(&resp).align(egui::RectAlign::BOTTOM_END).width(280.0).show(|ui| self.web_profile_menu(ui, project, true));
    }

    /// The chip's width (`full`: with the profile's name) for a page's project.
    pub fn web_profile_chip_width(&self, ui: &Ui, id: PaneId, full: bool) -> f32 {
        if !full {
            return CHIP_WIDTH;
        }
        let store = self.browsers.get(&id).and_then(|b| self.web_store_of(b.project));
        let name = self.web_profile_name(store.as_deref());
        let w = ui.painter().layout_no_wrap(name, style::medium(12.5), Color32::PLACEHOLDER).size().x.min(140.0);
        CHIP_WIDTH + CHIP_GAP + w
    }
}

/// What leads a row of the profiles' list.
enum Mark {
    Globe,
    Avatar(Color32),
}

/// A row of the profiles' list: a check when it is the choice, the profile's mark, its name (a
/// line under it), and a quiet note at the right. Hovered, it fills as menu rows do.
fn profile_row(ui: &mut Ui, mark: Mark, name: &str, under: Option<&str>, right: Option<&str>, checked: bool, key: &str) -> egui::Response {
    let p = style::pal(ui);
    let dark = ui.visuals().dark_mode;
    let name_g = ui.painter().layout_no_wrap(name.to_string(), egui::FontId::proportional(13.0), p.text);
    let under_g = under.map(|u| ui.painter().layout_no_wrap(u.to_string(), egui::FontId::proportional(style::SMALL), p.text_faint));
    let right_g = right.map(|r| ui.painter().layout_no_wrap(r.to_string(), egui::FontId::proportional(style::SMALL), p.text_faint));
    let text_w = name_g.size().x.max(under_g.as_ref().map_or(0.0, |g| g.size().x));
    let want = 8.0 + 16.0 + 6.0 + 18.0 + 8.0 + text_w + right_g.as_ref().map_or(0.0, |g| 16.0 + g.size().x) + 8.0;
    let h = if under_g.is_some() { 40.0 } else { 30.0 };
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width().max(want), h), Sense::click());
    #[cfg(debug_assertions)]
    crate::devtest::record(key.to_string(), rect);
    #[cfg(not(debug_assertions))]
    let _ = key;
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        ui.painter().rect_filled(rect, CornerRadius::same(6), p.subtle);
    }
    let painter = ui.painter();
    let cy = rect.center().y;
    if checked {
        kit::paint_check_mark(painter, pos2(rect.left() + 8.0 + 8.0, cy), 11.0, p.accent_text);
    }
    let mc = pos2(rect.left() + 8.0 + 16.0 + 6.0 + 9.0, cy);
    match mark {
        Mark::Globe => {
            painter.circle_filled(mc, 9.0, p.subtle);
            painter.text(mc, Align2::CENTER_CENTER, icons::GLOBE, style::icon_font(11.0), p.text_muted);
        }
        Mark::Avatar(c) => paint_avatar(painter, mc, 9.0, name, c, dark),
    }
    let x = rect.left() + 8.0 + 16.0 + 6.0 + 18.0 + 8.0;
    match under_g {
        Some(u) => {
            let top = cy - (name_g.size().y + 1.0 + u.size().y) / 2.0;
            let nh = name_g.size().y;
            painter.galley(pos2(x, top), name_g, p.text);
            painter.galley(pos2(x, top + nh + 1.0), u, p.text_faint);
        }
        None => painter.galley(pos2(x, cy - name_g.size().y / 2.0), name_g, p.text),
    }
    if let Some(g) = right_g {
        painter.galley(pos2(rect.right() - 8.0 - g.size().x, cy - g.size().y / 2.0), g, p.text_faint);
    }
    resp
}

/// What the browser profile actions' sweep keeps between frames.
#[derive(Default)]
pub struct Sweep {
    /// The first try (when the app starts) was made.
    pub started: bool,
    /// When it was last tried.
    pub at: Option<Instant>,
    pub tries: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_names_are_one_short_line() {
        assert_eq!(clean_name("  Client\n  Acme  "), "Client Acme");
        assert_eq!(clean_name(&"x".repeat(80)).chars().count(), 40);
        assert_eq!(clean_name("   "), "");
    }

    #[test]
    fn new_profile_ids_are_valid_and_differ() {
        let a = WebProfile::new_id(random_bytes());
        let b = WebProfile::new_id(random_bytes());
        assert!(WebProfile::valid_id(&a) && WebProfile::valid_id(&b));
        assert_ne!(a, b);
    }

    #[test]
    fn every_colour_index_has_a_colour() {
        let p = style::palette(true);
        for i in 0..COLORS * 2 {
            assert_ne!(color(i, &p, true), Color32::TRANSPARENT);
        }
        assert_eq!(color(0, &p, true), p.folder);
    }
}
