//! Selectable Markdown shared by user messages, replies, and table cells.
//! Parsing never opens a destination or fetches images. Links use the feed's click handler.

mod unicode;
use super::*;
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

pub(super) fn has_blocks(text: &str) -> bool {
    let mut possible_table = false;
    for s in text.lines().map(str::trim_start) {
        if code_fence(s).is_some() || heading(s).is_some() || s.starts_with("> ")
            || list_item(s).is_some() || (possible_table && parse_table_separator(s).is_some())
        {
            return true;
        }
        possible_table = s.contains('|');
    }
    false
}

#[derive(Default)]
struct Inline {
    job: egui::text::LayoutJob,
    links: Vec<InlineLinkSpan>,
    code: Vec<(usize, usize)>,
    chars: usize,
    padding: f32,
}

impl Inline {
    fn append(&mut self, text: &str, fmt: &egui::TextFormat, code: bool) {
        if text.is_empty() {
            return;
        }
        let start = self.chars;
        self.chars += text.chars().count();
        self.job.append(text, if code { 4.0 } else { self.padding }, fmt.clone());
        self.padding = if code { 4.0 } else { 0.0 };
        if code {
            self.code.push((start, self.chars));
        }
    }

    fn plain(&mut self, text: &str, fmt: &egui::TextFormat, accent: Color32) {
        if !text.contains(['h', 'H']) {
            self.append(text, fmt, false);
            return;
        }
        let mut rest = text;
        for (offset, _) in text.match_indices(['h', 'H']) {
            let candidate = &text[offset..];
            if candidate.len() > rest.len() || !crate::platform::web_url(candidate) {
                continue;
            }
            if text[..offset].ends_with(|c: char| c.is_alphanumeric() || c == '_') {
                continue;
            }
            let end = candidate.find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '`')).unwrap_or(candidate.len());
            let mut url = candidate[..end].trim_end_matches(['.', ',', ';', ':', '!', '?', ']', '}']);
            if url.ends_with(')') && url.matches(')').count() > url.matches('(').count() {
                url = &url[..url.len() - 1];
            }
            if url.ends_with("://") {
                continue;
            }
            self.append(&rest[..rest.len() - candidate.len()], fmt, false);
            let start = self.chars;
            let mut style = fmt.clone();
            style.color = accent;
            self.append(url, &style, false);
            self.links.push(InlineLinkSpan { char_start: start, char_end: self.chars, url: url.to_owned() });
            rest = &candidate[url.len()..];
        }
        self.append(rest, fmt, false);
    }
}

