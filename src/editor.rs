//! The secondary editor (FR-E1–E3, E6): open files of a project, edited as text, saved only when
//! the file on disk is still the one that was loaded; a change made outside (an agent) reloads a
//! clean buffer and puts a choice in front of a dirty one.

use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::SystemTime;

use eframe::egui::{self, Color32, FontId, text::LayoutJob};
use syntect::highlighting::Theme;
use syntect::parsing::SyntaxSet;

/// Files larger than this open read-only (FR-E6).
pub const READ_ONLY_ABOVE: u64 = 10 * 1024 * 1024;
/// Notebook images are often large, single-line values. Only individual cells
/// enter TextEdit, so the whole serialized document can use a separate limit.
pub const NOTEBOOK_BYTES: usize = 8 << 20;

pub(crate) fn is_notebook(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("ipynb"))
}

fn buffer_limit(path: &Path) -> usize {
    if is_notebook(path) { NOTEBOOK_BYTES } else { SHOW_AT_MOST }
}

/// Only this much of a large file is shown.
pub const SHOW_AT_MOST: usize = 2 * 1024 * 1024;
/// Highlighting stops above this size (plain text is shown).
pub const HIGHLIGHT_AT_MOST: usize = 1024 * 1024;
/// Single lines longer than this skip syntect regex tokenization (prevents hangs on minified
/// HTML/JS/JSON/SVG bundles) and trigger the virtualized fast code viewer instead of egui's
/// non-virtualized TextEdit (which overflows wgpu's 256 MB vertex buffer on multi-MB lines).
pub const MAX_HIGHLIGHT_LINE_LEN: usize = 8 * 1024;
/// Files above this byte size render in the virtualized fast viewer (read-only) so egui's
/// vertex buffer stays tiny and never exceeds Metal/wgpu buffer size limits.
pub const MAX_TEXTEDIT_BYTES: usize = 350 * 1024;
/// Maximum characters painted on a single line in the virtualized code/diff viewer.
pub const MAX_VIRTUAL_LINE_CHARS: usize = 4_000;

/// Known binary / non-text extensions that should always open the unsupported-binary info card
/// rather than attempting UTF-8 text editing (even if the first 8 KB happen to lack NUL bytes).
const BINARY_EXTENSIONS: &[&str] = &[
    "bin", "exe", "dll", "so", "dylib", "o", "a", "lib", "wasm", "pyc", "pyo",
    "class", "jar", "war", "ear", "zip", "tar", "gz", "tgz", "bz2", "xz", "zst", "7z", "rar",
    "dmg", "pkg", "iso", "img", "deb", "rpm", "apk", "ipa", "msi", "cab", "mp3", "mp4", "m4a",
    "m4v", "mov", "avi", "mkv", "webm", "wav", "flac", "ogg", "opus", "aac", "ttf", "otf",
    "woff", "woff2", "eot", "sqlite", "sqlite3", "db", "mdb", "psd", "ai", "sketch", "fig",
    "blend", "fbx", "glb", "heic", "heif", "avif", "raw", "cr2", "nef", "dng", "icns", "cur",
    "p12", "pfx", "der", "keystore", "jks", "parquet", "avro", "arrow", "npy", "npz", "pt",
    "onnx", "safetensors", "gguf",
];

/// Keep one offset per line, plus sparse character checkpoints for scrolling
/// horizontally through minified Unicode without rescanning the whole prefix.
#[derive(Default)]
pub struct VirtualLines {
    starts: Vec<usize>,
    checkpoints: std::collections::HashMap<usize, Vec<usize>>,
    pub columns: usize,
}

impl VirtualLines {
    const STEP: usize = 256;

    pub fn new(text: &str) -> Self {
        let mut out = Self::default();
        let mut start = 0;
        for (i, row) in text.split('\n').enumerate() {
            out.starts.push(start);
            start += row.len() + 1;
            let row = row.strip_suffix('\r').unwrap_or(row);
            let width = if row.is_ascii() { row.len() } else if row.len() > MAX_VIRTUAL_LINE_CHARS {
                let checkpoints = out.checkpoints.entry(i).or_default();
                row.char_indices().enumerate().inspect(|(n, (byte, _))| {
                    if n.is_multiple_of(Self::STEP) { checkpoints.push(*byte); }
                }).count()
            } else { row.chars().count() };
            out.columns = out.columns.max(width);
        }
        out
    }

    pub fn line_count(&self) -> usize { self.starts.len() }

    pub fn line<'a>(&self, text: &'a str, i: usize) -> Option<&'a str> {
        let end = self.starts.get(i + 1).map_or(text.len(), |next| next - 1);
        let row = text.get(*self.starts.get(i)?..end)?;
        Some(row.strip_suffix('\r').unwrap_or(row))
    }

    pub fn window<'a>(&self, i: usize, row: &'a str, start: usize, count: usize) -> &'a str {
        let offset = |col: usize| match self.checkpoints.get(&i) {
            None => col.min(row.len()),
            Some(index) => {
                let Some(&byte) = index.get(col / Self::STEP) else { return row.len() };
                row[byte..].char_indices().nth(col % Self::STEP).map_or(row.len(), |(n, _)| byte + n)
            }
        };
        &row[offset(start)..offset(start + count)]
    }
}

pub struct OpenFile {
    /// Local to this tab. Never changes the terminal or other editors.
    pub text_zoom: f32,
    pub path: PathBuf,
    pub text: String,
    /// The text as loaded or last saved.
    pub saved: String,
    /// Cached `text != saved` flag so per-frame `dirty()` checks stay O(1) on multi-MB files.
    pub dirty: bool,
    pub mtime: Option<SystemTime>,
    pub read_only: bool,
    pub truncated: bool,
    /// The file changed on disk while the buffer had unsaved edits.
    pub conflict: bool,
    /// Show the difference between the disk and the buffer.
    pub compare: bool,
    /// That difference, worked out when Compare is pressed (not on every frame).
    pub compare_diff: Option<String>,
    /// Line and column of the caret (1-based), for the editor's status line.
    pub caret: (usize, usize),
    /// The character index `caret` was worked out for.
    pub caret_index: Option<usize>,
    /// The buffer revision `caret` was worked out for.
    pub caret_rev: u64,
    /// Number of lines (for the width of the line numbers).
    pub lines: usize,
    /// Byte length of the longest line in `text` (used to switch minified/single-line files to
    /// the virtualized viewer before egui tessellates millions of glyphs into one GPU buffer).
    pub max_line_bytes: usize,
    /// Lines end with CR LF.
    pub crlf: bool,
    /// Not UTF-8: shown with replacement marks (and so read-only).
    pub lossy: bool,
    /// Bumped whenever `text` changes (search results follow it).
    pub rev: u64,
    pub goto_line: Option<usize>,
    /// Put the caret here (a char range, selected) on the next frame.
    pub select: Option<(usize, usize)>,
    /// Active non-empty text selection `(start_char, end_char)` tracked from the editor widget.
    pub selection: Option<(usize, usize)>,
    /// Where lines start, for the revision it was made for (language server positions).
    pub index: Option<(u64, tc_lsp::pos::LineIndex)>,
    /// Cached line byte ranges for the virtualized viewer, keyed by `rev`.
    pub virtual_lines: Option<(u64, std::sync::Arc<VirtualLines>)>,
    pub syntax: String,
    /// Syntax colours, kept per line so an edit colours only what it changed.
    pub highlight: Highlight,
    pub(crate) structure: crate::ui::structure::Structure,
    /// A document (PDF, Word, sheet, image…) shown instead of text.
    pub doc: Option<Box<crate::docview::DocView>>,
    /// Cell focus, history and the runtime belong to this open file only.
    pub(crate) notebook: Option<Box<crate::ui::reader::notebook::Session>>,
    /// Lines on disk that differ from the agent's start (or the last commit), marked beside
    /// the line numbers; and what they were worked out for (asked again when that changes).
    pub marks: Vec<tc_git::LineMark>,
    pub marks_key: Option<String>,
    /// VS Code-style preview tab: single-clicking another file replaces this tab unless pinned
    /// by double-clicking the tab, editing the buffer, or following a symbol with Ctrl/⌘-click.
    pub preview: bool,
}

impl OpenFile {
    pub fn dirty(&self) -> bool {
        self.dirty || self.text.len() != self.saved.len()
    }

    pub fn refresh_dirty(&mut self) {
        self.dirty = self.text != self.saved;
        if self.dirty {
            self.preview = false;
        }
    }

    pub fn name(&self) -> String {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// True when this file is too large or has lines too long for egui's non-virtualized
    /// `TextEdit` (which would otherwise allocate >256 MB GPU vertex buffers and panic wgpu).
    pub fn use_virtual_viewer(&self) -> bool {
        self.truncated || self.text.len() > MAX_TEXTEDIT_BYTES || self.max_line_bytes > MAX_HIGHLIGHT_LINE_LEN
    }
}

#[derive(Default)]
pub struct Editor {
    pub visible: bool,
    pub side: Option<PathBuf>,
    pub side_left: bool,
    pub cursors: Option<MultiEdit>,
    pub files: Vec<OpenFile>,
    pub active: usize,
    pub width: f32,
    /// Files closed lately, newest first (offered when nothing is open).
    pub recent: Vec<PathBuf>,
    /// The find bar (⌘F while the editor has the keyboard).
    pub find: Option<Find>,
    /// Give the text the keyboard on the next frame (after the find bar closed; doing it in
    /// the same frame would hand it that frame's Enter or Esc).
    pub refocus: bool,
}

/// Search in the open file. A query `:42` goes to line 42 instead.
#[derive(Default)]
pub struct Find {
    pub query: String,
    /// Letters must match in case too (Aa).
    pub case: bool,
    /// Put the keyboard in the field on the next frame.
    pub focus: bool,
    pub matches: Vec<Match>,
    pub current: Option<usize>,
    /// Query, file and text revision the matches were found for.
    key: Option<(String, PathBuf, u64, bool)>,
}

/// One occurrence: its line (0-based), its columns in that line and its characters in the
/// whole text (for the selection).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Match {
    pub line: usize,
    pub col: (usize, usize),
    pub chars: (usize, usize),
}

