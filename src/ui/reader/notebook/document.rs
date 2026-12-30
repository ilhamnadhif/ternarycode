//! A plain text edit replaces just the source value. Keep the exact bytes of
//! unrelated metadata, attachments, large outputs, and extensions we don't know.
use super::{Block, Kind, MAX_BYTES, MAX_CELLS, MAX_JSON_MARKERS, MAX_TEXT, multiline};
use crate::i18n::t;
use serde::Deserialize;
use serde_json::{Value, json, value::RawValue};
use std::ops::Range;

pub(super) const EMPTY: &str = "{\n \"cells\": [],\n \"metadata\": {},\n \"nbformat\": 4,\n \"nbformat_minor\": 5\n}\n";
pub(super) const MAX_SOURCE: usize = 128 << 10;

#[derive(Deserialize)]
struct Envelope<'a> {
    #[serde(borrow)]
    cells: &'a RawValue,
}

#[derive(Deserialize)]
struct Source<'a> {
    #[serde(borrow)]
    source: Option<&'a RawValue>,
}

pub(super) struct Cell {
    pub block: usize,
    pub text: String,
    pub editable: bool,
    pub deletable: bool,
    pub id: Option<String>,
    pub range: Range<usize>,
    source: Option<Range<usize>>,
    array: bool,
}

pub(super) struct Document {
    pub cells: Vec<Cell>,
    array: Range<usize>,
    ids: bool,
    markers: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Change {
    AddCode, AddText, Duplicate, Delete, Up, Down, Clear, Convert,
}

fn span(input: &[u8], value: &RawValue) -> Range<usize> {
    // RawValue borrows from the input slice, including when deserialized via
    // an outer borrowed raw value.
    let start = value.get().as_ptr() as usize - input.as_ptr() as usize;
    start..start + value.get().len()
}

pub(super) fn markers(bytes: &[u8]) -> usize {
    bytes.iter().filter(|c| matches!(c, b'[' | b'{' | b',')).take(MAX_JSON_MARKERS + 1).count()
}

pub(super) fn valid_size(text: &str) -> bool {
    text.len() <= MAX_BYTES && markers(text.as_bytes()) <= MAX_JSON_MARKERS
}

fn stored_source(text: &str, array: bool) -> Value {
    if array {
        Value::Array(text.split_inclusive('\n').map(|line| Value::String(line.into())).collect())
    } else {
        Value::String(text.into())
    }
}

fn shift(range: &mut Range<usize>, delta: isize) {
    range.start = range.start.saturating_add_signed(delta);
    range.end = range.end.saturating_add_signed(delta);
}

pub(super) fn body(text: &str) -> &str {
    let s = text.trim_start_matches('\u{feff}');
    if s.trim().is_empty() { EMPTY } else { s }
}

impl Document {
    pub fn parse(input: &[u8], data: &Value, blocks: &[Block], markers: usize) -> Option<Self> {
        if data.get("nbformat").is_some_and(|v| v.as_u64() != Some(4)) { return None; }
        let layout: Envelope = serde_json::from_slice(input).ok()?;
        let raw: Vec<&RawValue> = serde_json::from_str(layout.cells.get()).ok()?;
        let mut cells = Vec::with_capacity(raw.len());
        let mut starts = blocks.iter().enumerate().filter_map(|(i, b)| matches!(b.kind,
            Kind::Input(_) | Kind::Markdown | Kind::Raw | Kind::Unsupported).then_some(i));
        for (index, value) in raw.into_iter().enumerate() {
            let cell = &data["cells"][index];
            let block = starts.next()?;
            let source = serde_json::from_str::<Source>(value.get()).ok()?.source;
            let array = cell["source"].is_array();
            let text = multiline(&cell["source"]);
            let editable = source.is_some() && (cell["source"].is_string()
                || cell["source"].as_array().is_some_and(|a| a.iter().all(Value::is_string)))
                && !matches!(blocks[block].kind, Kind::Unsupported)
                && text.len() <= MAX_SOURCE && cell["metadata"]["editable"] != false;
            cells.push(Cell {
                block, text, editable, deletable: cell["metadata"]["deletable"] != false,
                id: cell["id"].as_str().map(String::from),
                range: span(input, value), source: source.map(|s| span(input, s)), array,
            });
        }
        Some(Self { cells, markers, array: span(input, layout.cells), ids: data["nbformat_minor"].as_u64().unwrap_or(0) >= 5 })
    }

    pub fn at_line(&self, text: &str, line: usize) -> Option<usize> {
        let start = body(text).split_inclusive('\n').take(line).map(str::len).sum::<usize>();
        let i = self.cells.partition_point(|c| c.range.end <= start);
        (!self.cells.is_empty()).then(|| i.min(self.cells.len() - 1))
    }

