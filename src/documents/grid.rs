//! The spreadsheet grid: column letters, row numbers, grid lines and cell text, laid out for
//! a viewport. Shared by every tabular format (sheets, CSV/TSV): a format implements
//! [`GridSource`] and calls [`view`] from its [`Document::view`](super::Document::view).
//!
//! Only the cells inside the viewport are asked for, so a source can decode lazily.

use crate::cut::Cut;
use super::{theme::Palette, Align, Color, Family, Frame, Item, Measure, Rect, Size, Steps, TextStyle, Viewport};

// Grid metrics at 96 dpi, zoom 1. Sources without their own sizes get COL_W by ROW_H cells.
const COL_W: i32 = 110;
const ROW_H: i32 = 20;
const HDR_W: i32 = 44;
const FONT: i32 = 12;


/// Most cells one copy takes, so Ctrl+A, Ctrl+C on a huge CSV stays a few MB.
pub const MAX_COPY_CELLS: usize = 300_000;

/// The sizes a source that has none of its own gets.
pub static DEFAULT_COLS: Axis = Axis::uniform(COL_W);
pub static DEFAULT_ROWS: Axis = Axis::uniform(ROW_H);

/// One cell's display text and how it sits in the cell (Excel puts numbers on the right).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GridCell<'a> {
    pub text: &'a str,
    pub align: Align,
    pub valign: VAlign,
    /// Wrapped text stays inside its cell rather than spilling into the next ones.
    pub wrap: bool,
    /// Text colour, if not the default.
    pub color: Option<Color>,
    /// Indent levels from the aligned edge.
    pub indent: u8,
    /// Degrees counter-clockwise, -90..=90.
    pub angle: i8,
    /// Shrink the font until the text fits the cell.
    pub shrink: bool,
    /// A number: shown as `####` when it does not fit, never spilled.
    pub number: bool,
}

/// Where text sits from top to bottom of its cell. Excel's default is the bottom.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VAlign {
    Top,
    Center,
    #[default]
    Bottom,
}

/// How a cell looks beyond its text: background, font and borders. Sizes are 96-dpi,
/// zoom-1 pixels like everything else in the grid.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CellStyle {
    pub fill: Option<Color>,
    /// `None` for the grid's own font.
    pub font: Option<CellFont>,
    /// Left, right, top, bottom.
    pub borders: [Option<Edge>; 4],
}

/// What a conditional format adds to a cell: a colour-scale fill, and a data bar as a
/// share of the cell's width (0..=1000) in a colour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CondLook {
    pub fill: Option<Color>,
    pub bar: Option<(u16, Color)>,
}

/// One run of a cell's text that mixes fonts: up to byte `end`, in `font`, or in the cell's
/// own font if `None`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Run {
    pub end: u32,
    pub font: Option<CellFont>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellFont {
    pub size: i32,
    pub family: Family,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub color: Option<Color>,
}

/// One side of a cell's border.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Edge {
    pub color: Color,
    /// Line width in 96-dpi pixels (1 thin, 2 medium, 3 thick).
    pub width: i32,
    /// Two thin lines with a gap.
    pub double: bool,
}

/// Cells merged into one, shown with the text of the top-left one. 0-based, inclusive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Merge {
    pub row: u32,
    pub col: u32,
    pub last_row: u32,
    pub last_col: u32,
}

impl Merge {
    pub fn contains(&self, row: usize, col: usize) -> bool {
        (self.row as usize..=self.last_row as usize).contains(&row)
            && (self.col as usize..=self.last_col as usize).contains(&col)
    }
}

impl<'a> GridCell<'a> {
    pub fn left(text: &'a str) -> Self {
        GridCell {
            text,
            align: Align::Left,
            valign: VAlign::Bottom,
            wrap: false,
            color: None,
            indent: 0,
            angle: 0,
            shrink: false,
            number: false,
        }
    }
}

/// The sizes along one axis of a grid (column widths or row heights) in 96-dpi, zoom-1
/// pixels: one default size plus the few rows or columns that differ. A size of 0 is a
/// hidden row or column. Lookups both ways (index to offset, offset to index) are O(log n)
/// in the number of overrides, and an axis with none costs no memory.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Axis {
    default: i32,
    /// `(index, size)` for each row or column that is not `default`, sorted by index.
    sizes: Vec<(u32, i32)>,
    /// The offset of each entry in `sizes`.
    starts: Vec<i64>,
}

impl Axis {
    /// Every row or column `size` long.
    pub const fn uniform(size: i32) -> Axis {
        Axis {
            default: size,
            sizes: Vec::new(),
            starts: Vec::new(),
        }
    }

    /// `default` everywhere except the `(index, size)` pairs given (any order; for a repeated
    /// index, the last one wins).
    pub fn new(default: i32, mut sizes: Vec<(u32, i32)>) -> Axis {
        let default = default.max(1);
        sizes.reverse();
        sizes.sort_by_key(|&(i, _)| i); // stable: the last given for an index comes first
        sizes.dedup_by_key(|&mut (i, _)| i);
        sizes.retain(|&(_, s)| s != default);
        sizes.iter_mut().for_each(|e| e.1 = e.1.max(0));
        let mut starts = Vec::with_capacity(sizes.len());
        let mut delta = 0i64; // sum of (size - default) so far
        for &(i, s) in &sizes {
            starts.push(i as i64 * default as i64 + delta);
            delta += (s - default) as i64;
        }
        Axis {
            default,
            sizes,
            starts,
        }
    }

    /// The usual size.
    pub fn default_size(&self) -> i32 {
        self.default
    }

