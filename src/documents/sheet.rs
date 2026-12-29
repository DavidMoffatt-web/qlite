//! Spreadsheets (xlsx/xlsm/xlsb/xls/ods) via calamine: every visible sheet is a tab (hidden
//! ones are left out, as in Excel), only the active one is read, capped, showing the values last saved (no recalculation) in each cell's
//! number format where the reader exposes it (xlsx/xlsm), otherwise General. xlsx/xlsm also
//! keep the sheet's column widths and row heights, hidden rows and columns included.
//!
//! xlsx/xlsm/xlsb are streamed cell by cell and reading stops at the row cap. Only the first
//! [`FIRST_ROWS`] rows are read before the first paint; the rest, up to the cap, are read on
//! a background thread and taken over when they are ready (or waited for when the user
//! scrolls past the first rows before then). calamine reads
//! xls and ods whole (every sheet, uncapped) when they open, so those are refused beyond
//! [`MAX_WHOLE_READ`] to keep the Viewer inside its RAM budget.

mod cond;
mod numfmt;
mod xlsx_formats;

use std::{
    collections::HashMap,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering::Relaxed},
};

use calamine::{
    Cell, Data, DataRef, ExcelDateTime, ExcelDateTimeType, Reader, Xlsb, Xlsx,
};

use super::grid::{self, Axis, CellStyle, CondLook, GridCell, GridSource, Merge, Run, VAlign};
use super::later::{Answer, Later};
use super::show_all::{self, AllCost};
use super::{theme, Align, Host, Color, Document, Format, Frame, Measure, OpenContext, Selectable, Viewport};
use numfmt::NumFmt;
use xlsx_formats::Xf;

pub const EXTENSIONS: &[&str] = &["xlsx", "xlsm", "xlsb", "xls", "ods"];

/// Excel shows built-in dates in the user's short date: see [`numfmt::set_date_locale`].
pub use numfmt::set_date_locale;

pub const FORMAT: Format = Format { name: "sheet", extensions: EXTENSIONS, folders: false, open };

pub struct SheetDocument {
    path: PathBuf,
    max_rows: usize,
    max_cols: usize,
    sheets: Vec<String>,
    active: usize,
    cells: Cells,
    /// Starts the read of the rest of a sheet's rows (and wakes the window when it is in).
    bg: Host,
    /// Offers "Show all" when the row cap cuts a sheet short (not inside an email, and not
    /// once it has been chosen).
    offers_all: bool,
}

/// Rows read before the first paint: a few screens, so a big sheet shows straight away.
pub const FIRST_ROWS: usize = 200;

/// Most rows shown after "Show all": as many as Excel itself allows.
pub const ALL_ROWS: usize = 1 << 20;

/// The row cap for a sheet opened with `ctx`: the setting's, or after "Show all" [`ALL_ROWS`].
pub fn row_cap(ctx: &OpenContext) -> usize {
    if ctx.show_all {
        ALL_ROWS.max(ctx.max_rows)
    } else {
        ctx.max_rows
    }
}

/// The capped, formatted cells of the active sheet, row-major from A1.
/// One cell's shown text and how it sits.
/// Packed to 32 bytes: a capped sheet holds up to hundreds of thousands of these.
struct CellText {
    text: String,
    /// Alignment and flags, see [`CellText::pack`].
    bits: u8,
    indent: u8,
    angle: i8,
    /// From the number format (`[Red]`).
    color: Option<Color>,
}

const _: () = assert!(std::mem::size_of::<CellText>() == 32);

const WRAP: u8 = 1 << 4;
const SHRINK: u8 = 1 << 5;
const NUMBER: u8 = 1 << 6;

impl CellText {
    fn pack(align: Align, valign: VAlign, flags: u8) -> u8 {
        let a = match align {
            Align::Left => 0,
            Align::Center => 1,
            Align::Right => 2,
        };
        let v = match valign {
            VAlign::Bottom => 0,
            VAlign::Center => 1,
            VAlign::Top => 2,
        };
        a | v << 2 | flags
    }
    fn align(&self) -> Align {
        match self.bits & 3 {
            1 => Align::Center,
            2 => Align::Right,
            _ => Align::Left,
        }
    }
    fn valign(&self) -> VAlign {
        match self.bits >> 2 & 3 {
            1 => VAlign::Center,
            2 => VAlign::Top,
            _ => VAlign::Bottom,
        }
    }
}

