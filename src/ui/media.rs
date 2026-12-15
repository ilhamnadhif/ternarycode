//! The active image owns one bounded working set, not a decode of every file in the directory.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;

use eframe::egui::{self, Color32, Rect, Ui};
use tc_core::ProjectId;
use tc_term::widget::PathAction;

use super::inspect::{background, limited_read};
use super::{icons, kit, style};
use crate::actions::Action;
use crate::app::App;
use crate::i18n::t;

enum Thumbnail {
    Loading(Receiver<Option<egui::TextureHandle>>),
    Ready(Option<egui::TextureHandle>),
}

#[derive(Default)]
pub(crate) struct Gallery {
    thumbs: HashMap<PathBuf, Thumbnail>,
    path: PathBuf,
    files: Vec<PathBuf>,
    listing: Option<Receiver<Vec<PathBuf>>>,
    before: Option<(PathBuf, egui::TextureHandle)>,
    pixels: Option<egui::ColorImage>,
    decoding: Option<Receiver<Option<egui::ColorImage>>>,
    compare: bool,
    slider: f32,
    picking: bool,
    copy: bool,
    strip: bool,
    pub(super) actual_size: bool,
}

pub(super) fn decode(path: &Path, max: u32) -> Option<egui::ColorImage> {
    let bytes = limited_read(path, 32 << 20)?;
    let (w, h) = tc_doc::img::dimensions(&bytes)?;
    if u64::from(w) * u64::from(h) > 24_000_000 { return None; }
    let rgba = tc_doc::img::decode(&bytes, max).ok()?;
    Some(egui::ColorImage::from_rgba_unmultiplied([rgba.width as _, rgba.height as _], &rgba.pixels))
}

impl Gallery {
    pub(super) fn overlay(&mut self, ui: &mut Ui, rect: Rect) {
        if let Some((_, tex)) = self.before.as_ref().filter(|_| self.compare) {
            let left = rect.left() + rect.width() * self.slider;
            let mut clip = rect;
            clip.max.x = left;
            ui.painter_at(clip).image(tex.id(), rect, Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)), Color32::WHITE);
            ui.painter().vline(left, rect.y_range(), egui::Stroke::new(2.0, style::pal(ui).accent));
        }
        if self.picking && let Some(pixels) = &self.pixels
            && let Some(pos) = ui.ctx().pointer_hover_pos().filter(|p| rect.contains(*p) && ui.clip_rect().contains(*p))
        {
            let uv = (pos - rect.min) / rect.size();
            let x = ((uv.x * pixels.width() as f32) as usize).min(pixels.width() - 1);
            let y = ((uv.y * pixels.height() as f32) as usize).min(pixels.height() - 1);
            let [r, g, b, a] = pixels[(x, y)].to_srgba_unmultiplied();
            let color = format!("#{r:02X}{g:02X}{b:02X}{a:02X}");
            let resp = ui.interact(rect, ui.id().with("picker"), egui::Sense::click());
            if resp.clicked() {
                ui.ctx().copy_text(color.clone());
                self.picking = false;
            }
            resp.on_hover_cursor(egui::CursorIcon::Crosshair).on_hover_text_at_pointer(format!("{x}, {y}   {color}"));
        }
    }
}

impl Gallery {
    fn thumbnail(&self, path: &Path) -> Option<&egui::TextureHandle> {
        match self.thumbs.get(path) {
            Some(Thumbnail::Ready(Some(tex))) => Some(tex),
            _ => None,
        }
    }

    fn poll_thumbnails(&mut self) {
        for state in self.thumbs.values_mut() {
            if let Thumbnail::Loading(rx) = state && let Ok(image) = rx.try_recv() {
                *state = Thumbnail::Ready(image);
            }
        }
    }
}

impl App {
    fn request_thumbnails(&mut self, root: &Path, paths: Vec<PathBuf>) {
        let pending = self.gallery.thumbs.values().filter(|s| matches!(s, Thumbnail::Loading(_))).count();
        let mut slots = 2usize.saturating_sub(pending);
        for path in paths {
            if slots == 0 { break; }
            if self.gallery.thumbs.contains_key(&path) { continue; }
            if self.gallery.thumbs.len() >= 64 {
                self.gallery.thumbs.retain(|_, state| matches!(state, Thumbnail::Loading(_)));
            }
            let file = path.clone();
            let dir = root.to_owned();
            let ctx = self.ctx.clone();
            let rx = background(self, move || {
                let path = crate::paths::canonical(&file);
                if !path.starts_with(crate::paths::canonical(&dir)) { return None; }
                Some(ctx.load_texture("gallery-thumbnail", decode(&path, 192)?, Default::default()))
            });
            self.gallery.thumbs.insert(path, Thumbnail::Loading(rx));
            slots -= 1;
        }
    }


