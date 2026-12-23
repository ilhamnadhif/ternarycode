//! Spreadsheets (xlsx, xlsm, xlsb, xls, ods) and CSV as tables of display text.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use calamine::{Data, Reader, Sheets, open_workbook, open_workbook_auto};
use quick_xml::events::Event;

/// Cells kept per sheet; the rest is cut (the viewer says so).
pub const MAX_CELLS: usize = 2_000_000;
/// Total cells kept across all sheets of one workbook.
const WORKBOOK_MAX_CELLS: usize = 4_000_000;
/// Rows looked at to size the columns.
const WIDTH_SAMPLE: usize = 1000;

#[derive(Debug, Default)]
pub struct Workbook {
    pub sheets: Vec<Sheet>,
}

/// A cell as it is shown.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Cell {
    #[default]
    Empty,
    Text(Box<str>),
    /// A number (or date), formatted; shown right-aligned.
    Number(Box<str>),
    Bool(bool),
    Error(Box<str>),
}

impl Cell {
    pub fn text(&self) -> &str {
        match self {
            Cell::Empty => "",
            Cell::Text(s) | Cell::Number(s) | Cell::Error(s) => s,
            Cell::Bool(true) => "TRUE",
            Cell::Bool(false) => "FALSE",
        }
    }
}

#[derive(Debug, Default)]
pub struct Sheet {
    pub name: String,
    pub rows: usize,
    pub cols: usize,
    /// Row and column (0-based) of the first cell kept, so labels read as in the file (a sheet
    /// that starts at C5 shows C and 5).
    pub origin: (u32, u32),
    cells: Vec<Cell>,
    /// Each column's width in characters (its longest text among the first rows).
    pub widths: Vec<u16>,
    /// Rows were left out (too many cells).
    pub truncated: bool,
    /// The sheet could not be read.
    pub error: Option<String>,
}

impl Sheet {
    pub fn cell(&self, row: usize, col: usize) -> &Cell {
        static EMPTY: Cell = Cell::Empty;
        if row >= self.rows || col >= self.cols {
            return &EMPTY;
        }
        self.cells.get(row * self.cols + col).unwrap_or(&EMPTY)
    }

    fn from_rows(name: String, origin: (u32, u32), rows: impl Iterator<Item = Vec<Cell>>) -> Self {
        Self::from_rows_with_cap(name, origin, rows, MAX_CELLS)
    }

    fn from_rows_with_cap(name: String, origin: (u32, u32), rows: impl Iterator<Item = Vec<Cell>>, cap: usize) -> Self {
        let mut grid: Vec<Vec<Cell>> = Vec::new();
        let mut cols = 0;
        let mut truncated = false;
        for row in rows {
            let new_cols = cols.max(row.len());
            let eff_cols = new_cols.max(1);
            if (grid.len() + 1).checked_mul(eff_cols).is_none_or(|t| t > cap) {
                truncated = true;
                break;
            }
            cols = new_cols;
            grid.push(row);
        }
        // Trailing empty rows and columns are noise (a stray format far down the sheet).
        while grid.last().is_some_and(|r| r.iter().all(|c| *c == Cell::Empty)) {
            grid.pop();
        }
        while cols > 0 && grid.iter().all(|r| r.get(cols - 1).is_none_or(|c| *c == Cell::Empty)) {
            cols -= 1;
        }
        let mut widths = vec![3u16; cols];
        for row in grid.iter().take(WIDTH_SAMPLE) {
            for (c, cell) in row.iter().take(cols).enumerate() {
                let n = cell.text().chars().take(60).count() as u16;
                widths[c] = widths[c].max(n);
            }
        }
        let rows = grid.len();
        let mut cells = Vec::with_capacity(rows * cols);
        for mut row in grid {
            let end = cells.len() + cols;
            cells.extend(row.drain(..row.len().min(cols)));
            cells.resize(end, Cell::Empty);
        }
        Sheet { name, rows, cols, origin, cells, widths, truncated, error: None }
    }
}

