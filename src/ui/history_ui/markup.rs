//! Project forge text into the app's native Markdown blocks. Keep HTML inert:
//! no web view, external resources, local file links or executable content.
use std::cell::RefCell;
use std::sync::Arc;

use eframe::egui::{self, Align2, Sense, Ui, vec2};
use html5ever::tokenizer::{BufferQueue, StartTag, Token, TokenSink, TokenSinkResult, Tokenizer};
use pulldown_cmark::{Event, Parser, Tag, TagEnd};

use super::{Asks, icons, style, t};

#[derive(Debug, PartialEq)]
enum Block {
    Text(String),
    Details { label: String, open: bool },
    End,
}

#[derive(Default)]
struct Document {
    blocks: Vec<Block>,
    text: String,
    summary: bool,
    hidden: bool,
    pre: bool,
    href: Option<String>,
}

impl Document {
    fn flush(&mut self) {
        if self.text.contains("[//]:") {
            self.text = self.text.lines().filter(|line| !line.trim_start().starts_with("[//]: # (")).collect::<Vec<_>>().join("\n");
        }
        if !self.text.trim().is_empty() {
            self.blocks.push(Block::Text(std::mem::take(&mut self.text)));
        }
        self.text.clear();
    }

    fn append(&mut self, s: &str) {
        if self.hidden {
            return;
        }
        if self.summary && let Some(Block::Details { label, .. }) = self.blocks.last_mut() {
            label.push_str(s);
        } else {
            self.text.push_str(s);
        }
    }

    fn html(&mut self, src: &str) {
        let input = BufferQueue::default();
        input.push_back(src.into());
        let tokenizer = Tokenizer::new(Html(RefCell::new(self)), Default::default());
        let _ = tokenizer.feed(&input);
        tokenizer.end();
    }
}

struct Html<'a>(RefCell<&'a mut Document>);