    /// The size of row or column `i`; 0 if it is hidden.
    pub fn size(&self, i: usize) -> i32 {
        match self
            .sizes
            .binary_search_by_key(&(i as u64), |&(j, _)| j as u64)
        {
            Ok(k) => self.sizes[k].1,
            Err(_) => self.default,
        }
    }

    /// True if row or column `i` is hidden.
    pub fn is_hidden(&self, i: usize) -> bool {
        self.size(i) == 0
    }

    /// The offset of row or column `i` from the first one: the sum of the sizes before it.
    pub fn start(&self, i: usize) -> i64 {
        let k = self.sizes.partition_point(|&(j, _)| (j as usize) < i);
        if k == 0 {
            return i as i64 * self.default as i64;
        }
        let (j, s) = self.sizes[k - 1];
        self.starts[k - 1] + s as i64 + (i as i64 - j as i64 - 1) * self.default as i64
    }

    /// The row or column under offset `pos` (never a hidden one).
    pub fn index_at(&self, pos: i64) -> usize {
        let pos = pos.max(0);
        let k = self.starts.partition_point(|&s| s <= pos);
        if k == 0 {
            return (pos / self.default as i64) as usize;
        }
        let (j, s) = self.sizes[k - 1];
        let st = self.starts[k - 1];
        if pos < st + s as i64 {
            return j as usize;
        }
        j as usize + 1 + ((pos - st - s as i64) / self.default as i64) as usize
    }
}

/// The cells of a grid. Rows and columns are 0-based.
pub trait GridSource {
    /// Rows to show. A source that has not seen its end yet may return an estimate.
    fn rows(&self) -> usize;
    /// Columns to show.
    fn cols(&self) -> usize;
    /// The cell at (`row`, `col`), or `None` if it is empty. Only called for visible cells,
    /// so a lazy source can decode on demand (hence `&mut`).
    fn cell(&mut self, row: usize, col: usize) -> Option<GridCell<'_>>;
    /// Column widths (0 = hidden).
    fn col_axis(&self) -> &Axis {
        &DEFAULT_COLS
    }
    /// Row heights (0 = hidden).
    fn row_axis(&self) -> &Axis {
        &DEFAULT_ROWS
    }
    /// Merged cells, in any order.
    fn merges(&self) -> &[Merge] {
        &[]
    }
    /// How cell (`row`, `col`) looks beyond its text, if not plain.
    fn style(&self, _row: usize, _col: usize) -> Option<&CellStyle> {
        None
    }
    /// Frozen rows and columns at the top and left, which stay put while the rest scrolls.
    fn frozen(&self) -> (usize, usize) {
        (0, 0)
    }
    /// Called before the selection is copied: a source still reading rows in the background
    /// finishes, so the copy reaches the cap and not just the rows read so far.
    fn settle(&mut self) {}
    /// The runs of a cell whose text mixes fonts; `None` for one font throughout.
    fn runs(&self, _row: usize, _col: usize) -> Option<&[Run]> {
        None
    }
    /// A colour scale's fill or a data bar on the cell, if any.
    fn cond(&self, _row: usize, _col: usize) -> Option<CondLook> {
        None
    }
}

/// One visible row or column: its index, and where it is in the window and how long, in
/// device pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Span {
    i: usize,
    pos: i32,
    len: i32,
}

/// Zoom-1, 96-dpi offset to device pixels. Every edge goes through here, so neighbouring
/// cells share their edges exactly at any zoom.
fn dev(vp: &Viewport, v: i64) -> i64 {
    (v as f64 * vp.factor() as f64).round() as i64
}

/// The rows or columns of `axis` that show in a window `len` long, the first starting at
/// window position `origin` (past the headers), scrolled by `scroll`. Hidden ones are left out.
/// Goes on past `count` (as an empty sheet does) to fill the window.
fn spans(axis: &Axis, vp: &Viewport, origin: i32, scroll: i32, len: i32) -> Vec<Span> {
    let scroll = scroll.max(0) as i64;
    let f = vp.factor() as f64;
    let mut i = axis.index_at((scroll as f64 / f) as i64);
    // Rounding: step to the one whose device span really holds `scroll`.
    while i > 0 && dev(vp, axis.start(i)) > scroll {
        i -= 1;
    }
    while dev(vp, axis.start(i + 1)) <= scroll {
        i += 1;
    }
    let mut out = Vec::new();
    let mut start = dev(vp, axis.start(i));
    loop {
        let pos = origin as i64 + start - scroll;
        if pos >= len as i64 {
            break;
        }
        let end = dev(vp, axis.start(i + 1));
        if end > start {
            out.push(Span {
                i,
                pos: pos as i32,
                len: (end - start) as i32,
            });
        }
        start = end;
        i += 1;
    }
    out
}

/// How far back past the window's left edge to look for a cell whose text spills into it.
const LOOKBACK: usize = 64;

/// One cell's place in a row being laid out, with its text if it has any. `filled` cells
/// (with text, or inside a merged area) stop text spilling from their neighbours.
struct Slot {
    pos: i32,
    len: i32,
    filled: bool,
    text: Option<Owned>,
}

/// A cell's text and how it sits, copied out of the source.
struct Owned {
    text: String,
    align: Align,
    valign: VAlign,
    wrap: bool,
    color: Option<Color>,
    font: Option<CellFont>,
    indent: u8,
    angle: i8,
    shrink: bool,
    number: bool,
    runs: Option<Box<[Run]>>,
}