/// "A", "B", … "Z", "AA", … for a 0-based column.
pub fn column_name(mut c: u32) -> String {
    let mut out = Vec::new();
    loop {
        out.push(b'A' + (c % 26) as u8);
        if c < 26 {
            break;
        }
        c = c / 26 - 1;
    }
    out.reverse();
    String::from_utf8(out).unwrap_or_default()
}

/// A number the way a spreadsheet shows it by default: whole numbers without decimals, others
/// with up to 10 significant digits, very big or small ones in scientific notation.
pub fn format_number(v: f64) -> String {
    if !v.is_finite() {
        return v.to_string();
    }
    if v == v.trunc() && v.abs() < 1e15 {
        return format!("{v:.0}");
    }
    let mag = v.abs();
    if !(1e-5..1e15).contains(&mag) {
        return format!("{v:.4e}");
    }
    let int_digits = (mag.log10().floor() as i32 + 1).max(1);
    let decimals = (10 - int_digits).clamp(0, 10) as usize;
    let s = format!("{v:.decimals$}");
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s }
}

fn cell_of(d: &Data) -> Cell {
    match d {
        Data::Empty => Cell::Empty,
        Data::String(s) => {
            if s.is_empty() {
                Cell::Empty
            } else {
                Cell::Text(s.as_str().into())
            }
        }
        Data::Int(i) => Cell::Number(i.to_string().into()),
        Data::Float(f) => Cell::Number(format_number(*f).into()),
        Data::Bool(b) => Cell::Bool(*b),
        Data::DateTime(dt) => {
            let v = dt.as_f64();
            if dt.is_duration() {
                let secs = (v * 86400.0).round() as i64;
                let sign = if secs < 0 { "-" } else { "" };
                let abs = secs.unsigned_abs();
                Cell::Number(format!("{sign}{}:{:02}:{:02}", abs / 3600, abs / 60 % 60, abs % 60).into())
            } else {
                let (y, mo, d, h, mi, s, _) = dt.to_ymd_hms_milli();
                let text = if v.fract() == 0.0 {
                    format!("{y:04}-{mo:02}-{d:02}")
                } else if v < 1.0 {
                    format!("{h:02}:{mi:02}:{s:02}")
                } else {
                    format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}")
                };
                Cell::Number(text.into())
            }
        }
        Data::DateTimeIso(s) | Data::DurationIso(s) => Cell::Number(s.as_str().into()),
        // As Excel shows them ("#DIV/0!", "#N/A").
        Data::Error(e) => Cell::Error(e.to_string().into()),
    }
}

/// A cell that holds something, at its row and column (0-based).
type Placed = ((u32, u32), Cell);

/// The cells that hold something, from `next` (a sheet's cell reader), at most `MAX_CELLS` of
/// them; and whether there were more.
fn used_cells<E: ToString>(
    cap: usize,
    mut next: impl FnMut() -> Result<Option<((u32, u32), Data)>, E>,
) -> Result<(Vec<Placed>, bool), String> {
    let mut cells = Vec::new();
    while let Some((pos, data)) = next().map_err(|e| e.to_string())? {
        let cell = cell_of(&data);
        if cell == Cell::Empty {
            continue;
        }
        if cells.len() >= cap {
            return Ok((cells, true));
        }
        cells.push((pos, cell));
    }
    Ok((cells, false))
}

/// A sheet from the cells that hold something: its rows are made one by one, as many as
/// `from_rows` keeps (never the whole rectangle at once).
fn sheet_of_cells(name: String, mut cells: Vec<Placed>, more: bool, cap: usize) -> Sheet {
    cells.sort_by_key(|(pos, _)| *pos);
    let (Some(first), Some(last)) = (cells.first().map(|c| c.0.0), cells.last().map(|c| c.0.0)) else {
        return Sheet::from_rows_with_cap(name, (0, 0), std::iter::empty(), cap);
    };
    let c0 = cells.iter().map(|c| c.0.1).min().unwrap_or(0);
    let max_c = cells.iter().map(|c| c.0.1).max().unwrap_or(0);
    let full_width = u64::from(max_c - c0) + 1;
    let width = full_width.min(cap.max(1) as u64) as usize;
    let col_truncated = full_width > width as u64;
    let mut it = cells.into_iter().peekable();
    let rows = (first..=last).map(move |r| {
        let mut row = vec![Cell::Empty; width];
        while let Some(((_, c), cell)) = it.next_if(|((row, _), _)| *row == r) {
            let idx = (c - c0) as usize;
            if idx < width {
                row[idx] = cell;
            }
        }
        row
    });
    let mut sheet = Sheet::from_rows_with_cap(name, (first, c0), rows, cap);
    sheet.truncated |= more || col_truncated;
    sheet
}