/// At most this many occurrences are found (and highlighted).
pub const MAX_MATCHES: usize = 10_000;

impl Find {
    /// Brings the matches up to date with the query and text; returns whether they changed.
    pub fn refresh(&mut self, file: &OpenFile) -> bool {
        self.refresh_with(file, |query, case| {
            if query.starts_with(':') { Vec::new() } else { find_all_case(&file.text, query, case) }
        })
    }

    /// The search field follows the active tab. Keep the cache key with the matches
    /// even when the tab searches decoded notebook cells instead of the file text.
    pub(crate) fn refresh_with(&mut self, file: &OpenFile, search: impl FnOnce(&str, bool) -> Vec<Match>) -> bool {
        if let Some((q, p, rev, case)) = self.key.as_ref()
            && q == &self.query
            && p == &file.path
            && *rev == file.rev
            && *case == self.case
        {
            return false;
        }
        self.matches = search(&self.query, self.case);
        self.current = None;
        self.key = Some((self.query.clone(), file.path.clone(), file.rev, self.case));
        true
    }

    /// The match after (or before) the current one, or after the caret when there is none.
    pub fn step(&mut self, forward: bool, caret: usize) -> Option<Match> {
        if self.matches.is_empty() {
            self.current = None;
            return None;
        }
        let n = self.matches.len();
        let i = match self.current {
            Some(c) if forward => (c + 1) % n,
            Some(c) => (c + n - 1) % n,
            None if forward => self.matches.iter().position(|m| m.chars.0 >= caret).unwrap_or(0),
            None => self.matches.iter().rposition(|m| m.chars.0 < caret).unwrap_or(n - 1),
        };
        self.current = Some(i);
        Some(self.matches[i])
    }

    /// The line a `:N` query asks for (0-based).
    pub fn goto_line(&self) -> Option<usize> {
        self.query.strip_prefix(':')?.trim().parse::<usize>().ok().map(|n| n.saturating_sub(1))
    }
}

/// Char ranges in a specific buffer revision. The original text remains the
/// sole source for undo, saves, LSP sync and the clipboard.
pub struct MultiEdit {
    pub path: PathBuf,
    pub rev: u64,
    pub ranges: Vec<(usize, usize)>,
}

impl MultiEdit {
    pub fn occurrences(file: &OpenFile) -> Option<Self> {
        if file.read_only || file.doc.is_some() || file.use_virtual_viewer() { return None; }
        let (a, b) = file.selection.or_else(|| crate::lsp::word_range(&file.text, file.caret_index?))?;
        let query = file.text.chars().skip(a).take(b.checked_sub(a)?).collect::<String>();
        if query.is_empty() || query.contains('\n') { return None; }
        let mut ranges = Vec::new();
        let (mut last, mut start) = (0, 0);
        let ident = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$');
        for (at, _) in file.text.match_indices(&query) {
            if file.selection.is_none() && (file.text[..at].chars().next_back().is_some_and(ident)
                || file.text[at + query.len()..].chars().next().is_some_and(ident)) { continue; }
            start += file.text[last..at].chars().count();
            last = at;
            ranges.push((start, start + (b - a)));
            if ranges.len() > 512 { return None; }
        }
        if !(2..=512).contains(&ranges.len()) { return None; }
        Some(Self { path: file.path.clone(), rev: file.rev, ranges })
    }

    /// A single forward pass, including when a pasted string has multibyte characters.
    pub fn replace(&mut self, text: &mut String, insert: &str, backspace: bool, delete: bool) -> bool {
        if insert.len().saturating_mul(self.ranges.len()) > MAX_TEXTEDIT_BYTES { return false; }
        let mut result = String::with_capacity(text.len());
        let mut chars = text.chars();
        let mut positions = Vec::with_capacity(self.ranges.len());
        let mut last = 0;
        let mut cursor = 0;
        let added = insert.chars().count();
        for &(mut a, mut b) in &self.ranges {
            if a == b {
                if backspace { a = a.saturating_sub(1); }
                if delete { b += 1; }
            }
            if a < last { return false; }
            result.extend(chars.by_ref().take(a - last));
            if b > a { chars.by_ref().nth(b - a - 1); }
            result.push_str(insert);
            cursor += a - last + added;
            positions.push((cursor, cursor));
            last = b;
        }
        result.extend(chars);
        if result.len() > MAX_TEXTEDIT_BYTES || max_line_len(&result) > MAX_HIGHLIGHT_LINE_LEN { return false; }
        *text = result;
        positions.dedup();
        self.ranges = positions;
        true
    }
}

/// Every occurrence of `query` in `text` (in case too when `case`), in order.
pub fn find_all_case(text: &str, query: &str, case: bool) -> Vec<Match> {
    let mut out = Vec::new();
    if query.is_empty() {
        return out;
    }
    let hay = text.as_bytes();
    let fold = |b: u8| if case { b } else { b.to_ascii_lowercase() };
    let needle: Vec<u8> = query.bytes().map(fold).collect();
    let (mut line, mut line_start_char, mut chars, mut at) = (0usize, 0usize, 0usize, 0usize);
    let mut i = 0;
    while i + needle.len() <= hay.len() && out.len() < MAX_MATCHES {
        if hay[i..i + needle.len()].iter().zip(&needle).all(|(a, b)| fold(*a) == *b)
            && text.is_char_boundary(i)
            && text.is_char_boundary(i + needle.len())
        {
            // Count characters and lines between the last position and this match.
            for c in text[at..i].chars() {
                chars += 1;
                if c == '\n' {
                    line += 1;
                    line_start_char = chars;
                }
            }
            let len = text[i..i + needle.len()].chars().count();
            let col = chars - line_start_char;
            out.push(Match {
                line,
                col: (col, col + len),
                chars: (chars, chars + len),
            });
            at = i;
            i += needle.len().max(1);
        } else {
            i += 1;
        }
    }
    out
}

/// How many closed files [`Editor::recent`] keeps.
const RECENT: usize = 6;

impl Editor {
    /// Selecting a tab already visible in the other half of a split transfers focus
    /// without replacing either document or moving it to the opposite side.
    pub fn select_file(&mut self, index: usize) {
        if index != self.active && self.side.as_ref() == Some(&self.files[index].path) {
            self.side = self.file_mut().filter(|f| f.doc.is_none()).map(|f| {
                f.preview = false;
                f.path.clone()
            });
            self.side_left = !self.side_left;
            self.cursors = None;
            self.find = None;
        }
        self.active = index;
    }

    /// Closes file `i` (the caller checks it has no unsaved edits).
    pub fn close(&mut self, i: usize) {
        if i >= self.files.len() {
            return;
        }
        let f = self.files.remove(i);
        if self.side.as_ref() == Some(&f.path) { self.side = None; }
        self.recent.retain(|p| *p != f.path);
        self.recent.insert(0, f.path);
        self.recent.truncate(RECENT);
        if self.active > i || self.active >= self.files.len() {
            self.active = self.active.saturating_sub(1);
        }
    }

    /// Recently closed files that are not open now.
    pub fn recent_closed(&self) -> impl Iterator<Item = &PathBuf> {
        self.recent.iter().filter(|p| !self.files.iter().any(|f| f.path == **p))
    }

    pub fn file(&self) -> Option<&OpenFile> {
        self.files.get(self.active)
    }

    pub fn file_mut(&mut self) -> Option<&mut OpenFile> {
        self.files.get_mut(self.active)
    }

    /// Inserts a newly loaded file into the editor, replacing any existing clean preview tab when
    /// `preview` is true (VS Code preview-tab behavior). Returns the active index.
    pub fn insert_opened(&mut self, mut file: OpenFile, preview: bool) -> usize {
        file.preview = preview;
        if preview
            && let Some(pi) = self.files.iter().position(|f| f.preview && !f.dirty())
        {
            self.files[pi] = file;
            self.active = pi;
            return pi;
        }
        self.files.push(file);
        self.active = self.files.len() - 1;
        self.active
    }
}

pub enum OpenError {
    Binary,
    Io(String),
}

fn mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// Whether `path` or its leading bytes look like a binary / non-text file.
pub fn is_binary_file(path: &Path, head: &[u8]) -> bool {
    if let Some(ext) = path.extension().and_then(|e| e.to_str())
        && BINARY_EXTENSIONS.iter().any(|b| b.eq_ignore_ascii_case(ext))
    {
        return true;
    }
    let sample = &head[..head.len().min(8192)];
    if sample.is_empty() {
        return false;
    }
    if sample.contains(&0) {
        return true;
    }
    // Control bytes outside whitespace/ESC (> 30% of leading sample) indicate raw binary data.
    let ctrl = sample
        .iter()
        .filter(|&&b| (b < 0x08) || (0x0E..=0x1A).contains(&b) || (0x1C..=0x1F).contains(&b))
        .count();
    ctrl * 10 > sample.len() * 3
}