impl Owned {
    /// Cell (`row`, `col`) of `src`, if it has text.
    fn at(src: &mut dyn GridSource, row: usize, col: usize) -> Option<Owned> {
        let font = src.style(row, col).and_then(|s| s.font);
        let runs = src.runs(row, col).map(Box::from);
        src.cell(row, col).filter(|g| !g.text.is_empty()).map(|g| Owned::of(g, font, runs))
    }

    fn of(g: GridCell, font: Option<CellFont>, runs: Option<Box<[Run]>>) -> Owned {
        let runs = runs.filter(|r| r.last().is_some_and(|l| l.end as usize == g.text.len()));
        Owned {
            runs,
            text: g.text.to_string(),
            align: g.align,
            valign: g.valign,
            wrap: g.wrap,
            color: g.color,
            font,
            indent: g.indent,
            angle: g.angle,
            shrink: g.shrink,
            number: g.number,
        }
    }
}

/// One indent level, as Excel draws it at the default font.
const INDENT: i32 = 9;

/// How cell text is placed: the grid's font, the cell padding, and the box one line takes
/// (the default row height, so single lines sit where Excel puts them).
struct Lay<'v> {
    vp: &'v Viewport,
    pal: &'v Palette,
    m: &'v dyn Measure,
    style: TextStyle,
    pad: i32,
    line: i32,
}

impl Lay<'_> {
    /// The text style for `cell`: its own font if it has one, else the grid's.
    fn style_of(&self, cell: &Owned) -> TextStyle {
        self.style_with(cell, cell.font)
    }

    /// The text style for `cell` drawn in `font` (a run's, or the cell's own).
    fn style_with(&self, cell: &Owned, font: Option<CellFont>) -> TextStyle {
        let mut st = TextStyle { align: cell.align, ..self.style };
        if let Some(f) = font {
            st = TextStyle {
                size: self.vp.px(f.size),
                family: f.family,
                bold: f.bold,
                italic: f.italic,
                underline: f.underline,
                strike: f.strike,
                color: f.color.unwrap_or(st.color),
                ..st
            };
        }
        st.angle = cell.angle as i16;
        // A number format's colour ([Red]) wins over the font's. Black is what Excel writes
        // for "automatic": on dark paper it is the palette's text.
        let color = cell.color.unwrap_or(st.color);
        let color = if self.pal.dark && color == Color::BLACK { self.pal.text } else { color };
        TextStyle { color, ..st }
    }

    /// Height of one line of `style`: the default row for the grid's own size, else in
    /// proportion to it.
    fn line_of(&self, style: &TextStyle) -> i32 {
        if style.size == self.style.size {
            self.line
        } else {
            self.line * style.size / self.style.size.max(1)
        }
    }

    /// Draws `cell` inside `area` (a cell, a merged area or a spill), clipped to it.
    fn text(&self, f: &mut Frame, area: Rect, mut cell: Owned) {
        let mut style = self.style_of(&cell);
        let (mut x, mut w) = (area.x + self.pad, area.w - 2 * self.pad);
        let indent = self.vp.px(INDENT) * cell.indent as i32;
        match cell.align {
            Align::Left => x += indent,
            Align::Right => {}
            Align::Center => {}
        }
        w -= indent;
        if cell.angle != 0 {
            // Rotated: drawn from the cell's corner, clipped to the whole cell.
            f.text(Rect::new(area.x + self.pad, area.y + 1, area.w - self.pad, area.h - 1), cell.text, style);
            return;
        }
        // Numbers may use most of the padding before they count as too wide.
        if cell.number && cell.align == Align::Right {
            w += self.pad - 1;
        }
        let room = w;
        if !cell.wrap && (cell.shrink || cell.number) && cell.text.chars().count() as i64 * i64::from(style.size) / 2 >= i64::from(room) {
            let tw = self.m.text_width(&cell.text, &style);
            if tw > room && cell.shrink {
                // Font widths do not scale exactly with size (hinting), so measure again
                // until it fits.
                let mut tw = tw;
                for _ in 0..8 {
                    if tw <= room || style.size <= 1 {
                        break;
                    }
                    style.size = (style.size * room / tw.max(1)).min(style.size - 1).max(1);
                    tw = self.m.text_width(&cell.text, &style);
                }
                cell.runs = None;
            } else if tw > room {
                // Excel never cuts a number: it fills the cell with #.
                let hash = self.m.text_width("#", &style).max(1);
                cell.text = "#".repeat((w / hash).max(1) as usize);
                cell.runs = None;
            }
        }
        let line = self.line_of(&style);
        if let Some(runs) = cell.runs.take().filter(|_| !cell.wrap) {
            self.runs(f, area, (x, w), &cell, &runs);
            return;
        }
        if !cell.wrap {
            let y = self.top(area, line, cell.valign).max(area.y + 1);
            f.text(Rect::new(x, y, w, area.bottom() - y), cell.text, style);
            return;
        }
        // Wrapped: as many lines as the text takes at the cell's width, an item each.
        let step = self.m.line_height(&style).max(1);
        let mut lines = Vec::new();
        for para in cell.text.split('\n') {
            for range in super::wrap::wrap(para, w, &style, self.m) {
                lines.push(para.cut(range).trim_end().to_string());
            }
        }
        let block = (lines.len() as i32 - 1) * step + line;
        let mut y = self.top(area, block, cell.valign);
        for text in lines {
            let top = y.max(area.y + 1);
            let bottom = (y + line).min(area.bottom());
            if bottom > top && !text.is_empty() {
                f.text(Rect::new(x, top, w, bottom - top), text, style);
            }
            y += step;
        }
    }

    /// Draws a single line of text whose `runs` mix fonts: one item per run, side by side,
    /// each standing on the cell's alignment line, all clipped to `area`.
    fn runs(&self, f: &mut Frame, area: Rect, (x, w): (i32, i32), cell: &Owned, runs: &[Run]) {
        let mut parts = Vec::with_capacity(runs.len());
        let mut at = 0;
        let mut total = 0;
        for run in runs {
            let end = run.end as usize;
            if end <= at || !cell.text.is_char_boundary(end) {
                continue;
            }
            // Line breaks show as nothing on one line, as in an unwrapped Excel cell.
            let text = cell.text.cut(at..end).replace(['\r', '\n'], "");
            let st = TextStyle { align: Align::Left, ..self.style_with(cell, run.font.or(cell.font)) };
            let tw = self.m.text_width(&text, &st);
            total += tw;
            parts.push((text, st, tw));
            at = end;
        }
        let mut px = match cell.align {
            Align::Left => x,
            Align::Right => x + w - total,
            Align::Center => x + (w - total) / 2,
        };
        for (text, st, tw) in parts {
            let y = self.top(area, self.line_of(&st), cell.valign).max(area.y + 1);
            // Each run's box reaches the end of the area, so measuring a pixel short cuts
            // nothing; a run cut off on the left is drawn right-aligned to where it ends.
            let left = px.max(area.x);
            let (right, st) = if px < left { ((px + tw).min(area.right()), TextStyle { align: Align::Right, ..st }) } else { (area.right(), st) };
            if right > left && !text.is_empty() {
                f.text(Rect::new(left, y, right - left, area.bottom() - y), text, st);
            }
            px += tw;
        }
    }

    /// Where a block of text `block` high starts inside `area`.
    fn top(&self, area: Rect, block: i32, valign: VAlign) -> i32 {
        match valign {
            VAlign::Top => area.y + 2,
            VAlign::Center => area.y + (area.h - block) / 2 + 2,
            VAlign::Bottom => area.bottom() - block + 2,
        }
    }
}