#[derive(Default)]
struct Cells {
    rows: Vec<Vec<Option<CellText>>>,
    cols: usize,
    merges: Vec<Merge>,
    /// Rows and columns frozen at the top and left.
    frozen: (usize, usize),
    /// Cells whose text mixes fonts, with its runs.
    rich: HashMap<(u32, u32), Box<[Run]>>,
    /// Colour-scale fills and data bars.
    cond: HashMap<(u32, u32), CondLook>,
    /// Each cell's style index by row then column, and each style's fill, font and borders;
    /// both empty when no style has any.
    cell_xf: Vec<Vec<u16>>,
    looks: Vec<Option<CellStyle>>,
    /// Column widths and row heights; `None` for the grid's defaults (formats that do not
    /// say, or a package that could not be read for them).
    layout: Option<(Axis, Axis)>,
    /// The same sheet read up to the cap, while a background thread is still reading it.
    /// Dropped (another sheet, another file), it stops that read.
    rest: Option<Later<Cells>>,
    /// [`plain`](Self::plain), worked out on the first paint.
    plain: std::cell::OnceCell<bool>,
    /// The rows the sheet says it has (its `dimension`), when it says.
    declared_rows: Option<usize>,
    /// [`row_bytes`](Self::row_bytes), worked out once.
    row_bytes: std::cell::OnceCell<u64>,
    /// A cell was left unread because it lies past the row cap. Blank rows before the cap
    /// don't show in `rows`, so the row count alone can't say the cap was reached.
    more: bool,
}

impl Cells {
    /// True when nothing in the sheet has a colour of its own (fills, borders, coloured
    /// fonts, colour scales): it is plain content and goes dark with the theme. Black text
    /// counts as plain, since it is what Excel writes for "automatic".
    fn plain(&self) -> bool {
        *self.plain.get_or_init(|| self.work_out_plain())
    }

    fn work_out_plain(&self) -> bool {
        let plain_font = |c: Option<Color>| c.is_none_or(|c| c == Color::BLACK);
        self.cond.is_empty()
            && self.looks.iter().flatten().all(|l| {
                l.fill.is_none() && l.borders.iter().all(Option::is_none) && l.font.is_none_or(|f| plain_font(f.color))
            })
            && self.rich.values().flat_map(|runs| runs.iter()).all(|r| r.font.is_none_or(|f| plain_font(f.color)))
    }

    /// Memory the rows read take, on average per row: their cells, texts and styles.
    fn row_bytes(&self) -> u64 {
        *self.row_bytes.get_or_init(|| {
            let vec = std::mem::size_of::<Vec<u8>>();
            let cell = std::mem::size_of::<Option<CellText>>();
            let cells: usize = self.rows.iter().map(|r| vec + r.capacity() * cell + r.iter().flatten().map(|c| c.text.capacity()).sum::<usize>()).sum();
            let styles: usize = self.cell_xf.iter().map(|r| vec + r.capacity() * 2).sum();
            ((cells + styles) / self.rows.len().max(1)) as u64
        })
    }

    fn put(&mut self, row: usize, col: usize, cell: CellText) {
        if cell.text.is_empty() {
            return;
        }
        if self.rows.len() <= row {
            self.rows.resize_with(row + 1, Vec::new);
        }
        let r = &mut self.rows[row];
        if r.len() <= col {
            r.resize_with(col + 1, || None);
        }
        r[col] = Some(cell);
        self.cols = self.cols.max(col + 1);
    }
}

impl Cells {
    /// Swaps in the rows read in the background, if they are ready, or with `wait`, once they
    /// are. A failed read keeps what is here.
    fn take_rest(&mut self, wait: bool) {
        let Some(rest) = &self.rest else { return };
        let got = match rest.take() {
            Answer::Ready(cells) => Some(cells),
            Answer::Waiting if wait => rest.wait(),
            Answer::Waiting => return,
            Answer::None => None,
        };
        match got {
            Some(cells) => *self = cells,
            None => self.rest = None,
        }
    }
}

impl GridSource for Cells {
    fn settle(&mut self) {
        // Copy everything up to the cap, not just the rows read before the first paint.
        self.take_rest(true);
    }
    fn rows(&self) -> usize {
        self.rows.len()
    }
    fn cols(&self) -> usize {
        self.cols
    }
    fn cell(&mut self, row: usize, col: usize) -> Option<GridCell<'_>> {
        let c = self.rows.get(row)?.get(col)?.as_ref()?;
        Some(GridCell {
            text: &c.text,
            align: c.align(),
            valign: c.valign(),
            wrap: c.bits & WRAP != 0,
            color: c.color,
            indent: c.indent,
            angle: c.angle,
            shrink: c.bits & SHRINK != 0,
            number: c.bits & NUMBER != 0,
        })
    }
    fn col_axis(&self) -> &Axis {
        match &self.layout {
            Some((cols, _)) => cols,
            None => &grid::DEFAULT_COLS,
        }
    }
    fn row_axis(&self) -> &Axis {
        match &self.layout {
            Some((_, rows)) => rows,
            None => &grid::DEFAULT_ROWS,
        }
    }
    fn merges(&self) -> &[Merge] {
        &self.merges
    }
    fn style(&self, row: usize, col: usize) -> Option<&CellStyle> {
        let i = *self.cell_xf.get(row)?.get(col)?;
        self.looks.get(i as usize)?.as_ref()
    }
    fn frozen(&self) -> (usize, usize) {
        self.frozen
    }
    fn cond(&self, row: usize, col: usize) -> Option<CondLook> {
        if self.cond.is_empty() {
            return None;
        }
        self.cond.get(&(row as u32, col as u32)).copied()
    }
    fn runs(&self, row: usize, col: usize) -> Option<&[Run]> {
        if self.rich.is_empty() {
            return None;
        }
        self.rich.get(&(row as u32, col as u32)).map(|r| &r[..])
    }
}

