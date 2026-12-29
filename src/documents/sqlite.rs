//! SQLite databases, read by qlite itself: no SQLite library, nothing written, no journal or
//! lock touched. The first tab lists the tables with their columns and row counts; each
//! table has a tab of its own showing its first rows (capped like a sheet).
//!
//! Only the main file is read: changes still in a `-wal` file beside it are not shown.
//! Every page number and length in the file is checked before it is followed, and a b-tree
//! walk stops at a depth and page budget, so a damaged or hostile file can't loop.

use crate::cut::Cut;
use std::path::Path;

use super::grid::{self, GridCell, GridSource};
use super::locale::thousands;
use super::show_all::{self, AllCost};
use super::{theme, Align, Document, FileBytes, Format, Frame, Measure, OpenContext, Selectable, Viewport};

pub const EXTENSIONS: &[&str] = &["sqlite", "sqlite3", "db3", "db", "s3db", "sl3"];

pub const FORMAT: Format = Format { name: "sqlite", extensions: EXTENSIONS, folders: false, open };

const MAGIC: &[u8] = b"SQLite format 3\0";
/// Deepest b-tree walked; real ones are a handful of levels.
const MAX_DEPTH: usize = 24;
/// Pages visited counting rows for the table list, all tables together; past it a count is
/// shown as "N+". Mapped pages count towards the Viewer's memory, so this stays small.
const COUNT_PAGES: usize = 4096;
/// Characters of a text value shown in a cell.
const MAX_CELL: usize = 256;
/// Bytes of one value read through overflow pages.
const MAX_VALUE: usize = 64 * 1024;

fn open(path: &Path, ctx: &OpenContext) -> Result<Box<dyn Document>, String> {
    let file = crate::documents::file_access::open(path).map_err(|e| format!("This database can't be read: {e}"))?;
    let map = super::map_file(file.file(), ctx).map_err(|e| format!("This database can't be read: {e}"))?;
    // .db is shared with many other formats (Thumbs.db first): those show as if no format
    // claimed them.
    if super::has_extension(path, "db") && !is_database(&map) {
        drop(map);
        return Ok(super::unclaimed(path, ctx));
    }
    let db = Db::new(map)?;
    let tables = db.tables()?;
    let mut doc = SqliteDocument {
        db,
        tables,
        active: 0,
        max_rows: super::sheet::row_cap(ctx).max(1),
        max_cols: ctx.max_cols.max(1),
        grid: Grid::default(),
        counts: Vec::new(),
        offers_all: !ctx.show_all && ctx.embedded_rows.is_none(),
    };
    doc.grid = doc.summary();
    Ok(Box::new(doc))
}

/// A database file through its map.
pub struct Db {
    map: FileBytes,
    page_size: usize,
    usable: usize,
    pages: usize,
    encoding: u32,
}

/// A table (or a view, listed without rows).
#[derive(Clone, Debug)]
pub struct Table {
    pub name: String,
    pub root: u32,
    pub columns: Vec<String>,
    /// The column that is an alias of the rowid (`INTEGER PRIMARY KEY`), stored as NULL.
    rowid_col: Option<usize>,
    /// Stored in an index b-tree (`WITHOUT ROWID`).
    without_rowid: bool,
    view: bool,
}

/// One value of a record.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Int(i64),
    Real(f64),
    Text(String),
    Blob(usize),
}

impl Value {
    fn shown(&self) -> String {
        match self {
            Value::Null => String::new(),
            Value::Int(i) => i.to_string(),
            Value::Real(r) => r.to_string(),
            Value::Text(t) => {
                let one_line: String = t.chars().take(MAX_CELL).map(|c| if c.is_control() { ' ' } else { c }).collect();
                if t.chars().count() > MAX_CELL {
                    format!("{one_line}…")
                } else {
                    one_line
                }
            }
            Value::Blob(n) => format!("BLOB, {}", super::file_card::size_text(*n as u64)),
        }
    }
}

fn varint(b: &[u8], at: &mut usize) -> Option<u64> {
    let mut v: u64 = 0;
    for i in 0..9 {
        let c = *b.get(*at)?;
        *at += 1;
        if i == 8 {
            return Some((v << 8) | u64::from(c));
        }
        v = (v << 7) | u64::from(c & 0x7F);
        if c & 0x80 == 0 {
            return Some(v);
        }
    }
    Some(v)
}