/// Byte length of the longest line in `text`.
pub fn max_line_len(text: &str) -> usize {
    text.split('\n').map(str::len).max().unwrap_or(0)
}

/// Reads a file for the editor.
pub fn load(path: &Path) -> Result<OpenFile, OpenError> {
    let meta = std::fs::metadata(path).map_err(|e| OpenError::Io(e.to_string()))?;
    let limit = buffer_limit(path);
    let read_only = meta.len() > READ_ONLY_ABOVE || meta.permissions().readonly();
    let mut bytes = Vec::new();
    {
        use std::io::Read;
        let f = std::fs::File::open(path).map_err(|e| OpenError::Io(e.to_string()))?;
        f.take(limit as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| OpenError::Io(e.to_string()))?;
    }
    let truncated = bytes.len() > limit;
    bytes.truncate(limit);
    // Non-UTF-8 previews must never save a transcoded file over the original.
    let (text, lossy) = if let Some(text) = tc_doc::utf16_text(&bytes) {
        (text, true)
    } else {
        if is_binary_file(path, &bytes) { return Err(OpenError::Binary); }
        match String::from_utf8(bytes) {
            Ok(text) => (text, false),
            Err(e) if truncated && e.utf8_error().error_len().is_none() => {
                let end = e.utf8_error().valid_up_to();
                (String::from_utf8_lossy(&e.as_bytes()[..end]).into_owned(), false)
            }
            Err(e) => (String::from_utf8_lossy(e.as_bytes()).into_owned(), true),
        }
    };
    let (lines, max_line_bytes, crlf) = (count_lines(&text), max_line_len(&text), text.contains("\r\n"));
    let virtual_only = truncated || text.len() > MAX_TEXTEDIT_BYTES || max_line_bytes > MAX_HIGHLIGHT_LINE_LEN;
    Ok(OpenFile {
        text_zoom: 1.0,
        path: path.to_path_buf(),
        saved: text.clone(),
        text,
        dirty: false,
        mtime: Some(meta.modified().unwrap_or(SystemTime::UNIX_EPOCH)),
        read_only: read_only || truncated || lossy || (virtual_only && !is_notebook(path)),
        truncated,
        conflict: false,
        compare: false,
        compare_diff: None,
        caret: (1, 1),
        caret_index: None,
        caret_rev: 0,
        lines,
        max_line_bytes,
        crlf,
        lossy,
        rev: {
            use std::sync::atomic::{AtomicU64, Ordering};
            static NEXT: AtomicU64 = AtomicU64::new(1);
            NEXT.fetch_add(1 << 32, Ordering::Relaxed)
        },
        goto_line: None,
        select: None,
        selection: None,
        index: None,
        virtual_lines: None,
        syntax: syntax_for(path),
        notebook: None,
        highlight: Highlight::default(),
        structure: Default::default(),
        doc: None,
        marks: Vec::new(),
        marks_key: None,
        preview: false,
    })
}

impl OpenFile {
    /// A document shown by `DocView` (read in the background), not as text.
    pub fn document(path: PathBuf, ctx: &eframe::egui::Context) -> Self {
        let doc = crate::docview::DocView::open(path.clone(), ctx);
        Self::from_doc(path, doc)
    }

    /// An unsupported or binary file shown with an informative card (file type, size, Open in
    /// default app, Show in Finder) instead of crashing or only flashing a toast.
    pub fn unsupported_binary(path: PathBuf, ctx: &eframe::egui::Context) -> Self {
        let doc = crate::docview::DocView::unsupported_binary(path.clone(), ctx);
        Self::from_doc(path, doc)
    }

    fn from_doc(path: PathBuf, doc: crate::docview::DocView) -> Self {
        Self {
            text_zoom: 1.0,
            doc: Some(Box::new(doc)),
            notebook: None,
            mtime: mtime(&path),
            path,
            text: String::new(),
            saved: String::new(),
            dirty: false,
            read_only: true,
            truncated: false,
            conflict: false,
            compare: false,
            compare_diff: None,
            caret: (1, 1),
            caret_index: None,
            caret_rev: 0,
            lines: 0,
            max_line_bytes: 0,
            crlf: false,
            lossy: false,
            rev: 0,
            goto_line: None,
            select: None,
            selection: None,
            index: None,
            virtual_lines: None,
            syntax: String::new(),
            highlight: Highlight::default(),
            structure: Default::default(),
            marks: Vec::new(),
            marks_key: None,
            preview: false,
        }
    }
}

pub enum SaveError {
    /// The file changed on disk since it was loaded.
    ChangedOnDisk,
    Io(String),
}

/// Check by content even when the filesystem timestamp has not changed.
pub(crate) fn check_saved(file: &mut OpenFile) -> Result<(), SaveError> {
    // Bound the on-disk read: if the file grew far beyond `saved`, it changed on disk.
    let limit = file.saved.len().saturating_mul(2).saturating_add(4096) as u64;
    if std::fs::metadata(&file.path).is_ok_and(|m| m.len() > limit) {
        file.conflict = true;
        return Err(SaveError::ChangedOnDisk);
    }
    let disk = match std::fs::read(&file.path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            file.conflict = true;
            return Err(SaveError::ChangedOnDisk);
        }
        Err(e) => return Err(SaveError::Io(e.to_string())),
    };
    if !is_saved(file, &disk) {
        file.conflict = true;
        return Err(SaveError::ChangedOnDisk);
    }
    Ok(())
}

/// Saves the buffer, unless the file on disk changed since it was loaded (then nothing is
/// written: the user decides). Keeps the file's permissions.
pub fn save(file: &mut OpenFile, force: bool) -> Result<(), SaveError> {
    if file.read_only {
        return Err(SaveError::Io(crate::i18n::t("This file is read-only.").into()));
    }
    if !force {
        check_saved(file)?;
    }
    // A CRLF file stays one: lines typed here end with LF in the buffer.
    let data = if file.crlf { to_crlf(&file.text) } else { std::borrow::Cow::Borrowed(file.text.as_str()) };
    write_atomic(&file.path, data.as_bytes()).map_err(|e| SaveError::Io(e.to_string()))?;
    file.saved = file.text.clone();
    file.dirty = false;
    file.mtime = mtime(&file.path);
    file.conflict = false;
    file.compare = false;
    file.compare_diff = None;
    Ok(())
}

/// Called when the file may have changed on disk. A clean buffer follows the disk; a dirty one
/// is marked as in conflict. Returns whether anything changed.
pub fn on_disk_change(file: &mut OpenFile) -> bool {
    let now = mtime(&file.path);
    // An editable file is compared by content even when the time stamp is the same (a coarse
    // one gives an agent's write the stamp of the last load or save).
    let editable = file.doc.is_none() && !file.truncated && !file.read_only;
    if now == file.mtime && !editable {
        return false;
    }
    if let Some(doc) = file.doc.as_mut() {
        doc.reload = true;
        file.mtime = now;
        return true;
    }
    // Grown past what the editor edits (a log being written to): not read whole, on the UI
    // thread, at every change. Edits are kept (in conflict); else it shows as a big file opens.
    let grown = std::fs::metadata(&file.path).is_ok_and(|m| m.len() > buffer_limit(&file.path) as u64);
    if grown && file.dirty() {
        file.conflict = true;
        file.compare_diff = None;
        return true;
    }
    // A big file shows its first part only: read that part again, not the whole file.
    if file.truncated || file.read_only || grown {
        load_again(file);
        return true;
    }
    let Ok(disk) = std::fs::read_to_string(&file.path) else {
        return false;
    };
    if is_saved(file, disk.as_bytes()) {
        file.mtime = now;
        return false;
    }
    if file.dirty() {
        file.conflict = true;
        file.compare_diff = None;
    } else {
        file.lines = count_lines(&disk);
        file.max_line_bytes = max_line_len(&disk);
        file.rev += 1;
        file.crlf = disk.contains("\r\n");
        file.text = disk.clone();
        file.saved = disk;
        file.dirty = false;
        file.mtime = now;
    }
    true
}

/// The file as `load` reads it (a big one: its first part, read-only), in place of the buffer.
fn load_again(file: &mut OpenFile) {
    if let Ok(fresh) = load(&file.path) {
        file.lines = fresh.lines;
        file.max_line_bytes = fresh.max_line_bytes;
        file.crlf = fresh.crlf;
        file.lossy = fresh.lossy;
        file.rev += 1;
        file.text = fresh.text;
        file.saved = fresh.saved;
        file.dirty = false;
        file.truncated = fresh.truncated;
        file.read_only = fresh.read_only;
        file.mtime = fresh.mtime;
    }
}

/// Throws the edits away and takes the file from disk.
pub fn reload(file: &mut OpenFile) {
    if let Some(doc) = file.doc.as_mut() {
        doc.reload = true;
        file.mtime = mtime(&file.path);
        return;
    }
    if file.truncated || file.read_only || std::fs::metadata(&file.path).is_ok_and(|m| m.len() > buffer_limit(&file.path) as u64) {
        load_again(file);
    } else if let Ok(disk) = std::fs::read_to_string(&file.path) {
        file.lines = count_lines(&disk);
        file.max_line_bytes = max_line_len(&disk);
        file.rev += 1;
        file.crlf = disk.contains("\r\n");
        file.text = disk.clone();
        file.saved = disk;
        file.dirty = false;
        file.mtime = mtime(&file.path);
    }
    file.conflict = false;
    file.compare = false;
    file.compare_diff = None;
}

/// Whether `disk` is the text as loaded or last saved (a CRLF file's is written with CR LF on
/// every line, while lines typed since loading end with LF in `saved`).
fn is_saved(file: &OpenFile, disk: &[u8]) -> bool {
    disk == file.saved.as_bytes() || (file.crlf && disk == to_crlf(&file.saved).as_bytes())
}

