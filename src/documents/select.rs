//! The Preview selection: what the user has marked in a Preview to copy, either text or a
//! block of cells. Drag, Shift+click, double-click a word, Ctrl+A and Ctrl+C. Platform-free.
//!
//! A document only says what it lets the user select ([`Selectable`]); the [`Selection`] here
//! holds what is selected and does the selecting, so every format behaves the same way.
//!
//! Cells are a [`grid::Selection`], handed to the grid with each view in
//! [`Viewport::cells`] for it to draw.
//!
//! A text selection is two [`Point`]s in content coordinates (window point plus scroll), so it
//! stays put while the window scrolls. Nothing is kept per character: the text is found again
//! in a [`text_only`](Viewport::text_only) view of the document when the window needs it (a
//! paint while something is selected, a press, Ctrl+C), so a Preview with nothing selected
//! costs nothing extra.
//!
//! The text items of a view are put in reading order as a [`TextLayer`]: items whose middles
//! fall inside one another's height share a line, and a line reads left to right. A character
//! is selected when its middle lies between the two points in that order.

use crate::cut::Cut;
use super::grid::{self, GridSource};
use super::{Document, Frame, Item, Measure, Rect, TextStyle, ViewMode, Viewport, Wrapped};

/// What a document lets the user select, from [`Document::selectable`].
pub enum Selectable<'a> {
    /// The text its view draws. Asked for a [`text_only`](Viewport::text_only) view, the
    /// document must leave out pictures, page images and labels that are not content (a PDF
    /// adds its hidden text layer instead): text is found in such views while selecting and
    /// copying, so they must be cheap and hold only what is copied.
    Text,
    /// The cells of this grid. Its view draws the [`cells`](Viewport::cells) it is handed.
    Cells(&'a mut dyn GridSource),
    /// Nothing (a picture, a File card).
    Nothing,
}

/// [`Selectable`] without the grid: what the window shows the cursor as, and whether a drag
/// past its edge scrolls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    Cells,
    Nothing,
}

impl Selectable<'_> {
    pub fn kind(&self) -> Kind {
        match self {
            Selectable::Text => Kind::Text,
            Selectable::Cells(_) => Kind::Cells,
            Selectable::Nothing => Kind::Nothing,
        }
    }
}

/// Text selected with the mouse or Ctrl+A, in content coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextSelection {
    /// Where the selection started and where it reaches now.
    anchor: Point,
    focus: Point,
    /// True when `anchor` comes first in reading order.
    forward: bool,
    /// Width, zoom and scale it was made at: content coordinates change with them, so the
    /// selection is dropped when they do.
    made_at: (i32, f32, f32),
}

impl TextSelection {
    fn ends(&self) -> (Point, Point) {
        if self.forward {
            (self.anchor, self.focus)
        } else {
            (self.focus, self.anchor)
        }
    }

    fn is_empty(&self) -> bool {
        self.anchor == self.focus
    }
}

fn made_at(vp: &Viewport) -> (i32, f32, f32) {
    (vp.width, vp.zoom, vp.scale)
}

/// A Preview selection: nothing, some text, or a block of cells. Costs nothing per character:
/// text is found again in a text-only view each time it is needed.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Selection {
    #[default]
    None,
    Text(TextSelection),
    Cells(grid::Selection),
}

impl Selection {
    pub fn clear(&mut self) {
        *self = Selection::None;
    }

    /// The selected cells, for [`Viewport::cells`].
    pub fn cells(&self) -> Option<grid::Selection> {
        match self {
            Selection::Cells(c) => Some(*c),
            _ => None,
        }
    }

    /// The text selection, if it selects something and was made at `vp`'s width and zoom.
    fn live_text(&self, vp: &Viewport) -> Option<TextSelection> {
        match self {
            Selection::Text(t) if !t.is_empty() && t.made_at == made_at(vp) => Some(*t),
            _ => None,
        }
    }

