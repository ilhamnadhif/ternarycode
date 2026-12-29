//! Native rich text for scripts that need bidi layout, system font matching
//! or color glyphs. All offsets into the source remain in logical order.
use super::*;
use cosmic_text::{Attrs, Buffer, Color, Cursor, Family, FontSystem, Metrics, Shaping, SwashCache, Weight, Wrap, fontdb};
use icu_properties::{CodePointMapData, CodePointSetData, props::{BidiControl, EmojiPresentation, Script}};
use std::sync::{Arc, OnceLock};
use unicode_segmentation::UnicodeSegmentation;

type Job = egui::text::LayoutJob;

fn fonts() -> parking_lot::MutexGuard<'static, (FontSystem, SwashCache)> {
    static FONTS: OnceLock<parking_lot::Mutex<(FontSystem, SwashCache)>> = OnceLock::new();
    FONTS.get_or_init(|| {
        let bundled = egui::FontDefinitions::default();
        let fallback = ["NotoEmoji-Regular", "emoji-icon-font", "Hack"].into_iter()
            .filter_map(|name| bundled.font_data.get(name))
            .map(|face| fontdb::Source::Binary(Arc::new(face.font.clone())));
        let sources = tc_term::fonts::MESSAGE_FONTS.iter()
            .map(|&data| fontdb::Source::Binary(Arc::new(data))).chain(fallback);
        parking_lot::Mutex::new((FontSystem::new_with_fonts(sources), SwashCache::new()))
    }).lock()
}

fn needs_shaping(ui: &Ui, job: &Job) -> bool {
    if job.text.is_ascii() { return false; }
    // Leave simple scripts on the normal selectable egui path. Use Unicode
    // properties instead of a fixed list of code point ranges for everything else.
    let scripts = CodePointMapData::<Script>::new();
    job.text.chars().filter(|c| !c.is_ascii()).any(|c| {
        CodePointSetData::new::<EmojiPresentation>().contains(c)
            || CodePointSetData::new::<BidiControl>().contains(c)
            || !matches!(scripts.get(c), Script::Common | Script::Latin | Script::Greek | Script::Cyrillic
                | Script::Han | Script::Hangul | Script::Hiragana | Script::Katakana)
    }) || ui.fonts_mut(|f| job.sections.iter().any(|span| {
        job.text[span.byte_range.start.0..span.byte_range.end.0]
            .chars().any(|c| !c.is_ascii() && !f.has_glyph(&span.format.font_id, c))
    }))
}

fn emoji_cluster(cluster: &str) -> bool {
    !cluster.contains('\u{fe0e}') && (cluster.contains(['\u{fe0f}', '\u{20e3}'])
        || cluster.chars().any(|ch| CodePointSetData::new::<EmojiPresentation>().contains(ch)))
}

#[cfg(target_os = "macos")]
const EMOJI: &str = "Apple Color Emoji";
#[cfg(windows)]
const EMOJI: &str = "Segoe UI Emoji";
#[cfg(not(any(target_os = "macos", windows)))]
const EMOJI: &str = "Noto Color Emoji";

fn attributes(fmt: &egui::TextFormat) -> Attrs<'static> {
    use tc_term::fonts::{MEDIUM, MONO, MONO_MEDIUM, MONO_SEMIBOLD, SEMIBOLD};
    let family = match &fmt.font_id.family {
        egui::FontFamily::Name(name) => name.as_ref(),
        egui::FontFamily::Monospace => MONO,
        _ => "",
    };
    let mono = matches!(family, MONO | MONO_MEDIUM | MONO_SEMIBOLD);
    let weight = match family {
        SEMIBOLD | MONO_SEMIBOLD => Weight::SEMIBOLD,
        MEDIUM | MONO_MEDIUM => Weight::MEDIUM,
        _ => Weight::NORMAL,
    };
    let mut attrs = Attrs::new().family(Family::Name(if mono { "JetBrains Mono" } else { "Inter" }))
        .weight(weight).color(Color::rgb(fmt.color.r(), fmt.color.g(), fmt.color.b()))
        .metrics(Metrics::new(fmt.font_id.size, fmt.line_height.unwrap_or(fmt.font_id.size * 1.5)));
    if fmt.italics { attrs = attrs.style(cosmic_text::Style::Italic); }
    attrs
}

pub(super) struct Layout {
    buffer: Buffer,
    pub(super) size: egui::Vec2,
    line_offsets: Vec<usize>,
    char_offsets: OnceLock<Vec<usize>>,
    // Upload a line only when visible. Tile long unwrapped source lines.
    textures: Vec<Vec<OnceLock<egui::TextureHandle>>>,
    scale: f32,
}

const TILE: usize = 2048;

