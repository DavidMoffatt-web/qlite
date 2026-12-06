//! Images: PNG, JPG, GIF, BMP, TIFF and WebP, plus HEIC where Windows has the codec.
//!
//! Decoded by Windows Imaging Component straight to window size (a 50-megapixel photo costs a
//! window's worth of pixels, not 200 MB), first frame only, EXIF orientation applied. The WIC
//! code lives on the Windows side (`src/win/wic.rs`) and reaches this module through
//! [`platform`](super::platform); sizing, orientation, alpha and the [`Document`] itself are
//! plain Rust, tested on Linux through a [`Source`] stand-in. WebP is decoded in Rust
//! ([`webp`](super::webp)), by its header, so it needs no Store extension.
//!
//! The decoder is reusable: docx and pptx pictures call [`decode_bytes`] (or [`decode_file`]).
//!
//! A multi-page TIFF (scans, faxes) is shown as a stack of pages like a PDF, with a page label.
//! Only the tiles of pages on screen are decoded, under a 4 MB cache like PDF's.

use std::{path::Path, sync::Arc};

use crate::photo_pipe::{self, ChildPhoto, Decoder};

use super::{
    theme, webp, page_stack::{self, PageSource, PageStack, PagedDocument, PlacedPage, TileCache},
    Bitmap, Color, Document, Format, Selectable, Frame, Item, Measure, OpenContext, Rect, Size, Steps, TextStyle, ViewMode, Viewport,
};

pub const EXTENSIONS: &[&str] =
    &["png", "jpg", "jpeg", "jpe", "jfif", "gif", "bmp", "dib", "tif", "tiff", "webp", "heic", "heif"];

pub const FORMAT: Format = Format { name: "image", extensions: EXTENSIONS, folders: false, open };


/// Rendered page tiles kept for scrolling back through a multi-page TIFF.
const PAGE_CACHE_BYTES: usize = 4 * 1024 * 1024;

fn open(path: &Path, _ctx: &OpenContext) -> Result<Box<dyn Document>, String> {
    let src = open_source(path)?;
    if src.pages() > 1 {
        return Ok(pages_document(src));
    }
    let mut doc = ImageDoc::new(src, surround_bg);
    doc.path = Some(path.to_path_buf());
    Ok(Box::new(doc))
}

/// An image file, opened for decoding at any size. A HEIC or HEIF photo (by its header, not
/// its name) goes to a decoder process; everything else is decoded here.
pub fn open_source(path: &Path) -> Result<Box<dyn Source>, String> {
    if photo_pipe::file_is_heavy(path) {
        return Ok(Box::new(ChildPhoto::open(Decoder::installed(), path)?));
    }
    if file_is_webp(path) {
        return Ok(Box::new(webp::Webp::open(path)?));
    }
    (super::platform::get().open_image)(path)
}

/// Decodes the first frame of an encoded image (PNG, JPG, GIF, BMP, TIFF, WebP/HEIC with codec)
/// to fit inside `max` (see [`fit_within`]: aspect kept, never enlarged), upright, with
/// transparency laid over `bg`. Draw it into any rect; the window scales it.
/// `Err` = unreadable, or no codec (always, off Windows).
/// A HEIC or HEIF picture is decoded by a decoder process, like a HEIC file.
pub fn decode_bytes(bytes: &[u8], max: Size, bg: Color) -> Result<Bitmap, String> {
    if photo_pipe::is_heavy(bytes) {
        return ChildPhoto::from_bytes(Decoder::installed(), bytes)?.decode(max, bg);
    }
    if webp::is_webp(bytes) {
        return webp::decode_bytes(bytes, max, bg);
    }
    (super::platform::get().decode_image)(bytes, max, bg)
}

/// Whether the file starts like a WebP picture (its name doesn't matter).
fn file_is_webp(path: &Path) -> bool {
    use std::io::Read;
    let mut header = [0u8; 12];
    std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut header)).is_ok() && webp::is_webp(&header)
}

/// [`decode_bytes`] for a file on disk; WIC reads only what it needs from the file.
pub fn decode_file(path: &Path, max: Size, bg: Color) -> Result<Bitmap, String> {
    open_source(path)?.decode(max, bg)
}