/// `text` with every line ending in CR LF (a lone LF gets its CR).
pub fn to_crlf(text: &str) -> std::borrow::Cow<'_, str> {
    let b = text.as_bytes();
    if !(0..b.len()).any(|i| b[i] == b'\n' && (i == 0 || b[i - 1] != b'\r')) {
        return std::borrow::Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len() + text.len() / 16);
    let mut prev = '\0';
    for c in text.chars() {
        if c == '\n' && prev != '\r' {
            out.push('\r');
        }
        out.push(c);
        prev = c;
    }
    std::borrow::Cow::Owned(out)
}

/// Writes `data` to `path` through a temporary file beside it and a rename, so a reader (an
/// agent, a build) or a crash meets the old text or the new, never half of it. A symbolic link
/// stays one (the file it points at is written), a file keeps its permissions and a new one
/// gets the usual ones. Where no file can be made beside it, it is written in place.
pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let resolved;
    let path = if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        resolved = std::fs::canonicalize(path)?;
        resolved.as_path()
    } else {
        path
    };
    let perms = std::fs::metadata(path).ok().map(|m| m.permissions());
    // A rename would replace a file nobody may write.
    if perms.as_ref().is_some_and(|p| p.readonly()) {
        return Err(std::io::ErrorKind::PermissionDenied.into());
    }
    let dir = path.parent().unwrap_or(Path::new("."));
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = dir.join(format!(".{name}.{}-{n}.tc-tmp", std::process::id()));
    let Ok(mut f) = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp) else {
        return std::fs::write(path, data);
    };
    let result = (|| {
        f.write_all(data)?;
        drop(f);
        #[cfg(unix)]
        if let Some(p) = perms {
            std::fs::set_permissions(&tmp, p)?;
        }
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Lines in `text` (a text without a final newline still has its last line).
pub fn count_lines(text: &str) -> usize {
    text.bytes().filter(|b| *b == b'\n').count() + 1
}

/// The difference between the file on disk and the buffer, for Compare.
pub fn compare_diff(file: &OpenFile) -> String {
    use std::io::Read as _;
    let mut bytes = Vec::new();
    if let Ok(f) = std::fs::File::open(&file.path) {
        let _ = f.take(SHOW_AT_MOST as u64).read_to_end(&mut bytes);
    }
    let disk = String::from_utf8_lossy(&bytes);
    let text = if file.crlf { to_crlf(&file.text) } else { std::borrow::Cow::Borrowed(file.text.as_str()) };
    tc_agent::integrate::diff_lines(&disk, &text)
}

/// A readable name for the language of a file (shown in the editor's status line): its own
/// for the files whose colours borrow another language's (a .ts file is coloured as
/// JavaScript, but it is TypeScript).
pub fn language_for(path: &Path, syntax: &str) -> String {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let name = path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    let own = match ext.as_str() {
        "dart" => Some("Dart"),
        "kt" | "kts" => Some("Kotlin"),
        "vue" => Some("Vue"),
        "ts" | "mts" | "cts" => Some("TypeScript"),
        "tsx" => Some("TypeScript React"),
        "jsx" => Some("JavaScript React"),
        "toml" => Some("TOML"),
        "lock" if name == "cargo.lock" => Some("TOML"),
        "zsh" => Some("Zsh"),
        "fish" => Some("Fish"),
        "jsonc" => Some("JSON with Comments"),
        _ => None,
    };
    own.map(str::to_string).unwrap_or_else(|| language_name(syntax))
}

/// A readable name for a syntax.
pub fn language_name(syntax: &str) -> String {
    let h = highlighting();
    h.syntaxes
        .find_syntax_by_extension(syntax)
        .or_else(|| h.syntaxes.find_syntax_by_token(syntax))
        .map(|s| s.name.clone())
        .unwrap_or_else(|| crate::i18n::t("Plain Text").to_string())
}

/// The syntect syntax name for a file.
pub fn syntax_for(path: &Path) -> String {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    // Extensions the default syntax set lacks map to the closest one it has.
    match ext.as_str() {
        "ts" | "tsx" | "mts" | "cts" | "jsx" | "mjs" | "cjs" => "js".to_string(),
        "dart" | "kt" | "kts" => "java".to_string(),
        "vue" => "html".to_string(),
        "zsh" | "fish" => "sh".to_string(),
        "jsonc" | "ipynb" => "json".to_string(),
        "toml" | "lock" | "ini" | "cfg" | "conf" => "ini".to_string(),
        _ if name == "dockerfile" || name == "makefile" => name.clone(),
        _ => ext,
    }
}

struct Highlighting {
    syntaxes: SyntaxSet,
}

/// The syntaxes and themes, loaded when the editor first colours something and let go when it
/// has not been shown for a while (`release_highlighting`): the regexes syntect compiles while
/// colouring take tens of MB (about 25 MB for Markdown, 22 MB for Rust).
fn store() -> &'static std::sync::Mutex<Option<std::sync::Arc<Highlighting>>> {
    static H: OnceLock<std::sync::Mutex<Option<std::sync::Arc<Highlighting>>>> = OnceLock::new();
    H.get_or_init(|| std::sync::Mutex::new(None))
}

fn highlighting() -> std::sync::Arc<Highlighting> {
    let mut h = store().lock().unwrap_or_else(|e| e.into_inner());
    h.get_or_insert_with(|| {
        std::sync::Arc::new(Highlighting {
            syntaxes: SyntaxSet::load_defaults_newlines(),
        })
    })
    .clone()
}

/// Whether the syntaxes are loaded.
pub fn highlighting_loaded() -> bool {
    store().lock().map(|h| h.is_some()).unwrap_or(false)
}

/// Lets the syntaxes (and the regexes compiled from them) go; they load again when needed.
pub fn release_highlighting() {
    if let Ok(mut h) = store().lock() {
        *h = None;
    }
}

/// Syntax colours in TernaryCode's own palette (the ANSI colours of its terminal schemes):
/// keywords magenta, functions blue, types yellow, strings green, numbers orange, macros cyan,
/// comments faint.
fn theme(_h: &Highlighting, dark: bool) -> &'static Theme {
    static DARK: OnceLock<Theme> = OnceLock::new();
    static LIGHT: OnceLock<Theme> = OnceLock::new();
    let cell = if dark { &DARK } else { &LIGHT };
    cell.get_or_init(|| ternary_theme(dark))
}

fn ternary_theme(dark: bool) -> Theme {
    use std::str::FromStr;
    use syntect::highlighting::{Color as C, FontStyle, ScopeSelectors, StyleModifier, ThemeItem, ThemeSettings};
    let rgb = |v: u32| C { r: (v >> 16) as u8, g: (v >> 8) as u8, b: v as u8, a: 255 };
    let (text, kw, func, ty, string, num, com, mac) = if dark {
        (0xdcdee4, 0xc49bff, 0x7aa7ff, 0xebc06a, 0x7fd19a, 0xf0894a, 0x72737c, 0x62ccd8)
    } else {
        (0x1f2024, 0x6d3ac4, 0x1d58b8, 0x8c5105, 0x156f43, 0xa34506, 0x737580, 0x0d6d80)
    };
    let item = |scope: &str, color: u32, style: Option<FontStyle>| ThemeItem {
        scope: ScopeSelectors::from_str(scope).unwrap_or_default(),
        style: StyleModifier { foreground: Some(rgb(color)), background: None, font_style: style },
    };
    Theme {
        name: Some("TernaryCode".into()),
        author: None,
        settings: ThemeSettings { foreground: Some(rgb(text)), ..Default::default() },
        scopes: vec![
            item("comment, punctuation.definition.comment", com, Some(FontStyle::ITALIC)),
            item("string, punctuation.definition.string", string, None),
            item("constant.numeric, constant.language, constant.character", num, None),
            item("keyword, storage, keyword.operator.word", kw, None),
            item("entity.name.type, entity.name.struct, entity.name.enum, entity.name.class, entity.name.trait, support.type, support.class, storage.type.primitive", ty, None),
            item("entity.name.function, support.function, meta.function-call variable.function, variable.function", func, None),
            item("support.macro, entity.name.macro, variable.macro, meta.macro", mac, None),
            item("keyword.operator, punctuation", text, None),
        ],
    }
}

