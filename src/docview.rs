//! A document shown in the editor instead of text (PDF, Word, PowerPoint, spreadsheets, CSV,
//! images): what was read, and the pictures made from it. Files are read and pages rendered
//! off the UI thread (`tc-doc`); results come back through a channel the view polls when it is
//! drawn. Pictures are kept only while they are on screen. Drawn by `ui::docview_ui`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, mpsc};

use eframe::egui;
use tc_doc::{Doc, Kind, Rgba};

pub enum Content {
    Pdf,
    Text(tc_doc::office::RichDoc),
    Slides(tc_doc::office::Slides),
    Sheet(tc_doc::sheet::Workbook),
    Image,
}

pub enum State {
    Loading,
    Ready(Content),
    Failed(String),
}

/// What a reading thread sends, with the load it belongs to (`DocView::generation`).
enum Msg {
    Loaded(u64, Result<Doc, String>),
    Picture(u64, usize, Result<Rgba, String>),
}

/// A picture to decode: its load, index and bytes.
type PicJob = (u64, usize, Arc<Vec<u8>>);

/// A picture of the document as the view has it.
pub enum Pic {
    Pending,
    Ready(egui::TextureHandle),
    Failed,
}

/// A page of a PDF and a point on it, in points from its top left.
pub type PagePoint = (usize, [f32; 2]);

pub struct Pdf {
    renderer: tc_doc::pdf::Renderer,
    /// Each page's size in points.
    pub pages: Vec<(f32, f32)>,
    /// Rendered pages on screen, and the scale each was rendered at.
    pub textures: HashMap<usize, (f32, egui::TextureHandle)>,
    asked: HashMap<usize, f32>,
    /// Last keep-range sent to the worker thread so scrolled-away queued pages are dropped.
    kept: std::ops::Range<usize>,
    /// The page at the middle of the view (0-based).
    pub page: usize,
    /// Last visible center in page coordinates, for manual zoom.
    pub center: Option<[f32; 2]>,
    /// Scroll to this page on the next frame.
    pub jump: Option<usize>,
    /// Each page's text, once a search (or selecting with the mouse) asked for it.
    pub text: Vec<Option<tc_doc::pdf::PageText>>,
    text_asked: bool,
    /// Text selected with the mouse: from where the drag started to where it is, each as a page
    /// and a point on it (in points), so it holds before the page's text is read.
    pub sel: Option<(PagePoint, PagePoint)>,
    pub word: Option<PagePoint>,
    pub failed: std::collections::HashSet<usize>,
}

impl Pdf {
    pub fn retry(&mut self, i: usize) { self.asked.remove(&i); }
    /// The selection as characters: each page it covers, with its first and end character
    /// (only pages whose text is read).
    pub fn selection(&self) -> Vec<(usize, usize, usize)> {
        let Some((a, b)) = self.sel else { return Vec::new() };
        let at = |(page, pt): PagePoint| -> Option<(usize, usize)> {
            Some((page, self.text.get(page)?.as_ref()?.index_at(pt[0], pt[1])?))
        };
        let (Some(a), Some(b)) = (at(a), at(b)) else { return Vec::new() };
        let (from, to) = if a <= b { (a, b) } else { (b, a) };
        (from.0..=to.0)
            .filter_map(|page| {
                let t = self.text.get(page)?.as_ref()?;
                let start = if page == from.0 { from.1 } else { 0 };
                let end = if page == to.0 { to.1 } else { t.chars.len() };
                (end > start).then_some((page, start, end))
            })
            .collect()
    }

