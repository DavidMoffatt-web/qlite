//! Pages stacked vertically and scrolled continuously: the paged document shared by PDF
//! pages and pptx slides. Platform-free; the format only draws what this says is visible.
//!
//! [`PagedDocument`] owns the stack, the frame, the visible-page loop and the page label. A
//! format plugs in as a [`PageSource`], a generic parameter, so each page's draw call is
//! static and the compiler can inline it. Formats that rasterize (PDF) draw through
//! [`draw_tiled`] and keep a [`TileCache`] under their own byte budget.
//!
//! At zoom 1 in [`ViewMode::Fill`] the widest page fills the window width minus a margin
//! (fit-width); in [`ViewMode::Fit`] the largest page also fits the window's height, so a
//! whole page is in view. Zoom scales
//! everything, margins and gaps included, so content positions are exactly proportional to
//! zoom and [`Viewport::zoom_at`](super::Viewport::zoom_at) keeps the point under the cursor still.

use std::{cell::Cell, ops::Range, sync::Arc};

use super::{theme, Bitmap, Color, Document, Frame, Item, Measure, Rect, Selectable, Size, Steps, TextStyle, ViewMode, Viewport, Wrapped};

/// Margin around the stack and gap between pages, in 96-dpi pixels at zoom 1.
pub const MARGIN: i32 = 8;

/// Scroll steps for a page stack: lines and wheel notches move the same distance at any
/// zoom (40 px at 96 dpi), a page step is a window less one line.
pub fn steps(vp: &Viewport) -> Steps {
    let line = ((40.0 * vp.scale).round() as i32).max(1);
    Steps { line_x: line, line_y: line, page_y: (vp.height - line).max(line), wheel_y: 3 * line }
}

thread_local! {
    /// Whether the "3 / 12" label is drawn over the pages: not while the Preview shows it in
    /// its own title bar (see [`set_label`]).
    static LABEL: Cell<bool> = const { Cell::new(true) };
}

/// Draw the page label over the pages (`true`, as hosted Previews do) or leave it to the
/// title bar (`false`). For this thread's documents.
pub fn set_label(on: bool) {
    LABEL.with(|l| l.set(on));
}

/// Draws the "3 / 12" page label in the window's top-left corner on `bg`. It does not zoom
/// with the pages.
pub fn label(f: &mut Frame, vp: &Viewport, layout: &StackLayout, pages: usize, bg: Color) {
    let ui = vp.zoomed(1.0);
    let style = TextStyle::sized(ui.px(13)).colored(theme::surround().title);
    let text = format!("{} / {}", layout.current + 1, pages);
    f.fill(Rect::new(0, 0, ui.px(80), ui.px(22)), bg);
    f.text(Rect::new(ui.px(8), ui.px(4), ui.px(80), ui.px(20)), text, style);
}

/// Page sizes in the format's own units (PDF points, slide EMUs...), top to bottom.
#[derive(Clone, Debug)]
pub struct PageStack {
    sizes: Vec<(f32, f32)>,
    /// `tops[i]` = sum of the heights of pages before `i`, in page units.
    tops: Vec<f64>,
    max_width: f32,
    max_height: f32,
}

/// One page placed in the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlacedPage {
    pub index: usize,
    /// Where the whole page lands, in window pixels; may extend past the window's edges.
    pub rect: Rect,
    pub role: Role,
}

/// What a page is drawn as. The size can't tell: on a 300% screen a thumbnail is bigger than a
/// zoomed-out page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// A page of the view.
    View,
    /// Its thumbnail in the strip.
    Thumbnail,
}

/// Widest tile and most pixels per tile, so a zoomed-in page never renders more than the
/// window's worth (plus one tile's overhang) at once.
pub const TILE_MAX_WIDTH: i32 = 1024;
pub const TILE_MAX_PIXELS: i32 = 512 * 1024;

/// Part of a page to render: `src` in page pixels (the page's top-left is 0,0), `dst` in
/// window pixels. Tiles sit on a fixed grid per page size, so they stay the same while
/// scrolling and can be cached by `(page, page width, src)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tile {
    pub src: Rect,
    pub dst: Rect,
}