    /// A mouse press at window point (`x`, `y`) in `vp` (`extend`: Shift held, so the
    /// selection grows to here). True when the window repaints.
    pub fn press(&mut self, doc: &mut dyn Document, vp: &Viewport, x: i32, y: i32, extend: bool, m: &dyn Measure) -> bool {
        match doc.selectable() {
            Selectable::Nothing => false,
            Selectable::Cells(src) => {
                let (row, col) = grid::hit(src, vp, x, y);
                let mut cells = self.cells().unwrap_or_default();
                let changed = cells.press(row, col, extend);
                *self = Selection::Cells(cells);
                changed
            }
            Selectable::Text => {
                let had = self.live_text(vp).is_some();
                let p = Point::at(vp, x, y);
                // Shift+click grows the selection from the last press, even one that selected nothing.
                match *self {
                    Selection::Text(mut t) if extend && t.made_at == made_at(vp) => {
                        t.focus = p;
                        *self = Selection::Text(t);
                        self.order(doc, vp, m);
                    }
                    _ => *self = Selection::Text(TextSelection { anchor: p, focus: p, forward: true, made_at: made_at(vp) }),
                }
                had || self.live_text(vp).is_some()
            }
        }
    }

    /// The mouse moved to window point (`x`, `y`) with the button down: the selection follows.
    /// `y` is kept inside the window's first `bottom` pixels, and for cells below the column
    /// letters, so a drag past the edge (while the window scrolls) reaches the edge row or line.
    /// True when the window repaints.
    pub fn drag(&mut self, doc: &mut dyn Document, vp: &Viewport, x: i32, y: i32, bottom: i32, m: &dyn Measure) -> bool {
        let last = (bottom - 1).max(0);
        match doc.selectable() {
            Selectable::Nothing => false,
            Selectable::Cells(src) => {
                let top = grid::row_height(vp).min(last);
                let y = if y < 0 { top } else { y.min(last) };
                let Selection::Cells(mut cells) = *self else { return false };
                let (row, col) = grid::hit(src, vp, x, y);
                let changed = cells.press(row, col, true);
                *self = Selection::Cells(cells);
                changed
            }
            Selectable::Text => {
                let p = Point::at(vp, x, y.clamp(0, last));
                match self {
                    Selection::Text(t) if t.focus != p => t.focus = p,
                    _ => return false,
                }
                self.order(doc, vp, m);
                true
            }
        }
    }

    /// A double-click at window point (`x`, `y`): selects the word there. True when the window
    /// repaints.
    pub fn double_click(&mut self, doc: &mut dyn Document, vp: &Viewport, x: i32, y: i32, m: &dyn Measure) -> bool {
        if !matches!(doc.selectable(), Selectable::Text) {
            return false;
        }
        let tvp = vp.text();
        let frame = doc.view(&tvp, m);
        let Some((a, b)) = TextLayer::new(&frame, &tvp, m).word_at(Point::at(&tvp, x, y)) else { return false };
        *self = Selection::Text(TextSelection { anchor: a, focus: b, forward: true, made_at: made_at(vp) });
        true
    }

    /// Ctrl+A. True when the window repaints.
    pub fn select_all(&mut self, doc: &mut dyn Document, vp: &Viewport) -> bool {
        let all = match doc.selectable() {
            Selectable::Nothing => return false,
            Selectable::Cells(_) => {
                let mut cells = grid::Selection::default();
                cells.select_all();
                Selection::Cells(cells)
            }
            Selectable::Text => Selection::Text(TextSelection { anchor: Point::START, focus: Point::END, forward: true, made_at: made_at(vp) }),
        };
        std::mem::replace(self, all) != all
    }

    /// Ctrl+C: the selected cells or text, or `None` if nothing is selected. Text is read from
    /// the document only now, up to [`COPY_CAP`]; cells up to the grid's own cap.
    pub fn copy(&self, doc: &mut dyn Document, vp: &Viewport, m: &dyn Measure) -> Option<String> {
        match (*self, doc.selectable()) {
            (Selection::Cells(cells), Selectable::Cells(src)) => grid::copy_text(src, &cells),
            (Selection::Text(_), Selectable::Text) => {
                let (a, b) = self.live_text(vp)?.ends();
                copy(doc, vp, a, b, m)
            }
            _ => None,
        }
    }

    /// The selected text's highlight for a frame of `vp`, after it is viewed. A text
    /// selection made at another width or zoom is dropped: its points no longer match the text.
    pub fn marks(&mut self, doc: &mut dyn Document, vp: &Viewport, m: &dyn Measure) -> Vec<Rect> {
        if let Some(t) = self.live_text(vp) {
            let (a, b) = t.ends();
            let tvp = vp.text();
            let text = doc.view(&tvp, m);
            return TextLayer::new(&text, &tvp, m).marks(a, b);
        }
        if matches!(self, Selection::Text(t) if t.made_at != made_at(vp)) {
            self.clear();
        }
        Vec::new()
    }

