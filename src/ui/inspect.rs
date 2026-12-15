//! File targets from a PTY. Resolve relative to the originating session, never the
//! process working directory. Neither filesystem access nor decoding holds a grid lock.
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use eframe::egui::{self, Context, Ui};
use tc_core::PaneId;
use tc_term::widget::PathAction;

use super::panel::PanelTab;
use crate::actions::Action;
use crate::app::App;
use crate::i18n::{t, tf};

pub(super) fn background<T: Send + 'static>(app: &App, run: impl FnOnce() -> T + Send + 'static) -> Receiver<T> {
    let ctx = app.ctx.clone();
    let (tx, rx) = mpsc::channel();
    app.rt.spawn_blocking(move || {
        if tx.send(run()).is_ok() { ctx.request_repaint(); }
    });
    rx
}

#[derive(Clone)]
pub(super) struct Location {
    pub path: PathBuf,
    pub(super) line: Option<usize>,
    column: Option<usize>,
    end: Option<usize>,
    directory: bool,
}

impl Location {
    pub(super) fn action(&self) -> Action {
        if self.directory { return Action::RevealPath(self.path.clone()); }
        if let (Some(line), Some(col)) = (self.line, self.column) {
            return Action::GotoLocation(self.path.clone(), line - 1, col - 1);
        }
        Action::OpenFile(self.path.clone(), self.line)
    }
}

fn number(s: &str) -> Option<usize> {
    s.parse().ok().filter(|n| (1..=100_000_000).contains(n))
}

fn suffix(s: &str) -> (&str, Option<usize>, Option<usize>, Option<usize>) {
    if let Some((path, tail)) = s.rsplit_once("#L") {
        let (a, b) = tail.split_once('-').unwrap_or((tail, ""));
        let (l, c) = a.split_once('C').unwrap_or((a, ""));
        if let Some(n) = number(l) {
            return (path, Some(n), number(c), number(b.trim_start_matches('L')).filter(|&v| v >= n));
        }
    }
    if let Some((path, tail)) = s.rsplit_once(':')
        && let Some(n) = number(tail)
    {
        if let Some((base, l)) = path.rsplit_once(':') && let Some(line) = number(l) {
            return (base, Some(line), Some(n), None);
        }
        return (path, Some(n), None, None);
    }
    (s, None, None, None)
}

fn dart_package(name: &str, cwd: &Path, root: &Path) -> Option<PathBuf> {
    let (package, tail) = name.split_once('/')?;
    let dir = cwd.ancestors().take_while(|d| d.starts_with(root))
        .map(|d| d.join(".dart_tool")).find(|d| d.join("package_config.json").is_file())?;
    let data = limited_read(&dir.join("package_config.json"), 2 << 20)?;
    let config: serde_json::Value = serde_json::from_slice(&data).ok()?;
    let item = config["packages"].as_array()?.iter().find(|p| p["name"] == package)?;
    let uri = item["rootUri"].as_str()?;
    let base = if uri.starts_with("file:///") {
        super::focus::file_url_path(uri)?
    } else {
        if uri.contains(':') || uri.starts_with(['/', '\\']) { return None; }
        dir.join(uri.replace("%20", " "))
    };
    Some(base.join(item["packageUri"].as_str().unwrap_or("lib/")).join(tail))
}

