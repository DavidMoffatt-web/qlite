//! CSV/TSV as a grid: memory-mapped, records found only as far as the user has scrolled,
//! and only the visible rows parsed into cells, drawn with the shared [`grid`].
//!
//! The delimiter comes from the extension (`.tsv` = tab, otherwise comma). Fields follow
//! RFC 4180: a quoted field may hold the delimiter, `""` for a quote, and line breaks, which
//! are shown as spaces since a grid row is one line high. Text is UTF-8 (a BOM is skipped);
//! a field that is not valid UTF-8 is read as Windows-1252.
//!
//! Like the text document, the shared [`row_index`](super::row_index) (one checkpoint per
//! [`MARK_EVERY`] records) is built only as far as needed, so opening a 1 GB file costs the
//! same as a 1 KB one. Until the end has been seen, the row count is an estimate from the
//! bytes scanned so far.

use std::path::Path;

use crate::documents::FileBytes;

use super::grid::{self, GridCell, GridSource};
use super::row_index::{ByteMark, RowIndex, Scan};
use super::{theme, Align, Document, Format, Frame, Measure, OpenContext, Selectable, Viewport};

pub const EXTENSIONS: &[&str] = &["csv", "tsv"];

pub const FORMAT: Format = Format { name: "csv", extensions: EXTENSIONS, folders: false, open };

/// Records between index checkpoints.
const MARK_EVERY: usize = 128;
/// Most rows a grid shows, so its pixel extent stays inside `i32` at any sensible zoom.
const MAX_ROWS: usize = 5_000_000;
/// Longest cell text kept, in bytes; the rest of a huge field is skipped, not decoded.
const MAX_CELL: usize = 1024;
/// Parsed rows kept around; the visible window is far smaller.
const MAX_CACHED: usize = 512;

pub struct CsvDocument {
    map: Option<FileBytes>,
    delim: u8,
    max_cols: usize,
    /// Where records start, as far as the file has been scanned.
    index: RowIndex<Records>,
    cache: Cache,
}

/// Splits CSV into records, one row each (a quoted field may hold line breaks).
struct Records;

impl Scan for Records {
    type Mark = ByteMark;
    const EVERY: usize = MARK_EVERY;

    #[inline]
    fn item(&self, bytes: &[u8], at: usize) -> (usize, u64) {
        (record_end(bytes, at), 1)
    }
}

/// A run of consecutive parsed rows, `first..first + rows.len()`, and where the next one starts.
#[derive(Default)]
struct Cache {
    first: usize,
    rows: Vec<Vec<(String, Align)>>,
    next_byte: usize,
    cols: usize,
}

fn open(path: &Path, ctx: &OpenContext) -> Result<Box<dyn Document>, String> {
    let file = crate::documents::file_access::open(path).map_err(|e| e.to_string())?;
    let len = file.metadata().map_err(|e| e.to_string())?.len();
    // An empty file cannot be mapped on Windows.
    let map = if len == 0 {
        None
    } else {
        // SAFETY: the map is read-only; a file truncated underneath us is the same risk any
        // memory-mapped reader takes, and reads are bounds-checked against the length at open.
        Some(crate::documents::map_file(file.file(), ctx).map_err(|e| e.to_string())?)
    };
    let bytes = map.as_deref().unwrap_or(&[]);
    let start = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) { 3 } else { 0 };
    let delim = if super::extension(path) == "tsv" { b'\t' } else { b',' };
    let max_rows = ctx.embedded_rows.map_or(MAX_ROWS, |n| n.min(MAX_ROWS));
    let index = RowIndex::new(Records, start, bytes.len(), max_rows as u64);
    let mut doc = CsvDocument { map, delim, max_cols: ctx.max_cols.max(1), index, cache: Cache::default() };
    // The first record gives the grid its columns before the first paint; wider rows
    // found while scrolling widen it.
    doc.load(0);
    // Inside another document the cap is small: scan to it now, so the height and whether
    // the rows were cut off are exact before the first view.
    if ctx.embedded_rows.is_some() {
        doc.scan_to(max_rows);
    }
    Ok(Box::new(doc))
}

/// The byte just after the record starting at `at`: past its line break, or the end.
fn record_end(bytes: &[u8], mut at: usize) -> usize {
    let mut quoted = false;
    while at < bytes.len() {
        if quoted {
            match memchr::memchr(b'"', &bytes[at..]) {
                Some(i) => {
                    at += i + 1;
                    if bytes.get(at) == Some(&b'"') {
                        at += 1;
                    } else {
                        quoted = false;
                    }
                }
                None => return bytes.len(),
            }
        } else {
            match memchr::memchr2(b'"', b'\n', &bytes[at..]) {
                Some(i) if bytes[at + i] == b'\n' => return at + i + 1,
                Some(i) => {
                    at += i + 1;
                    quoted = true;
                }
                None => return bytes.len(),
            }
        }
    }
    bytes.len()
}