/// Sheet XML read past the first rows, before the first paint, looking for merged cells
/// (which Excel stores after all the rows). A sheet longer than this shows its merges once
/// the background read of the rest gets there.
const FIRST_MERGE_BUDGET: u64 = 2 << 20;

/// Largest xls or ods file read: calamine loads those whole, so a bigger one could take the
/// Viewer far past its RAM budget. Bigger ones get a File card.
pub const MAX_WHOLE_READ: u64 = 5 << 20;

/// Largest size the parts of a workbook that are read whole may unpack to: the shared strings,
/// styles and workbook parts of an xlsx or xlsb, and the content of an ods. A few MB on disk
/// can unpack to GBs; a workbook past this gets a File card. (Worksheets are read as a
/// stream, so they have no such limit unless they are [`PACKED_TIGHT`].)
pub const MAX_UNPACKED: u64 = 64 << 20;
/// How many times smaller than its contents a big worksheet has to be to count as filler. Rows
/// of cells pack about 10 times smaller, the emptiest perhaps 50; a run of one character, which
/// the reader has to hold whole, packs up to 1000.
const PACKED_TIGHT: u64 = 250;

/// Refuses a zip-packed workbook with a part that is read whole and unpacks past
/// [`MAX_UNPACKED`]. Anything else, also a file that isn't a zip, is left for the reader.
fn check_unpacked(path: &Path) -> Result<(), String> {
    let Ok(file) = crate::documents::file_access::open(path) else { return Ok(()) };
    let Ok(mut zip) = zip::ZipArchive::new(BufReader::new(file)) else { return Ok(()) };
    let whole = |name: &str| {
        let name = name.to_ascii_lowercase();
        let read = name.ends_with(".xml") || name.ends_with(".bin") || name.ends_with(".rels");
        read.then(|| !name.contains("/worksheets/"))
    };
    let read: Vec<(usize, bool)> =
        (0..zip.len()).filter_map(|i| zip.name_for_index(i)?.ok().and_then(|n| whole(&n)).map(|w| (i, w))).collect();
    for (i, whole) in read {
        // The reader stops with an error at the size the directory gives, so a part can't
        // unpack to more than it says here.
        let too_much = |size: u64, packed: u64| size > MAX_UNPACKED && (whole || size / PACKED_TIGHT > packed);
        if zip.by_index_raw(i).is_ok_and(|part| too_much(part.size(), part.compressed_size())) {
            return Err("This workbook is too large to preview".to_string());
        }
    }
    let checked = match zip.by_name("content.xml") {
        Ok(content) => check_repeats(content),
        Err(_) => Ok(()),
    };
    checked
}

/// Most cells an ods may come to once its repeats are written out, all its sheets together. A
/// few KB can ask for a row of 16,000 cells a million times over, and calamine writes them all
/// out before anything shows.
const MAX_ODS_CELLS: u64 = 2_000_000;

/// Refuses an ods whose repeated rows and cells come to more than [`MAX_ODS_CELLS`]. Rows and
/// cells that are empty to the end cost nothing: every ods ends with a million of those.
///
/// The reader goes through all of the content again after this, so only the rows that repeat
/// something that counts are taken apart here; the rest hold no more than they say.
fn check_repeats(content: impl std::io::Read) -> Result<(), String> {
    let (repeated, row_end) = (memchr::memmem::Finder::new("-repeated"), memchr::memmem::Finder::new("table-row>"));
    let mut content = BufReader::with_capacity(1 << 16, content);
    let mut tally = Repeats { rows: 1, ..Repeats::default() };
    let mut buf = Vec::new();
    // Up to here `buf` holds no end of a row.
    let mut seen = 0;
    loop {
        let more = content.fill_buf().map_or(0, |b| {
            buf.extend_from_slice(b);
            b.len()
        });
        content.consume(more);
        let mut done = 0;
        while let Some(at) = row_end.find(&buf[seen..]) {
            let end = seen + at + row_end.needle().len();
            let row = &buf[done..end];
            if tally.in_row || repeated.find(row).is_some_and(|at| !only_pads_the_end(row, at)) {
                tally.add(row);
            }
            if !tally.in_row {
                (tally.rows, tally.width, tally.filled) = (1, 0, 0);
            }
            (done, seen) = (end, end);
        }
        if more == 0 {
            tally.add(&buf[done..]); // rows whose end is written another way
        }
        if tally.cells > MAX_ODS_CELLS {
            return Err("This workbook is too large to preview".to_string());
        }
        if more == 0 {
            return Ok(()); // the end, or damage, which the reader reports better
        }
        buf.drain(..done);
        seen = buf.len().saturating_sub(row_end.needle().len());
    }
}