fn inline(text: &str, size: f32, heading: bool, p: &style::Palette, line_height: f32) -> Inline {
    let mut out = Inline::default();
    let base = egui::TextFormat {
        font_id: if heading { style::semibold(size) } else { FontId::proportional(size) },
        color: p.text,
        line_height: Some(line_height),
        ..Default::default()
    };
    let plain = || {
        let mut out = Inline::default();
        out.plain(text, &base, p.accent_text);
        out
    };
    if !text.contains(['*', '_', '`', '~', '[', '<']) {
        return plain();
    }
    let mut fmt = base.clone();
    let mut stack = Vec::new();
    let mut link = None;
    let mut paragraphs = 0;
    for event in Parser::new_ext(text, Options::ENABLE_STRIKETHROUGH) {
        match event {
            Event::Start(Tag::Paragraph) => {
                if paragraphs > 0 {
                    out.append("\n\n", &base, false);
                }
                paragraphs += 1;
            }
            Event::End(TagEnd::Paragraph) => {}
            Event::Start(tag) => {
                stack.push(fmt.clone());
                match tag {
                    Tag::Strong => fmt.font_id = style::semibold(size),
                    Tag::Emphasis => fmt.italics = true,
                    Tag::Strikethrough => {
                        fmt.strikethrough = Stroke::new(1.0, p.text_muted);
                        fmt.color = p.text_muted;
                    }
                    Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. } if link.is_none() => {
                        if fmt.font_id == base.font_id && !heading {
                            fmt.font_id = style::medium(size);
                        }
                        fmt.color = p.accent_text;
                        link = Some((out.chars, dest_url));
                    }
                    // Block markup is handled by the block renderer. Never lose a
                    // literal prompt or a table cell that looks like a block.
                    _ => return plain(),
                }
            }
            Event::End(end) => {
                if matches!(end, TagEnd::Link | TagEnd::Image)
                    && let Some((start, url)) = link.take()
                {
                    if start == out.chars {
                        out.append(&url, &fmt, false);
                    }
                    out.links.push(InlineLinkSpan {
                        char_start: start,
                        char_end: out.chars,
                        url: url.into_string(),
                    });
                }
                if let Some(previous) = stack.pop() {
                    fmt = previous;
                }
            }
            Event::Code(code) => {
                let mut code_fmt = fmt.clone();
                let mono = (size - 1.5).max(11.0);
                code_fmt.font_id = if fmt.font_id == style::semibold(size) {
                    style::mono_semibold(mono)
                } else {
                    style::mono(mono)
                };
                out.append(&code, &code_fmt, true);
            }
            Event::Text(s) if link.is_none() => out.plain(&s, &fmt, p.accent_text),
            Event::Text(s) | Event::InlineHtml(s) => out.append(&s, &fmt, false),
            Event::HardBreak | Event::SoftBreak => out.append("\n", &fmt, false),
            _ => return plain(),
        }
    }
    if out.chars == 0 { plain() } else { out }
}

pub(super) fn render_inline_markdown_label(
    ui: &mut Ui,
    text: &str,
    size: f32,
    heading: bool,
    p: &style::Palette,
    clicked_link_out: &mut Option<String>,
) {
    let mut rich = inline(text, size, heading, p, size * 1.6);
    rich.job.wrap.max_width = ui.available_width().max(1.0);
    if rich.links.is_empty() && rich.code.is_empty() {
        if let Some(layout) = unicode::layout(ui, &rich.job) {
            layout.show(ui, &rich.job, None);
        } else {
            ui.add(egui::Label::new(rich.job).wrap().selectable(true));
        }
        return;
    }
    let layout = MessageLayout::new(ui, &mut rich.job);
    show_inline(ui, layout, None, &rich, p, clicked_link_out);
}

pub(super) fn code_label(ui: &mut Ui, job: egui::text::LayoutJob) {
    if let Some(layout) = unicode::layout(ui, &job) {
        layout.show(ui, &job, None);
    } else {
        ui.add(egui::Label::new(job).extend().selectable(true));
    }
}

enum MessageLayout {
    Standard(std::sync::Arc<egui::Galley>),
    Shaped(std::sync::Arc<unicode::Layout>),
}

impl MessageLayout {
    fn new(ui: &Ui, job: &mut egui::text::LayoutJob) -> Self {
        match unicode::layout(ui, job) {
            Some(layout) => Self::Shaped(layout),
            None => Self::Standard(ui.painter().layout_job(std::mem::take(job))),
        }
    }

    fn size(&self) -> egui::Vec2 {
        match self {
            Self::Standard(g) => g.size(),
            Self::Shaped(layout) => layout.size,
        }
    }

    fn centered(&self, frame: Rect) -> Rect {
        match self {
            Self::Standard(g) => centered_text_rect(frame, g),
            Self::Shaped(layout) => Rect::from_center_size(frame.center(), layout.size),
        }
    }
}

/// Custom line heights leave extra space below the glyphs. Centre their actual
/// bounds, keeping the selectable label inside the frame even with blank lines.
fn centered_text_rect(frame: Rect, galley: &egui::Galley) -> Rect {
    let size = galley.size();
    let mut center = frame.center();
    if galley.mesh_bounds.is_finite() {
        let shift = size.y * 0.5 - galley.mesh_bounds.center().y;
        let limit = (frame.height() - size.y).max(0.0) * 0.5;
        center.y += shift.clamp(-limit, limit);
    }
    Rect::from_center_size(center, size)
}

