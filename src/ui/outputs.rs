//! Deliverables are claims by a session. Watcher events and paths mentioned on
//! screen are deliberately distinct; neither proves which process wrote a file.
use std::collections::{HashMap, VecDeque};
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::Instant;

use eframe::egui::{self, Ui};
use tc_core::{PaneId, ProjectId};
use tc_term::widget::PathAction;

use super::{icons, inspect, kit, media, style};
use crate::actions::Action;
use crate::app::App;
use crate::i18n::{t, tf};
use crate::pane::Pane;

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Artifact {
    pub path: String,
    #[serde(default)]
    pub title: String,
    #[serde(rename = "type", default)]
    pub kind: String,
}

pub(crate) fn artifacts(value: &serde_json::Value, root: &Path) -> Result<Vec<Artifact>, ()> {
    if value.as_array().is_none_or(|a| a.len() > 32) { return Err(()); }
    let files: Vec<Artifact> = serde_json::from_value(value.clone()).map_err(|_| ())?;
    for f in &files {
        if f.path.trim().is_empty() || f.path.len() > 1024 || f.title.len() > 480 || f.kind.len() > 192
            || [&f.path, &f.title, &f.kind].into_iter().any(|s| s.chars().any(char::is_control))
            || f.path.contains(':') || f.path.starts_with(['/', '\\'])
            || f.path.split(['/', '\\']).any(|s| matches!(s, ".." | ".git"))
            || Path::new(&f.path).components().any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
            || !root.join(&f.path).starts_with(root)
        { return Err(()); }
    }
    Ok(files)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    Reported(PaneId),
    Mentioned(PaneId),
    Changed,
}

struct Entry {
    project: ProjectId,
    path: PathBuf,
    title: String,
    source: Source,
    at: Instant,
}

struct Mentions {
    project: ProjectId,
    files: Vec<(PaneId, u64, PathBuf)>,
    problems: Vec<Problem>,
}

struct Problem {
    pane: PaneId,
    generation: u64,
    message: String,
    frames: Vec<String>,
}

enum Thumbnail {
    Loading(Receiver<Option<egui::TextureHandle>>),
    Ready(Option<egui::TextureHandle>),
}

#[derive(Default)]
pub(crate) struct Outputs {
    entries: VecDeque<Entry>,
    thumbs: HashMap<PathBuf, Thumbnail>,
    filter: usize,
    session: bool,
    query: String,
    scan: Option<Receiver<Mentions>>,
    problems: Vec<Problem>,
}

fn category(path: &Path) -> usize {
    if tc_doc::Kind::of(path) == Some(tc_doc::Kind::Image) { 1 }
    else if inspect::media(path) { 2 }
    else if tc_doc::Kind::of(path).is_some() || matches!(path.extension().and_then(|e| e.to_str()), Some("md" | "html" | "svg" | "ipynb")) { 3 }
    else { 4 }
}

impl Outputs {
    pub(super) fn thumbnail(&self, path: &Path) -> Option<&egui::TextureHandle> {
        match self.thumbs.get(path) {
            Some(Thumbnail::Ready(Some(tex))) => Some(tex),
            _ => None,
        }
    }

    pub(super) fn poll_thumbnails(&mut self) {
        for state in self.thumbs.values_mut() {
            if let Thumbnail::Loading(rx) = state && let Ok(image) = rx.try_recv() {
                *state = Thumbnail::Ready(image);
            }
        }
    }

    pub(crate) fn forget(&mut self, project: ProjectId) {
        self.entries.retain(|e| e.project != project);
        self.thumbs.retain(|path, _| self.entries.iter().any(|e| e.path == *path));
    }

    fn add(&mut self, project: ProjectId, path: PathBuf, title: String, source: Source) {
        self.thumbs.remove(&path);
        self.entries.retain(|e| !(e.project == project && e.path == path && e.source == source));
        self.entries.push_front(Entry { project, path, title, source, at: Instant::now() });
        self.entries.truncate(500);
    }

    pub(crate) fn report(&mut self, pane: &Pane, path: PathBuf, title: &str) {
        self.add(pane.project, path, title.into(), Source::Reported(pane.id));
    }

