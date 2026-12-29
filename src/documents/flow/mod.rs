//! A flowing document: paragraphs and tables wrapped to the window width and scrolled
//! vertically. Word, RTF, ODT, Markdown, contact and calendar cards parse into these blocks
//! and become a [`FlowDocument`]; email bodies (HTML, plain text and RTF) do too, inside the
//! email's own stack. This module lays them out and draws them, decoding pictures when they
//! first scroll into view.
//!
//! Its parts: [`style`] (how runs look), [`labels`] (list numbers and bullets), [`budget`]
//! (the character cap every parser works within) and [`FlowDocument`].
//!
//! The flow is laid out again only when the width or zoom changes. Pictures are named by a
//! key the format understands (a package part, an email's content id) and fetched through
//! a loader the caller passes to [`FlowView::view`].

pub mod budget;
mod document;
pub mod labels;
pub mod style;

pub use budget::{Budget, Flowed};
pub use document::{FlowDocument, NoPictures, PictureSource};

pub use style::{family_for, hex_color, placeholder, RunStyle, DEFAULT_COLOR, DEFAULT_PT};

use super::pictures::{Picture, Pictures};
use super::Host;
use super::rich::{self, Atom};
use super::{theme::Palette, Align, Color, Frame, Item, Measure, Rect, Size, Steps, Viewport};

/// Table cell padding at 96 dpi.
const CELL_PAD: i32 = 5;

// ---------------------------------------------------------------------------------------------
// The parsed document.

pub enum Block {
    Para(Para),
    Table(Table),
    /// A horizontal line across the column (HTML `<hr>`).
    Rule,
}

#[derive(Default)]
pub struct Para {
    pub inlines: Vec<Inline>,
    pub align: Align,
    /// Left indent, hanging indent, space before and after, all in twips.
    pub indent: i32,
    pub hanging: i32,
    pub before: i32,
    pub after: i32,
    /// List label ("•", "2.", "a)") and its style.
    pub label: Option<(String, RunStyle)>,
    /// Style of the paragraph mark: sets an empty paragraph's height.
    pub mark: RunStyle,
}

pub enum Inline {
    Text(String, RunStyle),
    Break,
    /// A picture, drawn `w` x `h` (96-dpi px). `key` is `None` if the link is broken.
    Picture { key: Option<String>, w: i32, h: i32 },
    /// Something not rendered: a labelled box.
    Placeholder { label: &'static str, w: i32, h: i32 },
}

pub struct Table {
    /// Grid column widths in twips (may be empty: equal shares).
    pub grid: Vec<i32>,
    pub rows: Vec<Vec<Cell>>,
    /// Draw cell borders (docx always; HTML when the table asks for them).
    pub borders: bool,
}

pub struct Cell {
    pub span: usize,
    pub shade: Option<Color>,
    pub blocks: Vec<Block>,
}

// ---------------------------------------------------------------------------------------------
// Layout: the flow in content coordinates, redone when the width or zoom changes. It is built
// a block at a time: the first view lays out what it shows, and later views carry on, so a
// long document opens as fast as a short one.

struct Layout {
    width: i32,
    factor: f32,
    items: Vec<Placed>,
    /// The first block not laid out yet, the y it starts from and the space after the block
    /// above it.
    next: usize,
    y: i32,
    prev_after: i32,
}

/// How long a view spends laying out blocks it doesn't show, while the rest is still to do.
const LAYOUT_SLICE: std::time::Duration = std::time::Duration::from_millis(12);

enum Placed {
    Item(Item),
    Picture { rect: Rect, key: String },
    Placeholder { rect: Rect, label: &'static str },
}

impl Placed {
    fn rect(&self) -> Rect {
        match self {
            Placed::Item(
                Item::Fill { rect, .. } | Item::Text { rect, .. } | Item::Bitmap { rect, .. } | Item::Shape { rect, .. },
            ) => *rect,
            Placed::Picture { rect, .. } | Placed::Placeholder { rect, .. } => *rect,
        }
    }
}

struct Flow<'a> {
    factor: f32,
    pal: &'a Palette,
    m: &'a dyn Measure,
    out: Vec<Placed>,
}

impl Flow<'_> {
    /// Twips (1/1440 inch) to device pixels.
    fn tw(&self, twips: i32) -> i32 {
        (twips as f32 / 15.0 * self.factor).round() as i32
    }

    fn px(&self, v: i32) -> i32 {
        (v as f32 * self.factor).round() as i32
    }