    pub fn replace(&mut self, buffer: &str, index: usize, text: &str) -> Result<String, &'static str> {
        let cell = &self.cells[index];
        if !cell.editable { return Err(t("This cell is read-only.")); }
        let range = cell.source.clone().ok_or(t("This cell has no editable source."))?;
        if text.len() > MAX_SOURCE || self.cells.iter().enumerate().filter(|(i, _)| *i != index)
            .map(|(_, c)| c.text.len()).sum::<usize>() + text.len() > MAX_TEXT {
            return Err(t("Cell or notebook text exceeds the editing limit."));
        }
        let encoded = stored_source(text, cell.array).to_string();
        // Only the source token changed. Avoid rescanning every embedded image on each keystroke.
        let raw = body(buffer);
        let size = buffer.len() - range.len() + encoded.len();
        let count = self.markers - markers(&raw.as_bytes()[range.clone()]) + markers(encoded.as_bytes());
        if size > MAX_BYTES || count > MAX_JSON_MARKERS {
            return Err(t("This edit would exceed the notebook size limit."));
        }
        let mut next = String::with_capacity(size);
        next.push_str(&buffer[..buffer.len() - raw.len() + range.start]);
        next.push_str(&encoded);
        next.push_str(&raw[range.end..]);
        let delta = encoded.len() as isize - range.len() as isize;
        self.markers = count;
        self.array.end = self.array.end.saturating_add_signed(delta);
        let cell = &mut self.cells[index];
        cell.range.end = cell.range.end.saturating_add_signed(delta);
        cell.source = Some(range.start..range.start + encoded.len());
        cell.text = text.to_owned();
        for other in &mut self.cells[index + 1..] {
            shift(&mut other.range, delta);
            if let Some(range) = &mut other.source { shift(range, delta); }
        }
        Ok(next)
    }

    fn assign_id(&self, cell: &mut Value) {
        if self.ids || cell.get("id").is_some() {
            loop {
                let id = crate::companion::random_token(12);
                if self.cells.iter().all(|c| c.id.as_ref() != Some(&id)) {
                    cell["id"] = Value::String(id);
                    break;
                }
            }
        }
    }

    pub fn can(&self, index: usize, op: Change) -> bool {
        let cell = self.cells.get(index);
        match op {
            Change::AddText | Change::AddCode => self.cells.len() < MAX_CELLS,
            Change::Duplicate => cell.is_some() && self.cells.len() < MAX_CELLS,
            Change::Delete => cell.is_some_and(|c| c.deletable),
            Change::Up => cell.is_some() && index > 0,
            Change::Down => index + 1 < self.cells.len(),
            Change::Clear | Change::Convert => cell.is_some_and(|c| c.editable),
        }
    }

    pub fn change(&self, buffer: &str, mut index: usize, op: Change) -> Result<(String, usize), &'static str> {
        if !self.can(index, op) { return Err(t("This action is unavailable for the selected cell.")); }
        let raw = body(buffer);
        let mut cells: Vec<_> = self.cells.iter().map(|c| &raw[c.range.clone()]).collect();
        let replacement;
        match op {
            Change::AddCode | Change::AddText | Change::Duplicate => {
                let mut cell = match op {
                    Change::Duplicate => serde_json::from_str(cells[index]).map_err(|_| t("Could not duplicate cell."))?,
                    Change::AddCode => json!({"cell_type":"code","execution_count":null,"metadata":{},"outputs":[],"source":[]}),
                    _ => json!({"cell_type":"markdown","metadata":{},"source":[]}),
                };
                self.assign_id(&mut cell);
                replacement = cell.to_string();
                index = (index + 1).min(cells.len());
                cells.insert(index, &replacement);
            }
            Change::Delete => { cells.remove(index); index = index.min(cells.len().saturating_sub(1)); }
            Change::Up => { cells.swap(index, index - 1); index -= 1; }
            Change::Down => { cells.swap(index, index + 1); index += 1; }
            Change::Clear | Change::Convert => {
                let mut cell: Value = serde_json::from_str(cells[index]).map_err(|_| t("Could not read cell."))?;
                if op == Change::Convert && cell["cell_type"] == "code" {
                    cell["cell_type"] = json!("markdown");
                    let map = cell.as_object_mut().unwrap();
                    map.remove("outputs");
                    map.remove("execution_count");
                } else {
                    if cell.get("attachments").is_some() {
                        return Err(t("Keep this cell as text to preserve its attachments."));
                    }
                    cell["cell_type"] = json!("code");
                    cell["outputs"] = json!([]);
                    cell["execution_count"] = Value::Null;
                }
                replacement = cell.to_string();
                cells[index] = &replacement;
            }
        }
        let mut next = raw.to_owned();
        next.replace_range(self.array.clone(), &format!("[\n  {}\n ]", cells.join(",\n  ")));
        if !valid_size(&next) { return Err(t("This change would exceed the notebook size limit.")); }
        Ok((with_bom(buffer, next), index))
    }
}