/// Whether all `row` repeats is one empty cell that ends it, its `-repeated` being at `at`:
/// that comes to nothing. Excel ends every row so, and taking each apart took as long as
/// reading the sheet.
fn only_pads_the_end(row: &[u8], at: usize) -> bool {
    let Some(cell) = memchr::memrchr(b'<', &row[..at]) else { return false };
    let (cell, repeats) = (&row[cell..], &row[at + 1..]);
    // With its quotes in pairs, the cell isn't part of another's attribute.
    cell.starts_with(b"<table:table-cell ")
        && memchr::memmem::find(repeats, b"-repeated").is_none()
        && memchr::memchr_iter(b'<', &cell[1..]).all(|i| cell.get(i + 2) == Some(&b'/'))
        && [&b"value-type"[..], b"formula", b"'"].iter().all(|n| memchr::memmem::find(cell, n).is_none())
        && memchr::memchr_iter(b'"', cell).count() % 2 == 0
}

/// What an ods's repeats come to.
#[derive(Default)]
struct Repeats {
    cells: u64,
    in_row: bool,
    /// The row being read: how often it repeats, how wide it is, and as far as something shows.
    rows: u64,
    width: u64,
    filled: u64,
}

impl Repeats {
    /// Counts the cells in `xml`, a piece of the content that ends where a row does.
    fn add(&mut self, xml: &[u8]) {
        use quick_xml::events::Event;
        let repeats = |e: &quick_xml::events::BytesStart, name: &[u8]| -> u64 {
            xlsx_formats::attr(e, name).and_then(|v| v.parse().ok()).unwrap_or(1)
        };
        let mut r = quick_xml::Reader::from_reader(xml);
        r.config_mut().check_end_names = false;
        r.config_mut().allow_unmatched_ends = true;
        let mut buf = Vec::new();
        loop {
            match r.read_event_into(&mut buf) {
                Ok(Event::Start(e)) if e.local_name().as_ref().as_bytes() == b"table-row" => {
                    (self.in_row, self.rows, self.width, self.filled) = (true, repeats(&e, b"number-rows-repeated"), 0, 0);
                }
                Ok(Event::Start(e) | Event::Empty(e)) if matches!(e.local_name().as_ref().as_bytes(), b"table-cell" | b"covered-table-cell") => {
                    self.width = self.width.saturating_add(repeats(&e, b"number-columns-repeated"));
                    if xlsx_formats::attr(&e, b"value-type").is_some() || xlsx_formats::attr(&e, b"formula").is_some() {
                        self.filled = self.width;
                    }
                }
                // A cell's text.
                Ok(Event::Start(e)) if e.local_name().as_ref().as_bytes() == b"p" => self.filled = self.width,
                Ok(Event::End(e)) if e.local_name().as_ref().as_bytes() == b"table-row" => {
                    self.cells = self.cells.saturating_add(self.rows.saturating_mul(self.filled));
                    self.in_row = false;
                }
                Ok(Event::Eof) | Err(_) => return,
                _ => {}
            }
            buf.clear();
        }
    }
}

fn open(path: &Path, ctx: &OpenContext) -> Result<Box<dyn Document>, String> {
    let max_rows = row_cap(ctx);
    let (sheets, cells) = load_first(path, None, max_rows, ctx.max_cols, ctx.host)?;
    Ok(Box::new(SheetDocument {
        path: path.to_path_buf(),
        max_rows,
        max_cols: ctx.max_cols,
        sheets,
        active: 0,
        cells,
        bg: ctx.host,
        offers_all: !ctx.show_all && ctx.embedded_rows.is_none(),
    }))
}

/// [`load`] for the first paint: up to [`FIRST_ROWS`] rows now and, if the sheet may go on
/// past them, the rest (up to `max_rows`) from a background thread, started through `bg`.
/// Sheet names, and the first rows with the rest of the rows still being read (if any) in
/// [`Cells::rest`].
type FirstLoad = (Vec<String>, Cells);