    pub(super) fn image_tools(&mut self, ui: &mut Ui, project: ProjectId, mut body: Rect) -> Rect {
        let Some(doc) = self.editors.get(&project).and_then(|e| e.file()).and_then(|f| f.doc.as_ref())
            .filter(|d| d.kind == tc_doc::Kind::Image) else { return body };
        let path = doc.path.clone();
        if self.gallery.path != path || doc.reload {
            let dir = path.parent().unwrap_or(&path).to_owned();
            let listing = background(self, move || {
                let mut images = Vec::new();
                if let Ok(entries) = dir.read_dir() {
                    images = entries.take(12_000).flatten().filter(|e| {
                        tc_doc::Kind::of(&e.path()) == Some(tc_doc::Kind::Image) && e.file_type().is_ok_and(|ty| ty.is_file())
                    }).take(1024).map(|e| e.path()).collect();
                    images.sort();
                }
                images
            });
            let before = self.gallery.before.take().filter(|(old, _)| old.parent() == path.parent());
            let thumbs = if !doc.reload && self.gallery.path.parent() == path.parent() {
                std::mem::take(&mut self.gallery.thumbs)
            } else { HashMap::new() };
            self.gallery = Gallery { thumbs, path: path.clone(), listing: Some(listing), before, strip: self.gallery.strip, slider: 0.5, ..Default::default() };
        }
        let tex = doc.pictures.get(&0).and_then(|pic| match pic {
            crate::docview::Pic::Ready(tex) => Some(tex.clone()),
            _ => None,
        });
        let mut step = 0;
        let mut fit = false;
        let mut attach = false;
        let mut fullscreen = false;
        let g = &mut self.gallery;
        if let Some(rx) = &g.listing && let Ok(files) = rx.try_recv() {
            g.files = files;
            g.listing = None;
        }
        let bar = Rect::from_min_size(body.min, egui::vec2(body.width(), 34.0));
        body.min.y = bar.bottom();
        ui.scope_builder(egui::UiBuilder::new().max_rect(bar), |ui| {
            ui.set_clip_rect(bar.intersect(ui.clip_rect()));
            egui::ScrollArea::horizontal().id_salt("image-tools").show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.add_space(6.0);
                    let button = |ui: &mut Ui, label| kit::button_ex(ui, kit::Kind::Ghost, None, label, true).clicked();
                    if kit::icon_button_ex(ui, icons::ARROW_LEFT, t("Previous image"), false, 24.0).clicked() { step = -1; }
                    if let Some(i) = g.files.iter().position(|p| p == &path) { ui.small(format!("{} / {}", i + 1, g.files.len())); }
                    let next = kit::icon_button_ex(ui, icons::ARROW_RIGHT, t("Next image"), false, 24.0);
                    #[cfg(debug_assertions)]
                    crate::devtest::record("gallery-next", next.rect);
                    if next.clicked() { step = 1; }
                    let strip = ui.selectable_label(g.strip, t("Gallery"));
                    #[cfg(debug_assertions)]
                    crate::devtest::record("gallery-strip", strip.rect);
                    if strip.clicked() { g.strip = !g.strip; }
                    ui.separator();
                    fit = button(ui, t("Fit"));
                    if button(ui, "1:1") { g.actual_size = true; }
                    if button(ui, t("Copy image")) { g.copy = true; }
                    if button(ui, t("Copy Path")) { ui.ctx().copy_text(path.display().to_string()); }
                    if ui.selectable_label(g.picking, t("Pick color")).clicked() {
                        g.picking = !g.picking;
                        g.compare = false;
                    }
                    let set = kit::button_ex(ui, kit::Kind::Ghost, None, t("Set before"), true);
                    #[cfg(debug_assertions)]
                    if tex.is_some() { crate::devtest::record("gallery-before", set.rect); }
                    if set.clicked() && let Some(tex) = tex {
                        g.before = Some((path.clone(), tex));
                    }
                    if let Some((name, _)) = &g.before {
                        let toggle = ui.selectable_label(g.compare, t("Compare")).on_hover_text(name.display().to_string());
                        #[cfg(debug_assertions)]
                        crate::devtest::record("gallery-compare", toggle.rect);
                        if toggle.clicked() {
                            g.compare = !g.compare;
                            g.picking = false;
                        }
                        if g.compare {
                            let _slider = ui.add(egui::Slider::new(&mut g.slider, 0.0..=1.0).show_value(false));
                            #[cfg(debug_assertions)]
                            crate::devtest::record("gallery-divider", _slider.rect);
                            if ui.small_button(t("Clear")).clicked() { g.before = None; g.compare = false; }
                        }
                    }
                    attach = button(ui, t("Attach to Agent"));
                    let full = ui.input(|i| i.viewport().fullscreen.unwrap_or(false));
                    fullscreen = button(ui, if full { t("Exit Full Screen") } else { t("Full Screen") });
                });
            });
        });
        if let Some(rx) = &g.decoding && let Ok(image) = rx.try_recv() {
            g.pixels = image;
            g.decoding = None;
            if g.pixels.is_none() {
                g.picking = false;
                g.copy = false;
                self.toast(t("Image too large or unavailable.").into());
                return body;
            }
        }
        if g.copy || g.picking {
            if let Some(pixels) = &g.pixels {
                if g.copy { ui.ctx().copy_image(pixels.clone()); g.copy = false; }
            } else if g.decoding.is_none() {
                let file = path.clone();
                self.gallery.decoding = Some(background(self, move || decode(&file, 100_000)));
            }
        } else {
            g.pixels = None;
        }
        if fit && let Some(doc) = self.editor_mut().and_then(|e| e.file_mut()).and_then(|f| f.doc.as_mut()) { doc.zoom = 1.0; }
        if fullscreen {
            let full = ui.input(|i| i.viewport().fullscreen.unwrap_or(false));
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Fullscreen(!full));
        }
        if attach && let Some(pane) = self.current_pane() {
            self.terminal_target(pane, None, Some(path.display().to_string()), PathAction::Attach);
        }
        if self.gallery.strip { self.gallery.poll_thumbnails(); }
        let files = &self.gallery.files;
        if step != 0 && let Some(i) = files.iter().position(|p| *p == path) {
            let next = (i as isize + step).rem_euclid(files.len() as isize) as usize;
            self.actions.push(Action::OpenFilePreview(files[next].clone()));
        }
        if self.gallery.strip && !files.is_empty() && body.height() > 220.0 && let Some(dir) = path.parent() {
            let strip = Rect::from_min_max(egui::pos2(body.left(), body.bottom() - 66.0), body.max);
            body.max.y = strip.top();
            let mut loads = Vec::new();
            ui.scope_builder(egui::UiBuilder::new().max_rect(strip), |ui| {
                ui.set_clip_rect(strip.intersect(ui.clip_rect()));
                egui::ScrollArea::horizontal().id_salt(("image-strip", dir)).show_viewport(ui, |ui, view| {
                    let (all, _) = ui.allocate_exact_size(egui::vec2(files.len() as f32 * 86.0, 60.0), egui::Sense::hover());
                    let start = (view.left() / 86.0) as usize;
                    let end = (view.right() / 86.0).ceil() as usize;
                    for (i, item) in files.iter().enumerate().take(end).skip(start) {
                        let r = Rect::from_min_size(all.min + egui::vec2(i as f32 * 86.0 + 3.0, 4.0), egui::vec2(80.0, 52.0));
                        let resp = ui.interact(r, ui.id().with(i), egui::Sense::click());
                        let p = style::pal(ui);
                        ui.painter().rect_filled(r, 4, if *item == path { p.accent } else if resp.hovered() { p.hover } else { p.inset });
                        if let Some(tex) = self.gallery.thumbnail(item) {
                            let size = tex.size_vec2();
                            let scale = (76.0 / size.x).min(48.0 / size.y);
                            ui.painter().image(tex.id(), Rect::from_center_size(r.center(), size * scale),
                                Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)), Color32::WHITE);
                            #[cfg(debug_assertions)]
                            crate::devtest::record(format!("gallery-item:{i}"), r);
                        } else { loads.push(item.clone()); }
                        if resp.on_hover_text(item.display().to_string()).clicked() {
                            self.actions.push(Action::OpenFilePreview(item.clone()));
                        }
                    }
                });
            });
            self.request_thumbnails(dir, loads);
        }
        body
    }
}