pub(super) fn resolve(raw: &str, cwd: &Path, root: &Path) -> Option<Location> {
    if raw.len() > 8192 || raw.chars().any(char::is_control) { return None; }
    let (s, line, column, end) = suffix(raw);
    if s.is_empty() || s.starts_with("//") || s.starts_with("\\\\") {
        return None;
    }
    let path = if let Some(pkg) = s.strip_prefix("package:") {
        dart_package(pkg, cwd, root)?
    } else if let Some(rest) = s.strip_prefix("file://") {
        let host = rest.split('/').next()?;
        if !matches!(host, "" | "localhost") && std::env::var("HOSTNAME").as_deref() != Ok(host) {
            return None;
        }
        super::focus::file_url_path(s)?
    } else {
        if s.contains("://") { return None; }
        let p = crate::paths::expand_tilde(&s.replace("%20", " "));
        if p.is_absolute() { p } else {
            let here = cwd.join(&p);
            if here.exists() { here } else { root.join(p) }
        }
    };
    if path.to_string_lossy().starts_with("//") || path.to_string_lossy().starts_with("\\\\") { return None; }
    let path = crate::paths::canonical(&path);
    let meta = path.metadata().ok()?;
    (meta.is_dir() || meta.is_file()).then_some(Location { path, line, column, end, directory: meta.is_dir() })
}

pub(super) fn limited_read(path: &Path, limit: u64) -> Option<Vec<u8>> {
    let info = path.metadata().ok()?;
    if !info.is_file() || info.len() > limit { return None; }
    let mut bytes = Vec::new();
    std::fs::File::open(path).ok()?.take(limit + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= limit).then_some(bytes)
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Target {
    pane: PaneId,
    generation: u64,
    cwd: PathBuf,
    raw: String,
}

pub(super) struct Preview {
    loc: Location,
    label: String,
    text: String,
    image: Option<egui::TextureHandle>,
    outside: bool,
}

impl Preview {
    fn load(ctx: &Context, target: &Target, root: &Path, action: Option<PathAction>) -> Option<Self> {
        let loc = resolve(&target.raw, &target.cwd, root)?;
        let outside = !loc.path.starts_with(crate::paths::canonical(root));
        let mut label = if loc.directory { t("Folder").into() } else {
            let meta = loc.path.metadata().ok()?;
            let mut size = match meta.len() {
                n if n >= 1 << 20 => format!("{:.1} MiB", n as f64 / 1048576.0),
                n if n >= 1024 => format!("{:.1} KiB", n as f64 / 1024.0),
                n => format!("{n} B"),
            };
            if let Some(age) = meta.modified().ok().and_then(|m| m.elapsed().ok())
                && let Some(at) = Instant::now().checked_sub(age)
            {
                size.push_str(&tf("  /  Updated {}", &[&super::status::short_age(at)]));
            }
            size
        };
        let mut text = String::new();
        let mut image = None;
        if !outside && !loc.directory && matches!(action, None | Some(PathAction::Preview | PathAction::History)) {
            if action == Some(PathAction::History) {
                let result = crate::platform::command("git").current_dir(root)
                    .args(["--no-pager", "log", "-30", "--format=%h  %as  %s", "--follow", "--"])
                    .arg(&loc.path).output().ok()?;
                text = String::from_utf8_lossy(&result.stdout).chars().take(5000).collect();
                if text.is_empty() { text = t("No file history found.").into(); }
            } else if loc.path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("apk")) {
                label = format!("APK  /  {label}");
                if let Some((count, abis)) = tc_doc::office::apk_info(&loc.path) {
                    text = tf("{} archive entries", &[&count.to_string()]);
                    if !abis.is_empty() { text.push_str(&format!("\nABI: {}", abis.join(", "))); }
                }
            } else if tc_doc::Kind::of(&loc.path) == Some(tc_doc::Kind::Image) {
                if let Some(bytes) = limited_read(&loc.path, 16 << 20)
                    && let Some((w, h)) = tc_doc::img::dimensions(&bytes)
                    && u64::from(w) * u64::from(h) <= 20_000_000
                    && let Ok(rgba) = tc_doc::img::decode(&bytes, if action.is_some() { 1024 } else { 400 })
                {
                    label = format!("{w} x {h} px  /  {label}");
                    let color = egui::ColorImage::from_rgba_unmultiplied([rgba.width as _, rgba.height as _], &rgba.pixels);
                    image = Some(ctx.load_texture("file-peek", color, Default::default()));
                }
            } else if let Some(bytes) = limited_read(&loc.path, 2 << 20)
                && !bytes.contains(&0)
                && let Ok(src) = std::str::from_utf8(&bytes)
            {
                let n = loc.line.unwrap_or(1);
                let count = if action.is_some() { 28 } else { 7 };
                for (i, line) in src.lines().enumerate().skip(n.saturating_sub(4)).take(count) {
                    let mark = if loc.line == Some(i + 1) { '>' } else { ' ' };
                    text.push_str(&format!("{mark}{:4}  {}\n", i + 1, line.chars().take(104).collect::<String>()));
                }
            }
        }
        Some(Self { loc, label, text, image, outside })
    }

    fn show(&self, ui: &mut Ui, width: f32) {
        ui.set_max_width(width);
        ui.strong(self.loc.path.file_name().unwrap_or_default().to_string_lossy());
        ui.weak(&self.label);
        if self.outside { ui.colored_label(super::style::pal(ui).warn, t("Outside this project")); }
        if let Some(tex) = &self.image {
            ui.add(egui::Image::new(tex).max_size(egui::vec2(width, width * 0.72)));
        } else if !self.text.is_empty() {
            ui.monospace(&self.text);
        }
        ui.small(self.loc.path.display().to_string());
    }
}