fn load_first(path: &Path, name: Option<&str>, max_rows: usize, max_cols: usize, bg: Host) -> Result<FirstLoad, String> {
    let go_on = AtomicBool::new(false);
    if max_rows <= FIRST_ROWS || matches!(kind(path), Kind::Whole) {
        return load(path, name, max_rows, max_cols, u64::MAX, &go_on);
    }
    let (sheets, mut cells) = load(path, name, FIRST_ROWS, max_cols, FIRST_MERGE_BUDGET, &go_on)?;
    if !cells.more {
        return Ok((sheets, cells));
    }
    let name = name.map(str::to_string).or_else(|| sheets.first().cloned());
    let path = path.to_path_buf();
    // The document may go (another file, another tab): the read then stops at the next cell.
    let rest = bg.start("sheet rows", move |stop| load(&path, name.as_deref(), max_rows, max_cols, u64::MAX, stop).ok().map(|(_, c)| c));
    // No thread to be had: the first rows are all it shows.
    cells.rest = rest.ok();
    Ok((sheets, cells))
}

/// How calamine reads a workbook.
enum Kind {
    /// Cell by cell, with each cell's number format (xlsx, xlsm).
    Xlsx,
    /// Cell by cell (xlsb).
    Xlsb,
    /// The whole workbook at once (xls, ods).
    Whole,
}

fn kind(path: &Path) -> Kind {
    match super::extension(path).as_str() {
        "xlsx" | "xlsm" => Kind::Xlsx,
        "xlsb" => Kind::Xlsb,
        _ => Kind::Whole,
    }
}

/// Opens the workbook once and reads sheet `name` (the first sheet if `None`), keeping at
/// most `max_rows` by `max_cols` cells from A1. Returns every sheet's name too.
/// Up to `merge_budget` bytes of sheet XML past the cap are read looking for merged cells.
/// Cell reading gives up (an error) once `stop` is set.
fn load(
    path: &Path,
    name: Option<&str>,
    max_rows: usize,
    max_cols: usize,
    merge_budget: u64,
    stop: &AtomicBool,
) -> Result<(Vec<String>, Cells), String> {
    fn pick(sheets: &[String], name: Option<&str>) -> Result<String, String> {
        name.or(sheets.first().map(String::as_str)).map(str::to_string).ok_or_else(|| "Workbook has no sheets".to_string())
    }
    /// The sheets Excel shows as tabs: all but the hidden ones (all, if every one is hidden).
    fn visible(meta: &[calamine::Sheet]) -> Vec<String> {
        let shown: Vec<String> =
            meta.iter().filter(|s| s.visible == calamine::SheetVisible::Visible).map(|s| s.name.clone()).collect();
        if shown.is_empty() {
            meta.iter().map(|s| s.name.clone()).collect()
        } else {
            shown
        }
    }
    check_unpacked(path)?;
    match kind(path) {
        Kind::Xlsx => {
            let file = crate::documents::file_access::open(path).map_err(|e| e.to_string())?;
            let mut wb: Xlsx<_> = Xlsx::new(BufReader::new(file)).map_err(|e: calamine::XlsxError| e.to_string())?;
            let sheets = visible(wb.sheets_metadata());
            let name = pick(&sheets, name)?;
            let formats = xlsx_formats::read(path, &name, max_rows, max_cols, merge_budget);
            let mut reader = wb.worksheet_cells_reader(&name).map_err(|e| e.to_string())?;
            let declared = declared_rows(reader.dimensions());
            // Numbers in cells that colour scales and data bars cover, for working out their looks.
            let ranges: Vec<Merge> = formats.iter().flat_map(|f| f.cond.iter().flat_map(|c| c.ranges.iter().copied())).collect();
            let mut values: HashMap<(u32, u32), f64> = HashMap::new();
            let mut cells = stream(
                || next_unless(stop, || reader.next_cell().map_err(|e| e.to_string())),
                max_rows,
                max_cols,
                |r, c| formats.as_ref().and_then(|f| f.xf(r, c).map(|x| (x, f.date1904))),
                |r, c, v| {
                    if !ranges.is_empty() && ranges.iter().any(|m| m.contains(r as usize, c as usize)) {
                        let n = match v {
                            DataRef::Int(i) => Some(*i as f64),
                            DataRef::Float(x) => Some(*x),
                            DataRef::DateTime(d) => Some(d.as_f64()),
                            _ => None,
                        };
                        if let Some(n) = n.filter(|n| n.is_finite()) {
                            values.insert((r, c), n);
                        }
                    }
                },
            )?;
            cells.declared_rows = declared;
            if let Some(f) = formats {
                cells.layout = Some((f.cols, f.rows));
                cells.merges = f.merges.unwrap_or_default();
                cells.frozen = (f.frozen.0 as usize, f.frozen.1 as usize);
                cells.rich = f.rich;
                cells.cond = cond::looks(&f.cond, &values);
                if f.xfs.iter().any(|x| x.look.is_some()) {
                    cells.looks = f.xfs.iter().map(|x| x.look).collect();
                    cells.cell_xf = f.cell_xf;
                }
            }
            Ok((sheets, cells))
        }
        Kind::Xlsb => {
            let file = crate::documents::file_access::open(path).map_err(|e| e.to_string())?;
            let mut wb: Xlsb<_> = Xlsb::new(BufReader::new(file)).map_err(|e: calamine::XlsbError| e.to_string())?;
            let sheets = visible(wb.sheets_metadata());
            let name = pick(&sheets, name)?;
            let mut reader = wb.worksheet_cells_reader(&name).map_err(|e| e.to_string())?;
            let declared = declared_rows(reader.dimensions());
            let mut cells = stream(
                || next_unless(stop, || reader.next_cell().map_err(|e| e.to_string())),
                max_rows,
                max_cols,
                |_, _| None,
                |_, _, _| {},
            )?;
            cells.declared_rows = declared;
            Ok((sheets, cells))
        }
        Kind::Whole => {
            let size = crate::documents::file_access::metadata(path).map_err(|e| e.to_string())?.len();
            if size > MAX_WHOLE_READ {
                return Err("This workbook is too large to preview".to_string());
            }
            let mut wb = whole_workbook(path)?;
            let sheets = visible(wb.sheets_metadata());
            let name = pick(&sheets, name)?;
            let range = wb.worksheet_range(&name).map_err(|e| e.to_string())?;
            Ok((sheets, whole_cells(&range, max_rows, max_cols)))
        }
    }
}