fn be(b: &[u8], at: usize, n: usize) -> Option<u64> {
    Some(b.get(at..at + n)?.iter().fold(0u64, |v, &c| (v << 8) | u64::from(c)))
}

impl Db {
    pub fn new(map: FileBytes) -> Result<Db, String> {
        if !map.starts_with(MAGIC) || map.len() < 100 {
            return Err("This isn't a SQLite database, or it is encrypted".to_string());
        }
        let raw = be(&map, 16, 2).unwrap_or(0) as usize;
        let page_size = if raw == 1 { 65536 } else { raw };
        if !(512..=65536).contains(&page_size) || !page_size.is_power_of_two() {
            return Err("This SQLite database is damaged".to_string());
        }
        let usable = page_size - map[20] as usize;
        if usable < 480 {
            return Err("This SQLite database is damaged".to_string());
        }
        let encoding = be(&map, 56, 4).unwrap_or(1) as u32;
        let pages = map.len() / page_size;
        Ok(Db { map, page_size, usable, pages, encoding })
    }

    /// Page `n` (from 1) and where its b-tree header starts in it.
    fn page(&self, n: u32) -> Option<(&[u8], usize)> {
        let n = n as usize;
        if n == 0 || n > self.pages {
            return None;
        }
        let at = (n - 1) * self.page_size;
        Some((&self.map[at..at + self.page_size], if n == 1 { 100 } else { 0 }))
    }

    /// A cell's whole payload: the local part, then its overflow pages, up to `max` bytes.
    fn payload(&self, page: &[u8], at: usize, len: usize, index: bool, max: usize) -> Option<Vec<u8>> {
        let u = self.usable;
        let x = if index { (u - 12) * 64 / 255 - 23 } else { u - 35 };
        let m = (u - 12) * 32 / 255 - 23;
        let local = if len <= x {
            len
        } else {
            let k = m + (len - m) % (u - 4);
            if k <= x {
                k
            } else {
                m
            }
        };
        let mut out = page.get(at..at + local)?.to_vec();
        if local < len {
            let mut next = be(page, at + local, 4)? as u32;
            let mut hops = 0;
            while out.len() < len.min(max) && next != 0 && hops < self.pages {
                let (p, _) = self.page(next)?;
                next = be(p, 0, 4)? as u32;
                let take = (u - 4).min(len - out.len());
                out.extend_from_slice(p.get(4..4 + take)?);
                hops += 1;
            }
        }
        out.truncate(max);
        Some(out)
    }