    /// Lays out `blocks` in a column at `x`, `width` wide, from `y`. Returns the y below them.
    fn blocks(&mut self, blocks: &[Block], x: i32, mut y: i32, width: i32) -> i32 {
        let mut prev_after = 0;
        for b in blocks {
            (y, prev_after) = self.block(b, x, y, width, prev_after);
        }
        y
    }

    /// Lays out one block below `y`, where the block above left `prev_after` of space after it.
    /// Returns the y below it and its own space after.
    fn block(&mut self, b: &Block, x: i32, mut y: i32, width: i32, prev_after: i32) -> (i32, i32) {
        match b {
            Block::Para(p) => {
                // Like Word, the larger of the space after and the space before applies.
                let before = self.tw(p.before);
                y += before.max(prev_after) - prev_after;
                y = self.para(p, x, y, width);
                let after = self.tw(p.after);
                (y + after, after)
            }
            Block::Table(t) => (self.table(t, x, y, width) + self.px(6), 0),
            Block::Rule => {
                let gap = self.px(6);
                self.out.push(Placed::Item(Item::Fill { rect: Rect::new(x, y + gap, width, self.px(1).max(1)), color: self.pal.rule }));
                (y + 2 * gap + 1, 0)
            }
        }
    }

    fn para(&mut self, p: &Para, x: i32, y: i32, width: i32) -> i32 {
        let indent = self.tw(p.indent).min(width - 1).max(0);
        let col_x = x + indent;
        let col_w = (width - indent).max(1);
        // Inline objects never overflow the column: scale them down keeping aspect.
        let fit = |w: i32, h: i32| {
            let (w, h) = (self.px(w).max(1), self.px(h).max(1));
            if w > col_w {
                (col_w, ((h as i64 * col_w as i64) / w as i64).max(1) as i32)
            } else {
                (w, h)
            }
        };
        let atoms: Vec<Atom> = p
            .inlines
            .iter()
            .enumerate()
            .map(|(i, inl)| match inl {
                Inline::Text(t, s) => Atom::Text(t.clone(), s.text_style_in(self.factor, self.pal.text)),
                Inline::Break => Atom::Break,
                Inline::Picture { w, h, .. } | Inline::Placeholder { w, h, .. } => {
                    let (w, h) = fit(*w, *h);
                    Atom::Box { w, h, id: i }
                }
            })
            .collect();
        let empty = p.mark.text_style_in(self.factor, self.pal.text);
        let lines = rich::layout(&atoms, col_w, &empty, self.m);

        if let (Some((label, style)), Some(first)) = (&p.label, lines.first()) {
            let style = style.text_style_in(self.factor, self.pal.text);
            let lh = self.m.line_height(&style);
            let lx = (col_x - self.tw(p.hanging)).max(x);
            let lw = self.m.text_width(label, &style);
            let rect = Rect::new(lx, y + (first.height - lh).max(0), lw, lh);
            self.out.push(Placed::Item(Item::Text { rect, text: label.clone(), style }));
        }

        let mut items = Vec::new();
        let mut boxes = Vec::new();
        let end = rich::emit(&lines, col_x, y, col_w, p.align, &mut items, |rect, id| boxes.push((rect, id)));
        self.out.extend(items.into_iter().map(Placed::Item));
        for (rect, id) in boxes {
            self.out.push(match &p.inlines[id] {
                Inline::Picture { key: Some(key), .. } => Placed::Picture { rect, key: key.clone() },
                Inline::Picture { key: None, .. } => Placed::Placeholder { rect, label: "Picture" },
                Inline::Placeholder { label, .. } => Placed::Placeholder { rect, label },
                _ => continue,
            });
        }
        end
    }