struct Query {
    target: Target,
    rx: Receiver<Option<Preview>>,
}

#[derive(Default)]
pub(crate) struct Inspector {
    pub(crate) hovered: Option<Target>,
    last: Option<(Target, Instant)>,
    hover: Option<Query>,
    card: Option<Preview>,
    pending: Option<(Query, PathAction)>,
    pinned: Option<(Target, Preview, PathAction)>,
}

impl Inspector {
    pub(crate) fn preview_open(&self) -> bool { self.pinned.is_some() }
}

impl App {
    pub(super) fn terminal_target(&mut self, id: PaneId, hover: Option<String>, click: Option<String>, action: PathAction) {
        let Some(pane) = self.panes.get(&id) else { return };
        if pane.remote_program() {
            if let Some(raw) = click {
                if crate::platform::openable_url(&raw) {
                    self.actions.push(Action::FocusPane(id));
                    self.actions.push(Action::OpenWeb(raw));
                } else {
                    self.toast(t("Remote paths need a local workspace mapping.").into());
                }
            }
            return;
        }
        let target = |raw| Target { pane: id, generation: pane.generation, cwd: pane.cwd.clone(), raw };
        if let Some(raw) = click {
            if let Some(hash) = raw.strip_prefix("commit:").filter(|s| (7..=64).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_hexdigit())) {
                self.focus_pane(id);
                self.open_history();
                if let Some(history) = &mut self.history {
                    history.query = hash.to_owned();
                    self.history_reload(false);
                }
            } else if let Some(n) = raw.strip_prefix("issue:").and_then(|s| s.parse::<u32>().ok()).filter(|n| *n > 0) {
                let pid = pane.project;
                if let Some(web) = self.ship.get(&pid).and_then(|s| s.facts.as_ref())
                    .and_then(|f| f.remote.as_ref()).and_then(|r| r.web.as_ref())
                {
                    let segment = if web.forge == tc_git::ship::Forge::GitLab { "-/issues" } else { "issues" };
                    let url = format!("{}/{segment}/{n}", web.url());
                    self.open_web_in(pid, &url, true);
                } else {
                    self.ship_want_facts(pid);
                    self.toast(t("No GitHub or GitLab remote available yet.").into());
                }
            } else if crate::platform::openable_url(&raw) {
                self.actions.push(Action::FocusPane(id));
                self.actions.push(Action::OpenWeb(raw));
            } else if let Some(query) = self.file_query(target(raw), Some(action)) {
                self.inspect.pending = Some((query, action));
            }
        } else if let Some(raw) = hover {
            self.inspect.hovered = Some(target(raw));
        }
    }

    fn file_query(&self, target: Target, action: Option<PathAction>) -> Option<Query> {
        let root = self.project(self.panes.get(&target.pane)?.project)?.path.clone();
        let ctx = self.ctx.clone();
        let key = target.clone();
        let rx = background(self, move || Preview::load(&ctx, &key, &root, action));
        Some(Query { target, rx })
    }

    fn use_target(&mut self, key: Target, loc: Location, action: PathAction) {
        let Some(pane) = self.panes.get(&key.pane).filter(|p| p.generation == key.generation && !p.remote_program()) else { return };
        let project = pane.project;
        let Some(root) = self.project(project).map(|p| p.path.clone()) else { return };
        let rel = loc.path.strip_prefix(&root).unwrap_or(&loc.path);
        let ctx = self.ctx.clone();
        match action {
            PathAction::Absolute => ctx.copy_text(loc.path.display().to_string()),
            PathAction::Relative => ctx.copy_text(rel.display().to_string()),
            PathAction::Reveal => crate::platform::reveal_in_folder(&loc.path),
            PathAction::External if tc_doc::Kind::of(&loc.path).is_some() || media(&loc.path) => crate::platform::reveal(&loc.path),
            PathAction::External => crate::platform::reveal_in_folder(&loc.path),
            PathAction::Attach | PathAction::Ask => {
                let agent = pane.tracker.agent.or_else(|| self.team.link(key.pane).map(|l| l.provider));
                if !agent.is_some_and(|kind| pane.agent_input_group(kind).is_ok()) {
                    self.toast(t("Select a running agent before attaching a file.").into());
                    return;
                }
                let name = loc.path.display().to_string();
                if name.chars().any(char::is_control) { return; }
                let draft = if action == PathAction::Ask { tf("Review this file: {} ", &[&name]) }
                    else { format!("{} ", crate::platform::shell_quote(&name)) };
                self.focus_pane(key.pane);
                self.send_prompt_to_pane(&ctx, key.pane, &draft, false);
            }
            PathAction::Changes => {
                self.focus_pane(key.pane);
                self.open_review(None);
                if let Some(r) = self.review.as_mut() { r.want = Some(loc.path); }
            }
            _ if loc.directory || action == PathAction::Files => {
                if !loc.path.starts_with(&root) { return crate::platform::reveal_in_folder(&loc.path); }
                self.focus_pane(key.pane);
                self.switch_panel(PanelTab::Files, false);
                if let Some(ex) = self.explorer_mut(project) { ex.reveal(&loc.path); }
            }
            _ => {
                self.outputs.mention(project, key.pane, loc.path.clone());
                self.focus_pane(key.pane);
                if action == PathAction::Beside && let Some(p) = self.project_mut(project) { p.stage_split = true; }
                if media(&loc.path) {
                    self.open_web_here(&crate::browser::file_url(&loc.path));
                } else {
                    self.dispatch(&ctx, loc.action());
                }
                if let (Some(line), Some(end)) = (loc.line, loc.end)
                    && let Some(f) = self.editor_mut().and_then(|e| e.file_mut()).filter(|f| f.path == loc.path)
                {
                    let ix = tc_lsp::pos::LineIndex::new(&f.text);
                    f.select = Some((ix.line_start(line - 1), ix.line_start(end)));
                }
            }
        }
    }

    pub(crate) fn inspect_ui(&mut self, ctx: &Context) {
        if let Some((query, action)) = self.inspect.pending.take() {
            match query.rx.try_recv() {
                Ok(Some(card)) if card.outside || matches!(action, PathAction::Preview | PathAction::History | PathAction::External) => {
                    self.inspect.pinned = Some((query.target, card, action));
                }
                Ok(Some(card)) => self.use_target(query.target, card.loc, action),
                Err(mpsc::TryRecvError::Empty) => self.inspect.pending = Some((query, action)),
                _ => self.toast(t("File not found in this session or project.").into()),
            }
        }
        if self.overlay_open() { return; }
        if let Some((target, card, action)) = self.inspect.pinned.take() {
            let mut open = !ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
            let mut chosen = None;
            egui::Window::new(t("Quick Preview")).id(egui::Id::new("file-peek")).open(&mut open)
                .default_width(560.0).show(ctx, |ui| {
                    egui::ScrollArea::vertical().max_height(ctx.content_rect().height() * 0.62)
                        .show(ui, |ui| card.show(ui, ui.available_width()));
                    ui.separator();
                    ui.horizontal_wrapped(|ui| {
                        let label = if action == PathAction::External { t("Open in default app") }
                            else if card.outside && !matches!(action, PathAction::Open | PathAction::Preview) { t("Continue") }
                            else { t("Open") };
                        if ui.button(label).clicked() { chosen = Some(action); }
                        if ui.button(t("Open to Side")).clicked() { chosen = Some(PathAction::Beside); }
                        if ui.button(t("Copy Path")).clicked() { chosen = Some(PathAction::Absolute); }
                    });
                });
            if let Some(choice) = chosen { self.use_target(target, card.loc, choice); }
            else if open { self.inspect.pinned = Some((target, card, action)); }
            return;
        }
        let here = self.inspect.hovered.take();
        if self.inspect.last.as_ref().map(|v| &v.0) != here.as_ref() {
            self.inspect.last = here.map(|k| (k, Instant::now()));
            self.inspect.hover = None;
            self.inspect.card = None;
        }
        let Some((key, since)) = &self.inspect.last else { return };
        let delay = Duration::from_millis(400).saturating_sub(since.elapsed());
        if !delay.is_zero() { return ctx.request_repaint_after(delay); }
        if self.inspect.hover.is_none() {
            self.inspect.hover = self.file_query(key.clone(), None);
        }
        if let Some(q) = &self.inspect.hover && let Ok(result) = q.rx.try_recv() {
            self.inspect.card = result;
        }
        if let Some(card) = &self.inspect.card && let Some(pos) = ctx.pointer_hover_pos() {
            egui::Area::new(egui::Id::new("path-preview")).order(egui::Order::Tooltip).interactable(false)
                .fixed_pos(pos + egui::vec2(12.0, 20.0)).show(ctx, |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        card.show(ui, 364.0);
                        ui.separator();
                        ui.weak(if cfg!(target_os = "macos") { t("Cmd-click to open  /  Cmd-Option-click to split") }
                            else { t("Ctrl-click to open  /  Ctrl-Alt-click to split") });
                    });
                });
        }
    }
}