/// Draws a cell's borders around `r`, each on the grid line it replaces.
fn borders(f: &mut Frame, vp: &Viewport, r: Rect, edges: &[Option<Edge>; 4]) {
    for (side, e) in edges.iter().enumerate() {
        let Some(e) = e else { continue };
        let wd = vp.px(e.width);
        let off = (wd - 1) / 2;
        let lines: &[i32] = if e.double { &[-1, 1] } else { &[0] };
        let gap = vp.px(1);
        for &k in lines {
            let d = k * gap;
            let rect = match side {
                0 => Rect::new(r.x - off + d, r.y, wd, r.h + 1),
                1 => Rect::new(r.right() - off + d, r.y, wd, r.h + 1),
                2 => Rect::new(r.x, r.y - off + d, r.w + 1, wd),
                _ => Rect::new(r.x, r.bottom() - off + d, r.w + 1, wd),
            };
            f.fill(rect, e.color);
        }
    }
}

/// Lays out the visible part of `src` for `vp`: grid lines, cell fills, borders and text,
/// then column letters along the top and row numbers down the left, which stay put while
/// the cells scroll. Text too long for its cell spills into empty neighbours as in Excel
/// (left-aligned to the right, centred both ways; numbers and wrapped text never), measured
/// with `m`. Merged areas show their top-left cell across the whole area. The viewport's
/// [`cells`](Viewport::cells), if any, are shaded under the text and outlined, and their row
/// numbers and column letters darkened. A [`text_only`](Viewport::text_only) view is the cells'
/// text alone. The grid's own colours (paper, lines, headers, selection, text with no colour
/// of its own) are `pal`'s.
pub fn view(src: &mut dyn GridSource, vp: &Viewport, m: &dyn Measure, pal: &Palette) -> Frame {
    let (rows, cols) = (src.rows(), src.cols());
    let (hdr_h, hdr_w) = (vp.px(ROW_H), vp.px(HDR_W));
    let pad = vp.px(4);
    let style = TextStyle::sized(vp.px(FONT)).colored(pal.text);
    let (w, h) = (vp.width, vp.height);
    let (fr, fc) = src.frozen();
    let (panes, extent, steps) = {
        let (ca, ra) = (src.col_axis(), src.row_axis());
        let to_i32 = |v: i64| v.clamp(0, i32::MAX as i64) as i32;
        let extent = Size {
            width: to_i32(hdr_w as i64 + dev(vp, ca.start(cols))),
            height: to_i32(hdr_h as i64 + dev(vp, ra.start(rows))),
        };
        let (fw, fh) = (to_i32(dev(vp, ca.start(fc))).min(w), to_i32(dev(vp, ra.start(fr))).min(h));
        let line_y = vp.px(ra.default_size());
        let page_y = ((h - hdr_h - fh) / line_y - 1).max(1) * line_y;
        let steps = Steps { line_x: vp.px(ca.default_size()), line_y, page_y, wheel_y: 3 * line_y };
        // The scrolling cells, then the frozen columns, rows and corner over them.
        let (x0, y0) = (hdr_w + fw, hdr_h + fh);
        let scroll_cols: Vec<Span> = spans(ca, vp, hdr_w, vp.scroll_x, w).into_iter().filter(|c| c.i >= fc).collect();
        let scroll_rows: Vec<Span> = spans(ra, vp, hdr_h, vp.scroll_y, h).into_iter().filter(|r| r.i >= fr).collect();
        let fixed_cols: Vec<Span> = spans(ca, vp, hdr_w, 0, x0).into_iter().filter(|c| c.i < fc).collect();
        let fixed_rows: Vec<Span> = spans(ra, vp, hdr_h, 0, y0).into_iter().filter(|r| r.i < fr).collect();
        let pane = |cols: &[Span], rows: &[Span], frozen_x: bool, frozen_y: bool| Pane {
            cols: cols.to_vec(),
            rows: rows.to_vec(),
            scroll_x: if frozen_x { 0 } else { vp.scroll_x },
            scroll_y: if frozen_y { 0 } else { vp.scroll_y },
            first_col: if frozen_x { 0 } else { fc },
            clip: Rect::new(
                if frozen_x { hdr_w } else { x0 },
                if frozen_y { hdr_h } else { y0 },
                if frozen_x { fw } else { w - x0 },
                if frozen_y { fh } else { h - y0 },
            ),
            frozen: frozen_x || frozen_y,
        };
        let mut panes = vec![pane(&scroll_cols, &scroll_rows, false, false)];
        if fc > 0 {
            panes.push(pane(&fixed_cols, &scroll_rows, true, false));
        }
        if fr > 0 {
            panes.push(pane(&scroll_cols, &fixed_rows, false, true));
        }
        if fc > 0 && fr > 0 {
            panes.push(pane(&fixed_cols, &fixed_rows, true, true));
        }
        (panes, extent, steps)
    };
    let sel = vp.cells.and_then(|s| s.range(rows, cols));
    let mut f = Frame::new(pal.paper, extent, steps);
    let lay = Lay { vp, m, style, pad, line: hdr_h, pal };
    for pane in &panes {
        paint_pane(&mut f, src, vp, &lay, pane, (rows, cols), sel);
    }
    // Asked for text only (a grid inside a document whose text is being selected, such as an
    // attachment in an email): the cells' text, without the column letters and row numbers.
    if vp.text_only {
        f.items.retain(|i| matches!(i, Item::Text { .. }));
        return f;
    }
    // Freeze lines.
    if fc > 0 {
        f.fill(Rect::new(panes[0].clip.x - 1, hdr_h, 1, h - hdr_h), pal.freeze);
    }
    if fr > 0 {
        f.fill(Rect::new(hdr_w, panes[0].clip.y - 1, w - hdr_w, 1), pal.freeze);
    }

    // Column letters over the cells, then row numbers in the gutter: the scrolling ones,
    // then the frozen ones over them.
    f.fill(Rect::new(0, 0, w, hdr_h), pal.header);
    for (k, pane) in panes.iter().enumerate().filter(|(_, p)| p.scroll_y == vp.scroll_y || fr == 0) {
        if k > 0 {
            f.fill(Rect::new(pane.clip.x, 0, pane.clip.w, hdr_h), pal.header);
        }
        for c in pane.cols.iter().take_while(|c| c.i < cols) {
            if sel.is_some_and(|(_, c0, _, c1)| (c0..=c1).contains(&c.i)) {
                f.fill(Rect::new(c.pos, 0, c.len, hdr_h), pal.selection_header);
            }
            f.fill(Rect::new(c.pos, 0, 1, hdr_h), pal.grid);
            f.text(Rect::new(c.pos + pad, 2, c.len - pad, hdr_h - 2), col_name(c.i), style);
        }
    }
    f.fill(Rect::new(0, hdr_h, hdr_w, h - hdr_h), pal.header);
    for (k, pane) in panes.iter().enumerate().filter(|(_, p)| p.scroll_x == vp.scroll_x || fc == 0) {
        if k > 0 {
            f.fill(Rect::new(0, pane.clip.y, hdr_w, pane.clip.h), pal.header);
        }
        for r in pane.rows.iter().take_while(|r| r.i < rows) {
            if sel.is_some_and(|(r0, _, r1, _)| (r0..=r1).contains(&r.i)) {
                f.fill(Rect::new(0, r.pos, hdr_w, r.len), pal.selection_header);
            }
            f.fill(Rect::new(0, r.pos, hdr_w, 1), pal.grid);
            let ty = (r.pos + r.len - hdr_h + 2).max(r.pos + 1);
            f.text(Rect::new(pad, ty, hdr_w - pad, r.pos + r.len - ty), (r.i + 1).to_string(), style);
        }
    }
    f.fill(Rect::new(0, 0, hdr_w, hdr_h), pal.header);
    f
}

