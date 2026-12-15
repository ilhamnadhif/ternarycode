//! Non-editing projections. Folding, notebook output and restoration previews
//! never replace the actual editor buffer or save a projection to disk.
use std::collections::{HashSet, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::mpsc::Receiver;
use std::time::Instant;

use eframe::egui::{self, Rect, RichText, Ui};
use pulldown_cmark::{Event, Parser, Tag, TagEnd};
use serde_json::Value;
use tc_core::ProjectId;

use super::{inspect::background, kit, style};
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
    history: VecDeque<(PathBuf, String, Instant)>,
    database_closed: Option<PathBuf>,
}

struct View {
    path: PathBuf,
    rev: u64,
    mode: Mode,
    table: Option<String>,
    request: Option<Receiver<Vec<Row>>>,
    rows: Vec<Row>,
    visible: Vec<usize>,
    folded: HashSet<usize>,
    selected: usize,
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
        self.current = Some(View { path: f.path.clone(), rev: f.rev, mode, table: None, request: None,
            rows: Vec::new(), visible: Vec::new(), folded: HashSet::new(), selected: 0, initialized: false });
    }

    pub(crate) fn remember(&mut self, path: &Path, text: &str) {
        if text.len() > 512 << 10 || self.history.front().is_some_and(|(p, last, _)| p == path && last == text) { return; }
        self.history.push_front((path.into(), text.into(), Instant::now()));
        let mut bytes = 0;
        self.history.retain(|(_, s, _)| { bytes += s.len(); bytes <= 4 << 20 });
        self.history.truncate(48);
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

fn code_rows(src: &str, folds: &[(usize, usize, String)], mode: Mode, file: &Path) -> Vec<Row> {
    if mode == Mode::Outline {
        return folds.iter().map(|(line, _, name)| Row { line: Some(*line), code: true, ..Row::text(name) }).collect();
    }
    let mut rows: Vec<_> = src.lines().take(30_000).enumerate().map(|(i, s)| Row { line: Some(i), code: true, ..Row::text(s) }).collect();
    if mode == Mode::Blame {
        if let Some(dir) = file.parent() && let Ok(result) = crate::platform::command("git").current_dir(dir)
            .args(["--no-pager", "blame", "--no-progress", "--date=short", "-L", "1,+30000", "--"]).arg(file).output()
            && result.status.success()
        {
            for (row, s) in rows.iter_mut().zip(String::from_utf8_lossy(&result.stdout).lines()) {
                if let Some((info, _)) = s.split_once(") ") { row.note = format!("{info})"); }
            }
        } else { return vec![Row::text(t("Git blame requires a tracked file."))]; }
    } else {
        for &(start, end, _) in folds {
            let stop = (end + 1).min(rows.len());
            if let Some(row) = rows.get_mut(start) { row.end = row.end.max(stop); }
        }
        let mut stack = Vec::new();
        for i in 0..rows.len() {
            if rows[i].text.trim_end().ends_with('{') { stack.push(i); }
            if rows[i].text.trim_start().starts_with('}') && let Some(a) = stack.pop() { rows[a].end = rows[a].end.max(i + 1); }
        }
    }
    rows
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
        let versions: Vec<_> = self.reader.history.iter().filter(|(p, _, _)| p == &f.path).collect();
        if !v.initialized {
            v.initialized = true;
            let file = f.path.clone();
            let dirty = f.dirty();
            let table = v.table.clone();
            let text = if mode == Mode::History { versions.get(v.selected).map(|s| s.1.clone()).unwrap_or_default() } else { f.text.clone() };
            let folds = self.lsp.outline.get(&file).filter(|(r, _)| *r == f.rev).map(|(_, s)| s.iter()
                .map(|s| (s.start as usize, s.end as usize, s.name.clone())).collect::<Vec<_>>()).unwrap_or_default();
            v.request = Some(background(self, move || match mode {
                Mode::Tables => database(&file, table.as_deref()),
                Mode::Preview => preview(&extension(&file), &text),
                Mode::Blame if dirty => vec![Row::text(t("Save changes first to align Git blame with the editor."))],
                _ => code_rows(&text, &folds, mode, &file),
            }));
        }
        if let Some(request) = &v.request && let Ok(rows) = request.try_recv() {
            v.rows = rows;
            v.visible.clear();
            v.request = None;
            v.folded.clear();
        }
        let p = style::pal(ui);
        ui.scope_builder(egui::UiBuilder::new().max_rect(body.shrink(10.0)), |ui| {
            ui.set_clip_rect(body.intersect(ui.clip_rect()));
            ui.horizontal_wrapped(|ui| {
                let back = kit::button_ex(ui, kit::Kind::Secondary, None, t("Back to file"), true);
                #[cfg(debug_assertions)]
                crate::devtest::record("reader-close", back.rect);
                if back.clicked() { close = true; }
                ui.strong(f.name());
                if mode == Mode::Tables && let Some(name) = &v.table {
                    ui.label(name);
                    if ui.button(t("Tables")).clicked() { table = Some(None); }
                }
                if mode == Mode::History {
                    for (i, (_, _, when)) in versions.iter().enumerate() {
                        if ui.selectable_label(i == v.selected, format!("#{} / {}", i + 1, super::status::short_age(*when))).clicked() {
                            v.selected = i;
                            v.initialized = false;
                        }
                    }
                    if let Some(s) = versions.get(v.selected) && !f.read_only && v.initialized && v.request.is_none() {
                        let button = ui.button(t("Restore to editor"));
                        #[cfg(debug_assertions)]
                        crate::devtest::record("restore-snapshot", button.rect);
                        if button.clicked() { restore = Some(s.1.clone()); }
                    }
                }
            });
            ui.separator();
            if v.request.is_some() { ui.spinner(); return; }
            if v.rows.is_empty() {
                ui.weak(match mode {
                    Mode::History => t("No earlier saves in this session."),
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
            egui::ScrollArea::both().id_salt(("projection", &v.path, mode as u8, &v.table)).show_rows(ui, 22.0, v.visible.len(), |ui, range| {
                for j in range {
                    let i = v.visible[j];
                    let row = &v.rows[i];
                    let foldable = row.end > i + 1;
                    let hidden = v.folded.contains(&i);
                    let mut text = RichText::new(&row.text);
                    if row.heading { text = text.strong().size(16.0); }
                    if row.code { text = text.monospace(); }
                    ui.horizontal(|ui| {
                        ui.add_space((row.indent.min(24) * 14) as f32);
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
                        if mode == Mode::Blame && !row.note.is_empty() {
                            let _note = ui.colored_label(p.text_faint, &row.note);
                            #[cfg(debug_assertions)]
                            crate::devtest::record(format!("blame-line:{i}"), _note.rect);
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
        if let Some(text) = restore {
            self.reader.remember(&f.path, &f.text);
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
        if !close { self.reader.current = Some(v); }
        else if mode == Mode::Tables { self.reader.database_closed = Some(v.path); }
        true
    }
}