pub(crate) fn media(path: &Path) -> bool {
    matches!(path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase().as_str(),
        "mov" | "mp4" | "webm" | "m4v" | "mp3" | "wav" | "ogg" | "m4a" | "flac")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_session_relative_and_locations_remain_precise() {
        let temp = tempfile::tempdir().unwrap();
        let root = crate::paths::canonical(temp.path());
        let dir = root.join("lib");
        std::fs::create_dir(&dir).unwrap();
        std::fs::create_dir(root.join(".dart_tool")).unwrap();
        std::fs::write(root.join(".dart_tool/package_config.json"),
            r#"{"packages":[{"name":"demo","rootUri":"../","packageUri":"lib/"}]}"#).unwrap();
        let file = dir.join("main.dart");
        std::fs::write(&file, "main() {}").unwrap();
        for key in ["package:demo/main.dart:1:4", "lib/main.dart:1:4", "main.dart:1:4"] {
            assert_eq!(resolve(key, &dir, &root).unwrap().action(), Action::GotoLocation(file.clone(), 0, 3));
        }
        let loc = resolve("main.dart#L1-L3", &dir, &root).unwrap();
        assert_eq!((loc.line, loc.end), (Some(1), Some(3)));
        assert!(resolve("file://other-host/lib/main.dart", &dir, &root).is_none());
    }
}