    fn text(&self, b: &[u8]) -> String {
        match self.encoding {
            2 | 3 => {
                let units = b.chunks_exact(2).map(|c| if self.encoding == 2 { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) });
                char::decode_utf16(units).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)).collect()
            }
            _ => String::from_utf8_lossy(b).into_owned(),
        }
    }

    /// The values of a record. A text or blob cut short by `max` is shown as far as it goes.
    fn record(&self, b: &[u8]) -> Vec<Value> {
        let mut at = 0;
        let Some(header) = varint(b, &mut at).map(|h| h as usize) else { return Vec::new() };
        let mut body = header;
        let mut out = Vec::new();
        while at < header.min(b.len()) && out.len() < 2000 {
            let Some(t) = varint(b, &mut at) else { break };
            let (v, n) = match t {
                0 => (Value::Null, 0),
                1..=6 => {
                    let n = [0, 1, 2, 3, 4, 6, 8][t as usize];
                    let raw = be(b, body, n).unwrap_or(0);
                    let shift = 64 - 8 * n as u32;
                    (Value::Int(((raw << shift) as i64) >> shift), n)
                }
                7 => (Value::Real(f64::from_bits(be(b, body, 8).unwrap_or(0))), 8),
                8 => (Value::Int(0), 0),
                9 => (Value::Int(1), 0),
                t if t >= 12 && t % 2 == 0 => (Value::Blob(((t - 12) / 2) as usize), ((t - 12) / 2) as usize),
                t if t >= 13 => {
                    let n = ((t - 13) / 2) as usize;
                    let end = (body + n).min(b.len());
                    (Value::Text(self.text(b.get(body.min(end)..end).unwrap_or(&[]))), n)
                }
                _ => (Value::Null, 0),
            };
            body = body.saturating_add(n);
            out.push(v);
        }
        out
    }

    /// Walks the b-tree at `root` in order, calling `each` with every row (rowid, record
    /// bytes) until it returns false, or `pages_left` runs out. A `max_value` of 0 skips
    /// reading payloads.
    fn walk(&self, root: u32, max_value: usize, pages_left: &mut usize, each: &mut dyn FnMut(i64, Option<Vec<u8>>) -> bool) -> bool {
        self.walk_page(root, 0, max_value, pages_left, each)
    }

    fn walk_page(&self, n: u32, depth: usize, max_value: usize, left: &mut usize, each: &mut dyn FnMut(i64, Option<Vec<u8>>) -> bool) -> bool {
        if depth > MAX_DEPTH || *left == 0 {
            return false;
        }
        *left -= 1;
        let Some((p, h)) = self.page(n) else { return false };
        let kind = p[h];
        let cells = be(p, h + 3, 2).unwrap_or(0) as usize;
        let interior = matches!(kind, 0x02 | 0x05);
        if !matches!(kind, 0x02 | 0x05 | 0x0A | 0x0D) {
            return false;
        }
        let ptrs = h + if interior { 12 } else { 8 };
        let index = matches!(kind, 0x02 | 0x0A);
        for i in 0..cells {
            let Some(at) = be(p, ptrs + 2 * i, 2).map(|v| v as usize) else { return false };
            let mut c = at;
            if interior {
                let Some(child) = be(p, c, 4) else { return false };
                if !self.walk_page(child as u32, depth + 1, max_value, left, each) {
                    return false;
                }
                c += 4;
                if !index {
                    continue; // a table interior cell holds only a key
                }
            }
            let Some(len) = varint(p, &mut c) else { return false };
            let rowid = if index { 0 } else {
                let Some(r) = varint(p, &mut c) else { return false };
                r as i64
            };
            let payload = if max_value == 0 { None } else { self.payload(p, c, len as usize, index, max_value) };
            if !each(rowid, payload) {
                return false;
            }
        }
        if interior {
            let Some(right) = be(p, h + 8, 4) else { return false };
            return self.walk_page(right as u32, depth + 1, max_value, left, each);
        }
        true
    }

    /// The tables and views in the schema, internal `sqlite_` tables left out.
    pub fn tables(&self) -> Result<Vec<Table>, String> {
        let mut out = Vec::new();
        let mut budget = self.pages.min(10_000);
        self.walk(1, MAX_VALUE, &mut budget, &mut |_, payload| {
            let vals = payload.map(|p| self.record(&p)).unwrap_or_default();
            let text = |i: usize| match vals.get(i) {
                Some(Value::Text(t)) => t.clone(),
                _ => String::new(),
            };
            let (kind, name, sql) = (text(0), text(1), text(4));
            let root = match vals.get(3) {
                Some(Value::Int(r)) => *r as u32,
                _ => 0,
            };
            if (kind == "table" || kind == "view") && !name.starts_with("sqlite_") {
                let (columns, rowid_col) = columns(&sql);
                let without_rowid = sql.to_ascii_lowercase().replace(char::is_whitespace, "").ends_with("withoutrowid");
                out.push(Table { name, root, columns, rowid_col, without_rowid, view: kind == "view" });
            }
            out.len() < 10_000
        });
        if out.is_empty() && be(&self.map, 100, 1).is_none() {
            return Err("This SQLite database is damaged".to_string());
        }
        Ok(out)
    }

    /// Rows in `t`, and whether the count is exact: it stops when `left` pages have been
    /// visited.
    pub fn count(&self, t: &Table, left: &mut usize) -> (u64, bool) {
        let mut n = 0u64;
        let finished = self.walk(t.root, 0, left, &mut |_, _| {
            n += 1;
            true
        });
        (n, finished)
    }

    /// The first `max` rows of `t`, each with at most `cols` values.
    pub fn rows(&self, t: &Table, max: usize, cols: usize) -> Vec<Vec<Value>> {
        let mut out = Vec::new();
        // A sound tree visits each page once; a damaged one that loops stops here.
        let mut left = self.pages;
        self.walk(t.root, MAX_VALUE, &mut left, &mut |rowid, payload| {
            let mut vals = payload.map(|p| self.record(&p)).unwrap_or_default();
            if let Some(i) = t.rowid_col.filter(|_| !t.without_rowid) {
                if matches!(vals.get(i), Some(Value::Null) | None) {
                    if vals.len() <= i {
                        vals.resize(i + 1, Value::Null);
                    }
                    vals[i] = Value::Int(rowid);
                }
            }
            vals.truncate(cols);
            // Only `MAX_CELL` characters are shown: keep one more, so the cut still shows.
            for v in &mut vals {
                if let Value::Text(t) = v {
                    if let Some((end, _)) = t.char_indices().nth(MAX_CELL + 1) {
                        t.truncate(end);
                        t.shrink_to_fit();
                    }
                }
            }
            out.push(vals);
            out.len() < max
        });
        out
    }
}