    /// Lays `t` out at (`x`, `y`); returns the y below it.
    fn table(&mut self, t: &Table, x: i32, y: i32, width: i32) -> i32 {
        let ncols = t.rows.iter().map(|r| r.iter().map(|c| c.span).sum::<usize>()).max().unwrap_or(0);
        if ncols == 0 {
            return y;
        }
        // Column widths: the grid's, scaled down to fit; equal shares if it has none.
        let mut cols: Vec<i32> = (0..ncols).map(|i| t.grid.get(i).copied().unwrap_or(0).clamp(0, WIDEST_COL)).collect();
        let total: i64 = cols.iter().map(|&w| i64::from(w)).sum();
        if total == 0 || cols.contains(&0) {
            cols = vec![width / ncols as i32; ncols];
        } else {
            let px_total = self.tw(total.min(i64::from(WIDEST_COL)) as i32).max(1);
            let target = px_total.min(width);
            let mut acc = 0;
            let mut prev = 0;
            for w in cols.iter_mut() {
                acc += *w as i64;
                let edge = (acc * i64::from(target) / total) as i32;
                *w = edge - prev;
                prev = edge;
            }
        }
        let pad = if t.borders { self.px(CELL_PAD).max(1) } else { self.px(2) };
        let mut row_y = y;
        for row in &t.rows {
            let mut cells = Vec::new();
            let mut cx = x;
            let mut col = 0;
            let mut row_h = if t.borders { 2 * pad + self.px(12) } else { 0 };
            let mark = self.out.len();
            for cell in row {
                let w: i32 = cols[col.min(ncols)..(col + cell.span).min(ncols)].iter().sum();
                let bottom = self.blocks(&cell.blocks, cx + pad, row_y + pad, (w - 2 * pad).max(1));
                row_h = row_h.max(bottom - row_y + pad);
                cells.push((cx, w, cell.shade));
                cx += w;
                col += cell.span;
            }
            let content: Vec<Placed> = self.out.drain(mark..).collect();
            for (cx, w, shade) in &cells {
                if let Some(color) = shade {
                    self.out.push(Placed::Item(Item::Fill { rect: Rect::new(*cx, row_y, *w, row_h), color: *color }));
                }
            }
            self.out.extend(content);
            if t.borders {
                for (cx, w, _) in &cells {
                    let b = |rect| Placed::Item(Item::Fill { rect, color: self.pal.border });
                    self.out.push(b(Rect::new(*cx, row_y, *w + 1, 1)));
                    self.out.push(b(Rect::new(*cx, row_y + row_h, *w + 1, 1)));
                    self.out.push(b(Rect::new(*cx, row_y, 1, row_h + 1)));
                    self.out.push(b(Rect::new(cx + w, row_y, 1, row_h + 1)));
                }
            }
            row_y += row_h;
        }
        row_y + if t.borders { 1 } else { 0 }
    }
}

// ---------------------------------------------------------------------------------------------
// The view.

/// The widest table column taken at its word, in twips: a file can ask for any width, and only
/// the columns' shares of the window matter past that.
const WIDEST_COL: i32 = 1 << 24;

/// Blocks laid out and drawn in `pal`'s colours (its paper under them, and under pictures
/// with see-through parts), with margins around the flow.
pub struct FlowView {
    blocks: Vec<Block>,
    pal: Palette,
    /// Margins at 96 dpi, zoom 1.
    margin_x: i32,
    margin_y: i32,
    pictures: Pictures,
    layout: Option<Layout>,
    /// Viewed before: later views spend a time slice on the layout still to do.
    viewed: bool,
}

impl FlowView {
    /// `bg` wakes the window as pictures finish decoding.
    pub fn new(blocks: Vec<Block>, pal: Palette, margin_x: i32, margin_y: i32, bg: Host) -> Self {
        FlowView { blocks, pal, margin_x, margin_y, pictures: Pictures::new(bg), layout: None, viewed: false }
    }

    /// The palette it is drawn in.
    pub fn palette(&self) -> Palette {
        self.pal
    }

    /// Draws in `pal` from now on, with new `blocks` if given (parsed again in its colours).
    /// The layout and decoded pictures go: both hold the old colours.
    pub fn restyle(&mut self, pal: Palette, blocks: Option<Vec<Block>>) {
        self.pal = pal;
        if let Some(b) = blocks {
            self.blocks = b;
        }
        self.layout = None;
        self.viewed = false;
        self.pictures.clear();
    }

    /// The layout at `vp`'s width and zoom, carried on until it reaches `until_y` (or the end),
    /// then for up to `slice` more.
    fn layout(&mut self, vp: &Viewport, m: &dyn Measure, until_y: i32, slice: Option<std::time::Duration>) -> &Layout {
        let factor = vp.factor();
        let fresh = matches!(&self.layout, Some(l) if l.width == vp.width && l.factor == factor);
        if !fresh {
            self.pictures.clear();
            self.layout = Some(Layout { width: vp.width, factor, items: Vec::new(), next: 0, y: vp.px(self.margin_y), prev_after: 0 });
        }
        let l = self.layout.as_mut().expect("set above");
        if l.next < self.blocks.len() {
            let mx = vp.px(self.margin_x);
            let width = (vp.width - 2 * mx).max(1);
            let mut flow = Flow { factor, pal: &self.pal, m, out: std::mem::take(&mut l.items) };
            let started = std::time::Instant::now();
            while let Some(b) = self.blocks.get(l.next) {
                let more_time = slice.is_some_and(|s| started.elapsed() < s);
                if l.y >= until_y && !more_time {
                    break;
                }
                (l.y, l.prev_after) = flow.block(b, mx, l.y, width, l.prev_after);
                l.next += 1;
            }
            l.items = flow.out;
        }
        self.layout.as_ref().expect("set above")
    }