/// One part of the window that scrolls together: the cells, or with frozen panes the frozen
/// columns, rows or corner. Frozen parts scroll 0 on their frozen axis.
struct Pane {
    cols: Vec<Span>,
    rows: Vec<Span>,
    scroll_x: i32,
    scroll_y: i32,
    /// No text spills in from before this column (the first unfrozen one).
    first_col: usize,
    /// Where the pane is in the window.
    clip: Rect,
    frozen: bool,
}

impl Pane {
    /// Where cell (`row`, `col`) is in the window when scrolled as this pane is.
    fn rect(&self, src: &dyn GridSource, vp: &Viewport, row: usize, col: usize) -> Rect {
        rect_scrolled(src, vp, row, col, self.scroll_x, self.scroll_y)
    }
}

/// Paints one pane's grid lines, fills, borders and text. A frozen pane first clears its
/// area and keeps what it draws inside it.
fn paint_pane(f: &mut Frame, src: &mut dyn GridSource, vp: &Viewport, lay: &Lay, pane: &Pane, (rows, cols): (usize, usize), sel: Option<(usize, usize, usize, usize)>) {
    let (m, pad) = (lay.m, lay.pad);
    let start = f.items.len();
    let clip = pane.clip;
    if pane.frozen {
        f.fill(clip, lay.pal.paper);
    }
    let col_spans = &pane.cols;
    let row_spans = &pane.rows;
    let data_cols = || col_spans.iter().take_while(|c| c.i < cols);
    let data_rows = || row_spans.iter().take_while(|r| r.i < rows);

    // Grid lines over the whole pane, like an empty sheet beyond the data.
    for c in col_spans {
        f.fill(Rect::new(c.pos, clip.y, 1, clip.h), lay.pal.grid);
    }
    for r in row_spans {
        f.fill(Rect::new(clip.x, r.pos, clip.w, 1), lay.pal.grid);
    }

    // Merged areas that show in the window, with where they are.
    let merges: Vec<(Merge, Rect)> = match (data_rows().next(), data_rows().last(), data_cols().next(), data_cols().last()) {
        (Some(r0), Some(r1), Some(c0), Some(c1)) => src
            .merges()
            .iter()
            .filter(|m| m.row as usize <= r1.i && m.last_row as usize >= r0.i && m.col as usize <= c1.i && m.last_col as usize >= c0.i)
            .map(|m| {
                let a = pane.rect(src, vp, m.row as usize, m.col as usize);
                let b = pane.rect(src, vp, m.last_row as usize, m.last_col as usize);
                (*m, Rect::new(a.x, a.y, b.right() - a.x, b.bottom() - a.y))
            })
            .collect(),
        _ => Vec::new(),
    };
    let merged = |r: usize, c: usize| merges.iter().any(|(m, _)| m.contains(r, c));

    // Lay out the text a row at a time, noting where spilled text hides grid lines.
    let mut covers = Vec::new();
    let mut texts: Vec<(Rect, Owned)> = Vec::new();
    for r in data_rows() {
        let mut slots: Vec<Slot> = data_cols()
            .map(|c| {
                let blocked = merged(r.i, c.i);
                let text = if blocked { None } else { Owned::at(src, r.i, c.i) };
                Slot { pos: c.pos, len: c.len, filled: blocked || text.is_some(), text }
            })
            .collect();
        // A cell left of the window can spill into it across the empty cells in between.
        if let Some(first) = col_spans.first().filter(|c| c.i > pane.first_col && c.i <= cols) {
            if slots.first().is_none_or(|s| !s.filled) {
                let found =
                    (first.i.saturating_sub(LOOKBACK).max(pane.first_col)..first.i).rev().find_map(|j| Owned::at(src, r.i, j).map(|o| (j, o)));
                if let Some((j, text)) = found.filter(|(j, t)| t.align != Align::Right && !t.wrap && !merged(r.i, *j)) {
                    let at = pane.rect(src, vp, r.i, j);
                    let gap = Slot { pos: at.right(), len: first.pos - at.right(), filled: false, text: None };
                    slots.splice(0..0, [Slot { pos: at.x, len: at.w, filled: true, text: Some(text) }, gap]);
                }
            }
        }
        for k in 0..slots.len() {
            let Some(cell) = slots[k].text.take() else { continue };
            let (x, len) = (slots[k].pos, slots[k].len);
            let mut area = Rect::new(x, r.pos, len, r.len);
            // Whether it can spill at all before measuring: a neighbour must be empty, and the
            // text must possibly be too long (no glyph is wider than the font is high).
            let empty = |j: usize| slots.get(j).is_some_and(|s| !s.filled);
            let open_right = empty(k + 1) || k + 1 == slots.len();
            let open_left = k > 0 && empty(k - 1);
            let may_spill = !cell.wrap
                && !cell.shrink
                && !cell.number
                && cell.angle == 0
                && match cell.align {
                    Align::Left => open_right,
                    Align::Center => open_right && open_left,
                    Align::Right => false,
                };
            let st = lay.style_of(&cell);
            if may_spill && cell.text.chars().count() as i32 * st.size > len - 2 * pad {
                let need = m.text_width(&cell.text, &st) + 2 * pad;
                if need > len {
                    // How far the empty neighbours on each side reach, up to `want` pixels;
                    // running off the window counts as room enough.
                    let reach = |dir: isize, want: i32| -> (i32, i32) {
                        let (mut got, mut edge) = (0, if dir > 0 { x + len } else { x });
                        let mut j = k as isize + dir;
                        while got < want {
                            match slots.get(j as usize).filter(|_| j >= 0) {
                                Some(s) if !s.filled => {
                                    got += s.len;
                                    edge = if dir > 0 { s.pos + s.len } else { s.pos };
                                }
                                Some(_) => break,
                                None => return (want, edge),
                            }
                            j += dir;
                        }
                        (got.min(want), edge)
                    };
                    let (left, right, (cl, cr)) = match cell.align {
                        Align::Left => {
                            let (got, edge) = reach(1, need - len);
                            (0, got, (x, edge))
                        }
                        _ => {
                            let half = (need - len + 1) / 2;
                            let ((gl, el), (gr, er)) = (reach(-1, half), reach(1, half));
                            let e = gl.min(gr);
                            (e, e, (el, er))
                        }
                    };
                    if left + right > 0 {
                        area = Rect::new(x - left, r.pos, len + left + right, r.len);
                        covers.push(Rect::new(cl + 1, r.pos + 1, cr - cl - 1, r.len - 1));
                    }
                }
            }
            texts.push((area, cell));
        }
    }
    for (mg, area) in &merges {
        covers.push(Rect::new(area.x + 1, area.y + 1, area.w - 1, area.h - 1));
        if let Some(cell) = Owned::at(src, mg.row as usize, mg.col as usize) {
            texts.push((*area, cell));
        }
    }

    // Paint: covers, fills, borders, text.
    for c in covers {
        f.fill(c, lay.pal.paper);
    }
    for r in data_rows() {
        for c in data_cols() {
            if merged(r.i, c.i) {
                continue;
            }
            let cond = src.cond(r.i, c.i).unwrap_or_default();
            // A colour scale wins over the cell's own fill, as in Excel.
            if let Some(fill) = cond.fill.or_else(|| src.style(r.i, c.i).and_then(|s| s.fill)) {
                f.fill(Rect::new(c.pos, r.pos, c.len + 1, r.len + 1), fill);
            }
            if let Some((share, color)) = cond.bar {
                let (inset, w) = (vp.px(2), c.len - vp.px(3));
                let len = (w as i64 * share as i64 / 1000) as i32;
                if len > 0 && r.len > 2 * inset {
                    f.fill(Rect::new(c.pos + inset, r.pos + inset, len, r.len - 2 * inset + 1), color);
                }
            }
        }
    }
    for (mg, area) in &merges {
        if let Some(fill) = src.style(mg.row as usize, mg.col as usize).and_then(|s| s.fill) {
            f.fill(Rect::new(area.x, area.y, area.w + 1, area.h + 1), fill);
        }
    }
    for r in data_rows() {
        for c in data_cols() {
            if let Some(s) = src.style(r.i, c.i).filter(|s| s.borders.iter().any(Option::is_some)) {
                let mut edges = s.borders;
                // Inside a merged area only its outer edge shows, as in Excel.
                if let Some((mg, _)) = merges.iter().find(|(mg, _)| mg.contains(r.i, c.i)) {
                    let (row, col) = (r.i as u32, c.i as u32);
                    let keep = [col == mg.col, col == mg.last_col, row == mg.row, row == mg.last_row];
                    for (e, k) in edges.iter_mut().zip(keep) {
                        if !k {
                            *e = None;
                        }
                    }
                }
                borders(f, vp, Rect::new(c.pos, r.pos, c.len, r.len), &edges);
            }
        }
    }
    // The selection, over the fills and under the text, clipped to the pane.
    let sel_px = sel.and_then(|(r0, c0, r1, c1)| {
        let (a, b) = (pane.rect(src, vp, r0, c0), pane.rect(src, vp, r1, c1));
        let (x, y) = (a.x.max(clip.x), a.y.max(clip.y));
        let (right, bottom) = (b.right().min(clip.right()), b.bottom().min(clip.bottom()));
        (right > x && bottom > y).then(|| Rect::new(x, y, right - x, bottom - y))
    });
    if let Some(r) = sel_px {
        f.fill(Rect::new(r.x + 1, r.y + 1, r.w - 1, r.h - 1), lay.pal.selection);
    }
    for (area, cell) in texts {
        lay.text(f, area, cell);
    }
    if let Some(r) = sel_px {
        let t = vp.px(2);
        f.fill(Rect::new(r.x, r.y, r.w, t), lay.pal.selection_edge);
        f.fill(Rect::new(r.x, r.bottom() - t + 1, r.w, t), lay.pal.selection_edge);
        f.fill(Rect::new(r.x, r.y, t, r.h), lay.pal.selection_edge);
        f.fill(Rect::new(r.right() - t + 1, r.y, t, r.h), lay.pal.selection_edge);
    }

    if pane.frozen {
        // Keep the frozen part's drawing inside it.
        for item in &mut f.items[start..] {
            let r = match item {
                Item::Fill { rect, .. } | Item::Text { rect, .. } => rect,
                Item::Bitmap { rect, .. } | Item::Shape { rect, .. } => rect,
            };
            let right = r.right().min(clip.right());
            let bottom = r.bottom().min(clip.bottom());
            r.w = right - r.x;
            r.h = bottom - r.y;
        }
    }
}