    pub(crate) fn mention(&mut self, project: ProjectId, pane: PaneId, path: PathBuf) {
        if self.entries.iter().any(|e| e.project == project && e.path == path
            && matches!(e.source, Source::Reported(id) | Source::Mentioned(id) if id == pane)) { return; }
        self.add(project, path, String::new(), Source::Mentioned(pane));
    }

    pub(crate) fn workspace_changes(&mut self, project: ProjectId, paths: &[PathBuf]) {
        for path in paths.iter().filter(|p| p.extension().is_some()).take(100) {
            self.add(project, path.clone(), String::new(), Source::Changed);
        }
    }
}

impl App {
    pub(super) fn request_thumbnails(&mut self, root: &Path, paths: Vec<PathBuf>) {
        let pending = self.outputs.thumbs.values().filter(|s| matches!(s, Thumbnail::Loading(_))).count();
        let mut slots = 2usize.saturating_sub(pending);
        for path in paths {
            if slots == 0 { break; }
            if self.outputs.thumbs.contains_key(&path) { continue; }
            if self.outputs.thumbs.len() >= 64 {
                self.outputs.thumbs.retain(|_, state| matches!(state, Thumbnail::Loading(_)));
            }
            let file = path.clone();
            let dir = root.to_owned();
            let ctx = self.ctx.clone();
            let rx = inspect::background(self, move || {
                let path = crate::paths::canonical(&file);
                if !path.starts_with(crate::paths::canonical(&dir)) { return None; }
                Some(ctx.load_texture("output", media::decode(&path, 192)?, Default::default()))
            });
            self.outputs.thumbs.insert(path, Thumbnail::Loading(rx));
            slots -= 1;
        }
    }

    /// Snapshot only when Outputs opens, never on the terminal render path.
    /// A CLI printing a path is evidence of a mention, not authorship.
    pub(super) fn collect_mentions(&mut self, project: ProjectId) {
        let Some(root) = self.project(project).map(|p| p.path.clone()) else { return };
        self.outputs.problems.clear();
        let panes = self.panes.values().filter(|p| p.project == project && !p.dormant() && !p.remote_program()).take(16)
            .map(|p| (p.id, p.generation, p.cwd.clone(), p.shared.clone())).collect::<Vec<_>>();
        self.outputs.scan = Some(inspect::background(self, move || {
            let mut files = Vec::new();
            let mut problems = Vec::new();
            for (id, generation, cwd, shared) in panes {
                let (text, _) = crate::pane::terminal_text(&shared, 120, true);
                let message = text.lines().rev().find(|line| {
                    let s = line.trim_start();
                    s.starts_with("npm ERR!") || s.starts_with("npm error") || s.starts_with("error:")
                        || s.starts_with("error[") || s.contains("panicked at ") || s.contains(" ... FAILED")
                        || s.starts_with("FAIL ") || s.contains("Exception:") || s.starts_with("Unhandled exception:")
                        || s.starts_with("Traceback (")
                });
                let mut frames = Vec::new();
                let mut seen = std::collections::HashSet::new();
                for raw in tc_term::widget::mentioned_paths(&text) {
                    let path = Path::new(&raw);
                    if !raw.starts_with("package:") && !path.starts_with(&root)
                        && path.components().any(|c| !matches!(c, Component::Normal(_) | Component::CurDir)) { continue; }
                    if path.extension().is_none() || !seen.insert(raw.clone()) { continue; }
                    if let Some(loc) = inspect::resolve(&raw, &cwd, &root)
                        && loc.path.starts_with(&root) && loc.path.is_file()
                    {
                        if loc.line.is_some() { frames.push(raw); }
                        files.push((id, generation, loc.path));
                    }
                }
                if message.is_some() || !frames.is_empty() {
                    frames.reverse();
                    problems.push(Problem { pane: id, generation, frames,
                        message: message.unwrap_or_default().chars().take(300).collect() });
                }
            }
            Mentions { project, files, problems }
        }));
    }