/// The colours of one line of code (coloured on its own, from the start state): for diffs.
/// Lines longer than [`MAX_HIGHLIGHT_LINE_LEN`] skip regex tokenization to avoid hangs.
/// Backed by a bounded thread-local cache so diff/virtual-viewer frames never re-run syntect
/// regexes or lock the global syntax set on unchanged lines.
pub fn line_colors(line: &str, syntax: &str, dark: bool, plain: Color32) -> Rc<[(Color32, String)]> {
    if line.len() > MAX_HIGHLIGHT_LINE_LEN {
        return Rc::from([(plain, line.to_string())]);
    }
    const LINE_CACHE_CAP: usize = 2048;
    type LineCacheEntry = (String, String, bool, Color32, Rc<[(Color32, String)]>);
    thread_local! {
        static LINE_CACHE: std::cell::RefCell<std::collections::HashMap<u64, LineCacheEntry>> =
            std::cell::RefCell::new(std::collections::HashMap::new());
    }
    let hash = {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        syntax.hash(&mut h);
        dark.hash(&mut h);
        plain.to_array().hash(&mut h);
        line.hash(&mut h);
        h.finish()
    };
    if let Some(hit) = LINE_CACHE.with_borrow(|c| {
        c.get(&hash)
            .filter(|(s, l, d, p, _)| s == syntax && l == line && *d == dark && *p == plain)
            .map(|(_, _, _, _, spans)| spans.clone())
    }) {
        return hit;
    }
    let h = highlighting();
    let Some(syntax_ref) = h.syntaxes.find_syntax_by_extension(syntax).or_else(|| h.syntaxes.find_syntax_by_token(syntax)) else {
        return Rc::from([(plain, line.to_string())]);
    };
    let mut hl = syntect::easy::HighlightLines::new(syntax_ref, theme(&h, dark));
    let spans: Rc<[_]> = match hl.highlight_line(line, &h.syntaxes) {
        Ok(ranges) => ranges
            .into_iter()
            .map(|(style, piece)| (Color32::from_rgb(style.foreground.r, style.foreground.g, style.foreground.b), piece.to_string()))
            .collect(),
        Err(_) => Rc::from([(plain, line.to_string())]),
    };
    LINE_CACHE.with_borrow_mut(|c| {
        if c.len() >= LINE_CACHE_CAP {
            c.clear();
        }
        c.insert(hash, (syntax.to_string(), line.to_string(), dark, plain, spans.clone()));
    });
    spans
}

/// The layout of `text` with syntax colours (plain above `HIGHLIGHT_AT_MOST`), coloured whole:
/// what [`cached_layout`] must give (the tests compare the two).
#[cfg(test)]
pub fn layout(text: &str, syntax: &str, dark: bool, font: FontId, plain: Color32) -> LayoutJob {
    let mut job = LayoutJob::default();
    let h = highlighting();
    let syntax_ref = (text.len() <= HIGHLIGHT_AT_MOST)
        .then(|| {
            h.syntaxes
                .find_syntax_by_extension(syntax)
                .or_else(|| h.syntaxes.find_syntax_by_token(syntax))
        })
        .flatten();
    let Some(syntax_ref) = syntax_ref else {
        job.append(text, 0.0, egui::TextFormat::simple(font, plain));
        return job;
    };
    let mut hl = syntect::easy::HighlightLines::new(syntax_ref, theme(&h, dark));
    for line in syntect::util::LinesWithEndings::from(text) {
        match hl.highlight_line(line, &h.syntaxes) {
            Ok(ranges) => {
                for (style, piece) in ranges {
                    let c = style.foreground;
                    job.append(
                        piece,
                        0.0,
                        egui::TextFormat::simple(font.clone(), Color32::from_rgb(c.r, c.g, c.b)),
                    );
                }
            }
            Err(_) => job.append(line, 0.0, egui::TextFormat::simple(font.clone(), plain)),
        }
    }
    job
}

/// Syntax colours of a file kept per line: an edit colours again only from the line it
/// changed until the parser is back in the state it had there (usually a line or two later),
/// not the whole file (a 20 KB Markdown file took about 170 ms on every key).
#[derive(Default)]
pub struct Highlight {
    /// What the lines were coloured for (syntax, theme, font size).
    key: Option<(String, bool, u32)>,
    lines: Vec<HlLine>,
    /// The parser's state after the last line.
    end: Option<HlState>,
    /// The layout of the text it was made for (its text is that text).
    job: Option<LayoutJob>,
    /// Cached shaped galley for `job` keyed by `(font_epoch, line_h_bits, ppp_bits)` so unchanged
    /// frames return an O(1) `Arc::clone` without cloning the `LayoutJob` or re-shaping the file.
    galley: Option<((u64, u32, u32), std::sync::Arc<egui::Galley>)>,
}

type HlState = (syntect::parsing::ParseState, syntect::highlighting::HighlightState);

/// Lines between two kept parser states (a state is a few hundred bytes to kilobytes; keeping
/// one per line cost megabytes on a long file, and colouring 16 lines again takes ~1 ms).
const CHECKPOINT: usize = 16;

struct HlLine {
    /// The line's text (hash and length), to tell whether it changed.
    hash: (u64, usize),
    /// The state the line starts in, kept on every `CHECKPOINT`th line.
    start: Option<HlState>,
    /// Colour and byte range of each piece of the line.
    spans: Vec<(Color32, usize, usize)>,
}

fn line_hash(line: &str) -> (u64, usize) {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    line.hash(&mut h);
    (h.finish(), line.len())
}

/// The layout of `text` with its syntax colours, coloured incrementally (`Highlight`).
pub fn cached_layout(
    cache: &mut Highlight,
    text: &str,
    syntax: &str,
    dark: bool,
    font: FontId,
    plain: Color32,
) -> LayoutJob {
    let same = cache.key.as_ref().is_some_and(|(s, d, f)| s == syntax && *d == dark && *f == font.size.to_bits());
    if !same {
        *cache = Highlight {
            key: Some((syntax.to_string(), dark, font.size.to_bits())),
            ..Default::default()
        };
    }
    // The text it was made for, compared (asked every frame: comparing is several times
    // quicker than hashing the whole file).
    if let Some(job) = cache.job.as_ref()
        && job.text == text
    {
        return job.clone();
    }
    let h = highlighting();
    let syntax_ref = (text.len() <= HIGHLIGHT_AT_MOST)
        .then(|| {
            h.syntaxes
                .find_syntax_by_extension(syntax)
                .or_else(|| h.syntaxes.find_syntax_by_token(syntax))
        })
        .flatten();
    let Some(syntax_ref) = syntax_ref else {
        let mut job = LayoutJob::default();
        job.append(text, 0.0, egui::TextFormat::simple(font, plain));
        cache.job = Some(job.clone());
        cache.galley = None;
        return job;
    };
    let highlighter = syntect::highlighting::Highlighter::new(theme(&h, dark));
    let lines: Vec<&str> = syntect::util::LinesWithEndings::from(text).collect();
    let hashes: Vec<(u64, usize)> = lines.iter().map(|l| line_hash(l)).collect();

    // Lines up to the first change keep their colours; colouring starts again from the last
    // kept state at or before it (or from the end, for text added after the last line).
    let mut old = std::mem::take(&mut cache.lines);
    let first = old.iter().zip(&hashes).take_while(|(o, n)| o.hash == **n).count();
    // Verify the unchanged suffix from the end so multi-hunk updates never skip re-highlighting
    // later changed lines when parser state converges between hunks.
    let suffix = old[first..]
        .iter()
        .rev()
        .zip(hashes[first..].iter().rev())
        .take_while(|(o, n)| o.hash == **n)
        .count();
    let reuse_from = lines.len().saturating_sub(suffix);
    let (resume, mut state) = if first > 0 && first == old.len() && cache.end.is_some() {
        (first, cache.end.clone().unwrap_or_else(|| initial(syntax_ref, &highlighter)))
    } else {
        old[..first.min(old.len())]
            .iter()
            .enumerate()
            .rev()
            .find_map(|(i, l)| l.start.clone().map(|s| (i, s)))
            .unwrap_or_else(|| (0, initial(syntax_ref, &highlighter)))
    };
    let tail = old.split_off(first.min(old.len()));
    old.truncate(resume);
    let mut out = old;
    let delta = lines.len() as isize - (first + tail.len()) as isize;
    let mut reused = false;
    let mut j = resume;
    while j < lines.len() {
        // Past all changed lines (inside the verified unchanged suffix), an old line with the
        // same starting state guarantees it and every line after it are unchanged.
        if j > first && j >= reuse_from {
            let k = j as isize - delta - first as isize;
            if k >= 0
                && let Some(cand) = tail.get(k as usize)
                && cand.hash == hashes[j]
                && cand.start.as_ref() == Some(&state)
            {
                out.extend(tail.into_iter().skip(k as usize));
                reused = true;
                break;
            }
        }
        let start = (j % CHECKPOINT == 0).then(|| state.clone());
        let line = lines[j];
        let spans = if line.len() > MAX_HIGHLIGHT_LINE_LEN {
            vec![(plain, 0, line.len())]
        } else {
            match state.0.parse_line(line, &h.syntaxes) {
                Ok(ops) => syntect::highlighting::RangedHighlightIterator::new(&mut state.1, &ops, line, &highlighter)
                    .map(|(style, _, r)| {
                        let c = style.foreground;
                        (Color32::from_rgb(c.r, c.g, c.b), r.start, r.end)
                    })
                    .collect(),
                Err(_) => vec![(plain, 0, line.len())],
            }
        };
        out.push(HlLine { hash: hashes[j], start, spans });
        j += 1;
    }
    if !reused {
        cache.end = Some(state);
    }
    cache.lines = out;

    let mut job = LayoutJob::default();
    for (line, hl) in lines.iter().zip(&cache.lines) {
        for &(color, a, b) in &hl.spans {
            if let Some(piece) = line.get(a..b) {
                job.append(piece, 0.0, egui::TextFormat::simple(font.clone(), color));
            }
        }
    }
    cache.job = Some(job.clone());
    cache.galley = None;
    job
}