/// The rows a sheet's `dimension` says it has, if it says (calamine gives A1:A1 when not).
fn declared_rows(d: calamine::Dimensions) -> Option<usize> {
    (d.end.0 > 0).then_some(d.end.0 as usize + 1)
}

/// The capped cells of a sheet read whole (xls, ods).
fn whole_cells(range: &calamine::Range<Data>, max_rows: usize, max_cols: usize) -> Cells {
    let mut cells = Cells { declared_rows: range.end().map(|(r, _)| r as usize + 1), ..Cells::default() };
    let (r0, c0) = range.start().unwrap_or((0, 0));
    for (r, c, v) in range.used_cells() {
        let (r, c) = (r0 as usize + r, c0 as usize + c);
        if r >= max_rows {
            cells.more = true;
        } else if c < max_cols {
            cells.put(r, c, display(&data_ref(v), None));
        }
    }
    cells
}

/// Every visible sheet of an xls or ods workbook from one read of it, capped: calamine reads
/// those whole anyway, so a sheet past the first costs no second read.
fn load_whole_all(path: &Path, max_rows: usize, max_cols: usize) -> Result<Vec<(String, Cells)>, String> {
    let size = crate::documents::file_access::metadata(path).map_err(|e| e.to_string())?.len();
    if size > MAX_WHOLE_READ {
        return Err("This workbook is too large to preview".to_string());
    }
    check_unpacked(path)?;
    let mut wb = whole_workbook(path)?;
    let meta = wb.sheets_metadata().to_vec();
    let shown: Vec<String> =
        meta.iter().filter(|s| s.visible == calamine::SheetVisible::Visible).map(|s| s.name.clone()).collect();
    let names = if shown.is_empty() { meta.iter().map(|s| s.name.clone()).collect() } else { shown };
    if names.is_empty() {
        return Err("Workbook has no sheets".to_string());
    }
    let mut out = Vec::with_capacity(names.len());
    for name in names {
        // A sheet that can't be read shows empty rather than losing the others.
        let cells = wb.worksheet_range(&name).map(|r| whole_cells(&r, max_rows, max_cols)).unwrap_or_default();
        out.push((name, cells));
    }
    Ok(out)
}

/// A workbook shown inside another document (an email's attachment), one document per
/// visible sheet, each opened once: an xlsx or xlsb sheet is read straight away when it is
/// asked for (never the first sheet first), and an xls or ods workbook is read once, every
/// sheet's capped cells kept from that read until their documents are taken.
pub struct Book {
    path: PathBuf,
    max_rows: usize,
    max_cols: usize,
    sheets: Vec<String>,
    /// xls/ods: the sheets read with the first, by index (the first is taken at open).
    read: Vec<Option<Cells>>,
    bg: Host,
}

