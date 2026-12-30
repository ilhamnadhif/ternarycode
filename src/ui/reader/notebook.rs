//! Jupyter cells. Keep the inert renderer separate from the editor and runtime.
//! Parsing and image decoding run off the UI thread.
mod document;
mod editing;
mod runtime;
pub(crate) use editing::Session;
use std::path::Path;

use base64::{Engine, engine::general_purpose::STANDARD};
use eframe::egui::{self, Align2, ColorImage, Rect, RichText, Stroke, Ui, pos2, text::LayoutJob, vec2};
use image::ImageDecoder;
use pulldown_cmark::{Alignment, Event, Options, Parser, Tag, TagEnd};
use serde_json::Value;

use crate::i18n::{count, t, tf};
use crate::ui::{icons, kit, style};

const MAX_BYTES: usize = crate::editor::NOTEBOOK_BYTES;
const MAX_JSON_MARKERS: usize = 150_000;
const MAX_CELLS: usize = 2_000;
const MAX_BLOCKS: usize = 4_000;
const MAX_TEXT: usize = 512 << 10;
const BLOCK_BYTES: usize = 16 << 10;
const BLOCK_LINES: usize = 300;
const MAX_IMAGES: usize = 24;
const MAX_PIXELS: u64 = 8_000_000;

#[derive(Default)]
pub(super) struct Notebook {
    blocks: Vec<Block>,
    document: Option<document::Document>,
    language: String,
    syntax: String,
    notice: Option<&'static str>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Markdown,
    Input(Option<u64>),
    Raw,
    Stream(bool),
    Result(Option<u64>),
    Display,
    Error,
    Unsupported,
}

struct Block {
    kind: Kind,
    content: Content,
    height: f32,
    // Exclusive end of this code cell's outputs or Markdown heading's section.
    end: usize,
    folded: bool,
}

enum Content {
    Code(String),
    Text(String),
    Markdown(Vec<Part>),
    Image(ColorImage),
    Texture(egui::TextureHandle),
}

#[derive(Default)]
struct Budget {
    text: usize,
    pixels: u64,
    images: usize,
}

fn parse(input: &[u8]) -> Notebook {
    let input = input.strip_prefix(b"\xef\xbb\xbf").unwrap_or(input);
    let input = if input.iter().all(u8::is_ascii_whitespace) { document::EMPTY.as_bytes() } else { input };
    // Cheap bound on the number of JSON nodes before allocating a Value tree.
    // Even a small document can otherwise contain millions of empty arrays.
    let markers = document::markers(input);
    if input.len() > MAX_BYTES || markers > MAX_JSON_MARKERS {
        return Notebook::notice(t("Notebook exceeds the size or complexity limit."));
    }
    let Ok(data) = serde_json::from_slice::<Value>(input) else {
        return Notebook::notice(t("The file is damaged or incomplete. Restore a complete copy and reopen it."));
    };
    let Some(cells) = data["cells"].as_array() else {
        return Notebook::notice(t("No readable cells were found. Export the notebook in Jupyter format and reopen it."));
    };
    let meta = &data["metadata"];
    let info = &meta["language_info"];
    let kernel = &meta["kernelspec"];
    let language = [&info["name"], &kernel["language"], &info["file_extension"], &kernel["name"]]
        .into_iter().filter_map(Value::as_str).map(|s| s.trim().trim_start_matches('.'))
        .find(|s| !s.is_empty() && s.len() <= 40 && !s.contains(char::is_control)).unwrap_or_default();
    let syntax = match language.to_ascii_lowercase().as_str() {
        "python" | "python2" | "python3" | "ipython" => "py".into(),
        "javascript" | "typescript" => "js".into(),
        "rust" => "rs".into(),
        "bash" | "shell" => "sh".into(),
        other => other.to_owned(),
    };
    let mut book = Notebook { syntax, language: language.into(), ..Default::default() };
    let mut budget = Budget::default();
    'cells: for (index, cell) in cells.iter().enumerate() {
        if index >= MAX_CELLS || book.full(&budget) {
            book.notice = Some(t("This notebook exceeds the display limit. Only part of it is visible."));
            break;
        }
        let number = cell["execution_count"].as_u64();
        let kind = match cell["cell_type"].as_str() {
            Some("markdown") => Kind::Markdown,
            Some("code") => Kind::Input(number),
            Some("raw") => Kind::Raw,
            _ => Kind::Unsupported,
        };
        let source = multiline(&cell["source"]);
        let content = if matches!(kind, Kind::Input(_)) && source.len() <= BLOCK_BYTES.min(MAX_TEXT - budget.text)
            && source.lines().count() <= BLOCK_LINES
        {
            // Retain trailing newlines for Copy, separate from visual whitespace.
            budget.text += source.len();
            Content::Code(source)
        } else {
            budget.text(source, kind == Kind::Markdown)
        };
        book.push(kind, content);
        if !matches!(kind, Kind::Input(_)) { continue; }
        for output in cell["outputs"].as_array().into_iter().flatten() {
            if book.full(&budget) {
                book.notice = Some(t("This notebook exceeds the display limit. Only part of it is visible."));
                break 'cells;
            }
            let (kind, content) = budget.output(output, number);
            book.push(kind, content);
        }
    }
    book.index_cells();
    if book.notice.is_none() {
        book.document = document::Document::parse(input, &data, &book.blocks, markers);
        if book.document.is_none() { book.notice = Some(t("Unsupported notebook format. Editing is disabled.")); }
    }
    book
}

// Notebook source and MIME data can be either one string or arbitrary chunks.
// Traceback entries, in contrast, are separate lines.
fn multiline(value: &Value) -> String {
    if let Some(text) = value.as_str() { return text.to_owned(); }
    value.as_array().into_iter().flatten().filter_map(Value::as_str).collect()
}

fn clean(text: &str) -> String {
    let mut out = crate::automations::strip_ansi(&text.replace('\u{9b}', "\x1b["));
    out.retain(|ch| matches!(ch, '\n' | '\t') || !ch.is_control());
    out
}