pub(super) fn blockquote(
    ui: &mut Ui,
    text: &str,
    size: f32,
    p: &style::Palette,
    clicked_link_out: &mut Option<String>,
) {
    let padding = vec2(14.0, 8.0);
    let mut rich = inline(text, size, false, p, size * 1.6);
    rich.job.wrap.max_width = (ui.available_width() - 2.0 * padding.x).max(1.0);
    let layout = MessageLayout::new(ui, &mut rich.job);
    let (frame, _) = ui.allocate_exact_size(layout.size() + padding * 2.0, Sense::hover());
    ui.painter().rect_filled(frame, CornerRadius::same(6), style::soft(p.accent_text, 0.065));
    ui.painter().vline(frame.left() + 2.0, frame.top()+4.0..=frame.bottom()-4.0, Stroke::new(2.5, p.accent_text));
    let text_rect = layout.centered(frame);
    show_inline(ui, layout, Some(text_rect), &rich, p, clicked_link_out);
}

pub(super) fn user_bubble(
    ui: &mut Ui,
    text: &str,
    col_w: f32,
    font_size: f32,
    p: &style::Palette,
    clicked_link_out: &mut Option<String>,
) -> (Rect, Rect) {
    let max_w = user_bubble_width(col_w);
    let mut rich = inline(text, font_size, false, p, font_size * 1.5);
    rich.job.wrap.max_width = max_w - 32.0;
    let layout = MessageLayout::new(ui, &mut rich.job);
    let width = (layout.size().x.ceil() + 32.0).clamp(48.0, max_w);
    let height = (layout.size().y.ceil() + 20.0).max(36.0);
    let row = ui.allocate_exact_size(vec2(col_w, height), Sense::hover()).0;
    let bubble = Rect::from_min_size(pos2(row.right() - width, row.top()), vec2(width, height));
    let radius = CornerRadius { se: 5, ..CornerRadius::same(19) };
    ui.painter().rect_filled(bubble, radius, user_bubble_fill(p));
    if style::is_translucent() {
        ui.painter().rect_stroke(bubble, radius, Stroke::new(1.0, p.border), StrokeKind::Inside);
    }
    let text_rect = layout.centered(bubble);
    show_inline(ui, layout, Some(text_rect), &rich, p, clicked_link_out);
    (row, bubble)
}