/// Reads every sheet of a workbook (a sheet that fails says why, the others still show).
pub fn read_workbook(path: &Path) -> Result<Workbook, String> {
    let mut book = match open_workbook_auto(path) {
        Ok(book) => book,
        Err(original) => {
            // Many "Excel" exports have an .xls extension but contain OOXML,
            // SpreadsheetML, an HTML table or tab-separated Unicode text.
            let mut head = Vec::new();
            File::open(path).and_then(|f| f.take(16_384).read_to_end(&mut head)).map_err(|e| e.to_string())?;
            if head.starts_with(b"PK\x03\x04") {
                if let Ok(x) = open_workbook(path) { Sheets::Xlsx(x) }
                else if let Ok(x) = open_workbook(path) { Sheets::Xlsb(x) }
                else { Sheets::Ods(open_workbook(path).map_err(|_| original.to_string())?) }
            } else if head.starts_with(b"\xd0\xcf\x11\xe0") {
                if let Ok(x) = open_workbook(path) { Sheets::Xls(x) }
                else { return legacy_xls(path).map_err(|_| original.to_string()); }
            } else {
                let decoded = crate::utf16_text(&head);
                let text = decoded.as_deref().unwrap_or_else(|| std::str::from_utf8(&head).unwrap_or(""));
                if text.trim_start_matches('\u{feff}').trim_start().starts_with('<') || head.first() == Some(&b'<') {
                    return markup_tables(path);
                }
                let sample = decoded.as_deref().map(str::as_bytes).unwrap_or(&head);
                if !sample.contains(&0) && sample.iter().any(|b| b",;\t|".contains(b)) {
                    return read_csv(path);
                }
                return Err(original.to_string());
            }
        }
    };
    let mut sheets = Vec::new();
    let mut budget = WORKBOOK_MAX_CELLS;
    for name in book.sheet_names() {
        let cap = MAX_CELLS.min(budget);
        if cap == 0 {
            sheets.push(Sheet { name, truncated: true, ..Default::default() });
            continue;
        }
        // xlsx and xlsb: read cell by cell. Their range would be the whole rectangle from the
        // first cell used to the last, every cell of it made at once (a file of a few KB with
        // A1 and XFD1048576 filled: 17 billion cells).
        let sparse = match &mut book {
            Sheets::Xlsx(x) => Some(match x.worksheet_cells_reader(&name) {
                Ok(mut r) => used_cells(cap, || r.next_cell().map(|c| c.map(|c| (c.get_position(), Data::from(c.get_value().clone()))))),
                // A chart sheet: no cells (as its range would say).
                Err(calamine::XlsxError::NotAWorksheet(_)) => Ok((Vec::new(), false)),
                Err(e) => Err(e.to_string()),
            }),
            Sheets::Xlsb(x) => Some(x.worksheet_cells_reader(&name).map_err(|e| e.to_string()).and_then(|mut r| {
                used_cells(cap, || r.next_cell().map(|c| c.map(|c| (c.get_position(), Data::from(c.get_value().clone())))))
            })),
            _ => None,
        };
        match sparse {
            Some(Ok((cells, more))) => {
                let sheet = sheet_of_cells(name, cells, more, cap);
                budget = budget.saturating_sub(sheet.cells.len());
                sheets.push(sheet);
                continue;
            }
            Some(Err(e)) => {
                sheets.push(Sheet { name, error: Some(e), ..Default::default() });
                continue;
            }
            None => {}
        }
        match book.worksheet_range(&name) {
            Ok(range) => {
                let origin = range.start().unwrap_or((0, 0));
                let rows = range.rows().map(|r| r.iter().map(cell_of).collect::<Vec<_>>());
                let sheet = Sheet::from_rows_with_cap(name, origin, rows, cap);
                budget = budget.saturating_sub(sheet.cells.len());
                sheets.push(sheet);
            }
            Err(e) => sheets.push(Sheet { name, error: Some(e.to_string()), ..Default::default() }),
        }
    }
    if matches!(book, Sheets::Xls(_)) && sheets.iter().all(|s| s.error.is_some())
        && let Ok(fallback) = legacy_xls(path)
    {
        return Ok(fallback);
    }
    if sheets.is_empty() {
        return Err("the workbook has no sheets".into());
    }
    Ok(Workbook { sheets })
}