/// An image that can be decoded at any size: WIC on Windows, a stand-in in tests.
pub trait Source {
    /// Size of the image as shown, in pixels (after EXIF orientation).
    fn size(&self) -> Size;
    /// The first frame, upright, at [`fit_within`]`(self.size(), max)`, transparency over `bg`.
    fn decode(&mut self, max: Size, bg: Color) -> Result<Bitmap, String>;

    /// Pages in the file: a multi-page TIFF's frames. 1 for everything else.
    fn pages(&self) -> usize {
        1
    }

    /// Size of page `index` in pixels.
    fn page_size(&mut self, _index: usize) -> Size {
        self.size()
    }

    /// The part `src` of page `index` scaled to `full` pixels, transparency over `bg`.
    fn render_page(&mut self, _index: usize, _full: Size, _src: Rect, _bg: Color) -> Result<Bitmap, String> {
        Err("This image has one page".to_string())
    }
}

/// The pages of a multi-page image, stacked and scrolled like a PDF's.
pub fn pages_document(mut src: Box<dyn Source>) -> Box<dyn Document> {
    let sizes: Vec<(f32, f32)> = (0..src.pages())
        .map(|i| {
            let s = src.page_size(i);
            (s.width as f32, s.height as f32)
        })
        .collect();
    let stack = PageStack::new(sizes);
    Box::new(PagedDocument::new(stack, ImagePages { src, cache: TileCache::new(PAGE_CACHE_BYTES) }))
}

pub struct ImagePages {
    src: Box<dyn Source>,
    cache: TileCache,
}

impl PageSource for ImagePages {
    const KIND: &'static str = "image-pages";
    const VIEW_KEY: &'static str = "tiff";
    const TEXT: bool = false;

    fn draw_page(&mut self, f: &mut Frame, placed: &PlacedPage, _scale: f64, window: Size, _m: &dyn Measure) {
        f.fill(placed.rect, Color::WHITE);
        let full = Size { width: placed.rect.w, height: placed.rect.h };
        let ImagePages { src, cache } = self;
        page_stack::draw_tiled(f, cache, placed, window, |tile| {
            src.render_page(placed.index, full, tile, Color::WHITE).ok()
        });
    }

    fn end_frame(&mut self) {
        self.cache.end_frame();
    }
}

/// The image document: the picture fitted to the window and centred, never enlarged, on the
/// theme's surround.
pub fn document(src: Box<dyn Source>) -> Box<dyn Document> {
    Box::new(ImageDoc::new(src, surround_bg))
}

/// [`document`] for a picture shown on a page (an email's attachment): see-through parts are
/// blended onto the theme's paper instead of the surround.
pub fn document_on_paper(src: Box<dyn Source>) -> Box<dyn Document> {
    Box::new(ImageDoc::new(src, paper_bg))
}

fn surround_bg() -> Color {
    theme::surround().bg
}

fn paper_bg() -> Color {
    theme::palette().paper
}

struct ImageDoc {
    src: Box<dyn Source>,
    /// The picture fitted to the window (Fit, or Fill when it fits anyway).
    cache: Option<Arc<Bitmap>>,
    /// Fill: tiles of the picture at window width, decoded as they scroll into view.
    tiles: TileCache,
    /// Set when the source can't decode tiles (a photo decoded in a child process): Fill then
    /// shows the fitted picture.
    no_tiles: bool,
    /// Set once a decode fails, so it is not retried on every paint.
    error: Option<String>,
    /// The file, when it is one: a failed decode then shows its File card with the reason
    /// (a HEIC photo whose codec is missing) instead of the bare message.
    path: Option<std::path::PathBuf>,
    card: Option<Box<dyn Document>>,
    /// What the cached pixels were decoded on (see-through pixels are blended onto it): the
    /// theme changing makes them stale.
    bg: Color,
    /// What to decode on now: the surround, or a page's paper.
    backdrop: fn() -> Color,
}

impl ImageDoc {
    fn new(src: Box<dyn Source>, backdrop: fn() -> Color) -> Self {
        ImageDoc {
            src,
            cache: None,
            tiles: TileCache::new(PAGE_CACHE_BYTES),
            no_tiles: false,
            error: None,
            path: None,
            card: None,
            bg: backdrop(),
            backdrop,
        }
    }
}