    pub(super) fn outputs_panel(&mut self, ui: &mut Ui, project: ProjectId) {
        let Some(root) = self.project(project).map(|p| p.path.clone()) else { return };
        let current = self.current_pane();
        let p = style::pal(ui);
        let mut loads = Vec::new();
        let mut selected = None;
        let mut frame = None;
        let mut refresh = false;
        let outputs = &mut self.outputs;
        if let Some(rx) = &outputs.scan && let Ok(scan) = rx.try_recv() {
            outputs.scan = None;
            if scan.project == project {
                outputs.problems = scan.problems;
                for (pane, generation, file) in scan.files {
                    if self.panes.get(&pane).is_some_and(|p| p.generation == generation && p.project == project) {
                        outputs.mention(project, pane, file);
                    }
                }
            }
        }
        outputs.poll_thumbnails();
        egui::Frame::NONE.inner_margin(10).show(ui, |ui| {
            ui.add(egui::TextEdit::singleline(&mut outputs.query).hint_text(t("Filter outputs")).desired_width(f32::INFINITY));
            ui.horizontal_wrapped(|ui| {
                for (i, label) in [t("All"), t("Images"), t("Media"), t("Documents"), t("Code")].iter().enumerate() {
                    ui.selectable_value(&mut outputs.filter, i, *label);
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut outputs.session, t("Current session only"));
                refresh = kit::icon_button_ex(ui, icons::ARROWS_CLOCKWISE, t("Refresh terminal paths"), false, 22.0).clicked();
            });
            for issue in &outputs.problems {
                if outputs.session && current != Some(issue.pane) { continue; }
                let Some(pane) = self.panes.get(&issue.pane).filter(|p| p.project == project && p.generation == issue.generation) else { continue };
                let _header = egui::CollapsingHeader::new(tf("Terminal locations / {}", &[&pane.label()]))
                    .id_salt(("frames", issue.pane)).show(ui, |ui| {
                        if !issue.message.is_empty() { ui.colored_label(p.warn, &issue.message); }
                        if ui.small_button(t("Open session")).clicked() { self.actions.push(Action::FocusPane(pane.id)); }
                        egui::ScrollArea::vertical().max_height(140.0).show(ui, |ui| {
                            for path in &issue.frames {
                                let r = ui.link(path);
                                #[cfg(debug_assertions)]
                                crate::devtest::record(format!("terminal-location:{path}"), r.rect);
                                if r.clicked() { frame = Some((pane.id, path.clone())); }
                            }
                        });
                    });
                #[cfg(debug_assertions)]
                crate::devtest::record(format!("terminal-locations:{}", pane.id), _header.header_response.rect);
            }
            for pane in self.panes.values().filter(|pane| pane.project == project && (!outputs.session || current == Some(pane.id))) {
                if let Some(report) = self.team.report_text(pane.id) {
                    egui::CollapsingHeader::new(tf("Report / {}", &[&pane.label()])).id_salt(("report", pane.id)).show(ui, |ui| {
                        egui::ScrollArea::vertical().max_height(120.0).show(ui, |ui| { ui.label(report); });
                        if ui.small_button(t("Open session")).clicked() { self.actions.push(Action::FocusPane(pane.id)); }
                    });
                }
            }
            let query = outputs.query.to_lowercase();
            let mut seen = std::collections::HashSet::new();
            let mut list = Vec::new();
            for source in [0, 1, 2] {
                for e in outputs.entries.iter().filter(|e| e.project == project) {
                    let (priority, id) = match e.source {
                        Source::Reported(id) => (0, Some(id)),
                        Source::Mentioned(id) => (1, Some(id)),
                        Source::Changed => (2, None),
                    };
                    if priority != source || (outputs.session && (id.is_none() || id != current))
                        || (outputs.filter != 0 && outputs.filter != category(&e.path))
                        || (!query.is_empty() && !e.title.to_lowercase().contains(&query) && !e.path.to_string_lossy().to_lowercase().contains(&query))
                        || !seen.insert(&e.path) { continue; }
                    list.push(e);
                }
            }
            ui.add_space(6.0);
            if list.is_empty() {
                ui.strong(t("No matching outputs"));
                ui.weak(t("Reported files, terminal paths and workspace changes appear here. Changes alone do not identify the author."));
                return;
            }
            let h = 106.0;
            egui::ScrollArea::vertical().id_salt(("outputs", project)).show_rows(ui, h, list.len(), |ui, range| {
                for i in range {
                    let e = list[i];
                    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), h), egui::Sense::hover());
                    let preview = egui::Rect::from_min_size(rect.min + egui::vec2(0.0, 5.0), egui::vec2(76.0, 88.0));
                    let response = ui.interact(preview, ui.id().with(("thumb", i)), egui::Sense::click());
                    ui.painter().rect_filled(preview, 6, p.subtle);
                    if category(&e.path) == 1 {
                        if let Some(Thumbnail::Ready(Some(tex))) = outputs.thumbs.get(&e.path) {
                            let size = tex.size_vec2();
                            let scale = (preview.width() / size.x).min(preview.height() / size.y);
                            ui.painter().image(tex.id(), egui::Rect::from_center_size(preview.center(), size * scale),
                                egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)), egui::Color32::WHITE);
                        } else if !outputs.thumbs.contains_key(&e.path) {
                            loads.push(e.path.clone());
                        }
                    } else {
                        ui.painter().text(preview.center(), egui::Align2::CENTER_CENTER, icons::PACKAGE, style::icon_font(24.0), p.text_muted);
                    }
                    let body = egui::Rect::from_min_max(rect.min + egui::vec2(84.0, 5.0), rect.max);
                    ui.scope_builder(egui::UiBuilder::new().max_rect(body), |ui| {
                        ui.set_clip_rect(body.intersect(ui.clip_rect()));
                        let name = e.path.file_name().unwrap_or_default().to_string_lossy();
                        let title = if e.title.is_empty() { &*name } else { &e.title };
                        let r = ui.add(egui::Label::new(egui::RichText::new(title).strong()).truncate().sense(egui::Sense::click()));
                        #[cfg(debug_assertions)]
                        crate::devtest::record(format!("output:{i}"), r.rect);
                        if r.clicked() || response.clicked() { selected = Some((e.path.clone(), PathAction::Open)); }
                        let rel = e.path.strip_prefix(&root).unwrap_or(&e.path);
                        let sub = if e.title.is_empty() { rel.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new(".")) } else { rel };
                        ui.add(egui::Label::new(sub.display().to_string()).truncate())
                            .on_hover_text(e.path.display().to_string());
                        let source = match e.source {
                            Source::Changed => t("Workspace change").to_owned(),
                            Source::Reported(id) => tf("Reported by #{}", &[&id.to_string()]),
                            Source::Mentioned(id) => tf("Mentioned in #{}", &[&id.to_string()]),
                        };
                        ui.small(format!("{source}  /  {}", super::status::short_age(e.at)));
                        ui.horizontal(|ui| {
                            for (icon, label, op) in [(icons::FOLDER_OPEN, t("Show in Folder"), PathAction::Reveal),
                                (icons::COPY, t("Copy Path"), PathAction::Absolute), (icons::SPARKLE, t("Ask Agent About File"), PathAction::Ask),
                                (icons::GIT_DIFF, t("Show Changes"), PathAction::Changes)] {
                                if kit::icon_button_ex(ui, icon, label, false, 22.0).clicked() { selected = Some((e.path.clone(), op)); }
                            }
                            if let Source::Reported(id) | Source::Mentioned(id) = e.source
                                && self.panes.contains_key(&id) && ui.small_button(t("Session")).clicked()
                            { self.actions.push(Action::FocusPane(id)); }
                        });
                    });
                }
            });
        });
        self.request_thumbnails(&root, loads);
        if refresh { self.collect_mentions(project); }
        if let Some((id, raw)) = frame { self.terminal_target(id, None, Some(raw), PathAction::Open); }
        if let Some((path, op)) = selected {
            if let Some(id) = current.filter(|id| self.panes.get(id).is_some_and(|pane| pane.project == project)) {
                self.terminal_target(id, None, Some(path.display().to_string()), op);
            } else {
                self.toast(t("Select a session in this project first.").into());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn reports_reject_nonlocal_paths_and_invalid_batches() {
        let root = Path::new("/project");
        for path in ["", "../draft", "a/../../draft", "file:///tmp/output", "/tmp/output", "C:\\temp", "a\\..\\output", ".git/config", "a\nb"] {
            assert!(artifacts(&json!([{"path": "ok.png"}, {"path": path}]), root).is_err(), "{path}");
        }
        assert!(artifacts(&Value::Array(vec![json!({"path":"ok"}); 33]), root).is_err());
        let items = artifacts(&json!([{"path":"folder/test image.png","type":"image","title":"Draft"}]), root).unwrap();
        assert_eq!(items[0].path, "folder/test image.png");
    }
}