fn legacy_xls(path: &Path) -> Result<Workbook, String> {
    let doc = office_oxide::Document::open(path).map_err(|e| e.to_string())?;
    let workbook = doc.as_xls().filter(|x| !x.sheets.is_empty()).ok_or("not an Excel workbook")?;
    let mut sheets = Vec::new();
    let mut budget = WORKBOOK_MAX_CELLS;
    for source in &workbook.sheets {
        let rows = source.rows.iter().enumerate().map(|(r, row)| (0..row.len()).map(|c| {
            source.display_text(r, c).map_or(Cell::Empty, |v| csv_cell(v.as_bytes()))
        }).collect());
        let sheet = Sheet::from_rows_with_cap(source.name.clone(), (0, 0), rows, budget.min(MAX_CELLS));
        budget = budget.saturating_sub(sheet.cells.len());
        sheets.push(sheet);
    }
    Ok(Workbook { sheets })
}

/// Treat exported tables as data only. Do not render HTML or execute scripts/formulas.
fn markup_tables(path: &Path) -> Result<Workbook, String> {
    let raw = std::fs::read(path).map_err(|e| e.to_string())?;
    let text = crate::utf16_text(&raw).map(std::borrow::Cow::Owned).unwrap_or_else(|| {
        std::str::from_utf8(&raw).map(std::borrow::Cow::Borrowed).unwrap_or_else(|_| encoding_rs::WINDOWS_1252.decode(&raw).0)
    });
    let mut reader = quick_xml::Reader::from_str(&text);
    reader.config_mut().check_end_names = false;
    reader.config_mut().allow_unmatched_ends = true;
    reader.config_mut().expand_empty_elements = true;
    let mut sheets = Vec::new();
    let mut name = None;
    let mut budget = WORKBOOK_MAX_CELLS;
    let mut cells = Vec::new();
    let mut value = None::<String>;
    let (mut row, mut col) = (0u32, 0u32);
    let mut in_table = false;
    let mut skip = false;
    loop {
        let event = reader.read_event().map_err(|e| e.to_string())?;
        match &event {
            Event::Start(e) => {
                let index = || crate::office::attr(e, b"Index").and_then(|s| s.parse::<u32>().ok()).and_then(|n| n.checked_sub(1));
                match e.local_name().as_ref().to_ascii_lowercase().as_slice() {
                    b"script" | b"style" => skip = true,
                    _ if skip => {}
                    b"worksheet" => name = crate::office::attr(e, b"Name"),
                    b"table" if !in_table => { in_table = true; row = 0; }
                    b"tr" | b"row" if in_table => { row = index().unwrap_or(row); col = 0; }
                    b"td" | b"th" | b"cell" if in_table => { col = index().unwrap_or(col); value = Some(String::new()); }
                    b"br" => if let Some(v) = &mut value { v.push('\n'); },
                    _ => {}
                }
            }
            Event::Text(t) if !skip => if let Some(v) = &mut value { v.push_str(&t.decode().map_err(|e| e.to_string())?); },
            Event::CData(t) if !skip => if let Some(v) = &mut value { v.push_str(&String::from_utf8_lossy(t)); },
            Event::GeneralRef(r) if !skip => if let Some(v) = &mut value { v.push_str(&crate::office::resolve_entity(&String::from_utf8_lossy(r))); },
            Event::End(e) => match e.local_name().as_ref().to_ascii_lowercase().as_slice() {
                b"script" | b"style" => skip = false,
                _ if skip || !in_table => {}
                b"td" | b"th" | b"cell" => {
                    if let Some(v) = value.take() && cells.len() <= budget.min(MAX_CELLS) {
                        cells.push(((row, col), csv_cell(v.trim().as_bytes())));
                    }
                    col = col.saturating_add(1);
                }
                b"tr" | b"row" => row = row.saturating_add(1),
                b"table" => {
                    in_table = false;
                    if !cells.is_empty() {
                        let title = name.take().unwrap_or_else(|| format!("Sheet {}", sheets.len() + 1));
                        let cap = budget.min(MAX_CELLS);
                        let more = cells.len() > cap;
                        let sheet = sheet_of_cells(title, std::mem::take(&mut cells), more, cap);
                        budget = budget.saturating_sub(sheet.cells.len());
                        sheets.push(sheet);
                        if budget == 0 { break; }
                    }
                }
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
    }
    if sheets.is_empty() { return Err("no readable spreadsheet tables".into()); }
    Ok(Workbook { sheets })
}

/// The separator a CSV file most likely uses (from its first lines).
fn sniff_delimiter(head: &[u8], tsv: bool) -> u8 {
    if tsv {
        return b'\t';
    }
    let mut rows = Vec::new();
    let mut quoted = false;
    let mut counts = [0usize; 4];
    let candidates = b"|\t;,";
    for &byte in head {
        if byte == b'"' {
            quoted = !quoted;
        } else if !quoted && byte == b'\n' {
            rows.push(counts);
            counts = [0; 4];
            if rows.len() == 5 { break; }
        } else if !quoted && let Some(i) = candidates.iter().position(|&d| d == byte) {
            counts[i] += 1;
        }
    }
    if rows.is_empty() || (rows.len() < 5 && counts != [0; 4]) { rows.push(counts); }
    let best = (0..4).max_by_key(|&i| {
        rows.iter().map(|r| r[i]).min().unwrap_or(0) * 4 + rows[0][i]
    }).unwrap_or(3);
    candidates[best]
}

#[test]
fn quoted_delimiters_and_newlines_do_not_choose_the_separator() {
    assert_eq!(sniff_delimiter(b"\"a,b,c\";1\n\"d,e,f\";2", false), b';');
    assert_eq!(sniff_delimiter(b"\"a;\n;b;c\"|1\nx|2", false), b'|');
    assert_eq!(sniff_delimiter(b"", false), b',');
}

/// A CSV field: numbers are shown right-aligned; codes with leading zeros stay text.
fn csv_cell(field: &[u8]) -> Cell {
    let s = std::str::from_utf8(field).map(std::borrow::Cow::Borrowed).unwrap_or_else(|_| encoding_rs::WINDOWS_1252.decode(field).0);
    let t = s.trim();
    if t.is_empty() {
        return Cell::Empty;
    }
    let leading_zero = t.len() > 1 && t.starts_with('0') && !t.starts_with("0.");
    if !leading_zero && t.len() < 18 && t.parse::<f64>().is_ok_and(f64::is_finite) {
        return Cell::Number(t.into());
    }
    Cell::Text(s.into_owned().into_boxed_str())
}

pub fn read_csv(path: &Path) -> Result<Workbook, String> {
    let mut file = File::open(path).map_err(|e| e.to_string())?;
    let mut head = Vec::with_capacity(16 * 1024);
    file.by_ref().take(16 * 1024).read_to_end(&mut head).map_err(|e| e.to_string())?;
    let bom = if head.starts_with(b"\xEF\xBB\xBF") { 3u64 } else { 0u64 };
    let sample = &head[bom as usize..];
    let tsv = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("tsv") || e.eq_ignore_ascii_case("tab"));
    if crate::utf16_text(sample).is_some() {
        file.take(crate::MAX_BYTES).read_to_end(&mut head).map_err(|e| e.to_string())?;
        let text = crate::utf16_text(&head).ok_or("invalid UTF-16 spreadsheet")?;
        return delimited(path, text.as_bytes(), sniff_delimiter(&text.as_bytes()[..text.len().min(16384)], tsv));
    }
    file.seek(SeekFrom::Start(bom)).map_err(|e| e.to_string())?;
    delimited(path, BufReader::new(file.take(crate::MAX_BYTES)), sniff_delimiter(sample, tsv))
}

fn delimited(path: &Path, data: impl Read, delimiter: u8) -> Result<Workbook, String> {
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .delimiter(delimiter)
        .from_reader(data);
    // A record that cannot be read ends the sheet there, marked as cut (not shortened silently).
    let mut broken = false;
    let rows = reader
        .byte_records()
        .map_while(|r| r.inspect_err(|_| broken = true).ok())
        .map(|r| r.iter().map(csv_cell).collect::<Vec<_>>());
    let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let mut sheet = Sheet::from_rows(name, (0, 0), rows);
    sheet.truncated |= broken;
    Ok(Workbook { sheets: vec![sheet] })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_are_named_like_a_spreadsheet() {
        assert_eq!(column_name(0), "A");
        assert_eq!(column_name(25), "Z");
        assert_eq!(column_name(26), "AA");
        assert_eq!(column_name(27), "AB");
        assert_eq!(column_name(701), "ZZ");
        assert_eq!(column_name(702), "AAA");
    }

    #[test]
    fn numbers_read_like_a_spreadsheet() {
        assert_eq!(format_number(42.0), "42");
        assert_eq!(format_number(-3.0), "-3");
        assert_eq!(format_number(0.1 + 0.2), "0.3");
        assert_eq!(format_number(1234.5678), "1234.5678");
        assert_eq!(format_number(1.0 / 3.0), "0.333333333");
        assert_eq!(format_number(1e20), "1.0000e20");
    }

    #[test]
    fn csv_files_become_one_sheet() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("x.csv");
        std::fs::write(&p, "\u{feff}name;qty;code\n\"Smith; J\";3;007\nLee;4.5;\n\n").unwrap();
        let book = read_csv(&p).unwrap();
        let s = &book.sheets[0];
        assert_eq!((s.rows, s.cols), (3, 3));
        assert_eq!(s.cell(1, 0), &Cell::Text("Smith; J".into()));
        assert_eq!(s.cell(1, 1), &Cell::Number("3".into()));
        assert_eq!(s.cell(1, 2), &Cell::Text("007".into()));
        assert_eq!(s.cell(2, 2), &Cell::Empty);
        assert_eq!(s.cell(99, 99), &Cell::Empty);
        assert_eq!(s.widths[0], 8);
    }

    #[test]
    fn the_delimiter_is_the_one_used_and_a_comma_on_ties() {
        assert_eq!(sniff_delimiter(b"one column\nno separator\n", false), b',');
        assert_eq!(sniff_delimiter(b"a;b|c\nd;e|f\n", false), b';');
        assert_eq!(sniff_delimiter(b"a|b|c\nd|e|f\n", false), b'|');
        assert_eq!(sniff_delimiter(b"a\tb\nc\td\n", false), b'\t');
        assert_eq!(sniff_delimiter(b"a,b\n", true), b'\t');
    }

    #[test]
    fn cell_errors_read_as_in_excel() {
        use calamine::CellErrorType as E;
        let text = |e| cell_of(&Data::Error(e)).text().to_string();
        assert_eq!(text(E::Div0), "#DIV/0!");
        assert_eq!(text(E::NA), "#N/A");
        assert_eq!(text(E::Name), "#NAME?");
        assert_eq!(text(E::Null), "#NULL!");
        assert_eq!(text(E::Num), "#NUM!");
        assert_eq!(text(E::Ref), "#REF!");
        assert_eq!(text(E::Value), "#VALUE!");
        assert_eq!(text(E::GettingData), "#DATA!");
    }

    #[test]
    fn biff8_and_html_xml_and_text_exports_under_the_same_extension() {
        let book = read_workbook(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/quarter.xls")).unwrap();
        assert_eq!(book.sheets.len(), 2);
        assert_eq!(book.sheets[0].cell(1, 1).text(), "Jakarta");
        assert_eq!(book.sheets[1].cell(0, 0).text(), "Annual");
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("export.xls");
        std::fs::write(&path, "<HTML><TABLE><TR><TH>A &amp; B</TH><TD>009</TD></TR></TABLE></HTML>").unwrap();
        let book = read_workbook(&path).unwrap();
        assert_eq!(book.sheets[0].cell(0, 0).text(), "A & B");
        assert_eq!(book.sheets[0].cell(0, 1).text(), "009");
        std::fs::write(&path, r#"<Workbook><Worksheet ss:Name="Sales"><Table><Row><Cell><Data>A</Data></Cell><Cell ss:Index="3"><Data>79</Data></Cell></Row></Table></Worksheet></Workbook>"#).unwrap();
        let book = read_workbook(&path).unwrap();
        assert_eq!(book.sheets[0].name, "Sales");
        assert_eq!(book.sheets[0].cell(0, 2).text(), "79");
        let utf16: Vec<_> = "\u{feff}city\tcode\r\nMedan\t07".encode_utf16().flat_map(u16::to_le_bytes).collect();
        std::fs::write(&path, utf16).unwrap();
        let book = read_workbook(&path).unwrap();
        assert_eq!(book.sheets[0].cell(1, 1).text(), "07");
        std::fs::write(&path, [0, 6, 44, 4, 3]).unwrap();
        assert!(read_workbook(&path).is_err());
    }

    #[test]
    fn a_workbook_reads_every_sheet() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("b.xlsx");
        crate::office::tests::write_zip(
            &p,
            &[
                (
                    "[Content_Types].xml",
                    r#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/></Types>"#,
                ),
                (
                    "_rels/.rels",
                    r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#,
                ),
                (
                    "xl/workbook.xml",
                    r#"<?xml version="1.0"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Data" sheetId="1" r:id="rId1"/></sheets></workbook>"#,
                ),
                (
                    "xl/_rels/workbook.xml.rels",
                    r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#,
                ),
                (
                    "xl/worksheets/sheet1.xml",
                    r#"<?xml version="1.0"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="2"><c r="B2" t="inlineStr"><is><t>hello</t></is></c><c r="C2"><v>2.5</v></c></row></sheetData></worksheet>"#,
                ),
            ],
        );
        let book = read_workbook(&p).unwrap();
        assert_eq!(book.sheets.len(), 1);
        let s = &book.sheets[0];
        assert_eq!(s.name, "Data");
        assert_eq!(s.origin, (1, 1));
        assert_eq!(s.cell(0, 0), &Cell::Text("hello".into()));
        assert_eq!(s.cell(0, 1), &Cell::Number("2.5".into()));
        for ext in ["xls", "XLS", "xltx", "xlsm", "xlam", "xla"] {
            let other = p.with_extension(ext);
            std::fs::copy(&p, &other).unwrap();
            assert_eq!(read_workbook(&other).unwrap().sheets[0].cell(0, 0).text(), "hello");
        }
    }

    #[test]
    fn negative_durations_and_ragged_sheets_behave_safely() {
        let neg = calamine::ExcelDateTime::new(-((3600.0 + 30.0 * 60.0 + 5.0) / 86400.0), calamine::ExcelDateTimeType::TimeDelta, false);
        assert_eq!(cell_of(&Data::DateTime(neg)), Cell::Number("-1:30:05".into()));

        // Ragged rows whose retroactive rectangle would exceed MAX_CELLS must truncate cleanly.
        let rows = (0..1000).map(|i| if i == 999 { vec![Cell::Text("x".into()); 3000] } else { vec![Cell::Text("a".into())] });
        let s = Sheet::from_rows("ragged".into(), (0, 0), rows);
        assert!(s.truncated);
        assert!(s.rows * s.cols <= MAX_CELLS);
    }
}