fn show_inline(
    ui: &mut Ui,
    layout: MessageLayout,
    rect: Option<Rect>,
    rich: &Inline,
    p: &style::Palette,
    clicked_link_out: &mut Option<String>,
) {
    let (links, code_spans) = (&rich.links, &rich.code);
    let bg_slot = (!code_spans.is_empty()).then(|| ui.painter().add(egui::Shape::Noop));
    let resp = match &layout {
        MessageLayout::Standard(galley) => {
            let label = egui::Label::new(galley.clone()).selectable(true);
            match rect {
                Some(rect) => ui.place(rect, label),
                None => ui.add(label),
            }
        }
        MessageLayout::Shaped(layout) => layout.show(ui, &rich.job, rect),
    };
    let boxes_for = |start, end| match &layout {
        MessageLayout::Standard(g) => inline_char_boxes(g, start, end),
        MessageLayout::Shaped(l) => l.char_boxes(&rich.job.text, start, end),
    };
    if let Some(slot) = bg_slot
        && ui.is_rect_visible(resp.rect)
    {
        let dark = p.is_dark();
        let pill_fill = if dark {
            Color32::from_rgba_unmultiplied(255, 255, 255, 16)
        } else {
            Color32::from_rgba_unmultiplied(20, 22, 26, 13)
        };
        let pill_stroke = Stroke::new(1.0, style::soft(p.border, if dark { 0.88 } else { 0.78 }));
        let mut shapes: Vec<egui::Shape> = Vec::with_capacity(code_spans.len() * 2);
        let origin = resp.rect.min.to_vec2();
        let max_right = resp.rect.right() + 2.0;
        for &(cs, ce) in code_spans {
            for raw_box in boxes_for(cs, ce) {
                let shifted = raw_box.translate(origin);
                let size = shifted.height() / 1.6;
                let top = shifted.top() + if matches!(layout, MessageLayout::Shaped(_)) { size * 0.18 } else { 1.0 };
                let bottom = (top + size * 1.24 - 1.0).min(shifted.bottom() - 1.0).max(top + size);
                let pill_r = Rect::from_min_max(
                    pos2((shifted.left() - 3.5).max(resp.rect.left() - 3.5), top),
                    pos2((shifted.right() + 3.5).min(max_right), bottom),
                );
                shapes.push(egui::Shape::rect_filled(pill_r, CornerRadius::same(5), pill_fill));
                shapes.push(egui::Shape::rect_stroke(
                    pill_r,
                    CornerRadius::same(5),
                    pill_stroke,
                    StrokeKind::Inside,
                ));
            }
        }
        if !shapes.is_empty() {
            ui.painter().set(slot, egui::Shape::Vec(shapes));
        }
    }

    #[cfg(debug_assertions)]
    if std::env::var_os("TERNARYCODE_DEV_SCRIPT").is_some() {
        for (index, link) in links.iter().enumerate() {
            if let Some(first) = boxes_for(link.char_start, link.char_end).first() {
                crate::devtest::record(format!("chat-link-{index}"), first.translate(resp.rect.min.to_vec2()));
            }
        }
    }
    if !links.is_empty() && resp.hovered()
        && let Some(pointer) = ui.input(|i| i.pointer.hover_pos())
    {
        let origin = resp.rect.min.to_vec2();
        for link in links {
            let boxes = boxes_for(link.char_start, link.char_end);
            if boxes.iter().any(|r| r.translate(origin).contains(pointer)) {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                for r in boxes {
                    let r = r.translate(origin);
                    ui.painter().hline(r.x_range(), r.bottom() - 2.0, Stroke::new(1.0, p.accent_text));
                }
                if resp.clicked() && !resp.dragged() {
                    *clicked_link_out = Some(link.url.clone());
                }
                resp.on_hover_text(&link.url);
                break;
            }
        }
    }
}

struct InlineLinkSpan {
    char_start: usize,
    char_end: usize,
    url: String,
}

/// Computes per-row bounding boxes for characters `start..end` inside a laid-out `Galley`
/// in pure `O(rows)` time (walking `galley.rows` once instead of calling `pos_from_cursor`
/// twice per character).
fn inline_char_boxes(galley: &egui::Galley, start: usize, end: usize) -> Vec<Rect> {
    let mut out: Vec<Rect> = Vec::new();
    if start >= end {
        return out;
    }
    let mut row_char_start = 0usize;
    for row in &galley.rows {
        let count_excl = row.char_count_excluding_newline().0;
        let count_incl = row.char_count_including_newline().0;
        if row_char_start >= end {
            break;
        }
        let row_vis_end = row_char_start + count_excl;
        if row_vis_end > start {
            let col_a = start.saturating_sub(row_char_start).min(count_excl);
            let col_b = end.saturating_sub(row_char_start).min(count_excl);
            if col_b > col_a {
                let x0 = row.pos.x + row.x_offset(egui::text::CharIndex(col_a));
                let x1 = row.pos.x + row.x_offset(egui::text::CharIndex(col_b));
                if x1 > x0 {
                    let rr = row.rect();
                    out.push(Rect::from_min_max(pos2(x0, rr.min.y), pos2(x1, rr.max.y)));
                }
            }
        }
        row_char_start += count_incl;
    }
    out
}