/// Shaped [`egui::Galley`] for `text` with syntax colours and fixed `line_h`, returning a cached
/// `Arc<Galley>` in O(1) whenever text, syntax, theme, font size, line height, and DPI scale are
/// unchanged (avoiding both `LayoutJob::clone()` and full-file text shaping every frame).
#[allow(clippy::too_many_arguments)]
pub fn cached_galley(
    ui: &egui::Ui,
    cache: &mut Highlight,
    text: &str,
    syntax: &str,
    dark: bool,
    font: FontId,
    plain: Color32,
    line_h: f32,
) -> std::sync::Arc<egui::Galley> {
    let ppp = ui.ctx().pixels_per_point();
    let gkey = (tc_term::fonts::epoch(), line_h.to_bits(), ppp.to_bits());
    let same_key = cache
        .key
        .as_ref()
        .is_some_and(|(s, d, f)| s == syntax && *d == dark && *f == font.size.to_bits());
    if same_key
        && cache.job.as_ref().is_some_and(|j| j.text == text)
        && let Some((k, g)) = &cache.galley
        && *k == gkey
    {
        return std::sync::Arc::clone(g);
    }
    let mut job = cached_layout(cache, text, syntax, dark, font, plain);
    // No wrapping: one row per line, so the line numbers line up.
    job.wrap.max_width = f32::INFINITY;
    for section in &mut job.sections {
        section.format.line_height = Some(line_h);
        section.format.valign = egui::Align::Center;
    }
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    cache.galley = Some((gkey, std::sync::Arc::clone(&galley)));
    galley
}

fn initial(syntax: &syntect::parsing::SyntaxReference, highlighter: &syntect::highlighting::Highlighter) -> HlState {
    (
        syntect::parsing::ParseState::new(syntax),
        syntect::highlighting::HighlightState::new(highlighter, syntect::parsing::ScopeStack::new()),
    )
}

/// Files of a project for the quick-open list: `git ls-files` (tracked and untracked, without
/// ignored ones) when it is a repository, else a bounded walk that skips build folders.
pub fn project_files(root: &Path, limit: usize) -> Vec<PathBuf> {
    let git = crate::platform::command("git")
        .arg("-C")
        .arg(root)
        .args(["ls-files", "-z", "--cached", "--others", "--exclude-standard"])
        .env("GIT_OPTIONAL_LOCKS", "0")
        .output();
    if let Ok(out) = git
        && out.status.success()
    {
        return out
            .stdout
            .split(|b| *b == 0)
            .filter(|s| !s.is_empty())
            .take(limit)
            .map(|s| PathBuf::from(String::from_utf8_lossy(s).into_owned()))
            .collect();
    }
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || matches!(name.as_str(), "target" | "node_modules" | "dist" | "build") {
                continue;
            }
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                stack.push(p);
            } else if ft.is_file() && let Ok(rel) = p.strip_prefix(root) {
                out.push(rel.to_path_buf());
                if out.len() >= limit {
                    return out;
                }
            }
        }
    }
    out
}

/// A `path[:line[:col]]` reference found in terminal output, resolved against `cwd`.
pub fn parse_location(word: &str, cwd: &Path) -> Option<(PathBuf, Option<usize>)> {
    let word = word
        .trim_matches(|c: char| matches!(c, '(' | ')' | '[' | ']' | '"' | '\'' | ',' | '`' | '<' | '>'))
        .trim_end_matches(['.', ':']);
    // Windows: the drive's colon (`C:\src\main.rs:12`) belongs to the path.
    let b = word.as_bytes();
    let drive = if cfg!(windows) && b.len() > 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/') {
        2
    } else {
        0
    };
    let mut parts = word[drive..].splitn(3, ':');
    let path = format!("{}{}", &word[..drive], parts.next()?);
    let line = parts.next().and_then(|l| l.parse::<usize>().ok());
    if path.is_empty() {
        return None;
    }
    let p = crate::paths::expand_tilde(&path);
    let full = if p.is_absolute() { p } else { cwd.join(p) };
    full.is_file().then_some((full, line))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multi_edit_tracks_unicode_and_keeps_longer_identifiers() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("test.rs");
        std::fs::write(&path, "foo + foo + food").unwrap();
        let mut f = load(&path).ok().unwrap();
        f.caret_index = Some(1);
        let mut edits = MultiEdit::occurrences(&f).unwrap();
        assert!(edits.replace(&mut f.text, "\u{03bb}", false, false));
        assert!(edits.replace(&mut f.text, "x", false, false));
        assert_eq!(f.text, "\u{03bb}x + \u{03bb}x + food");
        assert!(edits.replace(&mut f.text, "", true, false));
        assert_eq!(f.text, "\u{03bb} + \u{03bb} + food");
    }

    #[test]
    fn edits_survive_outside_changes_and_saves_never_clobber() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.rs");
        std::fs::write(&path, "fn main() {}\n").unwrap();
        let mut f = load(&path).ok().unwrap();
        assert!(!f.dirty());
        // A clean buffer follows the disk.
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&path, "fn main() { agent(); }\n").unwrap();
        assert!(on_disk_change(&mut f));
        assert_eq!(f.text, "fn main() { agent(); }\n");
        assert!(!f.conflict);
        // A dirty buffer is never overwritten: it is marked, and saving refuses.
        f.text.push_str("// mine\n");
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&path, "fn main() { agent2(); }\n").unwrap();
        assert!(on_disk_change(&mut f));
        assert!(f.conflict);
        assert!(f.text.ends_with("// mine\n"));
        assert!(matches!(save(&mut f, false), Err(SaveError::ChangedOnDisk)));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "fn main() { agent2(); }\n");
        // The user chooses: keep mine.
        assert!(save(&mut f, true).is_ok());
        assert!(std::fs::read_to_string(&path).unwrap().ends_with("// mine\n"));
        assert!(!f.conflict && !f.dirty());
    }

    /// A file open in the editor that grows big on disk (a log being written): it shows as a
    /// big file does (its first part, read-only), and edits made meanwhile are kept.
    #[test]
    fn a_file_grown_big_on_disk_is_not_read_whole() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("run.log");
        std::fs::write(&path, "start\n").unwrap();
        let mut f = load(&path).ok().unwrap();
        let big = "x".repeat(SHOW_AT_MOST + 10);
        std::fs::write(&path, &big).unwrap();
        assert!(on_disk_change(&mut f));
        assert!(f.truncated && f.read_only);
        assert_eq!(f.text.len(), SHOW_AT_MOST);
        // Edited before it grew: kept, in conflict.
        std::fs::write(&path, "start\n").unwrap();
        let mut g = load(&path).ok().unwrap();
        g.text.push_str("mine\n");
        std::fs::write(&path, &big).unwrap();
        assert!(on_disk_change(&mut g));
        assert!(g.conflict && g.text.ends_with("mine\n"));
        // Reloaded: its first part.
        reload(&mut g);
        assert!(g.truncated && !g.conflict && g.text.len() == SHOW_AT_MOST);
    }

    #[test]
    fn a_change_in_the_same_tick_is_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.rs");
        std::fs::write(&path, "one\n").unwrap();
        let mut f = load(&path).ok().unwrap();
        let stamp = std::fs::metadata(&path).unwrap().modified().unwrap();
        // An agent writes, and the time stamp reads as before (coarse file system clock).
        std::fs::write(&path, "agent\n").unwrap();
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(stamp).unwrap();
        // The watcher's event: the buffer had no edits, so it follows.
        assert!(on_disk_change(&mut f));
        assert_eq!(f.text, "agent\n");
        // Another write in the same tick, not seen yet, while there are edits: saving refuses.
        std::fs::write(&path, "agent 2\n").unwrap();
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(stamp).unwrap();
        f.text = "mine\n".into();
        assert!(matches!(save(&mut f, false), Err(SaveError::ChangedOnDisk)));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "agent 2\n");
    }

    #[test]
    fn saving_keeps_permissions_and_links_and_leaves_no_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("run.sh");
        std::fs::write(&real, "echo 1\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o755)).unwrap();
            let link = dir.path().join("link.sh");
            std::os::unix::fs::symlink(&real, &link).unwrap();
            let mut f = load(&link).ok().unwrap();
            f.text = "echo 2\n".into();
            assert!(save(&mut f, false).is_ok());
            assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
            assert_eq!(std::fs::read_to_string(&real).unwrap(), "echo 2\n");
            assert_eq!(std::fs::metadata(&real).unwrap().permissions().mode() & 0o777, 0o755);
            // A new file gets what any new file gets here (not private).
            let plain = dir.path().join("plain");
            std::fs::write(&plain, "").unwrap();
            let new = dir.path().join("new.txt");
            write_atomic(&new, b"x").unwrap();
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&new), mode(&plain));
            // A file nobody may write is not replaced by the rename.
            std::fs::set_permissions(&plain, std::fs::Permissions::from_mode(0o444)).unwrap();
            assert!(write_atomic(&plain, b"x").is_err());
            assert_eq!(std::fs::read(&plain).unwrap(), b"");
        }
        let mut f = load(&real).ok().unwrap();
        f.text = "echo 3\n".into();
        assert!(save(&mut f, false).is_ok());
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "echo 3\n");
        let names: Vec<String> = std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert!(!names.iter().any(|n| n.ends_with(".tc-tmp")), "{names:?}");
    }

    #[test]
    fn crlf_files_stay_crlf() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        std::fs::write(&path, "a\r\nb\r\n").unwrap();
        let mut f = load(&path).ok().unwrap();
        assert!(f.crlf);
        // A line typed here ends with LF; on disk every line ends with CR LF.
        f.text.push_str("c\n");
        assert!(save(&mut f, false).is_ok());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "a\r\nb\r\nc\r\n");
        assert!(!f.dirty());
        // What was written is what was saved: no conflict the next time.
        f.text.push('d');
        assert!(save(&mut f, false).is_ok());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "a\r\nb\r\nc\r\nd");
        // Converted to LF outside: the buffer follows, and so does its line ending.
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&path, "a\nb\n").unwrap();
        assert!(on_disk_change(&mut f));
        assert!(!f.crlf);
        std::fs::write(&path, "x\r\n").unwrap();
        reload(&mut f);
        assert!(f.crlf);
        assert_eq!(to_crlf("a\nb\r\nc"), "a\r\nb\r\nc");
        assert!(matches!(to_crlf("a\r\n"), std::borrow::Cow::Borrowed(_)));
    }

    #[test]
    fn find_ignores_case_and_steps_around_the_caret() {
        let text = "fn Main() {}\nlet main = 1; // é main\n";
        let m = find_all_case(text, "MAIN", false);
        assert_eq!(m.len(), 3);
        assert_eq!(m[0], Match { line: 0, col: (3, 7), chars: (3, 7) });
        assert_eq!(m[1].line, 1);
        assert_eq!(m[1].col, (4, 8));
        // After the multi-byte é, columns still count characters.
        assert_eq!(m[2].col, (19, 23));
        assert_eq!(&text.chars().skip(m[2].chars.0).take(4).collect::<String>(), "main");
        let mut f = Find { query: "main".into(), matches: m, ..Default::default() };
        // From a caret in line 1: the next is the second match, then around.
        assert_eq!(f.step(true, 14).map(|m| m.line), Some(1));
        assert_eq!(f.current, Some(1));
        assert_eq!(f.step(true, 0).map(|m| m.col.0), Some(19));
        assert_eq!(f.step(true, 0).map(|m| m.col.0), Some(3));
        assert_eq!(f.step(false, 0).map(|m| m.col.0), Some(19));
        assert!(find_all_case("abc", "", false).is_empty());
        let g = Find { query: ":42".into(), ..Default::default() };
        assert_eq!(g.goto_line(), Some(41));
    }

    #[test]
    fn closing_remembers_recent_files_and_keeps_the_active_one() {
        let dir = tempfile::tempdir().unwrap();
        let mut e = Editor::default();
        for n in ["a", "b", "c"] {
            let p = dir.path().join(n);
            std::fs::write(&p, n).unwrap();
            e.files.push(load(&p).ok().unwrap());
        }
        e.active = 2;
        e.close(0);
        assert_eq!(e.active, 1);
        assert_eq!(e.file().unwrap().name(), "c");
        e.close(1);
        assert_eq!(e.active, 0);
        assert_eq!(e.recent, [dir.path().join("c"), dir.path().join("a")]);
    }

    #[test]
    fn binary_large_and_locations() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("x.bin");
        std::fs::write(&bin, [0u8, 1, 2, 3]).unwrap();
        assert!(matches!(load(&bin), Err(OpenError::Binary)));
        let src = dir.path().join("src");
        std::fs::create_dir(&src).unwrap();
        std::fs::write(src.join("main.rs"), "x").unwrap();
        assert_eq!(
            parse_location("src/main.rs:42:7", dir.path()),
            Some((src.join("main.rs"), Some(42)))
        );
        assert_eq!(
            parse_location("(src/main.rs)", dir.path()),
            Some((src.join("main.rs"), None))
        );
        assert!(parse_location("nope.rs:1", dir.path()).is_none());
        // Windows: a drive is not a line number.
        #[cfg(windows)]
        {
            let abs = format!("{}:3", src.join("main.rs").display());
            assert_eq!(parse_location(&abs, Path::new(r"C:\")), Some((src.join("main.rs"), Some(3))));
        }
        assert_eq!(syntax_for(Path::new("a.tsx")), "js");
        assert_eq!(syntax_for(Path::new("Cargo.toml")), "ini");
    }

    #[test]
    fn highlighting_colours_rust() {
        let job = layout("fn main() { let x = 1; }\n", "rs", true, FontId::monospace(12.0), Color32::WHITE);
        let colors: std::collections::HashSet<_> = job.sections.iter().map(|s| s.format.color).collect();
        assert!(colors.len() > 2, "{colors:?}");
    }

    #[test]
    fn virtual_windows_keep_crlf_and_unicode_offsets_across_chunks() {
        let line = "a\u{1f680}".repeat(6200);
        let text = format!("one\r\n{line}\r\n");
        let view = VirtualLines::new(&text);
        assert_eq!(view.line_count(), 3);
        assert_eq!(view.columns, 12400);
        assert_eq!(view.line(&text, 0), Some("one"));
        assert_eq!(view.line(&text, 2), Some(""));
        assert_eq!(view.window(1, view.line(&text, 1).unwrap(), 8191, 3), "\u{1f680}a\u{1f680}");
        assert_eq!(view.window(1, &line, 12399, 300), "\u{1f680}");
    }

    #[test]
    fn utf16_code_is_readable_but_cannot_be_overwritten_as_utf8() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("build.ps1");
        let code = "Write-Output 'hello'\r\n";
        let bytes: Vec<u8> = std::iter::once(0xfeff).chain(code.encode_utf16()).flat_map(u16::to_le_bytes).collect();
        std::fs::write(&path, &bytes).unwrap();
        let file = load(&path).ok().unwrap();
        assert!(file.read_only && file.crlf);
        assert_eq!(file.text, code);
    }

    #[test]
    fn binary_detection_and_long_line_virtual_viewer_guards() {
        // Known binary extensions are refused even without leading NUL bytes.
        assert!(is_binary_file(Path::new("firmware.bin"), b"plain header"));
        assert!(is_binary_file(Path::new("archive.zip"), b"PK\x03\x04"));
        assert!(is_binary_file(Path::new("movie.mp4"), b"ftypisom"));
        // Normal UTF-8 HTML / Rust is NOT binary.
        assert!(!is_binary_file(Path::new("index.html"), b"<!DOCTYPE html><html><body>hi</body></html>"));
        // Raw control bytes without a known extension are detected as binary.
        assert!(is_binary_file(Path::new("blob"), &[1, 2, 3, 4, 5, 6, 7, 14, 15, 16]));
        // Single-line minified HTML > MAX_HIGHLIGHT_LINE_LEN triggers virtual viewer and skips slow regexes.
        let dir = tempfile::tempdir().unwrap();
        let html = dir.path().join("flow.html");
        let big_line = format!("<html><body><div data-x=\"{}\"></div></body></html>", "A".repeat(20_000));
        std::fs::write(&html, &big_line).unwrap();
        let f = load(&html).ok().unwrap();
        assert!(f.use_virtual_viewer());
        assert!(f.read_only);
        assert!(f.max_line_bytes > MAX_HIGHLIGHT_LINE_LEN);
        // Syntax highlighting a huge line returns immediately as plain text without hanging.
        let mut cache = Highlight::default();
        let job = cached_layout(&mut cache, &f.text, "html", true, FontId::monospace(12.0), Color32::WHITE);
        assert_eq!(job.text.len(), f.text.len());
        let lc = line_colors(&f.text, "html", true, Color32::WHITE);
        assert_eq!(lc.len(), 1);
    }
}