impl Layout {
    fn new(job: &Job, scale: f32) -> Self {
        let fmt = &job.sections[0].format;
        let metrics = Metrics::new(fmt.font_id.size, fmt.line_height.unwrap_or(fmt.font_id.size * 1.5));
        let mut spans = Vec::new();
        for section in &job.sections {
            let format = &section.format;
            let attrs = attributes(format);
            let s = &job.text[section.byte_range.start.0..section.byte_range.end.0];
            // A joined emoji (family, skin tone, variation selector or flag)
            // must reach one shaper in one font, including any ASCII base.
            let mut from = 0;
            for (i, cluster) in s.grapheme_indices(true) {
                if emoji_cluster(cluster) {
                    if from < i { spans.push((&s[from..i], attrs.clone())); }
                    let emoji = attrs.clone().family(Family::Name(EMOJI))
                        .weight(Weight::NORMAL).style(cosmic_text::Style::Normal);
                    spans.push((cluster, emoji));
                    from = i + cluster.len();
                }
            }
            if from < s.len() { spans.push((&s[from..], attrs)); }
        }
        let mut fonts = fonts();
        let mut buffer = Buffer::new(&mut fonts.0, metrics);
        let wrap = job.wrap.max_width;
        buffer.set_size(wrap.is_finite().then_some(wrap.max(1.0)), None);
        buffer.set_wrap(if wrap.is_finite() { Wrap::WordOrGlyph } else { Wrap::None });
        buffer.set_rich_text(spans, &Attrs::new(), Shaping::Advanced, Some(cosmic_text::Align::Left));
        buffer.shape_until_scroll(&mut fonts.0, false);
        drop(fonts);

        let mut size = egui::Vec2::ZERO;
        let textures = buffer.layout_runs().map(|run| {
            size.x = size.x.max(run.line_w);
            size.y = run.line_top + run.line_height;
            let tiles = ((run.line_w * scale).ceil() as usize).div_ceil(TILE);
            (0..tiles).map(|_| OnceLock::new()).collect()
        }).collect();
        // Match the shaper's paragraph boundaries, including U+2029 and CRLF.
        let line_offsets = cosmic_text::BidiParagraphs::new(&job.text)
            .map(|s| s.as_ptr() as usize - job.text.as_ptr() as usize).collect();
        Self { buffer, size, textures, scale, line_offsets, char_offsets: OnceLock::new() }
    }

    fn cursor(&self, byte: usize) -> Cursor {
        let line = self.line_offsets.partition_point(|&i| i <= byte) - 1;
        Cursor::new(line, byte - self.line_offsets[line])
    }

    // Markdown uses character offsets. The shaper uses UTF-8 offsets.
    pub(super) fn char_boxes(&self, text: &str, start: usize, end: usize) -> Vec<Rect> {
        let offsets = self.char_offsets.get_or_init(|| {
            text.char_indices().map(|(i, _)| i).chain([text.len()]).collect()
        });
        self.boxes(offsets[start], offsets[end], egui::Pos2::ZERO)
    }

    fn boxes(&self, start: usize, end: usize, at: egui::Pos2) -> Vec<Rect> {
        let (a, b) = (self.cursor(start), self.cursor(end));
        let mut rects = Vec::new();
        for run in self.buffer.layout_runs().filter(|r| (a.line..=b.line).contains(&r.line_i)) {
            for (x, w) in run.highlight(a, b) {
                rects.push(Rect::from_min_size(at + vec2(x, run.line_top), vec2(w, run.line_height)));
            }
        }
        rects
    }

    fn hit(&self, position: egui::Vec2) -> Option<usize> {
        let cursor = self.buffer.hit(position.x, position.y)?;
        let text = self.buffer.lines.get(cursor.line)?.text();
        // Some fonts retain a zero-width glyph for the variation selector.
        // Keep it (and all modifiers) attached to its base when copying.
        let mut boundary = unicode_segmentation::GraphemeCursor::new(cursor.index, text.len(), true);
        let end = if boundary.is_boundary(text, 0).ok()? {
            cursor.index
        } else {
            boundary.next_boundary(text, 0).ok()??
        };
        Some(self.line_offsets.get(cursor.line)? + end)
    }