fn error_text(output: &Value) -> String {
    let trace = &output["traceback"];
    let mut text = if let Some(lines) = trace.as_array() {
        lines.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("\n")
    } else { multiline(trace) };
    let name = output["ename"].as_str().unwrap_or_default();
    let value = output["evalue"].as_str().unwrap_or_default();
    if !text.contains(name) || !text.contains(value) {
        if !text.is_empty() { text.push('\n'); }
        text.push_str(name);
        if !name.is_empty() && !value.is_empty() { text.push_str(": "); }
        text.push_str(value);
    }
    text
}

impl Budget {
    fn text(&mut self, mut text: String, markdown: bool) -> Content {
        let limit = BLOCK_BYTES.min(MAX_TEXT.saturating_sub(self.text));
        let end = text.floor_char_boundary(limit);
        let end = text[..end].match_indices('\n').nth(BLOCK_LINES - 1).map_or(end, |(i, _)| i);
        let clipped = end < text.trim_end_matches(['\r', '\n']).len();
        text.truncate(end);
        text.truncate(text.trim_end_matches(['\r', '\n']).len());
        self.text += end;
        if clipped {
            text.push('\n');
            text.push_str(t("… Preview truncated"));
        }
        if markdown { Content::Markdown(markup(&text)) } else { Content::Text(text) }
    }

    fn output(&mut self, output: &Value, number: Option<u64>) -> (Kind, Content) {
        // Some older exports omit output_type. Only interpret known, inert fields.
        let output_type = output["output_type"].as_str();
        if output_type == Some("error") || output.get("traceback").is_some() {
            return (Kind::Error, self.text(clean(&error_text(output)), false));
        }
        if output_type == Some("stream") || output.get("text").is_some() {
            return (Kind::Stream(output["name"] == "stderr"), self.text(clean(&multiline(&output["text"])), false));
        }
        let kind = if output_type == Some("execute_result") {
            Kind::Result(output["execution_count"].as_u64().or(number))
        } else { Kind::Display };
        let data = &output["data"];
        for (mime, format) in [("image/png", image::ImageFormat::Png), ("image/jpeg", image::ImageFormat::Jpeg)] {
            if let Some(encoded) = data.get(mime)
                && let Some(image) = self.image(encoded, format)
            {
                return (kind, Content::Image(image));
            }
        }
        for mime in ["text/plain", "text/markdown"] {
            let text = clean(&multiline(&data[mime]));
            if !text.is_empty() { return (kind, self.text(text, mime == "text/markdown")); }
        }
        (kind, Content::Text(t("No supported output to preview.").into()))
    }

    fn image(&mut self, encoded: &Value, format: image::ImageFormat) -> Option<ColorImage> {
        if self.images >= MAX_IMAGES { return None; }
        self.images += 1;
        let mut encoded = multiline(encoded);
        if encoded.len() > 4 << 20 { return None; }
        encoded.retain(|c| !c.is_ascii_whitespace());
        let bytes = STANDARD.decode(encoded).ok()?;
        let mut reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), format);
        let mut limits = image::Limits::default();
        limits.max_alloc = Some(48 << 20);
        limits.max_image_width = Some(8192);
        limits.max_image_height = Some(8192);
        reader.limits(limits);
        let decoder = reader.into_decoder().ok()?;
        let (w, h) = decoder.dimensions();
        let pixels = u64::from(w) * u64::from(h);
        if pixels == 0 || pixels > 4_000_000 || self.pixels + pixels > MAX_PIXELS { return None; }
        self.pixels += pixels;
        let img = image::DynamicImage::from_decoder(decoder).ok()?;
        let img = if w.max(h) > 1600 { img.thumbnail(1600, 1600) } else { img };
        let size = [img.width() as usize, img.height() as usize];
        Some(ColorImage::from_rgba_unmultiplied(size, &img.into_rgba8()))
    }
}

#[derive(Default, Clone, Copy, PartialEq)]
struct Format {
    heading: u8,
    strong: bool,
    emphasis: bool,
    code: bool,
}

struct Run {
    text: String,
    format: Format,
}

enum Part {
    Text(Vec<Run>),
    Table { columns: Vec<Alignment>, rows: Vec<Vec<String>> },
}

impl Part {
    fn heading(&self) -> u8 {
        match self {
            Part::Text(runs) => runs.first().map_or(0, |r| r.format.heading),
            Part::Table { .. } => 0,
        }
    }
}

fn markup(src: &str) -> Vec<Part> {
    let mut parts = Vec::new();
    let mut runs: Vec<Run> = Vec::new();
    let mut fmt = Format::default();
    let mut lists = Vec::new();
    let mut events = Parser::new_ext(src, Options::ENABLE_TABLES);
    let flush = |parts: &mut Vec<Part>, runs: &mut Vec<Run>| {
        if !runs.is_empty() { parts.push(Part::Text(std::mem::take(runs))); }
    };
    let mut table_cells = 0;
    while let Some(event) = events.next() {
        let mut inline = fmt;
        let text = match event {
            Event::Start(Tag::Heading { level, .. }) => { fmt.heading = level as u8; continue; }
            Event::Start(Tag::Strong) => { fmt.strong = true; continue; }
            Event::Start(Tag::Emphasis) => { fmt.emphasis = true; continue; }
            Event::Start(Tag::CodeBlock(_)) => { fmt.code = true; continue; }
            Event::End(TagEnd::Strong) => { fmt.strong = false; continue; }
            Event::End(TagEnd::Emphasis) => { fmt.emphasis = false; continue; }
            Event::End(TagEnd::Heading(_) | TagEnd::CodeBlock | TagEnd::Paragraph | TagEnd::Item) => {
                flush(&mut parts, &mut runs);
                fmt = Format::default();
                continue;
            }
            Event::Start(Tag::Table(columns)) => {
                flush(&mut parts, &mut runs);
                let mut rows = Vec::new();
                let mut row = Vec::new();
                let mut cell = String::new();
                // The Markdown parser pads sparse rows. Bound the *expanded* grid.
                for event in events.by_ref() {
                    match event {
                        Event::Text(s) | Event::Code(s) => cell.push_str(&s),
                        Event::End(TagEnd::TableCell) => {
                            table_cells += 1;
                            if table_cells > 384 || columns.len() > 24 {
                                if !rows.is_empty() { parts.push(Part::Table { columns, rows }); }
                                parts.push(Part::Text(vec![Run { text: t("… Preview truncated").into(), format: fmt }]));
                                return parts;
                            }
                            row.push(std::mem::take(&mut cell));
                        }
                        Event::End(TagEnd::TableHead | TagEnd::TableRow) => rows.push(std::mem::take(&mut row)),
                        Event::End(TagEnd::Table) => break,
                        _ => {}
                    }
                }
                if !rows.is_empty() { parts.push(Part::Table { columns, rows }); }
                continue;
            }
            Event::Start(Tag::List(start)) => { flush(&mut parts, &mut runs); lists.push(start); continue; }
            Event::End(TagEnd::List(_)) => { lists.pop(); continue; }
            Event::Start(Tag::Item) => {
                let indent = "  ".repeat(lists.len().saturating_sub(1).min(8));
                if let Some(Some(n)) = lists.last_mut() {
                    let marker = format!("{indent}{n}. ");
                    *n = n.saturating_add(1);
                    marker
                } else { format!("{indent}• ") }
            }
            Event::SoftBreak => " ".into(),
            Event::HardBreak => "\n".into(),
            Event::Code(s) => { inline.code = true; s.into_string() }
            Event::Text(s) => s.into_string(),
            // HTML, image URLs and link targets never reach a renderer.
            _ => continue,
        };
        if let Some(last) = runs.last_mut() && last.format == inline {
            last.text.push_str(&text);
        } else {
            runs.push(Run { format: inline, text });
        }
    }
    flush(&mut parts, &mut runs);
    parts
}