impl PlacedPage {
    /// The tiles of this page that overlap a window of size `window`, top to bottom, left to right.
    pub fn tiles(&self, window: Size) -> Vec<Tile> {
        let Rect { x, y, w, h } = self.rect;
        if w <= 0 || h <= 0 {
            return Vec::new();
        }
        let cols = (w + TILE_MAX_WIDTH - 1) / TILE_MAX_WIDTH;
        let tw = (w + cols - 1) / cols;
        let th = (TILE_MAX_PIXELS / tw).max(64).min(h);
        // Visible part of the page, in page pixels.
        let (vx0, vx1) = ((-x).max(0), (window.width - x).min(w));
        let (vy0, vy1) = ((-y).max(0), (window.height - y).min(h));
        let mut tiles = Vec::new();
        if vx0 >= vx1 || vy0 >= vy1 {
            return tiles;
        }
        for row in (vy0 / th)..=((vy1 - 1) / th) {
            for col in (vx0 / tw)..=((vx1 - 1) / tw) {
                let (sx, sy) = (col * tw, row * th);
                let src = Rect::new(sx, sy, tw.min(w - sx), th.min(h - sy));
                tiles.push(Tile { src, dst: Rect::new(x + sx, y + sy, src.w, src.h) });
            }
        }
        tiles
    }
}

/// The stack laid out for one viewport.
#[derive(Clone, Debug, PartialEq)]
pub struct StackLayout {
    /// Device pixels per page unit.
    pub scale: f64,
    /// Whole content size, for scrolling.
    pub extent: Size,
    /// Pages that overlap the window, top to bottom.
    pub visible: Vec<PlacedPage>,
    /// The page across the middle of the window (0 for an empty stack).
    pub current: usize,
}

impl PageStack {
    pub fn new(sizes: impl IntoIterator<Item = (f32, f32)>) -> Self {
        let sizes: Vec<(f32, f32)> = sizes.into_iter().map(|(w, h)| (w.max(1.0), h.max(1.0))).collect();
        let mut tops = Vec::with_capacity(sizes.len() + 1);
        let mut y = 0.0;
        for &(_, h) in &sizes {
            tops.push(y);
            y += h as f64;
        }
        tops.push(y);
        let max_width = sizes.iter().map(|s| s.0).fold(1.0, f32::max);
        let max_height = sizes.iter().map(|s| s.1).fold(1.0, f32::max);
        PageStack { sizes, tops, max_width, max_height }
    }

    pub fn len(&self) -> usize {
        self.sizes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.sizes.is_empty()
    }

    /// Device pixels per page unit in `vp`: fit-width (Fill) or whole-page (Fit), times zoom.
    pub fn scale(&self, vp: &Viewport) -> f64 {
        let margin = (MARGIN as f64 * vp.scale as f64).round();
        let mut fit = ((vp.width as f64 - 2.0 * margin).max(1.0)) / self.max_width as f64;
        if vp.mode == ViewMode::Fit {
            fit = fit.min((vp.height as f64 - 2.0 * margin).max(1.0) / self.max_height as f64);
        }
        fit * vp.zoom as f64
    }

    /// The scroll position that shows page `i` at the top of the window, its margin above it.
    pub fn page_scroll(&self, vp: &Viewport, i: usize) -> Option<i32> {
        if i >= self.len() {
            return None;
        }
        let (scale, margin) = (self.scale(vp), self.margin(vp));
        Some((self.top(i, scale, margin) - margin).round().max(0.0) as i32)
    }