    pub(super) fn show(&self, ui: &mut Ui, job: &Job, rect: Option<Rect>) -> egui::Response {
        let sense = Sense::click_and_drag();
        let resp = match rect {
            Some(rect) => ui.interact(rect, ui.auto_id_with("shaped-text"), sense),
            None => {
                let (rect, mut resp) = ui.allocate_exact_size(self.size, sense);
                resp.rect = rect;
                resp
            }
        }.on_hover_cursor(CursorIcon::Text);
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, ui.is_enabled(), &job.text));
        let at = resp.rect.min;
        #[cfg(debug_assertions)]
        if std::env::var_os("TERNARYCODE_DEV_SCRIPT").is_some() {
            crate::devtest::record("chat-unicode", resp.rect);
        }

        // One active label. Store logical UTF-8 offsets, even for a reversed visual run.
        let key = egui::Id::new("shaped-message-selection");
        let id = resp.id.with(&job.text);
        let mut selection = ui.data(|d| d.get_temp::<(egui::Id, usize, usize)>(key));
        if ui.input(|i| i.pointer.any_pressed()) && selection.is_some() {
            ui.data_mut(|d| d.remove::<(egui::Id, usize, usize)>(key));
            selection = None;
        }
        if resp.double_clicked() || resp.triple_clicked() {
            selection = Some((id, 0, job.text.len()));
        } else if resp.dragged()
            && let Some(pointer) = resp.interact_pointer_pos()
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
            && let (Some(a), Some(b)) = (self.hit(origin - at), self.hit(pointer - at))
        {
            selection = Some((id, a.min(b), a.max(b)));
        }
        if let Some((owner, a, b)) = selection && owner == id {
            ui.data_mut(|d| d.insert_temp(key, (owner, a, b)));
            for r in self.boxes(a, b, at) {
                ui.painter().rect_filled(r, 0, ui.visuals().selection.bg_fill);
            }
            if ui.input(|i| i.events.contains(&egui::Event::Copy))
                && let Some(text) = job.text.get(a..b) && !text.is_empty()
            {
                ui.ctx().copy_text(text.into());
            }
        }
        self.paint(ui, at);
        for section in &job.sections {
            let stroke = section.format.strikethrough;
            if !stroke.is_empty() {
                for r in self.boxes(section.byte_range.start.0, section.byte_range.end.0, at) {
                    ui.painter().hline(r.x_range(), r.center().y, stroke);
                }
            }
        }
        resp
    }

    fn paint(&self, ui: &Ui, at: egui::Pos2) {
        use egui::emath::GuiRounding as _;
        let scale = self.scale;
        for (run, tiles) in self.buffer.layout_runs().zip(&self.textures) {
            let h = (run.line_height * scale).ceil() as usize;
            let w = (run.line_w * scale).ceil() as usize;
            for (i, tile) in tiles.iter().enumerate() {
                let left = i * TILE;
                let width = TILE.min(w - left);
                let origin = (at + vec2(left as f32 / scale, run.line_top)).round_to_pixels(scale);
                let rect = Rect::from_min_size(origin, vec2(width as f32, h as f32) / scale);
                if !ui.is_rect_visible(rect) { continue; }
                let texture = tile.get_or_init(|| {
                    let mut image = egui::ColorImage::filled([width, h], Color32::TRANSPARENT);
                    let mut guard = fonts();
                    let (system, cache) = &mut *guard;
                    if cache.image_cache.len() > 4096 { cache.image_cache.clear(); }
                    let baseline = (run.line_y - run.line_top) * scale;
                    for glyph in run.glyphs {
                        // Skip distant glyphs on very long unwrapped lines, allowing
                        // an em on either side for overhangs and combining marks.
                        let x = glyph.x * scale - left as f32;
                        let em = glyph.font_size * scale;
                        if x > width as f32 + em || x + glyph.w * scale < -em { continue; }
                        let g = glyph.physical((-(left as f32), baseline), scale);
                        let color = glyph.color_opt.unwrap_or(Color::rgb(255, 255, 255));
                        cache.with_pixels(system, g.cache_key, color, |x, y, c| {
                            let (x, y) = ((g.x + x) as usize, (g.y + y) as usize);
                            if x < width && y < h && c.a() != 0 {
                                let pixel = &mut image[(x, y)];
                                *pixel = pixel.blend(Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), c.a()));
                            }
                        });
                    }
                    drop(guard);
                    ui.ctx().load_texture("message-line", image, egui::TextureOptions::LINEAR)
                });
                ui.painter().image(texture.id(), rect, Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)), Color32::WHITE);
            }
        }
    }
}

#[derive(Default)]
struct Shape;

impl egui::cache::ComputerMut<(&Job, u32), Arc<Layout>> for Shape {
    fn compute(&mut self, (job, scale): (&Job, u32)) -> Arc<Layout> {
        Arc::new(Layout::new(job, f32::from_bits(scale)))
    }
}