pub(super) fn with_bom(buffer: &str, mut text: String) -> String {
    if buffer.starts_with('\u{feff}') { text.insert(0, '\u{feff}'); }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::parse;

    fn doc(text: &str) -> Document {
        parse(text.as_bytes()).document.unwrap()
    }

    #[test]
    fn editing_only_replaces_the_source_token_even_after_offsets_move() {
        let original = concat!("\u{feff}", r#"{ "metadata": {"precision":1.0000000000000000002001}, "cells" : [
            {"cell_type":"code","source": ["x", "+1"], "outputs":[{"text":"untouched"}]},
            {"cell_type":"markdown","attachments":{"p":{"image/png":"AAA"}},"source":"hello"}
        ] }"#);
        let mut d = doc(original);
        let a = d.replace(original, 0, "print('🍵')\n123\n").unwrap();
        let b = d.replace(&a, 1, "你好 · مرحبا").unwrap();
        let c = d.replace(&b, 0, "a").unwrap();
        assert_eq!(c, original.replace(r#"["x", "+1"]"#, r#"["a"]"#).replace("hello", "你好 · مرحبا"));
        assert_eq!(doc(&b).cells[0].text, "print('🍵')\n123\n");
        assert!(d.change(&c, 1, Change::Convert).is_err());
        let (next, i) = d.change(&c, 1, Change::Up).unwrap();
        assert_eq!(i, 0);
        assert_eq!(doc(&next).cells[0].text, "你好 · مرحبا");
        assert!(next.contains("1.0000000000000000002001"));
    }

    #[test]
    fn empty_to_new_cells_to_duplicate_move_convert_and_delete() {
        let (a, first) = doc("").change("", 0, Change::AddCode).unwrap();
        assert_eq!(first, 0);
        let a = doc(&a).replace(&a, 0, "total = 42").unwrap();
        let (b, i) = doc(&a).change(&a, 0, Change::Duplicate).unwrap();
        let d = doc(&b);
        assert_eq!(i, 1);
        assert!(d.cells[0].id.is_some() && d.cells[0].id != d.cells[1].id);
        let (b, _) = d.change(&b, 0, Change::Convert).unwrap();
        let (b, i) = doc(&b).change(&b, 0, Change::Down).unwrap();
        assert_eq!(i, 1);
        let v: Value = serde_json::from_str(&b).unwrap();
        assert_eq!(v["cells"][1]["cell_type"], "markdown");
        assert!(v["cells"][1].get("outputs").is_none());
        let (b, _) = doc(&b).change(&b, 1, Change::Delete).unwrap();
        let (b, _) = doc(&b).change(&b, 0, Change::Delete).unwrap();
        assert!(doc(&b).cells.is_empty());
        assert!(doc(&b).change(&b, 0, Change::AddText).is_ok());
    }

    #[test]
    fn protected_and_unsupported_sources_cannot_be_overwritten() {
        let text = r#"{"cells":[
            {"cell_type":"markdown","source":"hello","metadata":{"editable":false,"deletable":false}},
            {"cell_type":"code","source":["valid",1]},
            {"cell_type":"custom","source":["x"]},
            {"cell_type":"code","source":"a"}]}"#;
        let mut d = doc(text);
        assert!(d.change(text, 0, Change::Delete).is_err());
        for i in 0..3 { assert!(d.replace(text, i, "changed").is_err()); }
        assert!(d.replace(text, 3, &"a".repeat(MAX_SOURCE + 1)).is_err());
        assert_eq!(d.replace(text, 3, "b").unwrap(), text.replace("\"a\"", "\"b\""));
        assert!(parse(br#"{"nbformat":5,"cells":[]}"#).document.is_none());
        assert!(parse(br#"{"cells":[{"source":"a","source":"b"}]}"#).document.is_none());
    }

    #[test]
    fn complexity_budget_tracks_the_changed_source_and_rejects_overflow_atomically() {
        let original = serde_json::json!({
            "cells": [{"cell_type":"code", "source":["x"]}],
            "metadata":{"extension":",".repeat(MAX_JSON_MARKERS - 20)},
        }).to_string();
        let mut d = doc(&original);
        let a = d.replace(&original, 0, "a,b\nc").unwrap();
        assert_eq!(d.markers, markers(a.as_bytes()));
        assert!(d.replace(&a, 0, &",".repeat(24)).is_err());
        assert_eq!(d.markers, markers(a.as_bytes()));
        assert_eq!(d.replace(&a, 0, "x").unwrap(), original);
    }

    #[test]
    fn saved_outputs_are_retained_until_explicit_clear() {
        let text = r#"{"cells":[{"cell_type":"code","source":"a","execution_count":3,"outputs":[{"text":"x"}]}]}"#;
        let edited = doc(text).replace(text, 0, "a + b").unwrap();
        assert!(edited.contains(r#""outputs":[{"text":"x"}]"#));
        let (cleared, _) = doc(&edited).change(&edited, 0, Change::Clear).unwrap();
        let v: Value = serde_json::from_str(&cleared).unwrap();
        assert_eq!(v["cells"][0]["outputs"], json!([]));
        assert_eq!(v["cells"][0]["execution_count"], Value::Null);
        assert_eq!(v["cells"][0]["source"], "a + b");
    }
}