impl TokenSink for Html<'_> {
    type Handle = ();

    fn process_token(&self, token: Token, _: u64) -> TokenSinkResult<()> {
        let mut doc = self.0.borrow_mut();
        match token {
            Token::CharacterTokens(text) => doc.append(&text),
            Token::TagToken(tag) => {
                let start = tag.kind == StartTag;
                let attr = |key: &str| tag.attrs.iter().find(|a| &*a.name.local == key).map(|a| a.value.as_ref());
                match tag.name.as_ref() {
                    "script" | "style" | "template" => doc.hidden = start,
                    _ if doc.hidden => {}
                    "details" => {
                        doc.flush();
                        doc.summary = false;
                        doc.blocks.push(if start {
                            Block::Details { label: String::new(), open: attr("open").is_some() }
                        } else {
                            Block::End
                        });
                    }
                    "summary" => doc.summary = start,
                    _ if doc.summary => {}
                    "br" | "div" | "tr" => doc.append("\n"),
                    "p" | "blockquote" | "ul" | "ol" => doc.append("\n\n"),
                    "hr" => doc.append("\n\n---\n\n"),
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => doc.append(if start { "\n### " } else { "\n\n" }),
                    "li" => doc.append(if start { "\n- " } else { "\n" }),
                    "td" | "th" if !start => doc.append("   "),
                    "pre" => {
                        doc.pre = start;
                        doc.append(if start { "\n\n```\n" } else { "\n```\n\n" });
                    }
                    "code" | "kbd" if !doc.pre => doc.append("`"),
                    "strong" | "b" => doc.append("**"),
                    "em" | "i" => doc.append("*"),
                    "del" | "s" => doc.append("~~"),
                    "img" => doc.append(attr("alt").unwrap_or_default()),
                    "a" if start => {
                        doc.href = attr("href").filter(|url| crate::platform::web_url(url)).map(str::to_owned);
                        if doc.href.is_some() {
                            doc.append("[");
                        }
                    }
                    "a" => {
                        if let Some(url) = doc.href.take() {
                            doc.append(&format!("](<{url}>)"));
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        TokenSinkResult::Continue
    }
}

fn parse(src: &str) -> Vec<Block> {
    let mut doc = Document::default();
    let mut cursor = 0;
    let mut linked = false;
    // Only tokenize actual HTML ranges. Examples in code fences and inline code
    // must survive verbatim, even when they contain tags or bot directives.
    for (event, span) in Parser::new(src).into_offset_iter() {
        if span.start < cursor {
            continue;
        }
        match event {
            Event::Start(Tag::HtmlBlock) | Event::InlineHtml(_) => {
                doc.append(&src[cursor..span.start]);
                doc.html(&src[span.clone()]);
            }
            Event::Start(Tag::Link { .. }) => { linked = true; continue; }
            Event::End(TagEnd::Link) => { linked = false; continue; }
            Event::Start(Tag::Image { .. }) if linked => {
                // Keep the enclosing link on a badge's accessible name.
                doc.append(&src[cursor..span.start]);
                for part in Parser::new(&src[span.clone()]) {
                    if let Event::Text(s) | Event::Code(s) = part {
                        doc.append(&s);
                    }
                }
            }
            Event::Start(Tag::CodeBlock(_)) => {
                doc.append(&src[cursor..span.start]);
                doc.flush();
                doc.blocks.push(Block::Text(src[span.clone()].to_owned()));
            }
            _ => continue,
        }
        cursor = span.end;
    }
    doc.append(&src[cursor..]);
    doc.flush();
    doc.blocks
}

#[derive(Default)]
struct Parse;

impl egui::cache::ComputerMut<&str, Arc<Vec<Block>>> for Parse {
    fn compute(&mut self, src: &str) -> Arc<Vec<Block>> {
        Arc::new(parse(src))
    }
}

pub(super) fn show(ui: &mut Ui, text: &str, asks: &mut Asks) {
    type Cache = egui::cache::FrameCache<Arc<Vec<Block>>, Parse>;
    // A CLI can return many pages of logs in every review comment.
    let limit_id = ui.make_persistent_id("history-preview-limit");
    let limit = ui.data(|d| d.get_temp(limit_id)).unwrap_or(8192usize);
    let preview = &text[..text.floor_char_boundary(limit)];
    let blocks = ui.memory_mut(|m| m.caches.cache::<Cache>().get(preview).clone());
    let p = style::pal(ui);
    let mut skip = 0usize;
    let mut depth = 0usize;
    let mut link = None;
    let copy_id = ui.make_persistent_id("history-copy");
    let mut copied = ui.data(|d| d.get_temp(copy_id));
    for (i, block) in blocks.iter().enumerate() {
        let id = ui.make_persistent_id(i);
        match block {
            Block::End => {
                skip = skip.saturating_sub(1);
                depth = depth.saturating_sub(1);
            }
            Block::Details { label, open } => {
                depth += 1;
                if skip > 0 {
                    skip += 1;
                    continue;
                }
                let mut expanded = ui.data(|d| d.get_temp(id)).unwrap_or(*open);
                let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
                #[cfg(debug_assertions)]
                crate::devtest::record(format!("history-fold:{i}"), row);
                if resp.clicked() {
                    expanded = !expanded;
                    ui.data_mut(|d| d.insert_temp(id, expanded));
                }
                if resp.hovered() {
                    ui.painter().rect_filled(row, 5, p.hover);
                }
                resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                let at = row.left_center() + vec2(10.0, 0.0);
                let icon = if expanded { icons::CARET_DOWN } else { icons::CARET_RIGHT };
                ui.painter().text(at, Align2::CENTER_CENTER, icon, style::icon_font(13.0), p.text_muted);
                let label = if label.trim().is_empty() { t("Details") } else { label.trim() };
                let mut job = egui::text::LayoutJob::simple_singleline(label.into(), style::medium(style::BODY), p.text);
                job.wrap = egui::text::TextWrapping::truncate_at_width((row.width() - 28.0).max(1.0));
                let g = ui.painter().layout_job(job);
                ui.painter().galley(at + vec2(14.0, -g.size().y * 0.5), g, p.text);
                if !expanded {
                    skip = 1;
                }
            }
            Block::Text(s) if skip == 0 => {
                let left = if depth > 0 { 24 } else { 0 };
                egui::Frame::NONE.inner_margin(egui::Margin { left, ..Default::default() }).show(ui, |ui| {
                    super::super::chat_ui::render_markdown_prose(ui, id.value(), s.trim(), 14.0, &p, &mut copied, &mut link);
                });
            }
            _ => {}
        }
    }
    if preview.len() < text.len() && super::kit::button_ex(ui, super::kit::Kind::Ghost, Some(icons::CARET_DOWN), t("Show more"), true).clicked() {
        ui.data_mut(|d| d.insert_temp(limit_id, limit.saturating_mul(2)));
    }
    if let Some(copied) = copied {
        ui.data_mut(|d| d.insert_temp(copy_id, copied));
    }
    if let Some(url) = link.filter(|url| crate::platform::web_url(url)) {
        asks.open_url = Some(url);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dependabot_details_stay_separate_from_the_enclosing_markdown() {
        let blocks = parse(concat!(
            "Bumps [tool](https://example.com/tool) to 2.\r\n",
            "<details><summary>Release notes</summary>\r\n",
            "<blockquote><h2>What's new</h2><ul><li>Fix <code>429</code> &amp; retry</li></ul></blockquote>\r\n",
            "</details>\r\n<details open><summary>Commits</summary>",
            "<a href='https://example.com/c'>abcd</a></details>\r\n\r\n",
            "[![Compatibility](https://example.com/badge)](https://example.com/help)\n\n",
            "[//]: # (dependabot-automerge-start)\n[//]: # (dependabot-automerge-end)"
        ));
        assert!(matches!(blocks.as_slice(), [
            Block::Text(intro), Block::Details { label, open: false }, Block::Text(notes), Block::End,
            Block::Details { label: commits, open: true }, Block::Text(link), Block::End, Block::Text(outro)
        ] if intro.contains("[tool]") && label == "Release notes" && notes.contains("- Fix `429` & retry")
            && commits == "Commits" && link.trim() == "[abcd](<https://example.com/c>)"
            && outro.trim() == "[Compatibility](https://example.com/help)"), "{blocks:?}");
    }

    #[test]
    fn preserve_examples_but_skip_markup_and_unsafe_destinations() {
        let src = "`<details>` and <strong>bold</strong>\n\n```html\n<details>test</details>\n```\n\n\
            <script>ignored()</script>\n\n<!-- metadata -->\n\n<a href='file:///etc/passwd'>caption</a>";
        let blocks = parse(src);
        let mut text = String::new();
        for block in blocks {
            let Block::Text(s) = block else { panic!("code sample became a disclosure") };
            text.push_str(&s);
        }
        assert!(text.contains("`<details>` and **bold**"));
        assert!(text.contains("```html\n<details>test</details>"));
        assert!(text.contains("caption"));
        assert!(!text.contains("ignored") && !text.contains("file:") && !text.contains("metadata"));
    }

    #[test]
    fn nested_details_work_across_markdown_paragraphs() {
        let blocks = parse("<details>\n<summary>Outer</summary>\n\n- [x] Done\n\n<details><summary>Inner</summary>Nested</details>\n</details>\n\nAfter");
        assert!(matches!(blocks.as_slice(), [
            Block::Details { .. }, Block::Text(list), Block::Details { .. }, Block::Text(_),
            Block::End, Block::End, Block::Text(after)
        ] if list.trim() == "- [x] Done" && after.trim() == "After"), "{blocks:?}");
    }
}