fn prose_size(heading: u8) -> f32 {
    match heading { 1 => 26.0, 2 => 20.0, 3 => 17.0, 4 => 16.0, _ => 14.5 }
}

fn prose(runs: &[Run], p: &style::Palette, zoom: f32) -> LayoutJob {
    let mut job = LayoutJob::default();
    for run in runs {
        let fmt = run.format;
        let size = prose_size(fmt.heading) * zoom;
        let font = if fmt.code { style::mono(size * 0.91) }
            else if fmt.strong || matches!(fmt.heading, 1 | 2) { style::semibold(size) }
            else if fmt.heading > 0 { style::medium(size) }
            else { egui::FontId::proportional(size) };
        let mut format = egui::TextFormat::simple(font, p.text);
        format.italics = fmt.emphasis;
        format.line_height = Some(size * if fmt.heading > 0 { 1.35 } else { 1.55 });
        if fmt.code { format.background = p.subtle; }
        job.append(&run.text, 0.0, format);
    }
    job
}

const MONO: f32 = 13.5;
const LINE: f32 = 21.0;
const RADIUS: u8 = 5;

fn code(text: &str, syntax: &str, p: &style::Palette, zoom: f32) -> LayoutJob {
    let mut job = LayoutJob::default();
    let mut append = |text: &str, color| {
        let mut format = egui::TextFormat::simple(style::mono(MONO * zoom), color);
        format.line_height = Some(LINE * zoom);
        job.append(text, 0.0, format);
    };
    for line in text.split_inclusive('\n') {
        if syntax.is_empty() || line.len() > 512 {
            append(line, p.text);
        } else {
            for (color, part) in crate::editor::line_colors(line, syntax, p.is_dark(), p.text).iter() {
                append(part, *color);
            }
        }
    }
    job
}

impl Notebook {
    fn notice(message: &'static str) -> Self { Self { notice: Some(message), ..Default::default() } }

    fn full(&self, budget: &Budget) -> bool { self.blocks.len() >= MAX_BLOCKS || budget.text >= MAX_TEXT }

    fn push(&mut self, kind: Kind, content: Content) {
        let lines = match &content {
            Content::Code(s) | Content::Text(s) => s.lines().count().max(1),
            Content::Markdown(parts) => parts.iter().map(|part| match part {
                Part::Text(runs) => 1 + runs.iter().map(|r| r.text.matches('\n').count()).sum::<usize>(),
                Part::Table { rows, .. } => rows.len() * 2,
            }).sum::<usize>().max(1),
            _ => 12,
        };
        self.blocks.push(Block { kind, content, height: 20.0 + lines as f32 * LINE, end: 0, folded: false });
    }

    // Code outputs remain separate virtualized blocks, even inside one border.
    // A Markdown cell starting with a heading owns the cells until the next peer.
    fn index_cells(&mut self) {
        let mut next = self.blocks.len();
        let mut sections = [next; 7];
        for (i, block) in self.blocks.iter_mut().enumerate().rev() {
            if !matches!(block.kind, Kind::Markdown | Kind::Raw | Kind::Input(_) | Kind::Unsupported) { continue; }
            block.end = next;
            if let Content::Markdown(parts) = &block.content
                && let Some(level @ 1..=6) = parts.first().map(Part::heading)
            {
                block.end = sections[level as usize];
                sections[level as usize..].fill(i);
            }
            next = i;
        }
    }

    fn show(&mut self, ui: &mut Ui, path: &Path, zoom: f32, pad: &mut editing::Pad) {
        let p = style::pal(ui);
        ui.spacing_mut().scroll.fade.strength = 0.0;
        egui::ScrollArea::vertical().id_salt(("notebook", path)).auto_shrink([false, false]).show_viewport(ui, |ui, vp| {
            let origin = ui.cursor().min;
            let margin = (vp.width() * 0.04).clamp(8.0, 44.0);
            let width = (vp.width() - margin * 2.0).clamp(1.0, 1040.0 * zoom);
            let gutter = if width < 268.0 { 0.0 } else { 44.0 };
            let page = Page {
                p, zoom, syntax: &self.syntax, gutter, caret: Default::default(),
                left: origin.x + (vp.width() - width) / 2.0 + gutter,
                width: width - gutter,
            };
            let mut top = origin.y + 22.0 * zoom;
            let mut i = 0;
            let mut cursor = 0;
            while i < self.blocks.len() {
                // Blocks are already in file order. A folded section can skip several cells.
                let slot = self.document.as_ref().and_then(|doc| {
                    while cursor < doc.cells.len() && doc.cells[cursor].block < i { cursor += 1; }
                    doc.cells.get(cursor).filter(|c| c.block == i).map(|_| cursor)
                });
                let block = &self.blocks[i];
                let end = block.end;
                let heading = matches!(&block.content, Content::Markdown(parts) if parts.first().is_some_and(|p| p.heading() > 0));
                if i > 0 {
                    top += zoom * if heading { 23.0 } else if matches!(block.kind, Kind::Markdown) { 10.0 }
                        else if matches!(self.blocks[i - 1].kind, Kind::Markdown) { 16.0 } else { 12.0 };
                }
                let block = &mut self.blocks[i];
                let draft = pad.draft.as_mut().filter(|d| Some(d.index) == slot);
                let start = top;
                let current = i;
                if matches!(block.kind, Kind::Input(_)) {
                    let edited = slot.is_some_and(|index| pad.stale.contains(&index));
                    top = page.cell(ui, top, i, &mut self.blocks[i..end], draft, edited);
                    i = end;
                } else {
                    let rect = page.rect(top, block.height * zoom);
                    if ui.is_rect_visible(rect) {
                        let height = if let Some(draft) = draft {
                            page.edit(ui, top, i, block.kind, draft)
                        } else { page.document(ui, top, i, block) };
                        block.height = height / zoom;
                    }
                    top += block.height * zoom;
                    i = if block.folded { end } else { i + 1 };
                }
                let block = &self.blocks[current];
                let rect = page.rect(start, block.height * zoom);
                if let (Some(index), Some(doc)) = (slot, &self.document) {
                    pad.cell(ui, index, rect, &page, block, doc);
                    if let Some(caret) = page.caret.take() { pad.caret = Some(caret); }
                } else if let Kind::Input(number) = block.kind && ui.is_rect_visible(rect) {
                    page.prompt(ui, rect, current, number);
                }
            }
            if let Some(notice) = self.notice {
                let mut note = ui.new_child(egui::UiBuilder::new().max_rect(page.rect(top, 0.0)));
                top += note.colored_label(p.text_muted, notice).rect.height() + 8.0;
            }
            ui.set_min_height(top - origin.y + 30.0);
        });
    }
}

struct Page<'a> {
    p: style::Palette,
    zoom: f32,
    syntax: &'a str,
    gutter: f32,
    caret: std::cell::Cell<Option<usize>>,
    left: f32,
    width: f32,
}