impl Document for ImageDoc {
    fn selectable(&mut self) -> Selectable<'_> {
        Selectable::Nothing
    }

    fn kind(&self) -> &'static str {
        "image"
    }

    fn view_key(&self) -> Option<&'static str> {
        self.error.is_none().then_some("image")
    }

    fn view(&mut self, vp: &Viewport, m: &dyn Measure) -> Frame {
        let window = Size { width: vp.width, height: vp.height };
        let colors = theme::surround();
        let bg = (self.backdrop)();
        if bg != self.bg {
            self.bg = bg;
            self.cache = None;
            self.tiles.clear();
        }
        let mut f = Frame::new(self.bg, window, Steps::for_viewport(vp));
        if vp.width <= 0 || vp.height <= 0 {
            return f;
        }
        if self.error.is_none() && !self.no_tiles {
            let shown = shown_size(self.src.size(), vp, true);
            if shown.width > vp.width || shown.height > vp.height {
                if self.view_tiled(&mut f, vp, shown) {
                    return f;
                }
                self.no_tiles = true;
                f = Frame::new(self.bg, window, Steps::for_viewport(vp));
            }
        }
        self.tiles.clear();
        let target = fit_within(self.src.size(), window);
        // Same size or smaller: paint scales the cached pixels. Bigger: decode again, sharp.
        let stale = match &self.cache {
            Some(b) => target.width > b.width || target.height > b.height,
            None => true,
        };
        if stale && self.error.is_none() {
            self.cache = None; // free the old pixels before decoding the new ones
            match self.src.decode(window, self.bg) {
                Ok(b) => self.cache = Some(Arc::new(b)),
                Err(e) => self.error = Some(e),
            }
        }
        if let (Some(e), Some(path), None) = (&self.error, &self.path, &self.card) {
            self.card = Some(super::file_card::open(path, Some(e)));
        }
        if let Some(card) = self.card.as_mut() {
            return card.view(vp, m);
        }
        if let Some(b) = &self.cache {
            let shown = shown_size(self.src.size(), vp, false);
            let (extent, rect) = place(shown, vp);
            f.extent = extent;
            if extent == window {
                f.items.push(Item::Bitmap { rect, bitmap: b.clone() });
            } else if let Some((part, on_screen)) = visible_part(b, rect, window) {
                // Zoomed in on a picture that can't decode tiles (a photo from the decoder
                // process): the fitted pixels enlarged, only the part in the window.
                f.items.push(Item::Bitmap { rect: on_screen, bitmap: Arc::new(part) });
            }
        } else if let Some(e) = &self.error {
            let style = TextStyle::sized(vp.px(12)).colored(colors.soft);
            let pad = vp.px(16);
            f.text(Rect::new(pad, pad, (vp.width - 2 * pad).max(0), m.line_height(&style)), e.clone(), style);
        }
        f
    }
}

impl ImageDoc {
    /// A picture bigger than the window at `full` size (Fill on a tall picture, or zoomed in):
    /// only its tiles on screen are decoded, at that size. False if the source can't decode tiles.
    fn view_tiled(&mut self, f: &mut Frame, vp: &Viewport, full: Size) -> bool {
        self.cache = None; // the fitted picture isn't shown: let its pixels go
        let (extent, rect) = place(full, vp);
        f.extent = extent;
        let placed = PlacedPage { index: 0, rect };
        let window = Size { width: vp.width, height: vp.height };
        let ImageDoc { src, tiles, bg, .. } = self;
        let bg = *bg;
        let mut failed = false;
        page_stack::draw_tiled(f, tiles, &placed, window, |tile| match src.render_page(0, full, tile, bg) {
            Ok(b) => Some(b),
            Err(_) => {
                failed = true;
                None
            }
        });
        self.tiles.end_frame();
        !failed
    }
}

/// Largest side a zoomed picture is drawn at, in pixels.
const MAX_SHOWN: f64 = 65536.0;

/// The size a picture of `native` size is shown at in `vp`: Fill or Fit (with `tiles`; without,
/// always the fitted picture), times the zoom.
fn shown_size(native: Size, vp: &Viewport, tiles: bool) -> Size {
    let window = Size { width: vp.width, height: vp.height };
    let base = if tiles && vp.mode == ViewMode::Fill { fill_width(native, vp.width) } else { fit_within(native, window) };
    let (w, h) = (base.width as f64, base.height as f64);
    let zoom = (vp.zoom as f64).min(MAX_SHOWN / w.max(h));
    Size { width: ((w * zoom).round() as i32).max(1), height: ((h * zoom).round() as i32).max(1) }
}