    /// The selected text as written, pages one after another.
    pub fn selected_text(&self) -> String {
        self.selection()
            .iter()
            .filter_map(|(page, a, b)| Some(self.text.get(*page)?.as_ref()?.text_between(*a, *b)))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Selects the word at a point of a page (a double-click); false when there is none.
    pub fn select_word(&mut self, page: usize, pt: [f32; 2]) -> bool {
        let Some(t) = self.text.get(page).and_then(|t| t.as_ref()) else { return false };
        let Some(i) = t.index_at(pt[0], pt[1]) else { return false };
        let word = |i: usize| t.chars.get(i).is_some_and(|c| c.is_alphanumeric() || *c == '_');
        // The character under the point (`index_at` may give the place after it).
        let i = if word(i) { i } else if i > 0 && word(i - 1) { i - 1 } else { return false };
        let (mut a, mut b) = (i, i + 1);
        while a > 0 && word(a - 1) {
            a -= 1;
        }
        while word(b) {
            b += 1;
        }
        let (Some(Some(first)), Some(Some(last))) = (t.rects.get(a), t.rects.get(b - 1)) else { return false };
        let mid = |r: &[f32; 4]| (r[1] + r[3]) / 2.0;
        self.sel = Some(((page, [first[0] + 0.01, mid(first)]), (page, [last[2] - 0.01, mid(last)])));
        true
    }
}

/// ⌘F in a document: what is searched for and where it was found.
#[derive(Default)]
pub struct DocFind {
    pub query: String,
    /// Put the keyboard in the field on the next frame.
    pub focus: bool,
    pub matches: Vec<DocMatch>,
    pub current: Option<usize>,
    /// The query and the state of the document the matches are for.
    pub key: Option<(String, u64)>,
    /// Bring the current match into view on the next frame.
    pub jump: bool,
    /// A PDF's text is still being read: more matches may come.
    pub searching: bool,
    /// Number of PDF pages already scanned for the current query (enables O(N) incremental find).
    pub searched_pages: usize,
}

/// Matches stop being counted here.
pub const MAX_DOC_MATCHES: usize = 5000;

#[derive(Clone, Debug, PartialEq)]
pub enum DocMatch {
    /// In a Word or PowerPoint file: chars `start..end` of laid-out text `item`.
    Text { item: usize, start: usize, end: usize },
    Cell { sheet: usize, row: usize, col: usize },
    /// On a PDF page: one box per line, in points from the page's top left.
    Pdf { page: usize, rects: Vec<[f32; 4]> },
}

impl DocFind {
    /// Moves to the next (or previous) match, wrapping around.
    pub fn step(&mut self, forward: bool) {
        let n = self.matches.len();
        if n == 0 {
            self.current = None;
            return;
        }
        self.current = Some(match self.current {
            None => 0,
            Some(c) if forward => (c + 1) % n,
            Some(c) => (c + n - 1) % n,
        });
        self.jump = true;
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fit { Manual, Page, Width }

pub struct DocView {
    pub kind: Kind,
    pub path: PathBuf,
    pub state: State,
    /// Auto fit is recomputed from the viewport until the user zooms manually.
    pub fit: Fit,
    pub viewport: egui::Vec2,
    /// 1 = 100% (one point per PDF point, one physical pixel per image pixel).
    pub zoom: f32,
    pub sheet: usize,
    /// The selected cell of the sheet (row, column).
    pub cell: Option<(usize, usize)>,
    pub pdf: Option<Pdf>,
    /// Pictures by index (an image file is picture 0).
    pub pictures: HashMap<usize, Pic>,
    /// The picture of an image file, until it is made a texture.
    image: Option<Rgba>,
    pub image_size: Option<(u32, u32)>,
    /// Laid-out text of a Word or PowerPoint file, for the width it was laid out at.
    pub layout: Option<crate::ui::docview_ui::Layout>,
    /// A deck: the slide at the middle of the view (0-based), and one to scroll to.
    pub slide: usize,
    pub slide_jump: Option<usize>,
    /// The file changed on disk: read it again when shown.
    pub reload: bool,
    /// The sheet's scroll offset, and whether to bring the selected cell into view.
    pub sheet_scroll: egui::Vec2,
    pub scroll_to_cell: bool,
    /// ⌘F: searching the document.
    pub find: Option<DocFind>,
    tx: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<Msg>,
    /// Bumped by each load: what an earlier one sends (a reload overtook it) is dropped.
    generation: Arc<AtomicU64>,
    /// The thread decoding pictures one after another (started with the first one asked for;
    /// it ends with the view).
    pictures_tx: Option<mpsc::Sender<PicJob>>,
}

impl DocView {
    /// Starts reading `path` (shown as loading until it is read).
    pub fn open(path: PathBuf, ctx: &egui::Context) -> Self {
        let kind = Kind::of(&path).unwrap_or(Kind::Unsupported);
        let (tx, rx) = mpsc::channel();
        let mut view = Self {
            kind,
            path,
            state: State::Loading,
            fit: match kind {
                Kind::Pdf | Kind::Slides => Fit::Width,
                Kind::Image | Kind::Preview => Fit::Page,
                _ => Fit::Manual,
            },
            viewport: egui::Vec2::ZERO,
            zoom: 1.0,
            sheet: 0,
            cell: None,
            pdf: None,
            pictures: HashMap::new(),
            image: None,
            image_size: None,
            layout: None,
            slide: 0,
            slide_jump: None,
            reload: false,
            sheet_scroll: egui::Vec2::ZERO,
            scroll_to_cell: false,
            find: None,
            tx,
            rx,
            generation: Arc::new(AtomicU64::new(0)),
            pictures_tx: None,
        };
        view.start(ctx);
        view
    }

    /// Creates a static info view for a binary / unsupported file (e.g. `.bin`, `.mp4`,
    /// `.exe`) so clicking it in the file tree opens a clear explanation with Open / Reveal actions.
    pub fn unsupported_binary(path: PathBuf, _ctx: &egui::Context) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            kind: Kind::Unsupported,
            fit: Fit::Manual,
            viewport: egui::Vec2::ZERO,
            path,
            state: State::Failed("binary file cannot be shown here".into()),
            zoom: 1.0,
            sheet: 0,
            cell: None,
            pdf: None,
            pictures: HashMap::new(),
            image: None,
            image_size: None,
            layout: None,
            slide: 0,
            slide_jump: None,
            reload: false,
            sheet_scroll: egui::Vec2::ZERO,
            scroll_to_cell: false,
            find: None,
            tx,
            rx,
            generation: Arc::new(AtomicU64::new(0)),
            pictures_tx: None,
        }
    }