    /// Works out which end of the text selection comes first, from the text on screen.
    fn order(&mut self, doc: &mut dyn Document, vp: &Viewport, m: &dyn Measure) {
        let Selection::Text(t) = self else { return };
        if t.is_empty() {
            return;
        }
        let tvp = vp.text();
        let frame = doc.view(&tvp, m);
        let forward = TextLayer::new(&frame, &tvp, m).in_order(t.anchor, t.focus);
        if let Selection::Text(t) = self {
            t.forward = forward;
        }
    }
}

/// Most text one copy takes (bytes of UTF-8), so Ctrl+A, Ctrl+C on a huge file stays a few MB.
pub const COPY_CAP: usize = 4 * 1024 * 1024;

/// A point in content coordinates: a window point plus the scroll position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

impl Point {
    /// Before all content (Ctrl+A's start).
    pub const START: Point = Point { x: i32::MIN, y: i32::MIN };
    /// After all content (Ctrl+A's end).
    pub const END: Point = Point { x: i32::MAX, y: i32::MAX };

    /// Window point (`x`, `y`) in `vp`.
    pub fn at(vp: &Viewport, x: i32, y: i32) -> Point {
        Point { x: x.saturating_add(vp.scroll_x), y: y.saturating_add(vp.scroll_y) }
    }
}

/// One text item at its content position, with the box its text covers.
struct Run<'a> {
    x: i32,
    w: i32,
    text: &'a str,
    style: &'a TextStyle,
    line: usize,
}

/// A line's top and bottom, in content coordinates.
struct Line {
    top: i32,
    bottom: i32,
}