    /// Height of the laid-out flow, or a guess from the blocks done so far.
    fn extent(&self, vp: &Viewport) -> i32 {
        let l = self.layout.as_ref().expect("laid out first");
        let bottom = if l.next >= self.blocks.len() || l.next == 0 {
            l.y
        } else {
            (l.y as i64 * self.blocks.len() as i64 / l.next as i64).min(i32::MAX as i64 / 2) as i32
        };
        bottom + vp.px(self.margin_y)
    }

    /// True while part of the flow is still to be laid out: views carry on with it.
    pub fn busy(&self) -> bool {
        self.layout.as_ref().is_some_and(|l| l.next < self.blocks.len())
    }

    /// Height of the whole flow at `vp`'s width and zoom (lays all of it out).
    pub fn height(&mut self, vp: &Viewport, m: &dyn Measure) -> i32 {
        self.layout(vp, m, i32::MAX, None);
        self.extent(vp)
    }

    /// Height so far, laying out only down to `until_y`: a guess from the blocks done until
    /// [`busy`](Self::busy) is false. For a flow inside another document (an email body) whose
    /// sections below depend on it; its views lay out the rest a time slice at a time.
    pub fn height_so_far(&mut self, vp: &Viewport, m: &dyn Measure, until_y: i32) -> i32 {
        self.layout(vp, m, until_y, None);
        self.extent(vp)
    }

    /// What is visible in `vp`. `load` returns the encoded bytes of a picture by key.
    pub fn view(&mut self, vp: &Viewport, m: &dyn Measure, load: &mut dyn FnMut(&str) -> Option<Vec<u8>>) -> Frame {
        // Lay out what is shown and a screen more; a view near the guessed end (the End key)
        // lays out everything so it lands on the real end.
        let ahead = vp.scroll_y.saturating_add(vp.height.saturating_mul(2));
        let started = std::mem::replace(&mut self.viewed, true);
        self.layout(vp, m, ahead, started.then_some(LAYOUT_SLICE));
        if self.busy() && vp.scroll_y.saturating_add(vp.height) >= self.extent(vp) - vp.height {
            self.layout(vp, m, i32::MAX, None);
        }
        let height = self.extent(vp);
        let mut f = Frame::new(self.pal.paper, Size { width: vp.width, height }, Steps::for_viewport(vp));
        let label_style = RunStyle { size_pt: Some(9.0), ..RunStyle::default() }.text_style_in(vp.factor(), self.pal.text);
        let (top, bottom) = (vp.scroll_y, vp.scroll_y.saturating_add(vp.height));
        let shift = |r: Rect| Rect::new(r.x - vp.scroll_x, r.y - vp.scroll_y, r.w, r.h);
        let FlowView { pictures, layout, pal, .. } = self;
        for p in &layout.as_ref().expect("laid out above").items {
            let r = p.rect();
            if r.bottom() <= top || r.y >= bottom {
                continue;
            }
            if vp.text_only {
                if let Placed::Item(Item::Text { rect, text, style }) = p {
                    f.items.push(Item::Text { rect: shift(*rect), text: text.clone(), style: *style });
                }
                continue;
            }
            match p {
                Placed::Item(item) => f.items.push(match item.clone() {
                    Item::Fill { rect, color } => Item::Fill { rect: shift(rect), color },
                    Item::Text { rect, text, style } => Item::Text { rect: shift(rect), text, style },
                    Item::Bitmap { rect, bitmap } => Item::Bitmap { rect: shift(rect), bitmap },
                    Item::Shape { rect, shape } => Item::Shape { rect: shift(rect), shape },
                }),
                Placed::Picture { rect, key } => {
                    let size = Size { width: rect.w, height: rect.h };
                    match pictures.get(key, size, pal.paper, || load(key)) {
                        Picture::Ready(bitmap) => f.items.push(Item::Bitmap { rect: shift(*rect), bitmap }),
                        Picture::Loading => f.fill(shift(*rect), pal.loading),
                        Picture::Failed => placeholder(&mut f, shift(*rect), "Picture", label_style, pal),
                    }
                }
                Placed::Placeholder { rect, label } => placeholder(&mut f, shift(*rect), label, label_style, pal),
            }
        }
        if !vp.text_only {
            pictures.end_view();
        }
        f
    }
}