    fn start(&mut self, ctx: &egui::Context) {
        let generation = self.generation.fetch_add(1, Ordering::Relaxed) + 1;
        self.layout = None;
        self.pictures.clear();
        self.pictures_tx = None;
        self.image = None;
        if let Some(f) = self.find.as_mut() {
            f.key = None;
            f.matches.clear();
            f.current = None;
            f.searched_pages = 0;
        }
        match self.kind {
            Kind::Unsupported => {
                self.state = State::Failed(crate::i18n::t("This format cannot be shown here.").to_string());
            }
            Kind::Pdf => {
                let c = ctx.clone();
                let renderer = tc_doc::pdf::Renderer::open(self.path.clone(), Arc::new(move || c.request_repaint()));
                let (page, zoom) = (self.pdf.as_ref().map_or(0, |p| p.page), self.zoom);
                self.pdf = Some(Pdf {
                    renderer,
                    pages: Vec::new(),
                    textures: HashMap::new(),
                    asked: HashMap::new(),
                    kept: 0..0,
                    page,
                    center: None,
                    jump: (page > 0).then_some(page),
                    text: Vec::new(),
                    text_asked: false,
                    sel: None, word: None, failed: Default::default(),
                });
                self.zoom = zoom;
                self.state = State::Loading;
            }
            _ => {
                let (tx, path, c) = (self.tx.clone(), self.path.clone(), ctx.clone());
                let current = self.generation.clone();
                self.state = State::Loading;
                if let Err(e) = std::thread::Builder::new().name("ternarycode-doc".into()).spawn(move || {
                    if generation != current.load(Ordering::Relaxed) { return; }
                    let doc = std::panic::catch_unwind(|| tc_doc::load(&path))
                        .unwrap_or_else(|_| Err(crate::i18n::t("The file could not be read.").to_string()));
                    if generation == current.load(Ordering::Relaxed) && tx.send(Msg::Loaded(generation, doc)).is_ok() {
                        c.request_repaint();
                    }
                }) {
                    self.state = State::Failed(e.to_string());
                }
            }
        }
    }

