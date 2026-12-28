//! Non-editing projections. Notebook output and restoration previews
//! never replace the actual editor buffer or save a projection to disk.
use std::collections::{HashSet, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::mpsc::Receiver;
use std::time::SystemTime;

use eframe::egui::{self, Rect, RichText, Ui};
use pulldown_cmark::{Event, Parser, Tag, TagEnd};
use serde_json::Value;
use tc_core::ProjectId;

use super::{inspect::background, kit};
use crate::actions::Action;
use crate::app::App;
use crate::editor::OpenFile;
use crate::i18n::{t, tf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode { Preview, Outline, Fold, History, Blame, Tables }

pub(super) const MODES: [(&str, Mode); 5] = [
    ("Preview", Mode::Preview), ("Symbol Outline", Mode::Outline), ("Fold code", Mode::Fold),
    ("Local History", Mode::History), ("Git Blame", Mode::Blame),
];

fn extension(path: &Path) -> String {
    path.extension().unwrap_or_default().to_string_lossy().to_ascii_lowercase()
}

impl Mode {
    pub(super) fn available(self, path: &Path) -> bool {
        self != Self::Preview || matches!(extension(path).as_str(), "json" | "md" | "mdx" | "markdown" | "ipynb")
    }
}

#[derive(Default)]
pub(crate) struct Reader {
    current: Option<View>,
    history: VecDeque<Snapshot>,
    loaded: bool,
    database_closed: Option<PathBuf>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Snapshot {
    path: PathBuf,
    text: String,
    at: SystemTime,
    // A draft displaced by Restore is recoverable in memory only.
    #[serde(skip)]
    draft: bool,
}

fn history_path() -> PathBuf { crate::paths::data_dir().join("local-history.json") }

struct View {
    zoom: f32,
    path: PathBuf,
    rev: u64,
    mode: Mode,
    table: Option<String>,
    request: Option<Receiver<Vec<Row>>>,
    rows: Vec<Row>,
    visible: Vec<usize>,
    folded: HashSet<usize>,
    selected: usize,
    confirm_clear: bool,
    initialized: bool,
}

#[derive(Default)]
struct Row {
    line: Option<usize>,
    indent: usize,
    end: usize,
    heading: bool,
    code: bool,
    text: String,
    note: String,
}

impl Row {
    fn text(s: &str) -> Self { Self { text: s.chars().take(1200).collect(), ..Default::default() } }
}

impl Reader {
    pub(super) fn start(&mut self, f: &OpenFile, mode: Mode) {
        self.current = Some(View { zoom: 1.0, path: f.path.clone(), rev: f.rev, mode, table: None, request: None,
            rows: Vec::new(), visible: Vec::new(), folded: HashSet::new(), selected: 0, confirm_clear: false, initialized: false });
    }

    fn load_history(&mut self, file: &Path) {
        if self.loaded { return; }
        self.loaded = true;
        if let Some(bytes) = super::inspect::limited_read(file, 28 << 20)
            && let Ok(history) = serde_json::from_slice(&bytes)
        {
            self.history = history;
            self.trim();
        }
    }

    fn trim(&mut self) {
        let mut bytes = 0;
        self.history.retain(|s| {
            if s.text.len() > 512 << 10 { return false; }
            bytes += s.text.len();
            bytes <= 4 << 20
        });
        self.history.truncate(48);
    }

    fn archive(&self) -> Option<Vec<u8>> {
        serde_json::to_vec(&self.history.iter().filter(|s| !s.draft).collect::<Vec<_>>()).ok()
    }

    pub(crate) fn remember(&mut self, path: &Path, text: &str, draft: bool) -> bool {
        if text.len() > 512 << 10 || path == history_path() { return false; }
        self.load_history(&history_path());
        if self.history.iter().find(|s| s.path == path).is_some_and(|s| s.text == text && s.draft == draft) { return false; }
        self.history.push_front(Snapshot { path: path.into(), text: text.into(), at: SystemTime::now(), draft });
        self.trim();
        !draft
    }

    pub(crate) fn persist(&self, saver: &std::sync::Arc<crate::paths::Saver>, rt: &tokio::runtime::Runtime) {
        if let Some(bytes) = self.archive() { saver.queue(rt, history_path(), bytes); }
    }

}

fn markdown(src: &str, rows: &mut Vec<Row>) {
    let mut line = Row::default();
    for event in Parser::new(src) {
        if rows.len() >= 20_000 { break; }
        match event {
            Event::Start(Tag::Heading { .. }) => line.heading = true,
            Event::Start(Tag::CodeBlock(_)) => line.code = true,
            Event::Start(Tag::Item) => line.text.push_str("- "),
            Event::Text(s) | Event::Code(s) => {
                for (i, part) in s.split('\n').enumerate() {
                    if i > 0 && !line.text.is_empty() {
                        let code = line.code;
                        rows.push(std::mem::take(&mut line));
                        line.code = code;
                    }
                    line.text.extend(part.chars().take(1200));
                }
            }
            Event::SoftBreak | Event::HardBreak | Event::End(TagEnd::Heading(_) | TagEnd::Paragraph | TagEnd::Item | TagEnd::CodeBlock) => {
                if !line.text.is_empty() { rows.push(std::mem::take(&mut line)); }
                line = Row::default();
            }
            _ => {}
        }
    }
    if !line.text.is_empty() { rows.push(line); }
}

fn tree(name: &str, value: &Value, indent: usize, rows: &mut Vec<Row>) {
    if rows.len() >= 20_000 { return; }
    let idx = rows.len();
    let label = match value {
        Value::Object(v) => format!("{name}  {{ {} }}", v.len()),
        Value::Array(v) => format!("{name}  [ {} ]", v.len()),
        v => format!("{name}: {v}"),
    };
    rows.push(Row { indent, code: true, ..Row::text(&label) });
    match value {
        Value::Object(map) => for (key, val) in map { tree(key, val, indent + 1, rows); },
        Value::Array(list) => for (i, val) in list.iter().enumerate() { tree(&i.to_string(), val, indent + 1, rows); },
        _ => {}
    }
    rows[idx].end = rows.len();
}

fn preview(ext: &str, text: &str) -> Vec<Row> {
    let mut rows = Vec::new();
    if matches!(ext, "json" | "ipynb") {
        let data = match serde_json::from_str::<Value>(text) {
            Ok(data) => data,
            Err(e) => return vec![Row::text(&e.to_string())],
        };
        if ext == "ipynb" {
            for (i, cell) in data["cells"].as_array().into_iter().flatten().enumerate().take(2000) {
                let source = |v: &Value| v.as_str().map(str::to_owned).unwrap_or_else(|| v.as_array().into_iter()
                    .flatten().filter_map(Value::as_str).collect());
                let raw = source(&cell["source"]);
                if cell["cell_type"] == "markdown" { markdown(&raw, &mut rows); }
                else {
                    rows.push(Row { heading: true, ..Row::text(&tf("Cell {}", &[&(i + 1).to_string()])) });
                    rows.extend(raw.lines().map(|s| Row { code: true, ..Row::text(s) }));
                    for output in cell["outputs"].as_array().into_iter().flatten() {
                        let out = output.get("text").unwrap_or(&output["data"]["text/plain"]);
                        rows.extend(source(out).lines().map(Row::text));
                    }
                }
            }
        } else { tree("$", &data, 0, &mut rows); }
    } else { markdown(text, &mut rows); }
    rows
}

fn database(path: &Path, table: Option<&str>) -> Vec<Row> {
    let query = if let Some(table) = table {
        format!("SELECT * FROM \"{}\" LIMIT 100", table.replace('"', "\"\""))
    } else {
        "SELECT name FROM sqlite_schema WHERE type='table' AND name NOT LIKE 'sqlite_%' AND sql NOT LIKE 'CREATE VIRTUAL%' ORDER BY name LIMIT 250".into()
    };
    let Ok(mut child) = crate::platform::command("sqlite3").args(["-init", if cfg!(windows) { "NUL" } else { "/dev/null" },
        "-readonly", "-safe", "-json"]).arg(path).arg(query).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()
    else { return vec![Row::text(t("The sqlite3 command is not installed."))]; };
    let mut bytes = Vec::new();
    if let Some(stdout) = child.stdout.take() { let _ = stdout.take(2 << 20).read_to_end(&mut bytes); }
    if bytes.len() >= 2 << 20 { let _ = child.kill(); }
    let ok = child.wait().is_ok_and(|s| s.success());
    if !ok { return vec![Row::text(t("Could not read this database within the preview limit."))]; }
    let mut rows = Vec::new();
    if let Ok(items) = serde_json::from_slice::<Vec<Value>>(&bytes) {
        for (i, item) in items.iter().enumerate() {
            if table.is_some() { tree(&format!("#{i}"), item, 0, &mut rows); }
            else if let Some(name) = item["name"].as_str() {
                rows.push(Row { heading: true, note: name.into(), ..Row::text(name) });
            }
        }
    }
    rows
}

fn code_rows(src: &str, folds: &[(usize, usize, String)], mode: Mode) -> Vec<Row> {
    if mode == Mode::Outline {
        return folds.iter().map(|(line, _, name)| Row { line: Some(*line), code: true, ..Row::text(name) }).collect();
    }
    src.lines().take(30_000).enumerate().map(|(i, s)| Row { line: Some(i), code: true, ..Row::text(s) }).collect()
}

impl App {
    pub(super) fn reader_body(&mut self, ui: &mut Ui, project: ProjectId, body: Rect) -> bool {
        let Some(f) = self.editors.get(&project).and_then(|e| e.file()) else { return false };
        if self.reader.current.as_ref().is_some_and(|v| v.path != f.path || v.rev != f.rev) { self.reader.current = None; }
        if self.reader.database_closed.as_ref().is_some_and(|p| *p != f.path) {
            self.reader.database_closed = None;
        }
        if self.reader.current.is_none() && matches!(extension(&f.path).as_str(), "sqlite" | "db" | "sqlite3")
            && self.reader.database_closed.as_ref() != Some(&f.path)
        { self.reader.start(f, Mode::Tables); }
        let Some(mut v) = self.reader.current.take() else { return false };
        let mode = v.mode;
        let mut close = !self.overlay_open() && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        let mut restore = None;
        let mut jump = None;
        let mut table = None;
        if mode == Mode::History { self.reader.load_history(&history_path()); }
        let versions: Vec<_> = self.reader.history.iter().filter(|s| s.path == f.path).collect();
        let mut clear = false;
        let first = !v.initialized;
        if first || (mode == Mode::Outline && v.request.is_none() && v.rows.is_empty()
            && self.lsp.outline.get(&v.path).is_some_and(|(r, s)| *r == v.rev && !s.is_empty())) {
            v.initialized = true;
            let file = f.path.clone();
            let table = v.table.clone();
            let text = if mode == Mode::History { versions.get(v.selected).map(|s| s.text.clone()).unwrap_or_default() } else { f.text.clone() };
            let folds = self.lsp.outline.get(&file).filter(|(r, _)| *r == f.rev).map(|(_, s)| s.iter()
                .map(|s| (s.start as usize, s.end as usize, s.name.clone())).collect::<Vec<_>>()).unwrap_or_default();
            v.request = Some(background(self, move || match mode {
                Mode::Tables => database(&file, table.as_deref()),
                Mode::Preview => preview(&extension(&file), &text),
                _ => code_rows(&text, &folds, mode),
            }));
        }
        if let Some(request) = &v.request && let Ok(rows) = request.try_recv() {
            v.rows = rows;
            v.visible.clear();
            v.request = None;
            v.folded.clear();
        }
        ui.scope_builder(egui::UiBuilder::new().max_rect(body.shrink(10.0)), |ui| {
            ui.set_clip_rect(body.intersect(ui.clip_rect()));
            ui.horizontal_wrapped(|ui| {
                let back = kit::button_ex(ui, kit::Kind::Secondary, None, t("Back to file"), true);
                #[cfg(debug_assertions)]
                crate::devtest::record("reader-close", back.rect);
                if back.clicked() { close = true; }
                let (r, _) = ui.allocate_exact_size(egui::vec2(86.0,24.0), egui::Sense::hover());
                super::docview_ui::zoom_controls(ui, &mut v.zoom, r.right(), r.center().y, 0.8, 2.5);
                ui.add(egui::Label::new(RichText::new(f.name()).strong()).truncate());
                if mode == Mode::Tables && let Some(name) = &v.table {
                    ui.label(name);
                    if ui.button(t("Tables")).clicked() { table = Some(None); }
                }
                if mode == Mode::History {
                    if !versions.is_empty() {
                        let label = |i: usize| {
                            let snapshot = versions[i];
                            let time = chrono::DateTime::<chrono::Local>::from(snapshot.at);
                            let stamp = format!("#{}  {}", i + 1, time.format("%Y-%m-%d %H:%M:%S"));
                            if snapshot.draft { tf("Draft · {}", &[&stamp]) } else { stamp }
                        };
                        v.selected = v.selected.min(versions.len() - 1);
                        let _picker = egui::ComboBox::from_id_salt("history-version")
                            .selected_text(label(v.selected))
                            .show_ui(ui, |ui| {
                                for i in 0..versions.len() {
                                    let choice = ui.selectable_label(i == v.selected, label(i));
                                    #[cfg(debug_assertions)]
                                    crate::devtest::record(format!("history-version:{i}"), choice.rect);
                                    if choice.clicked() {
                                        v.selected = i;
                                        v.initialized = false;
                                        v.confirm_clear = false;
                                        v.request = None;
                                    }
                                }
                            });
                        #[cfg(debug_assertions)]
                        crate::devtest::record("history-picker", _picker.response.rect);
                        if v.confirm_clear {
                            if ui.button(t("Delete all versions of this file")).clicked() { clear = true; }
                            if ui.button(t("Cancel")).clicked() { v.confirm_clear = false; }
                        } else if ui.button(t("Clear file history")).clicked() { v.confirm_clear = true; }
                    }
                    if let Some(s) = versions.get(v.selected) && !f.read_only && v.initialized && v.request.is_none() {
                        let button = ui.button(t("Restore to editor"));
                        #[cfg(debug_assertions)]
                        crate::devtest::record("restore-snapshot", button.rect);
                        if button.clicked() { restore = Some(s.text.clone()); }
                    }
                }
            });
            ui.separator();
            if v.request.is_some() { ui.spinner(); return; }
            if v.rows.is_empty() {
                ui.weak(match mode {
                    Mode::History => t("No earlier saves for this file."),
                    Mode::Outline => t("Start the language server to load symbols."),
                    _ => t("Nothing to preview."),
                });
            }
            if v.visible.is_empty() {
                let mut i = 0;
                while i < v.rows.len() {
                    v.visible.push(i);
                    i = if v.folded.contains(&i) { v.rows[i].end.max(i + 1) } else { i + 1 };
                }
            }
            let mut changed = false;
            let row_height = (22.0*v.zoom).max(22.0);
            egui::ScrollArea::both().id_salt(("projection", &v.path, mode as u8, &v.table)).show_rows(ui, row_height, v.visible.len(), |ui, range| {
                for j in range {
                    let i = v.visible[j];
                    let row = &v.rows[i];
                    let foldable = row.end > i + 1;
                    let hidden = v.folded.contains(&i);
                    let mut text = RichText::new(&row.text).size(13.0*v.zoom);
                    if row.heading { text = text.strong().size(16.0*v.zoom); }
                    if row.code { text = text.monospace(); }
                    ui.horizontal(|ui| {
                        ui.set_min_height(row_height);
                        ui.add_space((row.indent.min(24) * 14) as f32 * v.zoom);
                        if let Some(line) = row.line { ui.weak(format!("{:4}", line + 1)); }
                        if foldable {
                            let fold = ui.small_button(if hidden { "+" } else { "-" });
                            #[cfg(debug_assertions)]
                            crate::devtest::record(format!("reader-fold:{i}"), fold.rect);
                            if fold.clicked() {
                                changed = true;
                                if hidden { v.folded.remove(&i); } else { v.folded.insert(i); }
                            }
                        }
                        let r = ui.add(egui::Label::new(text).extend().sense(egui::Sense::click()));
                        #[cfg(debug_assertions)]
                        crate::devtest::record(format!("reader-row:{i}"), r.rect);
                        if r.clicked() {
                            if mode == Mode::Tables && !row.note.is_empty() { table = Some(Some(row.note.clone())); }
                            else if mode != Mode::History { jump = row.line; }
                        }
                        if hidden { ui.weak(format!("... {}", row.end - i - 1)); }
                    });
                }
            });
            if changed { v.visible.clear(); }
        });
        if let Some(next) = table { v.table = next; v.initialized = false; }
        if clear {
            self.reader.history.retain(|s| s.path != f.path);
            self.reader.persist(&self.saver, &self.rt);
            close = true;
        }
        if let Some(text) = restore {
            if self.reader.remember(&f.path, &f.text, f.dirty()) {
                self.reader.persist(&self.saver, &self.rt);
            }
            if let Some(f) = self.editor_mut().and_then(|e| e.file_mut()) {
                f.text = text;
                f.preview = false;
                f.compare_diff = None;
                f.rev += 1;
                f.lines = crate::editor::count_lines(&f.text);
                f.max_line_bytes = crate::editor::max_line_len(&f.text);
                f.refresh_dirty();
                f.select = Some((0, 0));
            }
            self.actions.push(Action::Ide(crate::lsp::IdeCmd::Edited));
            close = true;
        }
        if let Some(line) = jump {
            self.actions.push(Action::GotoLocation(v.path.clone(), line, 0));
            close = true;
        }
        if !close && mode == Mode::Outline && self.settings.lsp && self.active == Some(project) {
            if let Some(s) = self.lsp.server_for(&v.path) {
                if s.state == crate::lsp::ServerState::Ready && self.lsp.outline_asked.get(&v.path).is_none_or(|x| x.0 != v.rev) {
                    self.actions.push(Action::Ide(crate::lsp::IdeCmd::Outline));
                }
            } else if first { self.lsp_open(ui.ctx(), &v.path); }
        }
        if !close { self.reader.current = Some(v); }
        else if mode == Mode::Tables { self.reader.database_closed = Some(v.path); }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_survives_restart_without_unsaved_drafts() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("versions");
        let path = dir.path().join("example.rs");
        let mut reader = Reader::default();
        reader.load_history(&file);
        for n in 0..55 { reader.remember(&path, &n.to_string(), false); }
        assert_eq!(reader.history.len(), 48);
        reader.remember(&path, "draft", true);
        crate::paths::write_private(&file, &reader.archive().unwrap()).unwrap();
        let mut reopened = Reader::default();
        reopened.load_history(&file);
        assert_eq!(reopened.history[0].text, "54");
        assert_eq!(reopened.history[0].path, path);
        assert_eq!(reopened.history.len(), 47);
    }
}