pub(super) fn layout(ui: &Ui, job: &Job) -> Option<Arc<Layout>> {
    if job.sections.is_empty() || !needs_shaping(ui, job) { return None; }
    type Cache = egui::cache::FrameCache<Arc<Layout>, Shape>;
    let scale = ui.ctx().pixels_per_point().to_bits();
    Some(ui.memory_mut(|m| m.caches.cache::<Cache>().get((job, scale)).clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(text: &str, width: f32) -> Job {
        let mut job = inline(text, 14.0, false, &style::opaque_palette(true), 22.4).job;
        job.wrap.max_width = width;
        job
    }

    #[test]
    fn presentation_selectors_and_joined_emoji_stay_together() {
        for cluster in ["❤️", "👩🏽‍💻", "1️⃣", "🇮🇩", "⬜", "🟩"] {
            assert_eq!(cluster.graphemes(true).count(), 1);
            assert!(emoji_cluster(cluster));
        }
        for cluster in ["1", "█", "❤︎", "x"] {
            assert!(!emoji_cluster(cluster));
        }
    }

    #[test]
    fn wrapped_selection_preserves_logical_offsets_across_scripts() {
        let job = sample("🟩 88,9%\nمرحبا بالعالم\u{2029}你好 [read more about this file](notes.txt)", 75.0);
        let layout = Layout::new(&job, 1.0);
        assert_eq!(layout.buffer.is_rtl(1), Some(true));
        let start = job.text.find("read").unwrap();
        assert_eq!(layout.cursor(start).line, 2);
        let rects = layout.char_boxes(&job.text, job.text[..start].chars().count(), job.text.chars().count());
        assert!(rects.len() > 1);
        for r in rects {
            let offset = layout.hit(r.center().to_vec2()).unwrap();
            assert!(job.text.is_char_boundary(offset) && offset >= start);
        }
        let arabic = job.text.find("مرحبا").unwrap();
        let end = arabic + "مرحبا".len();
        let r = layout.boxes(arabic, end, egui::Pos2::ZERO)[0];
        let a = layout.hit(r.right_center().to_vec2() - vec2(0.1, 0.)).unwrap();
        let b = layout.hit(r.left_center().to_vec2() + vec2(0.1, 0.)).unwrap();
        assert_eq!(&job.text[a..b], "مرحبا");
    }

    #[test]
    fn dragging_rtl_text_copies_the_original_string() {
        let ctx = egui::Context::default();
        let job = sample("مرحبا بالعالم", 400.0);
        let layout = Layout::new(&job, 1.0);
        let mut rect = Rect::NOTHING;
        let mut frame = |events| {
            let input = egui::RawInput { events, ..Default::default() };
            let mut output = ctx.run_ui(input, |ui| rect = layout.show(ui, &job, None).rect);
            output.textures_delta.clear();
            (rect, output)
        };
        let (r, _) = frame(Vec::new());
        let start = r.right_center() - vec2(0.1, 0.);
        let end = r.left_center() + vec2(0.1, 0.);
        let mouse = |pos, pressed| egui::Event::PointerButton {
            pos, pressed, button: egui::PointerButton::Primary, modifiers: Default::default(),
        };
        frame(vec![egui::Event::PointerMoved(start), mouse(start, true)]);
        frame(vec![egui::Event::PointerMoved(end)]);
        frame(vec![mouse(end, false)]);
        let (_, output) = frame(vec![egui::Event::Copy]);
        assert!(output.platform_output.commands.iter().any(|command| {
            matches!(command, egui::OutputCommand::CopyText(s) if s == &job.text)
        }));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn apple_emoji_and_multilingual_text_produce_real_glyphs() {
        for s in ["🟩", "⬜", "👩🏽‍💻", "🇮🇩", "❤️"] {
            let layout = Layout::new(&sample(s, 300.0), 2.0);
            let run = layout.buffer.layout_runs().next().unwrap();
            let visible: Vec<_> = run.glyphs.iter().filter(|g| g.w > 0.0).collect();
            assert_eq!(visible.len(), 1, "{s}: {:?}", run.glyphs);
            let edge = vec2(run.line_w - 0.1, run.line_height * 0.5);
            assert_eq!(layout.hit(edge), Some(s.len()), "{s}");
            let key = visible[0].physical((0., 0.), 2.0).cache_key;
            let (system, cache) = &mut *fonts();
            let image = cache.get_image(system, key).as_ref().unwrap();
            assert_eq!(image.content, cosmic_text::SwashContent::Color, "{s}");
            assert!(image.data.as_chunks::<4>().0.iter().any(|pixel| pixel[3] != 0));
        }
        let job = sample("████░ 88,9% 中文 日本語 한국어 العربية עברית नमस्ते ไทย", 500.0);
        let layout = Layout::new(&job, 2.0);
        for run in layout.buffer.layout_runs() {
            for glyph in run.glyphs {
                assert_ne!(glyph.glyph_id, 0, "{}", &run.text[glyph.start..glyph.end]);
            }
        }
    }
}