/// Opens `path` as a [`Book`], with its first sheet's document.
pub fn open_book(path: &Path, ctx: &OpenContext) -> Result<(Book, Box<dyn Document>), String> {
    let mut book = Book {
        path: path.to_path_buf(),
        max_rows: ctx.max_rows,
        max_cols: ctx.max_cols,
        sheets: Vec::new(),
        read: Vec::new(),
        bg: ctx.host,
    };
    let first = match kind(path) {
        Kind::Whole => {
            let all = load_whole_all(path, ctx.max_rows, ctx.max_cols)?;
            let (sheets, mut read): (Vec<String>, Vec<Option<Cells>>) = all.into_iter().map(|(n, c)| (n, Some(c))).unzip();
            let cells = read[0].take().unwrap_or_default();
            book.sheets = sheets;
            book.read = read;
            cells
        }
        _ => {
            let (sheets, cells) = load_first(path, None, ctx.max_rows, ctx.max_cols, ctx.host)?;
            book.sheets = sheets;
            cells
        }
    };
    let doc = book.document(0, first);
    Ok((book, doc))
}

impl Book {
    /// The visible sheets' names, in tab order.
    pub fn names(&self) -> &[String] {
        &self.sheets
    }

    /// Sheet `index`'s document (once each: a second ask for the same sheet reads it again).
    pub fn sheet(&mut self, index: usize) -> Result<Box<dyn Document>, String> {
        let name = self.sheets.get(index).ok_or("This sheet couldn't be read")?.clone();
        let cells = match self.read.get_mut(index).and_then(Option::take) {
            Some(cells) => cells,
            None => load_first(&self.path, Some(&name), self.max_rows, self.max_cols, self.bg)?.1,
        };
        Ok(self.document(index, cells))
    }

    fn document(&self, active: usize, cells: Cells) -> Box<dyn Document> {
        Box::new(SheetDocument {
            path: self.path.clone(),
            max_rows: self.max_rows,
            max_cols: self.max_cols,
            sheets: self.sheets.clone(),
            active,
            cells,
            bg: self.bg,
            offers_all: false,
        })
    }
}

/// Reads cells in row order from `next` until the row cap, formatting each with `format_of`.
/// The next cell from `next`, or an error once `stop` is set.
fn next_unless<T>(stop: &AtomicBool, next: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    if stop.load(Relaxed) {
        return Err("stopped".to_string());
    }
    next()
}

fn stream<'a, 'f>(
    mut next: impl FnMut() -> Result<Option<Cell<DataRef<'a>>>, String>,
    max_rows: usize,
    max_cols: usize,
    format_of: impl Fn(u32, u32) -> Option<(&'f Xf, bool)>,
    mut seen: impl FnMut(u32, u32, &DataRef),
) -> Result<Cells, String> {
    let mut cells = Cells::default();
    while let Some(cell) = next()? {
        let (r, c) = cell.get_position();
        if r as usize >= max_rows {
            cells.more = true;
            break;
        }
        if (c as usize) < max_cols {
            seen(r, c, cell.get_value());
            cells.put(r as usize, c as usize, display(cell.get_value(), format_of(r, c)));
        }
    }
    Ok(cells)
}

fn data_ref(v: &Data) -> DataRef<'_> {
    match v {
        Data::Int(i) => DataRef::Int(*i),
        Data::Float(x) => DataRef::Float(*x),
        Data::String(s) => DataRef::SharedString(s),
        Data::Bool(b) => DataRef::Bool(*b),
        Data::DateTime(d) => DataRef::DateTime(*d),
        Data::DateTimeIso(s) => DataRef::DateTimeIso(s.clone()),
        Data::DurationIso(s) => DataRef::DurationIso(s.clone()),
        Data::Error(e) => DataRef::Error(e.clone()),
        Data::Empty => DataRef::Empty,
    }
}

/// What Excel shows for a saved value in a cell of style `xf`, and where in the cell.
fn display(v: &DataRef, xf: Option<(&Xf, bool)>) -> CellText {
    let fmt = xf.and_then(|(x, date1904)| Some((x.fmt.as_deref()?, date1904)));
    let (text, align, color) = shown(v, fmt);
    let number = matches!(v, DataRef::Int(_) | DataRef::Float(_) | DataRef::DateTime(_));
    let mut flags = if number { NUMBER } else { 0 };
    let (align, valign, indent, angle) = match xf {
        Some((x, _)) => {
            flags |= if x.wrap { WRAP } else { 0 } | if x.shrink { SHRINK } else { 0 };
            (x.halign.unwrap_or(align), x.valign, x.indent, x.angle)
        }
        None => (align, VAlign::Bottom, 0, 0),
    };
    CellText { text, bits: CellText::pack(align, valign, flags), indent, angle, color }
}

/// The text Excel shows for a saved value, where General alignment puts it (numbers right,
/// text left, booleans and errors centred) and the colour its number format gives it.
fn shown(v: &DataRef, fmt: Option<(&NumFmt, bool)>) -> (String, Align, Option<Color>) {
    let number = |x: f64| match fmt {
        Some((f, date1904)) => f.format_colored(x, date1904),
        None => (numfmt::general(x), None),
    };
    let plain = |(text, align): (String, Align)| (text, align, None);
    match v {
        DataRef::Int(i) => {
            let (t, c) = number(*i as f64);
            (t, Align::Right, c)
        }
        DataRef::Float(x) => {
            let (t, c) = number(*x);
            (t, Align::Right, c)
        }
        _ => plain(shown_other(v, fmt)),
    }
}