#[cfg(test)]
mod bench_highlight {
    /// `TC_BENCH_FILE=path cargo test --lib bench_highlight -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn time_highlighting_a_file() {
        let Ok(path) = std::env::var("TC_BENCH_FILE") else { return };
        let text = std::fs::read_to_string(&path).unwrap();
        let ext = std::path::Path::new(&path).extension().unwrap().to_string_lossy().to_string();
        let font = eframe::egui::FontId::monospace(13.0);
        let rss = || tc_agent::proc::own_resident_bytes().unwrap_or(0) as f64 / 1048576.0;
        eprintln!("BENCH rss start: {:.1} MB", rss());
        let _ = super::highlighting();
        eprintln!("BENCH rss syntax set loaded: {:.1} MB", rss());
        let _ = super::layout(&text, &ext, true, font.clone(), eframe::egui::Color32::WHITE);
        let t = std::time::Instant::now();
        for _ in 0..5 {
            let _ = super::layout(&text, &ext, true, font.clone(), eframe::egui::Color32::WHITE);
        }
        eprintln!("BENCH layout {} bytes: {:?} per call", text.len(), t.elapsed() / 5);
        let mb = || tc_agent::proc::own_resident_bytes().unwrap_or(0) as f64 / 1048576.0;
        eprintln!("BENCH rss after highlighting: {:.1} MB", mb());
        // Typing in the middle: one char at a time, incremental.
        let mut cache = super::Highlight::default();
        let mut text = text;
        let _ = super::cached_layout(&mut cache, &text, &ext, true, font.clone(), eframe::egui::Color32::WHITE);
        let at = text.len() / 2;
        let at = (0..=at).rev().find(|i| text.is_char_boundary(*i)).unwrap();
        let t = std::time::Instant::now();
        for i in 0..20 {
            text.insert(at + i, 'x');
            let _ = super::cached_layout(&mut cache, &text, &ext, true, font.clone(), eframe::egui::Color32::WHITE);
        }
        eprintln!("BENCH incremental: {:?} per key", t.elapsed() / 20);
        // The result is the same as colouring from scratch.
        let full = super::layout(&text, &ext, true, font.clone(), eframe::egui::Color32::WHITE);
        let inc = super::cached_layout(&mut cache, &text, &ext, true, font.clone(), eframe::egui::Color32::WHITE);
        assert_eq!(full.text, inc.text);
        let colors = |j: &eframe::egui::text::LayoutJob| j.sections.iter().map(|s| (s.byte_range.clone(), s.format.color)).collect::<Vec<_>>();
        assert_eq!(colors(&full), colors(&inc));
    }
}

#[cfg(test)]
mod incremental_highlight {
    use eframe::egui::{Color32, FontId, text::LayoutJob};

    fn colors(j: &LayoutJob) -> Vec<(String, Color32)> {
        j.sections.iter().map(|s| (format!("{:?}", s.byte_range), s.format.color)).collect()
    }