/// The content's extent and the picture's rect in the window for a picture shown at `shown`:
/// centred along a side that fits the window, scrolled along one that doesn't.
fn place(shown: Size, vp: &Viewport) -> (Size, Rect) {
    let extent = Size { width: shown.width.max(vp.width), height: shown.height.max(vp.height) };
    let at = |shown: i32, window: i32, scroll: i32| {
        if shown <= window {
            (window - shown) / 2
        } else {
            -scroll.clamp(0, shown - window)
        }
    };
    let rect = Rect::new(at(shown.width, vp.width, vp.scroll_x), at(shown.height, vp.height, vp.scroll_y), shown.width, shown.height);
    (extent, rect)
}

/// The pixels of `b` that land in `window` when `b` is drawn stretched to `rect`, and the rect
/// to draw them at. `None` if none do.
fn visible_part(b: &Bitmap, rect: Rect, window: Size) -> Option<(Bitmap, Rect)> {
    let (x0, x1) = (rect.x.max(0), rect.right().min(window.width));
    let (y0, y1) = (rect.y.max(0), rect.bottom().min(window.height));
    if x0 >= x1 || y0 >= y1 || b.width <= 0 || b.height <= 0 {
        return None;
    }
    // Window x to bitmap column, rounded out; and back.
    let to_src = |v: i32, origin: i32, shown: i32, size: i32, up: bool| {
        let n = (v - origin) as i64 * size as i64;
        let d = shown.max(1) as i64;
        (if up { (n + d - 1) / d } else { n / d }).clamp(0, size as i64) as i32
    };
    let to_dst = |c: i32, origin: i32, shown: i32, size: i32| origin + (c as i64 * shown as i64 / size as i64) as i32;
    let (sx0, sx1) = (to_src(x0, rect.x, rect.w, b.width, false), to_src(x1, rect.x, rect.w, b.width, true));
    let (sy0, sy1) = (to_src(y0, rect.y, rect.h, b.height, false), to_src(y1, rect.y, rect.h, b.height, true));
    if sx0 >= sx1 || sy0 >= sy1 {
        return None;
    }
    let (w, h) = (sx1 - sx0, sy1 - sy0);
    let mut bgrx = Vec::with_capacity((w * h * 4) as usize);
    for row in sy0..sy1 {
        let start = ((row * b.width + sx0) * 4) as usize;
        bgrx.extend_from_slice(&b.bgrx[start..start + (w * 4) as usize]);
    }
    let (dx0, dx1) = (to_dst(sx0, rect.x, rect.w, b.width), to_dst(sx1, rect.x, rect.w, b.width));
    let (dy0, dy1) = (to_dst(sy0, rect.y, rect.h, b.height), to_dst(sy1, rect.y, rect.h, b.height));
    Some((Bitmap { alpha: b.alpha, width: w, height: h, bgrx }, Rect::new(dx0, dy0, dx1 - dx0, dy1 - dy0)))
}

/// Fill: the size of a picture of `native` size at the window's `width`, never enlarged.
pub fn fill_width(native: Size, width: i32) -> Size {
    let (w, h) = (native.width.max(1) as f64, native.height.max(1) as f64);
    let scale = (width.max(1) as f64 / w).min(1.0);
    Size { width: ((w * scale).round() as i32).max(1), height: ((h * scale).round() as i32).max(1) }
}

/// A vector picture format Windows draws itself (through GDI+), not WIC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Metafile {
    Emf,
    /// `placeable` when it starts with the Aldus header that gives its size.
    Wmf { placeable: bool },
}