/// Which cell window point (`x`, `y`) is over in `vp`: `(row, col)`, where `None` means the
/// column-letter header (row) or the row-number gutter (col). Points past the data still
/// give a row and column, as on an empty sheet; callers check them against the source.
/// Frozen rows and columns are found where they are drawn.
pub fn hit(src: &dyn GridSource, vp: &Viewport, x: i32, y: i32) -> (Option<usize>, Option<usize>) {
    let (hdr_h, hdr_w) = (vp.px(ROW_H), vp.px(HDR_W));
    let (fr, fc) = src.frozen();
    let find = |axis: &Axis, origin: i32, scroll: i32, frozen: usize, p: i32| -> Option<usize> {
        if p < origin {
            return None;
        }
        let edge = origin as i64 + dev(vp, axis.start(frozen));
        let scroll = if (p as i64) < edge { 0 } else { scroll };
        spans(axis, vp, origin, scroll, p + 1).into_iter().rev().find(|s| s.pos <= p).map(|s| s.i)
    };
    (find(src.row_axis(), hdr_h, vp.scroll_y, fr, y), find(src.col_axis(), hdr_w, vp.scroll_x, fc, x))
}

/// Where cell (`row`, `col`) is in the window for `vp`, in device pixels (it may be partly
/// or wholly outside the window, or 0 wide or high if hidden). Frozen rows and columns
/// do not scroll.
pub fn cell_rect(src: &dyn GridSource, vp: &Viewport, row: usize, col: usize) -> Rect {
    let (fr, fc) = src.frozen();
    let sx = if col < fc { 0 } else { vp.scroll_x };
    let sy = if row < fr { 0 } else { vp.scroll_y };
    rect_scrolled(src, vp, row, col, sx, sy)
}