    /// The last page whose [`page_scroll`](Self::page_scroll) is at or above `vp`'s scroll
    /// position: the page the window starts on. `None` for an empty stack.
    pub fn page_at(&self, vp: &Viewport) -> Option<usize> {
        if self.is_empty() {
            return None;
        }
        let (mut lo, mut hi) = (0, self.len());
        while lo < hi {
            let mid = (lo + hi) / 2;
            // One pixel of slack for rounding.
            if self.page_scroll(vp, mid).unwrap_or(i32::MAX) <= vp.scroll_y + 1 {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        Some(lo.saturating_sub(1))
    }

    /// Margin and gap in device pixels at `vp`'s zoom.
    fn margin(&self, vp: &Viewport) -> f64 {
        (MARGIN as f64 * vp.scale as f64).round() * vp.zoom as f64
    }

    /// Top of page `i` in content pixels.
    fn top(&self, i: usize, scale: f64, margin: f64) -> f64 {
        margin + self.tops[i] * scale + i as f64 * margin
    }

    pub fn layout(&self, vp: &Viewport) -> StackLayout {
        let scale = self.scale(vp);
        let margin = self.margin(vp);
        let n = self.len();
        let content_w = (self.max_width as f64 * scale + 2.0 * margin).round() as i32;
        let width = content_w.max(vp.width);
        let height = if n == 0 { 0 } else { (self.top(n, scale, margin)).round() as i32 };
        let extent = Size { width, height };

        let (top, bottom) = (vp.scroll_y as f64, (vp.scroll_y + vp.height) as f64);
        // First page whose bottom edge is below the window's top.
        let first = self.first_ending_after(top, scale, margin);
        let mut visible = Vec::new();
        for i in first..n {
            let y = self.top(i, scale, margin);
            if y >= bottom {
                break;
            }
            let (pw, ph) = self.sizes[i];
            let w = (pw as f64 * scale).round() as i32;
            let h = (ph as f64 * scale).round() as i32;
            let x = (width - w) / 2;
            visible
                .push(PlacedPage { index: i, rect: Rect::new(x - vp.scroll_x, y.round() as i32 - vp.scroll_y, w, h), role: Role::View });
        }
        let middle = (vp.scroll_y + vp.height / 2) as f64;
        let current = self.first_ending_after(middle, scale, margin).min(n.saturating_sub(1));
        StackLayout { scale, extent, visible, current }
    }

    /// Index of the first page whose bottom is below content y `y` (binary search).
    fn first_ending_after(&self, y: f64, scale: f64, margin: f64) -> usize {
        let (mut lo, mut hi) = (0, self.len());
        while lo < hi {
            let mid = (lo + hi) / 2;
            let bottom = self.top(mid, scale, margin) + self.sizes[mid].1 as f64 * scale;
            if bottom <= y {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo
    }
}

/// A small cache of rendered tiles with a byte budget. Call [`get`](Self::get) or
/// [`insert`](Self::insert) for each tile a paint draws, then [`end_frame`](Self::end_frame):
/// that drops the least recently used entries until the cache fits its budget, but never
/// one drawn in the paint just finished.
pub struct RenderCache<K, V> {
    budget: usize,
    /// Oldest use first.
    entries: Vec<Entry<K, V>>,
}

struct Entry<K, V> {
    key: K,
    value: V,
    bytes: usize,
    in_frame: bool,
}

impl<K: PartialEq, V: Clone> RenderCache<K, V> {
    pub fn new(budget_bytes: usize) -> Self {
        RenderCache { budget: budget_bytes, entries: Vec::new() }
    }

    /// The cached value for `key`, marking it used by this paint.
    pub fn get(&mut self, key: &K) -> Option<V> {
        let i = self.entries.iter().position(|e| &e.key == key)?;
        let mut e = self.entries.remove(i);
        e.in_frame = true;
        let v = e.value.clone();
        self.entries.push(e);
        Some(v)
    }

    /// Adds (or replaces) `key`, costing `bytes`, as used by this paint.
    pub fn insert(&mut self, key: K, value: V, bytes: usize) {
        self.entries.retain(|e| e.key != key);
        self.entries.push(Entry { key, value, bytes, in_frame: true });
    }

    /// Total bytes held.
    pub fn bytes(&self) -> usize {
        self.entries.iter().map(|e| e.bytes).sum()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Ends a paint: evicts down to the budget, keeping what this paint used.
    pub fn end_frame(&mut self) {
        let mut total = self.bytes();
        let mut i = 0;
        while total > self.budget && i < self.entries.len() {
            if self.entries[i].in_frame {
                i += 1;
            } else {
                total -= self.entries.remove(i).bytes;
            }
        }
        for e in &mut self.entries {
            e.in_frame = false;
        }
    }
}

/// (page, page width in pixels, tile's top-left in page pixels): one tile at one scale.
pub type TileKey = (usize, i32, i32, i32);

/// Rendered tiles under a byte budget the format chooses.
pub type TileCache = RenderCache<TileKey, Arc<Bitmap>>;

/// Draws the tiles of `placed` that are in `window`: from `cache` when there, otherwise from
/// `render(src)` (`src` in page pixels at the layout's scale), cached as they are made.
/// `render` is generic, so it is inlined; it is only called for tiles that are missing.
/// Call [`RenderCache::end_frame`] once the whole frame is drawn.
pub fn draw_tiled<R>(f: &mut Frame, cache: &mut TileCache, placed: &PlacedPage, window: Size, mut render: R)
where
    R: FnMut(Rect) -> Option<Bitmap>,
{
    for tile in placed.tiles(window) {
        let key = (placed.index, placed.rect.w, tile.src.x, tile.src.y);
        let bitmap = match cache.get(&key) {
            Some(bm) => Some(bm),
            None => render(tile.src).map(|bm| {
                let bm = Arc::new(bm);
                cache.insert(key, bm.clone(), bm.bgrx.len());
                bm
            }),
        };
        if let Some(bitmap) = bitmap {
            f.items.push(Item::Bitmap { rect: tile.dst, bitmap });
        }
    }
}

/// One format's pages: what a [`PagedDocument`] asks of it.
pub trait PageSource {
    /// The format's name, for [`Document::kind`].
    const KIND: &'static str;
    /// Whether the pages have text to select (see [`draw_text`](Self::draw_text)).
    const TEXT: bool = true;
    /// The settings key for its Fill/Fit choice (see [`Document::view_key`]).
    const VIEW_KEY: &'static str;
    /// Whether a page thumbnail costs as much as decoding the whole page.
    const COSTLY_THUMBNAILS: bool = false;

    /// Draws page `placed.index` at `placed.rect`, `scale` device pixels per page unit.
    fn draw_page(&mut self, f: &mut Frame, placed: &PlacedPage, scale: f64, window: Size, m: &dyn Measure);

    /// The text of page `placed.index` at `placed.rect`, for selecting and copying it (a
    /// [`text_only`](Viewport::text_only) view): no pictures or page images.
    fn draw_text(&mut self, _f: &mut Frame, _placed: &PlacedPage, _scale: f64, _m: &dyn Measure) {}

    /// The pages on screen are about to change to `pages` (a contiguous run): a chance to
    /// drop what only the old ones needed.
    fn visible_changed(&mut self, _pages: Range<usize>) {}

    /// Every visible page has been drawn.
    fn end_frame(&mut self) {}
}

/// A stack of pages drawn by `S`.
pub struct PagedDocument<S> {
    stack: PageStack,
    source: S,
    /// Pages on screen in the last frame.
    shown: Range<usize>,
}

impl<S: PageSource> PagedDocument<S> {
    pub fn new(stack: PageStack, source: S) -> Self {
        PagedDocument { stack, source, shown: 0..0 }
    }

    pub fn source(&self) -> &S {
        &self.source
    }
}

impl<S: PageSource> Document for PagedDocument<S> {
    fn kind(&self) -> &'static str {
        S::KIND
    }

    fn selectable(&mut self) -> Selectable<'_> {
        if S::TEXT {
            Selectable::Text
        } else {
            Selectable::Nothing
        }
    }

    fn view_key(&self) -> Option<&'static str> {
        Some(S::VIEW_KEY)
    }

    fn page_at(&self, vp: &Viewport) -> Option<usize> {
        self.stack.page_at(vp)
    }

    fn page_scroll(&self, vp: &Viewport, page: usize) -> Option<i32> {
        self.stack.page_scroll(vp, page)
    }

    fn page_count(&self) -> Option<usize> {
        Some(self.stack.len())
    }

    fn thumbnails_costly(&self) -> bool {
        S::COSTLY_THUMBNAILS
    }

    fn page_shape(&self, page: usize) -> Option<(f32, f32)> {
        self.stack.sizes.get(page).copied()
    }

    fn draw_thumbnail(&mut self, f: &mut Frame, page: usize, rect: Rect, m: &dyn Measure) {
        let Some(&(pw, _)) = self.stack.sizes.get(page) else { return };
        if pw <= 0.0 || rect.w <= 0 || rect.h <= 0 {
            return;
        }
        // Drawn as the page alone in a window its own size, so tiled formats render it whole
        // (and cache it like any tile, under the format's own budget), then moved into place.
        let placed = PlacedPage { index: page, rect: Rect::new(0, 0, rect.w, rect.h), role: Role::Thumbnail };
        let mut t = Frame::new(f.background, Size { width: rect.w, height: rect.h }, f.steps);
        self.source.draw_page(&mut t, &placed, rect.w as f64 / pw as f64, Size { width: rect.w, height: rect.h }, m);
        t.shift(rect.x, rect.y);
        f.items.extend(t.items);
    }

    fn view(&mut self, vp: &Viewport, m: &dyn Measure) -> Frame {
        let layout = self.stack.layout(vp);
        // Under and between the pages and behind the label: the theme's surround.
        let bg = theme::surround().bg;
        let mut f = Frame::new(bg, layout.extent, steps(vp));
        if vp.text_only {
            // Leaves the render caches and the visible pages alone: this is not what's shown.
            for placed in &layout.visible {
                self.source.draw_text(&mut f, placed, layout.scale, m);
            }
            return f;
        }
        let window = Size { width: vp.width, height: vp.height };
        // Visible pages are always a contiguous run.
        let shown = match (layout.visible.first(), layout.visible.last()) {
            (Some(a), Some(b)) => a.index..b.index + 1,
            _ => 0..0,
        };
        if shown != self.shown {
            self.source.visible_changed(shown.clone());
            self.shown = shown;
        }
        for placed in &layout.visible {
            self.source.draw_page(&mut f, placed, layout.scale, window, m);
        }
        self.source.end_frame();
        if LABEL.with(Cell::get) {
            label(&mut f, vp, &layout, self.stack.len(), bg);
        }
        f
    }
}

/// One line of a page's text layer, in page points with the origin at the bottom left (so
/// `top > bottom`), and whether its last word ends in a hyphen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextLine {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub hyphen: bool,
}

/// How each line of a page's text follows the line before it, so that copying joins the lines
/// a paragraph was wrapped into and starts a new line only between paragraphs. A page stores
/// lines, not paragraphs, so this is a guess from the layout: a line continues the paragraph
/// above when it is the same size, sits right under it (no paragraph gap), starts at the
/// paragraph's left edge (no indent) and the line above ran on to about the paragraph's right
/// edge (it was not a short last line). Runs only when text is selected or copied.
pub fn line_joins(lines: &[TextLine]) -> Vec<Wrapped> {
    let mut out = Vec::with_capacity(lines.len());
    // The left and right edges of the paragraph so far.
    let (mut left, mut right) = (f32::MAX, f32::MIN);
    for (i, l) in lines.iter().enumerate() {
        let h = l.top - l.bottom;
        let joined = i > 0 && {
            let p = &lines[i - 1];
            let ph = p.top - p.bottom;
            let gap = p.bottom - l.top;
            let same_size = (h - ph).abs() <= 0.2 * ph.max(h);
            let under = gap > -0.3 * h && gap < 0.6 * h;
            // The first line of a paragraph may be indented; later ones start at its left edge.
            let base = left.min(p.left);
            let at_left = l.left <= base + 1.5 * h && l.left >= base - 4.0 * h;
            let full = p.right >= right.max(l.right) - 4.0 * h;
            same_size && under && at_left && full
        };
        if joined {
            out.push(if lines[i - 1].hyphen { Wrapped::Hyphen } else { Wrapped::Space });
            left = left.min(l.left);
            right = right.max(l.right);
        } else {
            out.push(Wrapped::No);
            (left, right) = (l.left, l.right);
        }
    }
    out
}