    #[test]
    fn edits_colour_the_same_as_colouring_from_scratch() {
        let font = FontId::monospace(13.0);
        let mut text: String = (0..200).map(|i| format!("fn f{i}() -> i32 {{ let s = \"x{i}\"; {i} }}\n")).collect();
        let mut cache = super::Highlight::default();
        let check = |text: &str, cache: &mut super::Highlight| {
            let inc = super::cached_layout(cache, text, "rs", true, font.clone(), Color32::WHITE);
            let full = super::layout(text, "rs", true, font.clone(), Color32::WHITE);
            assert_eq!(inc.text, full.text);
            assert_eq!(colors(&inc), colors(&full));
        };
        check(&text, &mut cache);
        // A char typed in the middle.
        let mid = text.len() / 2;
        text.insert(mid, 'z');
        check(&text, &mut cache);
        // A block comment opened: everything after it changes colour.
        text.insert_str(text.find("fn f50").unwrap(), "/* ");
        check(&text, &mut cache);
        // And closed again further down.
        text.insert_str(text.find("fn f60").unwrap(), "*/ ");
        check(&text, &mut cache);
        // Lines removed and added.
        let a = text.find("fn f10").unwrap();
        let b = text.find("fn f20").unwrap();
        text.replace_range(a..b, "");
        check(&text, &mut cache);
        text.insert_str(0, "// new first line\n// and another\n");
        check(&text, &mut cache);
        // Text appended at the end, then all of it removed.
        text.push_str("fn last() {}");
        check(&text, &mut cache);
        // Multi-hunk change in one update (e.g. git checkout / LSP format / agent edit):
        // changing lines near top AND near bottom simultaneously must re-highlight the second hunk
        // even though parser state converges in the unchanged middle section.
        let mut multi: String = (0..120).map(|i| format!("fn m{i}() -> i32 {{ let v = {i}; v }}\n")).collect();
        check(&multi, &mut cache);
        let h1 = multi.find("fn m5").unwrap();
        multi.replace_range(h1..h1 + 5, "fn a5");
        let h2 = multi.find("fn m90").unwrap();
        multi.replace_range(h2..h2 + 6, "/* c */ fn m90");
        check(&multi, &mut cache);

        text.clear();
        check(&text, &mut cache);
    }

    #[test]
    fn save_propagates_read_io_error_instead_of_silently_overwriting() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("target.rs");
        std::fs::write(&path, "fn main() {}\n").unwrap();
        let mut f = super::load(&path).ok().unwrap();
        f.text = "fn main() { 1 }\n".into();
        // Replace file with a directory so fs::read fails with EISDIR (non-NotFound).
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(matches!(super::save(&mut f, false), Err(super::SaveError::Io(_))));
    }

    #[test]
    fn extracts_editor_selection_and_formats_ask_agent_prompt() {
        let src = "fn alpha() {\n    let msg = \"héllo\";\n    println!(\"{msg}\");\n}\n";
        let start = src[..src.find("let").unwrap()].chars().count();
        let end = src.find(");").map(|b| src[..b + 2].chars().count()).unwrap();
        let (l0, l1, code) = super::extract_selection(src, (start, end)).unwrap();
        assert_eq!((l0, l1), (2, 3));
        assert!(code.contains("héllo"));
        assert!(code.contains("println!"));

        let prompt = super::format_editor_selection_prompt("src/lib.rs", l0, l1, "rs", &code, "Check UTF-8 safety");
        assert!(prompt.starts_with("In `src/lib.rs` (L2-L3):\n```rs\n"));
        assert!(prompt.contains("Check UTF-8 safety"));
    }

    #[test]
    fn selecting_a_split_tab_keeps_both_files_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let mut ed = super::Editor::default();
        for name in ["a.rs", "b.rs"] {
            let path = dir.path().join(name);
            std::fs::write(&path, name).unwrap();
            ed.insert_opened(super::load(&path).ok().unwrap(), false);
        }
        ed.side = Some(ed.files[0].path.clone());
        ed.select_file(0);
        assert_eq!(ed.active, 0);
        assert_eq!(ed.side.as_ref(), Some(&ed.files[1].path));
        assert!(ed.side_left);
        ed.select_file(1);
        assert_eq!(ed.side.as_ref(), Some(&ed.files[0].path));
        assert!(!ed.side_left);
    }

    #[test]
    fn preview_tab_replaces_clean_preview_until_pinned() {
        use super::Editor;

        let dir = tempfile::tempdir().unwrap();
        let make = |name: &str, body: &str| {
            let p = dir.path().join(name);
            std::fs::write(&p, body).unwrap();
            let f = super::load(&p).ok().unwrap();
            assert!(!f.preview);
            (p, f)
        };

        let mut ed = Editor::default();
        let (_pa, fa) = make("a.rs", "fn a() {}");
        let (_pb, fb) = make("b.rs", "fn b() {}");
        let (pc, fc) = make("c.rs", "fn c() {}");
        let (pd, fd) = make("d.rs", "fn d() {}");
        let (pe, fe) = make("e.rs", "fn e() {}");

        // 1. Open pinned file A, then preview file B -> [A(pinned), B(preview)].
        ed.insert_opened(fa, false);
        ed.insert_opened(fb, true);
        assert_eq!(ed.files.len(), 2);
        assert!(!ed.files[0].preview);
        assert!(ed.files[1].preview);
        assert_eq!(ed.active, 1);

        // 2. Single-clicking file C replaces clean preview tab B in-place -> [A(pinned), C(preview)].
        ed.insert_opened(fc, true);
        assert_eq!(ed.files.len(), 2);
        assert_eq!(ed.files[1].path, pc);
        assert!(ed.files[1].preview);
        assert_eq!(ed.active, 1);

        // 3. Editing C pins it automatically via refresh_dirty -> next preview D opens beside it.
        ed.files[1].text.push_str("\n// edited");
        ed.files[1].refresh_dirty();
        assert!(ed.files[1].dirty());
        assert!(!ed.files[1].preview);

        ed.insert_opened(fd, true);
        assert_eq!(ed.files.len(), 3);
        assert_eq!(ed.files[1].path, pc);
        assert_eq!(ed.files[2].path, pd);
        assert!(ed.files[2].preview);
        assert_eq!(ed.active, 2);

        // 4. Pinning D keeps it open when previewing E -> [A, C, D(pinned), E(preview)].
        ed.files[2].preview = false;
        ed.insert_opened(fe, true);
        assert_eq!(ed.files.len(), 4);
        assert_eq!(ed.files[2].path, pd);
        assert_eq!(ed.files[3].path, pe);
        assert!(ed.files[3].preview);
    }
}

/// Extracts `(start_line_1based, end_line_1based, snippet)` for a sorted char range `(lo, hi)`
/// inside `text`, capped cleanly at 12 KB.
pub fn extract_selection(text: &str, range: (usize, usize)) -> Option<(usize, usize, String)> {
    let (lo, hi) = (range.0.min(range.1), range.0.max(range.1));
    if lo >= hi {
        return None;
    }
    let mut start_byte = None;
    let mut end_byte = text.len();
    let mut start_line = 1usize;
    let mut end_line = 1usize;
    let mut line = 1usize;
    for (ci, (bi, ch)) in text.char_indices().enumerate() {
        if ci == lo {
            start_byte = Some(bi);
            start_line = line;
        }
        if ci == hi {
            end_byte = bi;
            end_line = if bi > 0 && text.as_bytes()[bi - 1] == b'\n' {
                line.saturating_sub(1).max(start_line)
            } else {
                line
            };
            break;
        }
        if ch == '\n' {
            line += 1;
        }
    }
    let sb = start_byte?;
    if sb >= end_byte {
        return None;
    }
    if end_byte == text.len() {
        end_line = if end_byte > sb && text.as_bytes()[end_byte - 1] == b'\n' {
            line.saturating_sub(1).max(start_line)
        } else {
            line
        };
    }
    let slice = text.get(sb..end_byte)?;
    if slice.trim().is_empty() {
        return None;
    }
    const MAX_BYTES: usize = 12_000;
    let clipped = if slice.len() > MAX_BYTES {
        let mut cut = MAX_BYTES;
        while cut > 0 && !slice.is_char_boundary(cut) {
            cut -= 1;
        }
        format!("{}…", &slice[..cut])
    } else {
        slice.to_string()
    };
    Some((start_line, end_line.max(start_line), clipped))
}

/// Extracts a single 1-based line from `text` (fallback when asking about caret line without selection).
pub fn extract_line(text: &str, line_1based: usize) -> Option<(usize, usize, String)> {
    let ln = line_1based.max(1);
    let line = text.lines().nth(ln - 1)?;
    if line.trim().is_empty() {
        return None;
    }
    Some((ln, ln, line.to_string()))
}

/// Formats an editor code selection + user question into a clean prompt for the active AI agent.
pub fn format_editor_selection_prompt(
    rel_path: &str,
    start_line: usize,
    end_line: usize,
    syntax: &str,
    code: &str,
    question: &str,
) -> String {
    let loc = if start_line == end_line {
        format!("L{start_line}")
    } else {
        format!("L{start_line}-L{end_line}")
    };
    let lang = syntax.trim();
    let ask = question.trim();
    let ask = if ask.is_empty() {
        "Please review and explain or improve this code."
    } else {
        ask
    };
    format!("In `{rel_path}` ({loc}):\n```{lang}\n{}\n```\n\n{ask}\n", code.trim_end_matches(['\r', '\n']))
}