/// Whether `bytes` are a WMF or EMF picture, by their header.
pub fn metafile_kind(bytes: &[u8]) -> Option<Metafile> {
    let u16_at = |i: usize| bytes.get(i..i + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    if bytes.get(0..4) == Some(&[1, 0, 0, 0]) && bytes.get(40..44) == Some(b" EMF") {
        return Some(Metafile::Emf);
    }
    if bytes.get(0..4) == Some(&[0xD7, 0xCD, 0xC6, 0x9A]) {
        return Some(Metafile::Wmf { placeable: true });
    }
    // A bare WMF header: type 1 or 2, 9 words long, version 1 or 3.
    let bare = matches!(u16_at(0), Some(1 | 2)) && u16_at(2) == Some(9) && matches!(u16_at(4), Some(0x0100 | 0x0300));
    bare.then_some(Metafile::Wmf { placeable: false })
}

/// The size to decode an image of `native` size to so it fits inside `max`: same aspect ratio,
/// never larger than the image itself, at least 1x1.
pub fn fit_within(native: Size, max: Size) -> Size {
    let (w, h) = (native.width.max(1) as f64, native.height.max(1) as f64);
    let scale = (max.width as f64 / w).min(max.height as f64 / h).min(1.0);
    let px = |v: f64| ((v * scale).round() as i32).max(1);
    Size { width: px(w), height: px(h) }
}

/// Premultiplied BGRA pixels laid over `bg`, as the opaque BGRx the window paints.
/// Reuses the buffer: no second copy of the pixels.
pub fn composite(width: i32, height: i32, mut pbgra: Vec<u8>, bg: Color) -> Bitmap {
    let bg = [bg.b, bg.g, bg.r];
    for px in pbgra.chunks_exact_mut(4) {
        let rest = 255 - px[3] as u32;
        if rest != 0 {
            for c in 0..3 {
                px[c] = (px[c] as u32 + (bg[c] as u32 * rest + 127) / 255).min(255) as u8;
            }
        }
        px[3] = 0;
    }
    Bitmap { alpha: false, width, height, bgrx: pbgra }
}

/// How stored pixels must be turned to display upright: the EXIF/TIFF Orientation tag (274).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Orientation(u16);

impl Default for Orientation {
    fn default() -> Self {
        Orientation::UPRIGHT
    }
}

impl Orientation {
    /// Stored the right way up (tag value 1).
    pub const UPRIGHT: Orientation = Orientation(1);

    /// From the tag's value, 1-8. Anything else (missing, corrupt) means "as stored".
    pub fn from_exif(v: u16) -> Self {
        Orientation(if (1..=8).contains(&v) { v } else { 1 })
    }

    /// True for 5-8: the image is shown a quarter turn from how it is stored.
    pub fn swaps_axes(&self) -> bool {
        self.0 >= 5
    }

    /// Size on screen of an image stored at `stored` size (also maps a display size back).
    pub fn displayed(&self, stored: Size) -> Size {
        if self.swaps_axes() {
            Size { width: stored.height, height: stored.width }
        } else {
            stored
        }
    }

    /// `stored` turned the right way up.
    pub fn apply(&self, stored: &Bitmap) -> Bitmap {
        let (w, h) = (stored.width, stored.height);
        let out = self.displayed(Size { width: w, height: h });
        if *self == Self::UPRIGHT {
            return Bitmap { alpha: stored.alpha, width: w, height: h, bgrx: stored.bgrx.clone() };
        }
        let mut bgrx = Vec::with_capacity(stored.bgrx.len());
        for dy in 0..out.height {
            for dx in 0..out.width {
                let (sx, sy) = self.stored_point(dx, dy, w, h);
                let i = ((sy * w + sx) * 4) as usize;
                bgrx.extend_from_slice(&stored.bgrx[i..i + 4]);
            }
        }
        Bitmap { alpha: stored.alpha, width: out.width, height: out.height, bgrx }
    }

    /// The stored pixel that lands on display pixel (`dx`, `dy`) of an image stored `w` x `h`.
    fn stored_point(&self, dx: i32, dy: i32, w: i32, h: i32) -> (i32, i32) {
        match self.0 {
            2 => (w - 1 - dx, dy),
            3 => (w - 1 - dx, h - 1 - dy),
            4 => (dx, h - 1 - dy),
            5 => (dy, dx),
            6 => (dy, h - 1 - dx),
            7 => (w - 1 - dy, h - 1 - dx),
            8 => (w - 1 - dy, dx),
            _ => (dx, dy),
        }
    }

    /// The part of the stored image that, turned upright with [`apply`](Self::apply), becomes
    /// `display` (a rect of the upright image, `full` its whole size). For decoding one tile.
    pub fn stored_rect(&self, display: Rect, full: Size) -> Rect {
        let stored = self.displayed(full);
        let a = self.stored_point(display.x, display.y, stored.width, stored.height);
        let b = self.stored_point(display.right() - 1, display.bottom() - 1, stored.width, stored.height);
        let (x0, x1) = (a.0.min(b.0), a.0.max(b.0));
        let (y0, y1) = (a.1.min(b.1), a.1.max(b.1));
        Rect::new(x0, y0, x1 - x0 + 1, y1 - y0 + 1)
    }
}