/// Column names from a `CREATE TABLE` statement, and which one is `INTEGER PRIMARY KEY`.
fn columns(sql: &str) -> (Vec<String>, Option<usize>) {
    let (Some(open), Some(close)) = (sql.find('('), sql.rfind(')')) else { return (Vec::new(), None) };
    if close <= open {
        return (Vec::new(), None);
    }
    let body = sql.cut(open + 1..close);
    let mut parts = Vec::new();
    let (mut depth, mut start, mut quote) = (0i32, 0, None::<char>);
    for (i, c) in body.char_indices() {
        match (quote, c) {
            (Some(q), c) if c == q || (q == '[' && c == ']') => quote = None,
            (Some(_), _) => {}
            (None, '\'' | '"' | '`' | '[') => quote = Some(c),
            (None, '(') => depth += 1,
            (None, ')') => depth -= 1,
            (None, ',') if depth == 0 => {
                parts.push(body.cut(start..i));
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(body.cut(start..));
    let mut names = Vec::new();
    let mut rowid = None;
    for part in parts {
        let p = part.trim();
        let first = p.split_whitespace().next().unwrap_or("").to_ascii_uppercase();
        if matches!(first.as_str(), "PRIMARY" | "UNIQUE" | "CHECK" | "FOREIGN" | "CONSTRAINT") {
            continue;
        }
        let name = match p.chars().next() {
            Some(q @ ('"' | '`' | '[')) => {
                let end = if q == '[' { ']' } else { q };
                p.cut(1..).split(end).next().unwrap_or("").trim_matches(|c| c == '"' || c == '`').to_string()
            }
            _ => p.split(|c: char| c.is_whitespace()).next().unwrap_or("").to_string(),
        };
        let rest = p.to_ascii_uppercase().split_whitespace().collect::<Vec<_>>().join(" ");
        if rowid.is_none() && rest.contains(" INTEGER PRIMARY KEY") && !rest.contains(" DESC") {
            rowid = Some(names.len());
        }
        names.push(name);
    }
    (names, rowid)
}

/// What a tab shows: rows of text, the first being the column names.
#[derive(Default)]
struct Grid {
    rows: Vec<Vec<(String, Align)>>,
    cols: usize,
    capped: bool,
    /// [`measure_rows`](Self::measure_rows) for a capped table.
    row_bytes: u64,
}

impl Grid {
    /// Memory its rows take, on average per row.
    fn measure_rows(&self) -> u64 {
        let vec = std::mem::size_of::<Vec<u8>>();
        let cell = std::mem::size_of::<(String, Align)>();
        let all: usize = self.rows.iter().map(|r| vec + r.capacity() * cell + r.iter().map(|(t, _)| t.capacity()).sum::<usize>()).sum();
        (all / self.rows.len().max(1)) as u64
    }
}

pub struct SqliteDocument {
    db: Db,
    tables: Vec<Table>,
    /// 0 is the table list; table `i` is tab `i + 1`.
    active: usize,
    max_rows: usize,
    max_cols: usize,
    grid: Grid,
    /// Each table's row count from the table list, and whether it is exact.
    counts: Vec<(u64, bool)>,
    /// Offers "Show all" when a table stops at the row cap.
    offers_all: bool,
}

impl SqliteDocument {
    fn summary(&mut self) -> Grid {
        self.counts.clear();
        let mut rows = vec![vec![("Table".to_string(), Align::Left), ("Rows".to_string(), Align::Right), ("Columns".to_string(), Align::Left)]];
        let mut left = COUNT_PAGES;
        for t in &self.tables {
            let count = if t.view {
                "view".to_string()
            } else {
                let (n, exact) = self.db.count(t, &mut left);
                self.counts.push((n, exact));
                format!("{}{}", thousands(n), if exact { "" } else { "+" })
            };
            if t.view {
                self.counts.push((0, false));
            }
            rows.push(vec![(t.name.clone(), Align::Left), (count, Align::Right), (t.columns.join(", "), Align::Left)]);
        }
        Grid { rows, cols: 3, capped: false, row_bytes: 0 }
    }

    fn table_grid(&self, t: &Table) -> Grid {
        let cols = t.columns.len().clamp(1, self.max_cols);
        let mut rows = vec![t.columns.iter().take(cols).map(|c| (c.clone(), Align::Left)).collect::<Vec<_>>()];
        if t.view {
            rows.push(vec![("A view: its rows are worked out by a query, which qlite doesn't run".to_string(), Align::Left)]);
            return Grid { rows, cols, capped: false, row_bytes: 0 };
        }
        let data = self.db.rows(t, self.max_rows, cols);
        let capped = data.len() >= self.max_rows;
        let cols = data.iter().map(Vec::len).max().unwrap_or(0).max(cols).min(self.max_cols);
        for r in data {
            rows.push(r.iter().map(|v| (v.shown(), if matches!(v, Value::Int(_) | Value::Real(_)) { Align::Right } else { Align::Left })).collect());
        }
        let mut grid = Grid { rows, cols, capped, row_bytes: 0 };
        if capped {
            grid.row_bytes = grid.measure_rows();
        }
        grid
    }
}

impl GridSource for SqliteDocument {
    fn rows(&self) -> usize {
        self.grid.rows.len()
    }
    fn cols(&self) -> usize {
        self.grid.cols
    }
    fn cell(&mut self, row: usize, col: usize) -> Option<GridCell<'_>> {
        let (text, align) = self.grid.rows.get(row)?.get(col)?;
        Some(GridCell { align: *align, ..GridCell::left(text) })
    }
    fn frozen(&self) -> (usize, usize) {
        (1, 0)
    }
}

impl Document for SqliteDocument {
    fn kind(&self) -> &'static str {
        "sqlite"
    }

    fn view(&mut self, vp: &Viewport, m: &dyn Measure) -> Frame {
        let pal = theme::palette();
        grid::view(self, vp, m, &pal)
    }

    fn tabs(&self) -> Vec<String> {
        std::iter::once("Tables".to_string()).chain(self.tables.iter().map(|t| t.name.clone())).collect()
    }

    fn active_tab(&self) -> usize {
        self.active
    }

    fn select_tab(&mut self, index: usize) -> bool {
        if index > self.tables.len() {
            return false;
        }
        if index != self.active {
            self.grid = if index == 0 { self.summary() } else { self.table_grid(&self.tables[index - 1]) };
            self.active = index;
        }
        true
    }

    fn capped(&self) -> bool {
        self.grid.capped
    }

    fn show_all(&self) -> Option<AllCost> {
        if !self.offers_all || !self.grid.capped || self.active == 0 {
            return None;
        }
        let read = self.grid.rows.len() - 1;
        let more = match self.counts.get(self.active - 1) {
            // Counted, and no more rows than shown: nothing to add.
            Some(&(n, true)) if n <= read as u64 => return None,
            Some(&(n, true)) => Some(n - read as u64),
            _ => None,
        };
        let ceiling = super::sheet::ALL_ROWS.saturating_sub(read) as u64;
        Some(show_all::cost_of(more, self.grid.row_bytes, ceiling))
    }

    fn selectable(&mut self) -> Selectable<'_> {
        Selectable::Cells(self)
    }
}

/// True if `b`, a file's start, is a SQLite database (for `.db`, which many formats share).
pub fn is_database(b: &[u8]) -> bool {
    b.starts_with(MAGIC)
}