/// The text of one text-only view, in reading order.
pub struct TextLayer<'a> {
    runs: Vec<Run<'a>>,
    lines: Vec<Line>,
    m: &'a dyn Measure,
    scroll_x: i32,
    scroll_y: i32,
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl<'a> TextLayer<'a> {
    /// The text items of `frame`, a view of `vp`.
    pub fn new(frame: &'a Frame, vp: &Viewport, m: &'a dyn Measure) -> Self {
        // (x, top, bottom, w, text, style)
        let mut found: Vec<(i32, i32, i32, i32, &str, &TextStyle)> = Vec::new();
        for item in &frame.items {
            let Item::Text { rect, text, style } = item else { continue };
            let (x, w) = if style.hidden || style.angle != 0 {
                (rect.x, rect.w)
            } else {
                let w = if text.is_empty() { 0 } else { m.text_width(text, style) };
                let x = match style.align {
                    super::Align::Left => rect.x,
                    super::Align::Center => rect.x + (rect.w - w) / 2,
                    super::Align::Right => rect.right() - w,
                };
                (x, w)
            };
            let top = rect.y.saturating_add(vp.scroll_y);
            found.push((x.saturating_add(vp.scroll_x), top, top.saturating_add(rect.h.max(1)), w, text, style));
        }
        // Middles in order; a run whose middle is inside the line so far joins it.
        found.sort_by_key(|r| r.1 + (r.2 - r.1) / 2);
        let mut lines: Vec<Line> = Vec::new();
        let mut runs = Vec::with_capacity(found.len());
        for (x, top, bottom, w, text, style) in found {
            let mid = top + (bottom - top) / 2;
            match lines.last_mut() {
                Some(l) if mid < l.bottom => {
                    l.top = l.top.min(top);
                    l.bottom = l.bottom.max(bottom);
                }
                _ => lines.push(Line { top, bottom }),
            }
            runs.push(Run { x, w, text, style, line: lines.len() - 1 });
        }
        runs.sort_by_key(|r| (r.line, r.x));
        TextLayer { runs, lines, m, scroll_x: vp.scroll_x, scroll_y: vp.scroll_y }
    }

    /// True if the layer has no text at all.
    pub fn is_empty(&self) -> bool {
        self.runs.is_empty()
    }

    /// Each line's box in window coordinates: from its first character to its last, a line
    /// high. A press inside one starts a text selection; elsewhere on a page it pans.
    pub fn line_boxes(&self) -> Vec<Rect> {
        let mut spans: Vec<(i32, i32)> = vec![(i32::MAX, i32::MIN); self.lines.len()];
        for r in &self.runs {
            let s = &mut spans[r.line];
            s.0 = s.0.min(r.x);
            s.1 = s.1.max(r.x.saturating_add(r.w));
        }
        self.lines
            .iter()
            .zip(spans)
            .filter(|(_, (x0, x1))| x0 < x1)
            .map(|(l, (x0, x1))| Rect::new(x0 - self.scroll_x, l.top - self.scroll_y, x1 - x0, l.bottom - l.top))
            .collect()
    }

    /// The line holding content y `y`, if any.
    fn line_at(&self, y: i32) -> Option<usize> {
        self.lines.iter().position(|l| l.top <= y && y < l.bottom)
    }

    /// True if `a` comes before (or is) `b` in reading order: by x on a shared line, else by y.
    pub fn in_order(&self, a: Point, b: Point) -> bool {
        match (self.line_at(a.y), self.line_at(b.y)) {
            (Some(la), Some(lb)) if la == lb => a.x <= b.x,
            _ => (a.y, a.x) <= (b.y, b.x),
        }
    }

    /// Every character boundary of `r`: (byte offset, content x), from 0 to the text's length.
    fn bounds(&self, r: &Run) -> Vec<(usize, i32)> {
        let mut out: Vec<(usize, i32)> = r.text.char_indices().map(|(i, _)| (i, 0)).collect();
        out.push((r.text.len(), 0));
        let n = (out.len() - 1).max(1) as i64;
        for (k, (i, x)) in out.iter_mut().enumerate() {
            *x = if r.style.hidden || r.style.angle != 0 {
                r.x + (r.w as i64 * k as i64 / n) as i32
            } else if *i == 0 {
                r.x
            } else {
                r.x + self.m.text_width(r.text.cut(..*i), r.style)
            };
        }
        out
    }

    /// The part of `r` selected between `s` and `e` (in order): byte range and content x range.
    /// An empty run on a line wholly inside the selection gives an empty range, so a blank
    /// line is still copied.
    fn selected(&self, r: &Run, s: Point, e: Point) -> Option<(usize, usize, i32, i32)> {
        let l = &self.lines[r.line];
        if e.y < l.top || s.y >= l.bottom {
            return None;
        }
        let (s_in, e_in) = (s.y >= l.top, e.y < l.bottom);
        if !s_in && !e_in {
            return Some((0, r.text.len(), r.x, r.x + r.w));
        }
        // A run wholly on one side of an end needs no measuring: a long line has many.
        if !r.text.is_empty() {
            let right = r.x.saturating_add(r.w);
            if (s_in && right <= s.x) || (e_in && r.x >= e.x) {
                return None;
            }
            if (!s_in || r.x >= s.x) && (!e_in || right <= e.x) {
                return Some((0, r.text.len(), r.x, right));
            }
        }
        let b = self.bounds(r);
        // Characters whose middle is left of `x`.
        let before = |x: i32| b.windows(2).take_while(|w| w[0].1 + (w[1].1 - w[0].1) / 2 < x).count();
        let i0 = if s_in { before(s.x) } else { 0 };
        let i1 = if e_in { before(e.x) } else { b.len() - 1 };
        (i0 < i1).then(|| (b[i0].0, b[i1].0, b[i0].1, b[i1].1))
    }

    /// The selection between `s` and `e` (in order) as rects in window coordinates, a line high,
    /// joined across the gaps between selected runs.
    pub fn marks(&self, s: Point, e: Point) -> Vec<Rect> {
        let mut out: Vec<(usize, i32, i32, bool)> = Vec::new(); // (line, x0, x1, reaches run end)
        for r in &self.runs {
            let Some((b0, b1, x0, x1)) = self.selected(r, s, e) else { continue };
            if x1 <= x0 {
                continue;
            }
            match out.last_mut() {
                Some(last) if last.0 == r.line && last.3 && b0 == 0 => {
                    last.2 = x1;
                    last.3 = b1 == r.text.len();
                }
                _ => out.push((r.line, x0, x1, b1 == r.text.len())),
            }
        }
        out.into_iter()
            .map(|(line, x0, x1, _)| {
                let l = &self.lines[line];
                Rect::new(x0 - self.scroll_x, l.top - self.scroll_y, x1 - x0, l.bottom - l.top)
            })
            .collect()
    }

    /// The word (or run of spaces, or single other character) under content point `p`, as the
    /// points that select it.
    pub fn word_at(&self, p: Point) -> Option<(Point, Point)> {
        let line = self.line_at(p.y)?;
        let r = self.runs.iter().find(|r| r.line == line && r.x <= p.x && p.x < r.x + r.w)?;
        let b = self.bounds(r);
        let k = b.windows(2).position(|w| w[0].1 <= p.x && p.x < w[1].1)?;
        let chars: Vec<char> = r.text.chars().collect();
        let kind = |c: char| if is_word(c) { 0 } else if c.is_whitespace() { 1 } else { 2 };
        let want = kind(chars[k]);
        let (mut a, mut z) = (k, k + 1);
        if want != 2 {
            while a > 0 && kind(chars[a - 1]) == want {
                a -= 1;
            }
            while z < chars.len() && kind(chars[z]) == want {
                z += 1;
            }
        }
        let l = &self.lines[line];
        let y = l.top + (l.bottom - l.top) / 2;
        Some((Point { x: b[a].1, y }, Point { x: b[z].1, y }))
    }
}