/// Splits the record `bytes[at..end]` into at most `max_cols` display cells.
fn parse_record(bytes: &[u8], at: usize, end: usize, delim: u8, max_cols: usize) -> Vec<(String, Align)> {
    let mut rec = &bytes[at..end];
    if let Some(r) = rec.strip_suffix(b"\n") {
        rec = r.strip_suffix(b"\r").unwrap_or(r);
    }
    let mut cells = Vec::new();
    let mut field = Vec::new();
    let mut i = 0;
    loop {
        // One field: quoted or bare, up to the delimiter or the end of the record.
        field.clear();
        let mut quoted = false;
        if rec.get(i) == Some(&b'"') {
            quoted = true;
            i += 1;
        }
        while i < rec.len() {
            let b = rec[i];
            if quoted {
                if b == b'"' {
                    if rec.get(i + 1) == Some(&b'"') {
                        i += 1;
                    } else {
                        quoted = false;
                        i += 1;
                        continue;
                    }
                }
            } else if b == delim {
                break;
            }
            if field.len() < MAX_CELL {
                field.push(b);
            }
            i += 1;
        }
        cells.push(display(&field));
        if i >= rec.len() || cells.len() >= max_cols {
            break;
        }
        i += 1; // the delimiter
    }
    while cells.last().is_some_and(|(t, _)| t.is_empty()) {
        cells.pop();
    }
    cells
}

/// A field's display text, line breaks shown as spaces, and numbers on the right as in Excel.
fn display(field: &[u8]) -> (String, Align) {
    let text = match std::str::from_utf8(field) {
        Ok(s) => s.to_string(),
        // A cut at MAX_CELL may split a character; keep the valid part.
        Err(e) if e.error_len().is_none() => String::from_utf8_lossy(&field[..e.valid_up_to()]).into_owned(),
        Err(_) => field.iter().map(|&b| cp1252(b)).collect(),
    };
    let text = text.replace("\r\n", " ").replace(['\n', '\r'], " ");
    let trimmed = text.trim();
    let align = if !trimmed.is_empty() && trimmed.parse::<f64>().is_ok_and(f64::is_finite) {
        Align::Right
    } else {
        Align::Left
    };
    (text, align)
}

/// Windows-1252, the usual codepage for a CSV saved by Excel on a Western system.
fn cp1252(b: u8) -> char {
    const HIGH: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8D}', 'Ž', '\u{8F}', '\u{90}',
        '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9D}', 'ž', 'Ÿ',
    ];
    match b {
        0x80..=0x9F => HIGH[(b - 0x80) as usize],
        _ => b as char,
    }
}

impl CsvDocument {
    fn bytes(&self) -> &[u8] {
        self.map.as_deref().unwrap_or(&[])
    }

    /// Scans records until record `target` has been seen or the file ends.
    fn scan_to(&mut self, target: usize) {
        let CsvDocument { map, index, .. } = self;
        index.scan_to(map.as_deref().unwrap_or(&[]), target as u64);
    }

    /// Byte offset of record `row`, if the file has one.
    fn locate(&mut self, row: usize) -> Option<usize> {
        let CsvDocument { map, index, .. } = self;
        index.locate(map.as_deref().unwrap_or(&[]), row as u64).map(|(at, _)| at)
    }

    /// Parses `row` into the cache, continuing the cached run when it is the next row.
    fn load(&mut self, row: usize) -> bool {
        let c = &self.cache;
        if row >= c.first && row < c.first + c.rows.len() {
            return true;
        }
        let at = if row == c.first + c.rows.len() && !c.rows.is_empty() && (row as u64) < self.index.known_rows() {
            c.next_byte
        } else {
            match self.locate(row) {
                Some(at) => {
                    self.cache.first = row;
                    self.cache.rows.clear();
                    at
                }
                None => return false,
            }
        };
        if self.cache.rows.len() >= MAX_CACHED {
            self.cache.first = row;
            self.cache.rows.clear();
        }
        let bytes = self.map.as_deref().unwrap_or(&[]);
        let end = record_end(bytes, at);
        let cells = parse_record(bytes, at, end, self.delim, self.max_cols);
        self.cache.cols = self.cache.cols.max(cells.len());
        self.cache.rows.push(cells);
        self.cache.next_byte = end;
        true
    }

    /// Row count: exact once the end has been seen, otherwise an estimate (see
    /// [`RowIndex::rows_estimate`]).
    fn row_count(&self) -> usize {
        self.index.rows_estimate(self.bytes().len()) as usize
    }
}

impl GridSource for CsvDocument {
    fn rows(&self) -> usize {
        self.row_count()
    }
    fn cols(&self) -> usize {
        self.cache.cols
    }
    fn cell(&mut self, row: usize, col: usize) -> Option<GridCell<'_>> {
        if !self.load(row) {
            return None;
        }
        let (text, align) = self.cache.rows[row - self.cache.first].get(col)?;
        Some(GridCell { align: *align, ..GridCell::left(text) })
    }
}

impl Document for CsvDocument {
    fn selectable(&mut self) -> Selectable<'_> {
        Selectable::Cells(self)
    }

    fn kind(&self) -> &'static str {
        "csv"
    }

    fn capped(&self) -> bool {
        self.index.capped(self.map.as_deref().map_or(0, <[u8]>::len))
    }

    /// Lays out the grid, then again if the visible rows changed what it knew (a wider row,
    /// or the end of the file), so the frame never shows stale columns or rows.
    fn view(&mut self, vp: &Viewport, m: &dyn Measure) -> Frame {
        // Find every record that could be on screen first, so the row count the grid lays
        // out with already covers the window.
        let row_h = grid::row_height(vp);
        self.scan_to(((vp.scroll_y.max(0) + vp.height) / row_h) as usize);
        let mut known = (self.rows(), self.cols());
        let pal = theme::palette();
        let mut frame = grid::view(self, vp, m, &pal);
        for _ in 0..2 {
            let now = (self.rows(), self.cols());
            if now == known {
                break;
            }
            known = now;
            frame = grid::view(self, vp, m, &pal);
        }
        frame
    }
}
