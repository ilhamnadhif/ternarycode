//! Structural guides and gutter tools. Folding changes row geometry only. All editor,
//! clipboard, search and LSP offsets still refer to the complete buffer.
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::Receiver;

use eframe::egui::{self, Align2, Galley, Stroke, Ui, vec2};

use super::style;
use crate::i18n::t;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Pair {
    open: (usize, usize),
    close: (usize, usize),
}

fn pairs(text: &str, path: &Path) -> Vec<Pair> {
    let ext = path.extension().and_then(|s| s.to_str()).unwrap_or_default();
    let hash = matches!(ext, "py" | "rb" | "sh" | "toml" | "yaml" | "yml" | "ps1" | "fish");
    let mut stack = Vec::new();
    let mut pairs = Vec::new();
    let mut block = 0usize;
    let mut quote = None;
    for (line, s) in text.lines().enumerate() {
        let mut chars = s.chars().enumerate().peekable();
        while let Some((col, ch)) = chars.next() {
            let next = chars.peek().map(|&(_, c)| c);
            if block > 0 {
                if ch == '*' && next == Some('/') { block -= 1; chars.next(); }
                else if ext == "rs" && ch == '/' && next == Some('*') { block += 1; chars.next(); }
                continue;
            }
            if let Some(q) = quote {
                if ch == '\\' { chars.next(); }
                else if ch == q { quote = None; }
                continue;
            }
            if hash && ch == '#' || !hash && ch == '/' && next == Some('/') { break; }
            if !hash && ch == '/' && next == Some('*') { block = 1; chars.next(); continue; }
            if matches!(ch, '"' | '\'' | '`') {
                // A Rust lifetime or loop label is not a character literal.
                if ext == "rs" && ch == '\'' && next != Some('\\') && chars.clone().nth(1).is_none_or(|(_, c)| c != '\'') {
                    continue;
                }
                quote = Some(ch);
                continue;
            }
            match ch {
                '(' | '[' | '{' => stack.push((ch, (line, col))),
                ')' | ']' | '}' => {
                    if stack.last().is_some_and(|(c, _)| matches!((*c, ch), ('(', ')') | ('[', ']') | ('{', '}')))
                        && let Some((_, open)) = stack.pop()
                    {
                        pairs.push(Pair { open, close: (line, col) });
                    }
                }
                _ => {}
            }
        }
        if quote != Some('`') && !matches!(ext, "rs" | "go") { quote = None; }
    }
    pairs
}

#[derive(Default)]
pub(crate) struct Structure {
    rev: Option<u64>,
    pairs: Vec<Pair>,
    ranges: BTreeMap<usize, usize>,
    folded: BTreeMap<usize, usize>,
    cache: Option<(Arc<Galley>, Arc<Galley>)>,
    pub folding: bool,
    pub blame: Option<Receiver<Option<Vec<String>>>>,
    pub notes: Option<Vec<String>>,
}

impl Structure {
    pub fn update(&mut self, text: &str, path: &Path, rev: u64) {
        if self.rev == Some(rev) { return; }
        self.rev = Some(rev);
        self.cache = None;
        self.pairs = pairs(text, path);
        self.ranges.clear();
        for pair in &self.pairs {
            if pair.close.0 > pair.open.0 {
                self.ranges.insert(pair.open.0, pair.close.0);
            }
        }
        self.folded.retain(|start, end| self.ranges.get(start) == Some(end));
        self.blame = None;
        self.notes = None;
    }

    pub fn add_symbol(&mut self, start: usize, end: usize) {
        if end > start { self.ranges.entry(start).or_insert(end); }
    }

    pub fn unfold(&mut self) {
        self.folded.clear();
        self.cache = None;
    }

    pub fn reveal(&mut self, line: usize) {
        let n = self.folded.len();
        self.folded.retain(|&start, end| !(start < line && line <= *end));
        if n != self.folded.len() { self.cache = None; }
    }

    /// Count visual rows before a target, ignoring nested ranges already hidden.
    pub fn visible_row(&self, line: usize) -> usize {
        let mut hidden = 0;
        let mut through = 0;
        for (&start, &end) in self.folded.range(..line) {
            let start = start.max(through);
            hidden += end.min(line).saturating_sub(start);
            through = through.max(end);
        }
        line.saturating_sub(hidden)
    }

    pub fn layout(&mut self, source: Arc<Galley>) -> Arc<Galley> {
        if self.folded.is_empty() { return source; }
        if let Some((original, cached)) = &self.cache && Arc::ptr_eq(original, &source) {
            return cached.clone();
        }
        let mut result = (*source).clone();
        let mut last_hidden = None;
        let mut removed = 0.0;
        for (i, row) in result.rows.iter_mut().enumerate() {
            row.pos.y -= removed;
            if last_hidden.is_some_and(|end| i <= end) {
                let data = Arc::make_mut(&mut row.row);
                removed += data.size.y;
                result.num_indices = result.num_indices.saturating_sub(data.visuals.mesh.indices.len());
                result.num_vertices = result.num_vertices.saturating_sub(data.visuals.mesh.vertices.len());
                data.size.y = 0.0;
                data.visuals = Default::default();
                // egui uses these offsets when recoloring a partial text selection.
                // Keep all logical glyphs pointing at the new empty mesh.
                for glyph in &mut data.glyphs { glyph.first_vertex = 0; }
            } else {
                last_hidden = self.folded.get(&i).copied();
            }
        }
        result.rect.max.y -= removed;
        let result = Arc::new(result);
        self.cache = Some((source, result.clone()));
        result
    }