pub(super) fn code_job(code: &str, lang: &str, size: f32, p: &style::Palette) -> egui::text::LayoutJob {
    let font = style::mono(size);
    let mut job = egui::text::LayoutJob::default();
    let token = lang.split_whitespace().next().unwrap_or_default().to_ascii_lowercase();
    let syntax = match token.as_str() {
        "typescript" | "tsx" | "jsx" | "javascript" => "js",
        "shell" | "bash" | "zsh" => "sh",
        "python" => "py",
        "rust" => "rs",
        other => other,
    };
    let mut append = |s: &str, color| {
        let mut fmt = egui::TextFormat::simple(font.clone(), color);
        fmt.line_height = Some(size * 1.55);
        job.append(s, 0.0, fmt);
    };
    // Bound per-frame work on large pastes. The editor caches token colours per line.
    if matches!(syntax, "" | "text" | "plain" | "plaintext") || code.len() > 32_768 || code.lines().count() > 400 {
        append(code, p.text);
    } else {
        for line in code.split_inclusive('\n') {
            if matches!(syntax, "patch" | "diff") {
                let color = match line.as_bytes().first() {
                    Some(b'+') => p.ok,
                    Some(b'-') => p.err,
                    Some(b'@') => p.accent_text,
                    _ => p.text,
                };
                append(line, color);
            } else {
                for (color, span) in crate::editor::line_colors(line, syntax, p.is_dark(), p.text).iter() {
                    append(span, *color);
                }
            }
        }
    }
    job
}