/// Builds the copied text from one text layer after another.
struct Copier {
    out: String,
    /// The last piece: its line (chunk, line), right edge, and whether it ended in whitespace.
    prev: Option<((usize, usize), i32, bool)>,
}

impl Copier {
    /// Adds the selected text of the lines in `layer` that start inside `top..bottom` (content
    /// y), so a line in two overlapping views is copied once. False once the cap is reached.
    fn add(&mut self, layer: &TextLayer, chunk: usize, top: i32, bottom: i32, s: Point, e: Point) -> bool {
        for r in &layer.runs {
            let lt = layer.lines[r.line].top;
            if lt < top || lt >= bottom {
                continue;
            }
            let Some((b0, b1, x0, x1)) = layer.selected(r, s, e) else { continue };
            let t = r.text.cut(b0..b1);
            let key = (chunk, r.line);
            if let Some((pkey, px, pws)) = self.prev {
                let starts_ws = t.starts_with(char::is_whitespace);
                if pkey == key {
                    let space = if r.style.hidden { (r.style.size / 4).max(1) } else { layer.m.text_width(" ", r.style).max(1) };
                    let gap = x0 - px;
                    // A PDF's justified lines stretch their spaces, and at small zooms its
                    // rounded boxes do too: only a gap of over 1.5 em there is a column.
                    let tab = if r.style.hidden { (r.style.size * 3 / 2).max(3 * space) } else { 3 * space };
                    if gap > tab {
                        self.out.push('\t');
                    } else if 3 * gap > space && !pws && !starts_ws {
                        self.out.push(' ');
                    }
                } else {
                    match r.style.wrapped {
                        Wrapped::No => self.out.push_str("\r\n"),
                        Wrapped::Space if !pws && !starts_ws => self.out.push(' '),
                        Wrapped::Hyphen => {
                            if self.out.ends_with(['-', '\u{AD}']) {
                                self.out.pop();
                            }
                        }
                        Wrapped::Space | Wrapped::Join => {}
                    }
                }
            }
            self.out.push_str(t);
            let ws = match t.chars().last() {
                Some(c) => c.is_whitespace(),
                None => self.prev.is_some_and(|p| p.0 == key && p.2),
            };
            self.prev = Some((key, x1, ws));
            if self.out.len() >= COPY_CAP {
                let mut cut = COPY_CAP;
                while !self.out.is_char_boundary(cut) {
                    cut -= 1;
                }
                self.out.truncate(cut);
                return false;
            }
        }
        true
    }
}

/// The text between `a` and `b` (in either order is not allowed: `a` first), read from `doc`
/// in text-only views of `vp` a few screens tall, up to [`COPY_CAP`]. `None` if it is empty.
pub fn copy(doc: &mut dyn Document, vp: &Viewport, a: Point, b: Point, m: &dyn Measure) -> Option<String> {
    // In Fit a paged document scales its pages to the window's height, so a taller chunk would
    // lay the text out smaller than the selection was made at: read it a window at a time.
    let chunk_h = if vp.mode == ViewMode::Fit { vp.height.max(1) } else { vp.height.saturating_mul(4).max(2048) };
    // Start a screen above the first point: the line it is on may start higher.
    let mut top = a.y.max(0).saturating_sub(vp.height.max(0)).max(0);
    let mut copier = Copier { out: String::new(), prev: None };
    let mut chunk = 0;
    loop {
        let cvp = Viewport { scroll_y: top, height: chunk_h, ..*vp }.text();
        let frame = doc.view(&cvp, m);
        let layer = TextLayer::new(&frame, &cvp, m);
        let bottom = top.saturating_add(chunk_h);
        if !copier.add(&layer, chunk, top, bottom, a, b) {
            break;
        }
        if bottom > b.y || bottom >= frame.extent.height || bottom == i32::MAX {
            break;
        }
        top = bottom;
        chunk += 1;
    }
    (!copier.out.is_empty()).then_some(copier.out)
}