fn rect_scrolled(src: &dyn GridSource, vp: &Viewport, row: usize, col: usize, sx: i32, sy: i32) -> Rect {
    let (hdr_h, hdr_w) = (vp.px(ROW_H), vp.px(HDR_W));
    let (ca, ra) = (src.col_axis(), src.row_axis());
    let (x0, x1) = (dev(vp, ca.start(col)), dev(vp, ca.start(col + 1)));
    let (y0, y1) = (dev(vp, ra.start(row)), dev(vp, ra.start(row + 1)));
    let x = hdr_w as i64 + x0 - sx.max(0) as i64;
    let y = hdr_h as i64 + y0 - sy.max(0) as i64;
    let c = |v: i64| v.clamp(i32::MIN as i64, i32::MAX as i64) as i32;
    Rect::new(c(x), c(y), c(x1 - x0), c(y1 - y0))
}

/// What a selection covers whole: single cells, whole rows (from a row number), whole
/// columns (from a column letter) or everything.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum SelSpan {
    #[default]
    Cells,
    Rows,
    Cols,
    All,
}

/// Selected cells: from where the press started (`anchor`) to where it is now (`focus`),
/// both corners included. Whole rows or columns reach [`usize::MAX`], clamped to the grid
/// when used, so a selection stays right while a lazy source finds more rows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    anchor: Option<(usize, usize)>,
    focus: (usize, usize),
    span: SelSpan,
}