pub(super) fn block_header(
    ui: &mut Ui,
    icon: &str,
    title: &str,
    source: &str,
    key: u64,
    copied: &mut Option<(u64, std::time::Instant)>,
    p: &style::Palette,
) {
    let done = copied.is_some_and(|(k, at)| k == key && at.elapsed().as_secs_f32() < 1.6);
    if done {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
    }
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
    let wide = r.width() > 180.0;
    let copy = Rect::from_center_size(r.right_center() - vec2(if wide { 44.0 } else { 19.0 }, 0.0),
        vec2(if wide { 76.0 } else { 26.0 }, 24.0));
    let resp = ui.interact(copy, ui.id().with(("block-copy", key)), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    #[cfg(debug_assertions)]
    crate::devtest::record(if icon == icons::CODE { "chat-code-copy" } else { "chat-table-copy" }, copy);
    let painter = ui.painter();
    painter.rect_filled(r, CornerRadius { nw: 9, ne: 9, sw: 0, se: 0 }, p.hover);
    painter.hline(r.x_range(), r.bottom(), Stroke::new(1.0, p.border));
    if r.width() >= 86.0 {
        painter.text(r.left_center() + vec2(18.0, 0.0), Align2::CENTER_CENTER, icon, style::icon_font(15.0), p.text_muted);
        truncated_label(painter, r.left_center() + vec2(33.0, 0.0), copy.left() - r.left() - 36.0, title, style::medium(12.0), p.text_muted);
    }
    if resp.hovered() {
        painter.rect_filled(copy, CornerRadius::same(6), p.hover);
    }
    let color = if done { p.ok } else if resp.hovered() { p.text } else { p.text_muted };
    painter.text(copy.left_center() + vec2(14.0, 0.0), Align2::CENTER_CENTER, if done { icons::CHECK } else { icons::COPY }, style::icon_font(13.0), color);
    let label = if done { t("Copied") } else { t("Copy") };
    if wide {
        truncated_label(painter, copy.left_center() + vec2(26.0, 0.0), 48.0, label, style::medium(11.5), color);
    }
    if resp.on_hover_text(label).clicked() {
        ui.ctx().copy_text(source.to_owned());
        *copied = Some((key, std::time::Instant::now()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_markdown_uses_character_offsets_and_keeps_destinations() {
        let p = style::opaque_palette(true);
        let rich = inline("É **[buka `main.rs`](https://a.test/x_(y))** dan _cek_ ~~lama~~", 14.0, false, &p, 21.0);
        assert_eq!(rich.job.text, "É buka main.rs dan cek lama");
        assert_eq!(rich.code, [(7, 14)]);
        let link = &rich.links[0];
        assert_eq!((link.char_start, link.char_end), (2, 14));
        assert_eq!(link.url, "https://a.test/x_(y)");
        assert!(rich.job.sections.iter().any(|s| s.format.italics));
        assert!(rich.job.sections.iter().any(|s| !s.format.strikethrough.is_empty()));
    }

    #[test]
    fn links_are_literal_inside_code_and_unfinished_markup_stays_visible() {
        let p = style::opaque_palette(false);
        let rich = inline("`https://a.test` (HTTPS://b.test). http://localhost:7318/a", 14.0, false, &p, 21.0);
        assert_eq!(rich.links.iter().map(|l| l.url.as_str()).collect::<Vec<_>>(), ["HTTPS://b.test", "http://localhost:7318/a"]);
        for text in ["2 * 3 * 4", "file_name.rs", "**starting", "see [abc](https://a.test", "   "] {
            assert_eq!(inline(text, 14.0, false, &p, 21.0).job.text, text);
        }
        assert!(has_blocks("### Heading\n- [x] Done"));
        assert!(has_blocks("a | b\n---|---\nx | y"));
        assert_eq!(code_fence("````rust"), Some(("````", "rust")));
        assert_eq!(list_item("- [X] Done"), Some((ListMarker::Task(true), "Done")));
        assert!(!has_blocks("2 * 3 * 4"));
    }

    #[test]
    fn code_preserves_the_source_and_colours_tokens() {
        let p = style::opaque_palette(true);
        let sample = "fn main() {\n    let n = 42;\n}";
        let job = code_job(sample, "rust", 12.5, &p);
        assert_eq!(job.text, sample);
        assert!(job.sections.iter().any(|s| s.format.color != job.sections[0].format.color));
        let diff = code_job("-old\n+new", "diff", 12.5, &p);
        assert_eq!(diff.sections[0].format.color, p.err);
        assert_eq!(diff.sections[1].format.color, p.ok);
    }

    #[test]
    fn messages_and_quotes_center_visible_glyphs_for_single_and_wrapped_lines() {
        let ctx = egui::Context::default();
        ctx.set_fonts(tc_term::fonts::definitions(&Default::default(), false));
        ctx.run_ui(Default::default(), |ui| {
            for size in [11.0, 13.5, 14.0, 22.0] {
                for (font, leading, padding) in [(size, 1.5, vec2(16.0, 10.0)), (size - 0.5, 1.6, vec2(14.0, 8.0))] {
                    for (text, width) in [
                        ("halo", 150.0),
                        ("Draf tetap tersedia saat akun berganti.", 540.0),
                        ("Draf tetap tersedia saat akun berganti.", 150.0),
                        ("Draf\nberpindah", 150.0),
                        ("  ", 150.0),
                    ] {
                        let mut rich = inline(text, font, false, &style::opaque_palette(true), font * leading);
                        rich.job.wrap.max_width = width;
                        let galley = ui.painter().layout_job(rich.job);
                        let frame = Rect::from_min_size(pos2(5.0, 7.0), galley.size() + padding * 2.0);
                        let label = centered_text_rect(frame, &galley);
                        assert!(frame.contains_rect(label));
                        if !text.trim().is_empty() {
                            let ink = galley.mesh_bounds.translate(label.min.to_vec2());
                            let top = ink.top() - frame.top();
                            let bottom = frame.bottom() - ink.bottom();
                            assert!((top - bottom).abs() < 0.01, "{font} pt {text:?}: {top} vs {bottom}");
                        }
                    }
                }
            }
        }).drop_without_applying_deltas();
    }
}