/// [`shown`] for anything but a plain number.
fn shown_other(v: &DataRef, fmt: Option<(&NumFmt, bool)>) -> (String, Align) {
    match v {
        DataRef::Empty => (String::new(), Align::Left),
        DataRef::String(s) => (s.clone(), Align::Left),
        DataRef::SharedString(s) => (s.to_string(), Align::Left),
        DataRef::Int(i) => (numfmt::general(*i as f64), Align::Right),
        DataRef::Float(x) => (numfmt::general(*x), Align::Right),
        DataRef::DateTime(dt) => {
            let text = match fmt {
                Some((f, date1904)) => f.format(dt.as_f64(), date1904),
                None => default_datetime(dt),
            };
            (text, Align::Right)
        }
        DataRef::DateTimeIso(s) | DataRef::DurationIso(s) => (s.replace('T', " "), Align::Right),
        DataRef::Bool(b) => ((if *b { "TRUE" } else { "FALSE" }).to_string(), Align::Center),
        DataRef::Error(e) => (e.to_string(), Align::Center),
    }
}

/// A date or time from a reader that says only that a cell is one (xls, xlsb): Excel's usual
/// short date, time, or both; elapsed time for durations.
fn default_datetime(dt: &ExcelDateTime) -> String {
    let v = dt.as_f64();
    let date1904 = *dt == ExcelDateTime::new(v, ExcelDateTimeType::DateTime, true)
        || *dt == ExcelDateTime::new(v, ExcelDateTimeType::TimeDelta, true);
    let duration = *dt == ExcelDateTime::new(v, ExcelDateTimeType::TimeDelta, date1904);
    let code = if duration {
        "[h]:mm:ss".to_string()
    } else if v < 1.0 {
        "h:mm:ss".to_string()
    } else {
        numfmt::builtin_local(if v.fract() == 0.0 { 14 } else { 22 }).unwrap_or_default()
    };
    NumFmt::parse(&code).format(v, date1904)
}

impl Document for SheetDocument {
    fn selectable(&mut self) -> Selectable<'_> {
        Selectable::Cells(&mut self.cells)
    }

    fn kind(&self) -> &'static str {
        "sheet"
    }


    fn tabs(&self) -> Vec<String> {
        self.sheets.clone()
    }

    fn active_tab(&self) -> usize {
        self.active
    }

    fn capped(&self) -> bool {
        self.cells.rows.len() >= self.max_rows || (self.cells.rest.is_none() && self.cells.more)
    }

    fn show_all(&self) -> Option<AllCost> {
        // Offered once the rows up to the cap are all in, and only if they reach it.
        if !self.offers_all || self.cells.rest.is_some() || !self.capped() {
            return None;
        }
        let read = self.cells.rows.len();
        // A sheet that says it ends right at the cap has nothing more to show.
        let more = match self.cells.declared_rows {
            Some(n) if n <= read => return None,
            n => n.map(|n| (n - read) as u64),
        };
        Some(show_all::cost_of(more, self.cells.row_bytes(), ALL_ROWS.saturating_sub(read) as u64))
    }

    fn select_tab(&mut self, index: usize) -> bool {
        let Some(name) = self.sheets.get(index) else { return false };
        if index == self.active {
            return true;
        }
        match load_first(&self.path, Some(name), self.max_rows, self.max_cols, self.bg) {
            Ok((_, cells)) => {
                self.cells = cells;
                self.active = index;
                true
            }
            Err(_) => false,
        }
    }

    fn view(&mut self, vp: &Viewport, m: &dyn Measure) -> Frame {
        if self.cells.rest.is_some() {
            // Rows this view reaches (with a screen to spare): past what is read, wait.
            let reach = grid::hit(&self.cells, vp, 0, vp.height * 2).0.unwrap_or(0);
            self.cells.take_rest(reach >= self.cells.rows.len());
        }
        // A sheet with no colours of its own is plain content; a styled one keeps its paper.
        let pal = theme::palette_for(self.cells.plain());
        grid::view(&mut self.cells, vp, m, &pal)
    }
}

/// An xls or ods workbook, read whole into memory (calamine reads those whole anyway) through
/// `file_access`, so a Viewer that can't open files by name reads it too.
fn whole_workbook(path: &Path) -> Result<calamine::Sheets<std::io::Cursor<Vec<u8>>>, String> {
    let bytes = crate::documents::file_access::read(path).map_err(|e| e.to_string())?;
    calamine::open_workbook_auto_from_rs(std::io::Cursor::new(bytes)).map_err(|e| e.to_string())
}