impl Selection {
    /// A press at what [`hit`] found (`None` = a header). `extend` (Shift, or a drag) moves
    /// the focus and keeps the anchor; otherwise the press starts a new selection.
    /// True if the selection changed.
    pub fn press(&mut self, row: Option<usize>, col: Option<usize>, extend: bool) -> bool {
        let before = *self;
        const END: usize = usize::MAX;
        if extend && self.anchor.is_some() {
            let f = &mut self.focus;
            match self.span {
                SelSpan::Cells => *f = (row.unwrap_or(f.0), col.unwrap_or(f.1)),
                SelSpan::Rows => f.0 = row.unwrap_or(f.0),
                SelSpan::Cols => f.1 = col.unwrap_or(f.1),
                SelSpan::All => {}
            }
        } else {
            self.span = match (row, col) {
                (Some(_), Some(_)) => SelSpan::Cells,
                (Some(_), None) => SelSpan::Rows,
                (None, Some(_)) => SelSpan::Cols,
                (None, None) => SelSpan::All,
            };
            self.anchor = Some((row.unwrap_or(0), col.unwrap_or(0)));
            self.focus = (row.unwrap_or(END), col.unwrap_or(END));
        }
        *self != before
    }

    /// Every cell (Ctrl+A). True if the selection changed.
    pub fn select_all(&mut self) -> bool {
        self.press(None, None, false)
    }

    /// The selected cells inside a `rows` x `cols` grid, as inclusive
    /// (first row, first col, last row, last col); `None` if nothing selected is in it.
    pub fn range(&self, rows: usize, cols: usize) -> Option<(usize, usize, usize, usize)> {
        let (a, f) = (self.anchor?, self.focus);
        let (r0, r1) = (a.0.min(f.0), a.0.max(f.0).min(rows.checked_sub(1)?));
        let (c0, c1) = (a.1.min(f.1), a.1.max(f.1).min(cols.checked_sub(1)?));
        (r0 <= r1 && c0 <= c1).then_some((r0, c0, r1, c1))
    }
}

/// The selected cells as Excel copies them: the displayed text, tab between cells, CRLF
/// after each row, and a cell holding a tab, line break or quote put in quotes. At most
/// [`MAX_COPY_CELLS`] cells, whole rows from the top. `None` if nothing is selected.
pub fn copy_text(src: &mut dyn GridSource, sel: &Selection) -> Option<String> {
    src.settle();
    let (r0, c0, r1, c1) = sel.range(src.rows(), src.cols())?;
    // Hidden rows and columns are left out, as Excel does.
    let cols: Vec<usize> = (c0..=c1).filter(|&c| !src.col_axis().is_hidden(c)).collect();
    let max_rows = (MAX_COPY_CELLS / cols.len().max(1)).max(1);
    let mut out = String::new();
    let mut taken = 0;
    for r in r0..=r1 {
        if taken == max_rows {
            break;
        }
        if src.row_axis().is_hidden(r) {
            continue;
        }
        taken += 1;
        for (k, &c) in cols.iter().enumerate() {
            if k > 0 {
                out.push('\t');
            }
            if let Some(cell) = src.cell(r, c) {
                let t = cell.text;
                if t.contains(['\t', '\n', '\r', '"']) {
                    out.push('"');
                    out.push_str(&t.replace('"', "\"\""));
                    out.push('"');
                } else {
                    out.push_str(t);
                }
            }
        }
        out.push_str("\r\n");
    }
    Some(out)
}

/// Height of the default grid row (and of the column-letter header) in `vp`, in device pixels.
pub fn row_height(vp: &Viewport) -> i32 {
    vp.px(ROW_H)
}

/// 0 -> A, 25 -> Z, 26 -> AA.
pub fn col_name(mut i: usize) -> String {
    let mut s = String::new();
    loop {
        s.insert(0, (b'A' + (i % 26) as u8) as char);
        if i < 26 {
            break;
        }
        i = i / 26 - 1;
    }
    s
}