    /// Takes what arrived from the reading threads. Call before drawing.
    pub fn poll(&mut self, ctx: &egui::Context) {
        if self.reload {
            self.reload = false;
            self.start(ctx);
        }
        let generation = self.generation.load(Ordering::Relaxed);
        let mut pic_uploads = 0usize;
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Loaded(g, _) | Msg::Picture(g, ..) if g != generation => {}
                Msg::Loaded(_, Ok(doc)) => {
                    self.state = State::Ready(match doc {
                        Doc::Text(d) => Content::Text(d),
                        Doc::Slides(s) => Content::Slides(s),
                        Doc::Sheet(b) => {
                            self.sheet = self.sheet.min(b.sheets.len().saturating_sub(1));
                            if let Some((r, c)) = self.cell
                                && b.sheets.get(self.sheet).is_none_or(|s| r >= s.rows || c >= s.cols)
                            {
                                self.cell = None;
                            }
                            Content::Sheet(b)
                        }
                        Doc::Image(img) => {
                            self.image_size = Some((img.width, img.height));
                            self.image = Some(img);
                            Content::Image
                        }
                    });
                }
                Msg::Loaded(_, Err(e)) => self.state = State::Failed(e),
                Msg::Picture(_, ix, Ok(img)) => {
                    if matches!(self.pictures.get(&ix), Some(Pic::Pending)) && img.width > 0 && img.height > 0 {
                        let tex = texture(ctx, &format!("doc-pic-{ix}"), &img);
                        self.pictures.insert(ix, Pic::Ready(tex));
                        pic_uploads += 1;
                        if pic_uploads >= 2 {
                            ctx.request_repaint();
                            break;
                        }
                    } else if matches!(self.pictures.get(&ix), Some(Pic::Pending)) {
                        self.pictures.insert(ix, Pic::Failed);
                    }
                }
                Msg::Picture(_, ix, Err(_)) => {
                    if matches!(self.pictures.get(&ix), Some(Pic::Pending)) {
                        self.pictures.insert(ix, Pic::Failed);
                    }
                }
            }
        }
        if let Some(pdf) = self.pdf.as_mut() {
            // Upload at most 2 rendered PDF pages per frame so fast scrolling never stalls the UI
            // thread with a burst of GPU texture uploads.
            let mut uploaded = 0usize;
            while let Ok(e) = pdf.renderer.events.try_recv() {
                match e {
                    tc_doc::pdf::Event::Opened { pages } => {
                        let last = pages.len().saturating_sub(1);
                        pdf.page = pdf.page.min(last);
                        pdf.jump = pdf.jump.map(|j| j.min(last));
                        pdf.text = vec![None; pages.len()];
                        pdf.pages = pages;
                        self.state = State::Ready(Content::Pdf);
                        // A search was open before the file was read again.
                        if self.find.is_some() {
                            pdf.text_asked = true;
                            pdf.renderer.request_text();
                        }
                    }
                    tc_doc::pdf::Event::Text { index, text } => {
                        if let Some(slot) = pdf.text.get_mut(index) {
                            *slot = Some(text);
                        }
                    }
                    tc_doc::pdf::Event::Page { index, scale, image } => {
                        // Still wanted at that scale (the view may have moved on); guard against
                        // zero-width or zero-height renders that would panic wgpu create_texture.
                        if pdf.asked.get(&index) == Some(&scale) && image.width > 0 && image.height > 0 {
                            let tex = texture_opaque(ctx, &format!("pdf-page-{index}"), &image);
                            pdf.textures.insert(index, (scale, tex));
                            uploaded += 1;
                            if uploaded >= 2 {
                                ctx.request_repaint();
                                break;
                            }
                        } else if pdf.asked.get(&index) == Some(&scale) {
                            pdf.failed.insert(index);
                            pdf.textures.remove(&index);
                        }
                    }
                    tc_doc::pdf::Event::Failed(e) => self.state = State::Failed(e),
                }
            }
        }
        if let Some(img) = self.image.take() {
            if img.width > 0 && img.height > 0 {
                let tex = texture(ctx, "doc-image", &img);
                self.pictures.insert(0, Pic::Ready(tex));
            } else {
                self.state = State::Failed(crate::i18n::t("The image could not be decoded.").to_string());
            }
        }
    }

    /// Opens the search (⌘F), or puts the keyboard back in it. A PDF's text is read from now on.
    pub fn open_find(&mut self) {
        self.find.get_or_insert_with(Default::default).focus = true;
        self.want_text();
    }

    /// A PDF's text is read (once), for searching it or selecting in it.
    pub fn want_text(&mut self) {
        if let Some(pdf) = self.pdf.as_mut()
            && !pdf.text_asked
            && !pdf.pages.is_empty()
        {
            pdf.text_asked = true;
            pdf.renderer.request_text();
        }
    }

    /// Asks for a page at a scale (pixels per point); nothing when it is already there or asked.
    pub fn want_page(&mut self, index: usize, scale: f32) {
        let Some(pdf) = self.pdf.as_mut() else { return };
        if pdf.asked.get(&index) == Some(&scale) {
            return;
        }
        pdf.failed.remove(&index);
        pdf.asked.insert(index, scale);
        pdf.renderer.request(index, scale);
    }

    /// Lets go of pages far from the view (they are rendered again when they come back) and
    /// cancels queued renders outside `keep` so the background worker never burns CPU on pages
    /// the user already scrolled past.
    pub fn keep_pages(&mut self, keep: std::ops::Range<usize>) {
        if let Some(pdf) = self.pdf.as_mut() {
            pdf.textures.retain(|i, _| keep.contains(i));
            pdf.asked.retain(|i, _| keep.contains(i));
            if pdf.kept != keep {
                pdf.kept = keep.clone();
                pdf.renderer.keep(keep);
            }
        }
    }

    /// Starts decoding a picture of a Word or PowerPoint file when it comes into view.
    pub fn want_picture(&mut self, ix: usize, ctx: &egui::Context) {
        if self.pictures.contains_key(&ix) {
            return;
        }
        let bytes = match &self.state {
            State::Ready(Content::Text(d)) => d.images.get(ix).map(|p| p.bytes.clone()),
            State::Ready(Content::Slides(s)) => s.images.get(ix).map(|p| p.bytes.clone()),
            _ => None,
        };
        let Some(bytes) = bytes else { return };
        self.pictures.insert(ix, Pic::Pending);
        // One thread per document, not per picture: a long file scrolled through asks for many.
        if self.pictures_tx.is_none() {
            let (jobs_tx, jobs) = mpsc::channel::<PicJob>();
            let (tx, c, current) = (self.tx.clone(), ctx.clone(), self.generation.clone());
            let started = std::thread::Builder::new().name("ternarycode-picture".into()).spawn(move || {
                while let Ok((generation, ix, bytes)) = jobs.recv() {
                    // Asked for before the file was read again: not wanted any more.
                    if generation != current.load(Ordering::Relaxed) {
                        continue;
                    }
                    let decoded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| tc_doc::img::decode(&bytes, 2048)))
                        .unwrap_or_else(|_| Err("picture decode failed".into()));
                    if tx.send(Msg::Picture(generation, ix, decoded)).is_err() {
                        return;
                    }
                    c.request_repaint();
                }
            });
            self.pictures_tx = started.is_ok().then_some(jobs_tx);
        }
        let generation = self.generation.load(Ordering::Relaxed);
        if self.pictures_tx.as_ref().is_none_or(|t| t.send((generation, ix, bytes)).is_err()) {
            self.pictures_tx = None;
            self.pictures.insert(ix, Pic::Failed);
        }
    }

    /// Lets go of pictures not on screen.
    pub fn keep_pictures(&mut self, shown: &std::collections::HashSet<usize>) {
        if matches!(self.kind, Kind::Image) {
            return;
        }
        self.pictures.retain(|i, p| shown.contains(i) || matches!(p, Pic::Pending));
    }

    /// Frees what can be made again (the editor was not shown for a while).
    pub fn release(&mut self) {
        if !matches!(self.kind, Kind::Image) {
            self.pictures.clear();
            self.pictures_tx = None;
        }
        self.layout = None;
        if let Some(pdf) = self.pdf.as_mut() {
            pdf.textures.clear();
            pdf.asked.clear();
            pdf.kept = 0..0;
            pdf.renderer.keep(0..0);
        }
    }

    /// Facts for the scripted UI checks: `kind=pdf state=ready pages=4 rendered=1 sheets=2
    /// rows=13 cols=5 slides=6 blocks=40 pictures=1`.
    pub fn facts(&self) -> String {
        let mut out = vec![format!("kind={}", format!("{:?}", self.kind).to_lowercase())];
        out.push(
            match self.state {
                State::Loading => "state=loading",
                State::Ready(_) => "state=ready",
                State::Failed(_) => "state=failed",
            }
            .to_string(),
        );
        out.push(format!("fit={:?}", self.fit).to_lowercase());
        out.push(format!("zoom={:.0}", self.zoom * 100.0));
        if let Some(pdf) = &self.pdf {
            out.push(format!("page={}", pdf.page + 1));
            out.push(format!("pages={}", pdf.pages.len()));
            out.push(format!("rendered={}", pdf.textures.len()));
        }
        match &self.state {
            State::Ready(Content::Sheet(b)) => {
                out.push(format!("sheets={}", b.sheets.len()));
                if let Some(s) = b.sheets.get(self.sheet) {
                    out.push(format!("rows={}", s.rows));
                    out.push(format!("cols={}", s.cols));
                }
            }
            State::Ready(Content::Slides(s)) => out.push(format!("slides={}", s.slides.len())),
            State::Ready(Content::Text(d)) => out.push(format!("blocks={}", d.blocks.len())),
            _ => {}
        }
        out.push(format!("pictures={}", self.pictures.values().filter(|p| matches!(p, Pic::Ready(_))).count()));
        if let Some(f) = &self.find {
            out.push(format!("matches={}", f.matches.len()));
            out.push(format!("current={}", f.current.map_or(0, |c| c + 1)));
        }
        if let Some((r, c)) = self.cell {
            out.push(format!("cell={r},{c}"));
        }
        out.join(" ")
    }

    /// What the status line says about it ("PDF · 12 pages").
    pub fn summary(&self) -> String {
        use crate::i18n::tf;
        let kind = crate::i18n::t(self.kind.label());
        let more = match &self.state {
            State::Ready(Content::Pdf) => self.pdf.as_ref().map(|p| tf("{} pages", &[&p.pages.len().to_string()])),
            State::Ready(Content::Slides(s)) => Some(tf("{} slides", &[&s.slides.len().to_string()])),
            State::Ready(Content::Sheet(b)) => b.sheets.get(self.sheet).map(|s| {
                let mut t = tf("{} rows × {} columns", &[&s.rows.to_string(), &s.cols.to_string()]);
                if b.sheets.len() > 1 {
                    t = format!("{} · {t}", tf("{} sheets", &[&b.sheets.len().to_string()]));
                }
                t
            }),
            State::Ready(Content::Image) => self.image_size.map(|(w, h)| format!("{w} × {h} px")),
            _ => None,
        };
        match more {
            Some(m) => format!("{kind} · {m}"),
            None => kind.to_string(),
        }
    }
}