fn button(ui: &mut Ui, id: (&str, usize), center: egui::Pos2, icon: &str, hint: &str) -> egui::Response {
    let rect = Rect::from_center_size(center, vec2(24.0, 24.0));
    let mut slot = ui.new_child(egui::UiBuilder::new().id(ui.id().with(id)).max_rect(rect));
    let response = kit::icon_button_ex(&mut slot, icon, hint, false, 24.0);
    #[cfg(debug_assertions)]
    crate::devtest::record(format!("notebook-{}:{}", id.0, id.1), response.rect);
    response
}

impl Page<'_> {
    fn rect(&self, y: f32, h: f32) -> Rect {
        Rect::from_min_size(pos2(self.left, y), vec2(self.width, h))
    }

    fn document(&self, ui: &mut Ui, top: f32, i: usize, block: &mut Block) -> f32 {
        let mut rect = self.rect(top, 0.0);
        // Keep the cell menu out of the text column, including on narrow splits.
        rect.max.x -= self.action_width();
        let mut content = ui.new_child(egui::UiBuilder::new().id_salt(i).max_rect(rect));
        let h = if let Content::Markdown(parts) = &block.content {
            let level = parts.first().map_or(0, Part::heading);
            let foldable = level > 0 && (block.end > i + 1 || parts.len() > 1);
            let mut x = self.left + 6.0;
            if foldable {
                if self.gutter == 0.0 { x += 24.0; }
                let cy = top + prose_size(level) * self.zoom * 0.675;
                let (icon, hint) = if block.folded { (icons::CARET_RIGHT, t("Expand section")) }
                    else { (icons::CARET_DOWN, t("Collapse section")) };
                let cx = if self.gutter == 0.0 { self.left + 14.0 } else { self.left - 20.0 };
                if button(ui, ("section", i), pos2(cx, cy), icon, hint).clicked() {
                    block.folded = !block.folded;
                }
            }
            let shown = if block.folded { &parts[..1] } else { parts.as_slice() };
            rect.min.x = x;
            if shown.is_empty() {
                content.label(RichText::new(t("Empty Markdown cell")).color(self.p.text_faint).italics()).rect.height().max(LINE * self.zoom)
            } else {
                self.markdown(&mut content, rect, shown)
            }
        } else {
            let title = if block.kind == Kind::Raw { t("Raw") } else { t("Unknown cell") };
            egui::Frame::NONE.fill(self.p.hover).corner_radius(RADIUS).inner_margin(10).show(&mut content, |ui| {
                ui.take_available_width();
                ui.label(RichText::new(title).font(style::medium(style::SMALL)).color(self.p.text_faint));
                if let Content::Text(text) = &block.content {
                    ui.add(egui::Label::new(code(text, "", &self.p, self.zoom)).wrap().selectable(true));
                }
            }).response.rect.height()
        };
        #[cfg(debug_assertions)]
        crate::devtest::record(format!("reader-row:{i}"), self.rect(top, h));
        h
    }

    fn markdown(&self, ui: &mut Ui, rect: Rect, parts: &[Part]) -> f32 {
        let mut md = ui.new_child(egui::UiBuilder::new().max_rect(rect));
        md.spacing_mut().item_spacing.y = 0.0;
        for (i, part) in parts.iter().enumerate() {
            if i > 0 {
                md.add_space(if part.heading() != 0 { 16.0 } else { 7.0 } * self.zoom);
            }
            match part {
                Part::Text(runs) => {
                    md.add(egui::Label::new(prose(runs, &self.p, self.zoom)).wrap().selectable(true));
                }
                Part::Table { columns, rows } => self.table(&mut md, i, columns, rows),
            }
        }
        md.min_rect().height()
    }

    fn table(&self, ui: &mut Ui, index: usize, columns: &[Alignment], rows: &[Vec<String>]) {
        if columns.is_empty() || rows.is_empty() { return; }
        let z = self.zoom;
        let widths: Vec<_> = (0..columns.len()).map(|col| {
            let chars = rows.iter().filter_map(|row| row.get(col)).map(|s| s.chars().count()).max().unwrap_or(0);
            (chars.clamp(7, 30) as f32 * 8.0 + 24.0) * z
        }).collect();
        let natural = widths.iter().sum::<f32>();
        let width = natural.max(ui.available_width().min(420.0 * z));
        egui::ScrollArea::horizontal().id_salt(("table", index)).auto_shrink([false, true]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for (r, row) in rows.iter().enumerate() {
                let font = if r == 0 { style::semibold(13.5 * z) } else { egui::FontId::proportional(13.5 * z) };
                let labels: Vec<_> = row.iter().zip(&widths).map(|(text, w)| {
                    ui.painter().layout(text.clone(), font.clone(), self.p.text, w * width / natural - 20.0 * z)
                }).collect();
                let h = labels.iter().map(|g| g.size().y).fold(18.0 * z, f32::max) + 13.0 * z;
                let (rect, _) = ui.allocate_exact_size(vec2(width, h), egui::Sense::hover());
                if !ui.is_rect_visible(rect) { continue; }
                if r == 0 || ui.rect_contains_pointer(rect) { ui.painter().rect_filled(rect, 0, self.p.hover); }
                let line = if r == 0 { self.p.border_strong } else { self.p.border };
                ui.painter().hline(rect.x_range(), rect.bottom(), Stroke::new(1.0, line));
                let mut x = rect.left();
                for ((g, align), w) in labels.into_iter().zip(columns).zip(&widths) {
                    let w = w * width / natural;
                    let dx = match align {
                        Alignment::Right => w - g.size().x - 10.0 * z,
                        Alignment::Center => (w - g.size().x) / 2.0,
                        _ => 10.0 * z,
                    };
                    let pos = pos2(x + dx, rect.center().y - g.size().y / 2.0);
                    ui.place(Rect::from_min_size(pos, g.size()), egui::Label::new(g).selectable(true));
                    x += w;
                }
            }
        });
    }

    fn cell(&self, ui: &mut Ui, top: f32, i: usize, blocks: &mut [Block], draft: Option<&mut editing::Draft>, edited: bool) -> f32 {
        let (input, outputs) = blocks.split_first_mut().unwrap();
        let z = self.zoom;
        if ui.is_rect_visible(self.rect(top, input.height * z)) {
            input.height = if let Some(draft) = draft {
                self.edit(ui, top, i, input.kind, draft)
            } else { self.input(ui, top, i, input) } / z;
        }
        let divider = top + input.height * z;
        let mut bottom = divider;
        if !outputs.is_empty() {
            let center = pos2(if self.gutter > 0.0 { self.left - 20.0 } else { self.left + 14.0 }, divider + 18.0 * z);
            if ui.is_rect_visible(self.rect(divider, 36.0 * z)) {
                let (icon, hint) = if input.folded { (icons::CARET_RIGHT, t("Show output")) }
                    else { (icons::CARET_DOWN, t("Hide output")) };
                if button(ui, ("output", i), center, icon, hint).clicked() { input.folded = !input.folded; }
            }
            if input.folded {
                let mut rect = self.rect(divider, 36.0 * z);
                rect.min.x += self.output_inset();
                if ui.is_rect_visible(rect) {
                    let hidden = count(outputs.len(), t("1 hidden output"), t("{} hidden outputs"));
                    let mut row = ui.new_child(egui::UiBuilder::new().id_salt(("hidden", i)).max_rect(rect));
                    let prompt = RichText::new(hidden).font(style::medium(12.0 * z)).color(self.p.text_muted);
                    if row.horizontal_centered(|ui| ui.add(egui::Label::new(prompt).truncate().sense(egui::Sense::click()))).inner.clicked() {
                        input.folded = false;
                    }
                }
                bottom = rect.bottom();
            } else {
                if edited {
                    let mut note = self.rect(bottom + 6.0, 20.0);
                    note.min.x += self.output_inset();
                    if ui.is_rect_visible(note) {
                        let text = RichText::new(t("Output before edits")).font(style::medium(style::SMALL)).color(self.p.text_muted);
                        let mut label = ui.new_child(egui::UiBuilder::new().max_rect(note)
                            .layout(egui::Layout::left_to_right(egui::Align::Center)));
                        label.add(egui::Label::new(text).truncate());
                    }
                    bottom += 16.0;
                }
                for (j, output) in outputs.iter_mut().enumerate() {
                    if ui.is_rect_visible(self.rect(bottom, output.height * z)) {
                        output.height = self.output(ui, bottom, i + j + 1, output, j == 0) / z;
                    }
                    bottom += output.height * z;
                }
            }
        }
        bottom
    }

    fn action_width(&self) -> f32 {
        if self.width >= 220.0 { 62.0 } else { 32.0 }
    }

    fn output_inset(&self) -> f32 {
        if self.gutter == 0.0 { 29.0 } else { self.source_margin(true).left as f32 }
    }

    // Reading and editing share exactly the same wrap width, first baseline and line numbers.
    fn source_margin(&self, code: bool) -> egui::Margin {
        let x = if code && self.width >= 430.0 * self.zoom { 43.0 } else { 12.0 };
        let y = (10.0 * self.zoom).round() as i8;
        egui::Margin {
            left: (x * self.zoom).round() as i8,
            right: self.action_width() as i8,
            top: if code && self.gutter == 0.0 { 30 } else { y },
            bottom: y,
        }
    }

    fn fill(&self) -> egui::Color32 {
        if self.p.is_dark() { self.p.surface } else { self.p.hover }
    }

    fn prompt_center(&self, rect: Rect) -> egui::Pos2 {
        if self.gutter == 0.0 { rect.min + vec2(22.0, 15.0) }
        else { rect.min + vec2(-20.0, (10.0 * self.zoom).round() + LINE * self.zoom * 0.5) }
    }

    fn prompt(&self, ui: &mut Ui, rect: Rect, i: usize, number: Option<u64>) {
        let label = match number {
            None => "[ ]".to_owned(),
            Some(n) if n > 999 => "[…]".to_owned(),
            Some(n) => format!("[{n}]"),
        };
        let prompt = ui.painter().text(self.prompt_center(rect), Align2::CENTER_CENTER, label,
            style::mono(11.5), self.p.text_muted);
        ui.interact(prompt, ui.id().with(("execution", i)), egui::Sense::hover()).on_hover_text(
            number.map_or_else(|| t("Not run").into(), |n| tf("Execution {}", &[&n.to_string()])));
    }

    fn line_numbers(&self, ui: &Ui, galley: &egui::Galley, left: f32, start: f32) {
        let z = self.zoom;
        let mut number = 1;
        for (row_idx, row) in galley.rows.iter().enumerate() {
            if row_idx == 0 || galley.rows[row_idx - 1].ends_with_newline {
                let pos = pos2(left - 17.0 * z, start + row.rect().center().y);
                ui.painter().text(pos, Align2::RIGHT_CENTER, number, style::mono(11.5 * z), self.p.text_faint);
                number += 1;
            }
        }
    }

    fn input(&self, ui: &mut Ui, top: f32, i: usize, block: &Block) -> f32 {
        let (Content::Code(source) | Content::Text(source)) = &block.content else { unreachable!() };
        let z = self.zoom;
        let margin = self.source_margin(true);
        let left = self.left + margin.left as f32;
        let right = self.left + self.width - margin.right as f32;
        let start = top + margin.top as f32;
        let mut job = code(source.trim_end_matches(['\r', '\n']), self.syntax, &self.p, z);
        job.wrap.max_width = (right - left).max(1.0);
        let galley = ui.painter().layout_job(job);
        let rect = self.rect(top, start - top + galley.size().y.max(LINE * z) + margin.bottom as f32);
        ui.painter().rect_filled(rect, RADIUS, self.fill());
        if self.width >= 430.0 * z { self.line_numbers(ui, &galley, left, start); }
        if ui.rect_contains_pointer(rect) && let Some(pos) = ui.input(|input| {
            input.pointer.primary_clicked().then(|| input.pointer.interact_pos()).flatten()
        }) {
            self.caret.set(Some(galley.cursor_from_pos(pos - pos2(left, start)).index.into()));
        }
        let code_rect = Rect::from_min_size(pos2(left, start), galley.size());
        let mut slot = ui.new_child(egui::UiBuilder::new().id_salt(("code", i)).max_rect(code_rect));
        slot.add(egui::Label::new(galley).selectable(true));
        // A clipped cell never copies the truncation message as source code.
        if matches!(block.content, Content::Code(_)) && !source.is_empty() {
            let id = ui.id().with(("copied", i));
            let now = ui.input(|i| i.time);
            let copied = ui.data(|d| d.get_temp::<f64>(id).is_some_and(|until| now < until));
            if copied || ui.rect_contains_pointer(rect) {
                let (icon, hint) = if copied { (icons::CHECK, t("Copied")) } else { (icons::COPY, t("Copy code")) };
                if button(ui, ("copy", i), pos2(rect.right() - 45.0, top + 17.0), icon, hint).clicked() {
                    ui.ctx().copy_text(source.clone());
                    ui.data_mut(|d| d.insert_temp(id, now + 1.5));
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(1500));
                }
            }
        }
        #[cfg(debug_assertions)]
        crate::devtest::record(format!("reader-row:{i}"), rect);
        rect.height()
    }

    fn output(&self, ui: &mut Ui, top: f32, i: usize, block: &mut Block, first: bool) -> f32 {
        let z = self.zoom;
        let mut rect = self.rect(top + if first { 9.0 } else { 4.0 } * z, 0.0);
        rect.min.x += self.output_inset();
        rect.max.x = (rect.max.x - 12.0 * z).max(rect.min.x + 1.0);
        let mut out = ui.new_child(egui::UiBuilder::new().id_salt(("output", i)).max_rect(rect));
        let tone = match block.kind {
            Kind::Error => Some(self.p.err),
            Kind::Stream(true) => Some(self.p.warn),
            _ => None,
        };
        if let Content::Image(img) = &mut block.content {
            let tex = ui.ctx().load_texture("notebook-output", std::mem::take(img), egui::TextureOptions::LINEAR);
            block.content = Content::Texture(tex);
        }
        let h = match &block.content {
            Content::Markdown(parts) => self.markdown(&mut out, rect, parts),
            Content::Text(text) => {
                let mut job = LayoutJob::default();
                let mut fmt = egui::TextFormat::simple(style::mono(MONO * z), tone.unwrap_or(self.p.text));
                fmt.line_height = Some(LINE * z);
                job.append(text, 0.0, fmt);
                out.add(egui::Label::new(job).wrap().selectable(true)).rect.height()
            }
            Content::Texture(tex) => {
                let natural = tex.size_vec2();
                let scale = z.min(rect.width() / natural.x).min(660.0 * z / natural.y);
                out.image((tex.id(), natural * scale)).rect.height()
            }
            _ => unreachable!(),
        };
        let bounds = self.rect(top, rect.top() - top + h.max(LINE * z) + 8.0 * z);
        if let Some(color) = tone {
            ui.painter().vline(rect.left() - 6.0, rect.top()..=bounds.bottom() - 8.0 * z, Stroke::new(2.0, color));
        }
        #[cfg(debug_assertions)]
        crate::devtest::record(format!("reader-row:{i}"), bounds);
        bounds.height()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn text(block: &Block) -> &str {
        let (Content::Text(text) | Content::Code(text)) = &block.content else { panic!("expected text") };
        text
    }

    #[test]
    fn saved_cells_keep_order_chunk_boundaries_and_prompts() {
        let doc = json!({"metadata":{"kernelspec":{"language":"Python"}}, "cells":[
            {"cell_type":"markdown","source":["# Price", " review\n\n## Tea\n\n**hot** and `cold`"]},
            {"cell_type":"code","source":["price = ", "42\n", "price"], "execution_count":3, "outputs":[
                {"output_type":"stream","name":"stdout","text":["4","2\n"]},
                {"output_type":"stream","name":"stderr","text":"\x1b[33mwarning\x1b[0m"},
                {"output_type":"execute_result","execution_count":7,"data":{"text/plain":["4","2"]}},
                {"output_type":"display_data","data":{"text/html":"<script>bad()</script>","text/plain":"ok"}}
            ]},
            {"cell_type":"raw","source":"<b>literal</b>"},
            {"cell_type":"code","source":[],"execution_count":null, "outputs":[{"text":["legacy"]}]}
        ]});
        let book = parse(doc.to_string().as_bytes());
        assert_eq!(book.document.as_ref().unwrap().cells.len(), 4);
        assert_eq!(book.syntax, "py");
        let blocks = &book.blocks;
        assert_eq!(blocks.iter().map(|b| b.kind).collect::<Vec<_>>(), [
            Kind::Markdown, Kind::Input(Some(3)), Kind::Stream(false), Kind::Stream(true),
            Kind::Result(Some(7)), Kind::Display, Kind::Raw, Kind::Input(None), Kind::Stream(false),
        ]);
        let Content::Markdown(parts) = &blocks[0].content else { panic!() };
        let runs: Vec<_> = parts.iter().flat_map(|p| match p {
            Part::Text(runs) => runs.iter(), _ => panic!(),
        }).collect();
        assert_eq!(runs[0].text, "Price review");
        assert_eq!(runs[0].format.heading, 1);
        assert_eq!(runs[1].format.heading, 2);
        assert!(runs.iter().any(|r| r.text == "hot" && r.format.strong));
        assert!(runs.iter().any(|r| r.text == "cold" && r.format.code));
        assert_eq!(text(&blocks[1]), "price = 42\nprice");
        assert_eq!(text(&blocks[2]), "42");
        assert_eq!(text(&blocks[3]), "warning");
        assert_eq!(text(&blocks[4]), "42");
        assert_eq!(text(&blocks[5]), "ok");
        assert_eq!(text(&blocks[6]), "<b>literal</b>");
        assert_eq!(text(&blocks[8]), "legacy");
    }

    #[test]
    fn tracebacks_are_lines_and_ansi_is_removed() {
        let doc = json!({"cells":[{"cell_type":"code","outputs":[
            {"output_type":"error","ename":"KeyError","evalue":"x",
                "traceback":["\x1b[31mline 1\x1b[0m","\x1b]0;title\x07KeyError: x"]},
            {"output_type":"error","ename":"TypeError","evalue":"wrong value"},
        ]}]});
        let book = parse(doc.to_string().as_bytes());
        assert_eq!(book.blocks[1].kind, Kind::Error);
        assert_eq!(text(&book.blocks[1]), "line 1\nKeyError: x");
        assert_eq!(text(&book.blocks[2]), "TypeError: wrong value");
    }

    #[test]
    fn links_html_and_active_mime_types_are_inert() {
        let doc = json!({"cells":[
            {"cell_type":"markdown","source":"[link](https://remote/) ![alt](file:///private/path)\n\n<script>bad()</script>"},
            {"cell_type":"code","outputs":[
                {"data":{"image/png":"https://remote/", "image/svg+xml":"<svg>bad()</svg>",
                         "text/html":"<iframe src='https://remote/'>","application/javascript":"bad()"}},
                {"data":{"image/jpeg":"not valid", "text/plain":"fallback"}}
            ]}
        ]});
        let book = parse(doc.to_string().as_bytes());
        let Content::Markdown(parts) = &book.blocks[0].content else { panic!() };
        let Part::Text(runs) = &parts[0] else { panic!() };
        assert_eq!(runs.iter().map(|r| r.text.as_str()).collect::<String>(), "link alt");
        assert_eq!(text(&book.blocks[2]), t("No supported output to preview."));
        assert_eq!(text(&book.blocks[3]), "fallback");
    }

    fn encoded(format: image::ImageFormat) -> String {
        let mut buf = std::io::Cursor::new(Vec::new());
        image::RgbImage::new(4, 2).write_to(&mut buf, format).unwrap();
        STANDARD.encode(buf.into_inner())
    }

    #[test]
    fn embedded_png_jpeg_and_aggregate_budget() {
        let png = encoded(image::ImageFormat::Png);
        let jpg = encoded(image::ImageFormat::Jpeg);
        let doc = json!({"cells":[{"cell_type":"code","outputs":[
            {"output_type":"display_data","data":{"image/png":[&png[..20],"\n",&png[20..]], "text/plain":"figure"}},
            {"output_type":"execute_result","data":{"image/jpeg":jpg}}
        ]}]});
        let book = parse(doc.to_string().as_bytes());
        for block in &book.blocks[1..] {
            assert!(matches!(&block.content, Content::Image(image) if image.size == [4, 2]));
        }
        let mut budget = Budget { pixels: MAX_PIXELS - 1, ..Default::default() };
        assert!(budget.image(&json!(png), image::ImageFormat::Png).is_none());
        assert!(Budget::default().image(&json!(png), image::ImageFormat::Jpeg).is_none());
    }

    #[test]
    fn malformed_or_expensive_inputs_are_bounded() {
        for data in ["{", "{}", "[]", r#"{"cells":{}}"#] {
            let book = parse(data.as_bytes());
            assert!(book.blocks.is_empty() && book.notice.is_some());
        }
        let cell = json!({"cell_type":"raw","source":"🍵".repeat(BLOCK_BYTES)});
        let doc = json!({"cells":vec![cell; MAX_TEXT / BLOCK_BYTES + 1]});
        let book = parse(doc.to_string().as_bytes());
        assert!(book.notice.is_some());
        assert_eq!(book.blocks.len(), MAX_TEXT / BLOCK_BYTES);
        assert!(text(&book.blocks[0]).ends_with(t("… Preview truncated")));
        assert!(text(&book.blocks[0]).len() <= BLOCK_BYTES + 30);
        let doc = json!({"cells":[{"cell_type":"code","source":"\n".repeat(1000),
            "outputs":vec![json!({"text":"x"}); MAX_BLOCKS]}]});
        let book = parse(doc.to_string().as_bytes());
        assert!(book.notice.is_some());
        assert_eq!(book.blocks.len(), MAX_BLOCKS);
        assert!(text(&book.blocks[0]).lines().count() <= BLOCK_LINES + 1);
    }

    #[test]
    fn markdown_tables_keep_alignment_and_bound_padded_cells() {
        let src = "## Data\n\n| Item | Price |\n| :--- | ----: |\n| [Tea](https://remote/) | `100` |\n\nDone";
        let parts = markup(src);
        assert_eq!(parts.len(), 3);
        let Part::Table { columns, rows } = &parts[1] else { panic!() };
        assert_eq!(columns, &[Alignment::Left, Alignment::Right]);
        assert_eq!(rows[0], ["Item", "Price"]);
        assert_eq!(rows[1], ["Tea", "100"]);
        let parts = markup(&format!("a|b|c|d\n---|---|---|---\n{}", "a|b\n".repeat(200)));
        let Part::Table { rows, .. } = &parts[0] else { panic!() };
        assert_eq!(rows.len(), 96);
        assert!(matches!(parts.last(), Some(Part::Text(_))));
    }

    #[test]
    fn section_boundaries_and_output_groups_do_not_cross_peer_headings() {
        let book = parse(br###"{"cells":[
            {"cell_type":"markdown","source":"# Start"},
            {"cell_type":"markdown","source":"## Details"},
            {"cell_type":"code","outputs":[{"text":"a"},{"text":"b"}]},
            {"cell_type":"markdown","source":"## Next"},
            {"cell_type":"raw","source":"raw"},
            {"cell_type":"markdown","source":"# End"}
        ]}"###);
        assert_eq!(book.blocks[0].end, 7);
        assert_eq!(book.blocks[1].end, 5);
        assert_eq!(book.blocks[2].end, 5);
        assert_eq!(book.blocks[5].end, 7);
    }

    #[test]
    fn native_copy_and_fold_buttons_act_on_the_visible_cell() {
        use egui::Event::{PointerButton, PointerMoved};
        let ctx = egui::Context::default();
        ctx.set_fonts(tc_term::fonts::definitions(&Default::default(), false));
        let src = "a = 42\nprint(a)\n";
        let doc = json!({"cells":[
            {"cell_type":"markdown","source":"# Start\n\nExample"},
            {"cell_type":"code","source":src,"execution_count":7,"outputs":[{"text":"answer"}]},
            {"cell_type":"markdown","source":"# Next"}
        ]});
        let mut book = parse(doc.to_string().as_bytes());
        let mut draw = |events| {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Default::default(), vec2(800.0, 600.0))),
                events, ..Default::default() };
            let mut output = ctx.run_ui(input, |ui| book.show(ui, Path::new("test.ipynb"), 1.0, &mut Default::default()));
            let text: Vec<_> = output.shapes.iter().filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some((t.galley.job.text.clone(), t.visual_bounding_rect().center())),
                _ => None,
            }).collect();
            let commands = std::mem::take(&mut output.platform_output.commands);
            output.drop_without_applying_deltas();
            (text, commands)
        };
        let (text, _) = draw(Vec::new());
        let find = |s: &str| text.iter().find(|(t, _)| t == s).unwrap().1;
        let code = find(src.trim_end());
        let section = find(icons::CARET_DOWN);
        let output = text.iter().rfind(|(t, _)| t == icons::CARET_DOWN).unwrap().1;
        assert!(section.y < find("[7]").y && output.y > find("2").y);
        let (hover, _) = draw(vec![PointerMoved(code)]);
        let copy = hover.iter().find(|(t, _)| t == icons::COPY).unwrap().1;
        let mut click = |pos| {
            let press = |pressed| PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            draw(vec![PointerMoved(pos)]);
            draw(vec![press(true)]);
            draw(vec![press(false)])
        };
        let (_, commands) = click(copy);
        assert!(commands.iter().any(|cmd| matches!(cmd, egui::OutputCommand::CopyText(s) if s == src)));
        let (hidden, _) = click(output);
        assert!(!hidden.iter().any(|(s, _)| s == "answer"));
        let (shown, _) = click(output);
        assert!(shown.iter().any(|(s, _)| s == "answer"));
        let (collapsed, _) = click(section);
        assert!(collapsed.iter().any(|(s, _)| s == "Next"));
        assert!(!collapsed.iter().any(|(s, _)| matches!(s.as_str(), "[7]" | "Example" | "answer")));
    }

    #[test]
    fn offscreen_outputs_stay_unuploaded_and_clipped_code_cannot_be_copied() {
        let doc = json!({"cells":[{"cell_type":"code","source":"a".repeat(BLOCK_BYTES + 1),
            "outputs":[{"data":{"image/png":encoded(image::ImageFormat::Png)}}]}]});
        let mut book = parse(doc.to_string().as_bytes());
        assert!(matches!(book.blocks[0].content, Content::Text(_)));
        let ctx = egui::Context::default();
        ctx.set_fonts(tc_term::fonts::definitions(&Default::default(), false));
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Default::default(), vec2(440.0, 300.0))),
            ..Default::default() };
        ctx.run_ui(input, |ui| book.show(ui, Path::new("large.ipynb"), 1.0, &mut Default::default())).drop_without_applying_deltas();
        assert!(matches!(book.blocks[1].content, Content::Image(_)));
    }

    #[test]
    fn visible_blocks_layout_in_both_themes_and_fit_a_narrow_pane() {
        let ctx = egui::Context::default();
        ctx.set_fonts(tc_term::fonts::definitions(&Default::default(), false));
        let src = "value = 41 + 1";
        let doc = json!({"metadata":{"language_info":{"name":"python"}},"cells":[
            {"cell_type":"markdown","source":"# Hello\n\nThis is a moderately long paragraph that should wrap.\n\na|b\n---|---\nx|y"},
            {"cell_type":"code","source":src,"execution_count":2,
                "outputs":[{"data":{"image/png":encoded(image::ImageFormat::Png)}}]}
        ]});
        let mut book = parse(doc.to_string().as_bytes());
        for (width, zoom, dark) in [(840.0, 1.0, true), (222.0, 1.25, false), (145.0, 2.5, true)] {
            let p = style::opaque_palette(dark);
            let job = code(src, &book.syntax, &p, zoom);
            assert_eq!(job.text, src);
            assert!(job.sections.iter().any(|s| s.format.color != job.sections[0].format.color));
            ctx.set_theme(if dark { egui::Theme::Dark } else { egui::Theme::Light });
            ctx.run_ui(Default::default(), |ui| {
                ui.set_width(width);
                book.show(ui, Path::new("example.ipynb"), zoom, &mut Default::default());
                assert!(ui.min_rect().width() <= width + 1.0);
            }).drop_without_applying_deltas();
            assert!(book.blocks.iter().all(|b| b.height > 0.0 && b.height.is_finite()));
            assert!(matches!(book.blocks[2].content, Content::Texture(_)));
        }
    }
}