    pub fn gutter(&mut self, ui: &mut Ui, id: egui::Id, i: usize, at: egui::Pos2, p: &style::Palette) {
        if !self.folding { return; }
        let Some(&end) = self.ranges.get(&i) else { return };
        let r = egui::Rect::from_center_size(at, vec2(15.0, 15.0));
        let button = ui.interact(r, id.with(("fold", i)), egui::Sense::click());
        #[cfg(debug_assertions)]
        crate::devtest::record(format!("reader-fold:{i}"), r);
        let hidden = self.folded.contains_key(&i);
        let icon = if hidden { super::icons::CARET_RIGHT } else { super::icons::CARET_DOWN };
        let color = if button.hovered() || hidden { p.accent_text } else { p.text_muted };
        ui.painter().text(at, Align2::CENTER_CENTER, icon, style::icon_font(12.0), color);
        if button.on_hover_text(if hidden { t("Expand block") } else { t("Fold block") }).clicked() {
            if hidden { self.folded.remove(&i); } else { self.folded.insert(i, end); }
            self.cache = None;
            ui.ctx().request_repaint();
        }
    }

    pub fn guides(&self, ui: &Ui, galley: &Galley, origin: egui::Pos2, caret: (usize, usize), p: &style::Palette) {
        let at = (caret.0.saturating_sub(1), caret.1.saturating_sub(1));
        let active = self.pairs.iter().find(|pair| pair.open <= at && at <= (pair.close.0, pair.close.1 + 1));
        let clip = ui.clip_rect();
        for pair in &self.pairs {
            let is_active = Some(pair) == active;
            if pair.open.0 == pair.close.0 && !is_active { continue; }
            let (Some(a), Some(b)) = (galley.rows.get(pair.open.0), galley.rows.get(pair.close.0)) else { continue };
            if origin.y + a.pos.y > clip.bottom() || origin.y + b.rect().bottom() < clip.top()
                || a.size.y == 0.0 || b.size.y == 0.0 { continue; }
            let x = |line: usize, col| {
                let r = &galley.rows[line];
                origin.x + r.pos.x + r.x_offset(egui::epaint::text::CharIndex(col))
            };
            let color = if is_active { p.accent } else { p.border };
            if b.pos.y > a.rect().bottom() {
                ui.painter().vline(x(pair.close.0, pair.close.1), origin.y + a.rect().bottom()..=origin.y + b.pos.y, Stroke::new(1.0, color));
            }
            if is_active {
                for (line, col) in [pair.open, pair.close] {
                    let y = origin.y + galley.rows[line].rect().bottom() - 1.0;
                    ui.painter().hline(x(line, col)..=x(line, col + 1), y, Stroke::new(2.0, color));
                }
            }
        }
    }
}

/// Give Git the exact visible revision, including any unsaved edits. Git reads
/// the complete input before producing annotations. No temporary file is needed.
pub(super) fn blame(file: &Path, text: &str) -> Option<Vec<String>> {
    use std::io::Write;
    use std::process::Stdio;
    let mut child = crate::platform::command("git").current_dir(file.parent()?)
        .args(["--no-pager", "blame", "--no-progress", "--date=short", "--contents", "-", "--"])
        .arg(file.file_name()?).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let sent = child.stdin.take()?.write_all(text.as_bytes());
    let output = child.wait_with_output().ok()?;
    sent.ok()?;
    if !output.status.success() { return None; }
    Some(String::from_utf8_lossy(&output.stdout).lines().map(|s|
        s.split_once(") ").map_or(String::new(), |(info, _)| format!("{info})"))
    ).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn navigation_counts_nested_folds_once_and_reveals_the_target() {
        let mut structure = Structure::default();
        structure.folded.extend([(0, 10), (2, 8), (14, 18)]);
        assert_eq!(structure.visible_row(20), 6);
        structure.reveal(16);
        assert_eq!(structure.visible_row(16), 6);
        structure.reveal(5);
        assert!(structure.folded.is_empty());
    }

    #[test]
    fn matched_ranges_skip_literals_comments_and_lifetimes() {
        let text = "fn f<'a>() {\n /* { /* ( */ } */\n let x = \"}\"; // }\n α[0]\n}";
        let found = pairs(text, Path::new("foo.rs"));
        assert_eq!(found.len(), 3);
        assert_eq!(found[1].open, (3, 2));
        assert_eq!(found[2].close, (4, 0));
        let mut state = Structure::default();
        state.update(text, Path::new("foo.rs"), 0);
        state.folded.insert(0, 4);
        state.reveal(2);
        assert!(state.folded.is_empty());
    }
}