fn texture(ctx: &egui::Context, name: &str, img: &Rgba) -> egui::TextureHandle {
    let image = egui::ColorImage::from_rgba_unmultiplied([img.width as usize, img.height as usize], &img.pixels);
    ctx.load_texture(name, image, egui::TextureOptions::LINEAR)
}

/// Fast path for opaque white-backed PDF renders (alpha is already 255 on every pixel, so
/// premultiplied == straight and we skip per-pixel alpha premultiplication on the UI thread).
fn texture_opaque(ctx: &egui::Context, name: &str, img: &Rgba) -> egui::TextureHandle {
    let image = egui::ColorImage::from_rgba_premultiplied([img.width as usize, img.height as usize], &img.pixels);
    ctx.load_texture(name, image, egui::TextureOptions::LINEAR)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_an_earlier_load_sends_is_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.csv");
        std::fs::write(&path, "a,b\n1,2\n").unwrap();
        let ctx = egui::Context::default();
        let mut view = DocView::open(path, &ctx);
        let wait = |view: &mut DocView| {
            let t = std::time::Instant::now();
            while matches!(view.state, State::Loading) && t.elapsed() < std::time::Duration::from_secs(10) {
                std::thread::sleep(std::time::Duration::from_millis(5));
                view.poll(&ctx);
            }
        };
        wait(&mut view);
        assert!(matches!(view.state, State::Ready(Content::Sheet(_))));
        // The file is read again; what the first load still sends arrives after that.
        let old = view.generation.load(Ordering::Relaxed);
        view.reload = true;
        view.poll(&ctx);
        let img = Rgba { width: 1, height: 1, pixels: vec![0; 4] };
        view.tx.send(Msg::Picture(old, 3, Ok(img))).unwrap();
        view.tx.send(Msg::Loaded(old, Err("old".into()))).unwrap();
        wait(&mut view);
        view.poll(&ctx);
        assert!(!view.pictures.contains_key(&3));
        assert!(matches!(view.state, State::Ready(Content::Sheet(_))));
    }
}
