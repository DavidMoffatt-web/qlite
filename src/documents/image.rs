//! Images: PNG, JPG, GIF, BMP, TIFF, WebP, icons, WMF/EMF and JPEG XR, plus HEIC and AVIF where Windows has the codec.
//!
//! Decoded by Windows Imaging Component straight to window size (a 50-megapixel photo costs a
//! window's worth of pixels, not 200 MB), first frame only, EXIF orientation applied. The WIC
//! code lives on the Windows side (`src/win/wic.rs`) and reaches this module through
//! [`platform`](super::platform); sizing, orientation, alpha and the [`Document`] itself are
//! plain Rust, tested on Linux through a [`Source`] stand-in. WebP is decoded in Rust
//! ([`webp`](super::webp)), by its header, so it needs no Store extension.
//!
//! Which reader a picture goes to (this module's WIC, or WebP, icons, metafiles, Photoshop,
//! RAW, SVG, a photo decoder process) is decided in [`picture_decoding`](super::picture_decoding),
//! for files and for pictures inside other files alike.
//!
//! A multi-page TIFF (scans, faxes) is shown as a stack of pages like a PDF, with a page label.
//! Only the tiles of pages on screen are decoded, under a 4 MB cache like PDF's.

use std::{path::Path, sync::Arc};

use super::platform::Platform;
use super::{
    theme, page_stack::{self, PageSource, PageStack, PagedDocument, PlacedPage, Role, TileCache},
    Bitmap, Color, Document, Format, Selectable, Frame, Item, Measure, OpenContext, Rect, Size, Steps, TextStyle, ViewMode, Viewport,
};

pub const EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "jpe", "jfif", "gif", "bmp", "dib", "tif", "tiff", "webp", "heic", "heif", "avif", "ico", "cur",
    "emf", "wmf", "jxr", "wdp", "hdp",
];

pub const FORMAT: Format = Format { name: "image", extensions: EXTENSIONS, folders: false, open };


/// Rendered page tiles kept for scrolling back through a multi-page TIFF.
const PAGE_CACHE_BYTES: usize = 4 * 1024 * 1024;

fn open(path: &Path, ctx: &OpenContext) -> Result<Box<dyn Document>, String> {
    let picture = super::picture_decoding::PictureFile::new(path, ctx.host.platform);
    // The header may pick another type's reader (a Photoshop file named .png): its switch holds.
    if let Some(shown) = super::switched(picture.reader().type_name(), path, ctx) {
        return shown;
    }
    open_picture(path, picture.open(ctx)?)
}

/// The document for picture file `path` opened as `src`: a stack of pages for a multi-page
/// TIFF, else the picture fitted to the window (its File card if it later fails to decode).
pub fn open_picture(path: &Path, src: Box<dyn Source>) -> Result<Box<dyn Document>, String> {
    if src.pages() > 1 {
        return Ok(pages_document(src));
    }
    let mut doc = ImageDoc::new(src, surround_bg);
    doc.path = Some(path.to_path_buf());
    Ok(Box::new(doc))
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

    /// [`render_page`](Self::render_page) for a page's thumbnail, drawn between the view's
    /// own tiles: a source that keeps a scaled page for the next tile must not lose the view's
    /// here, and may trade quality for speed.
    fn render_thumbnail(&mut self, index: usize, full: Size, src: Rect, bg: Color) -> Result<Bitmap, String> {
        self.render_page(index, full, src, bg)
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
    // WIC decodes a whole TIFF page (often one compressed strip) to make any part of it.
    const COSTLY_THUMBNAILS: bool = true;

    fn draw_page(&mut self, f: &mut Frame, placed: &PlacedPage, _scale: f64, window: Size, _m: &dyn Measure) {
        f.fill(placed.rect, Color::WHITE);
        let full = Size { width: placed.rect.w, height: placed.rect.h };
        let ImagePages { src, cache } = self;
        page_stack::draw_tiled(f, cache, placed, window, |tile| {
            match placed.role {
                Role::View => src.render_page(placed.index, full, tile, Color::WHITE),
                Role::Thumbnail => src.render_thumbnail(placed.index, full, tile, Color::WHITE),
            }
            .ok()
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
        let placed = PlacedPage { index: 0, rect, role: Role::View };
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

/// A WMF or EMF picture's size in 96-dpi pixels, from its header. A bare WMF doesn't say,
/// so it is taken as 640 x 480.
pub fn metafile_size(bytes: &[u8]) -> Option<Size> {
    let u16_at = |i: usize| Some(u16::from_le_bytes(bytes.get(i..i + 2)?.try_into().ok()?));
    let i16_at = |i: usize| u16_at(i).map(|v| v as i16 as i32);
    let i32_at = |i: usize| Some(i32::from_le_bytes(bytes.get(i..i + 4)?.try_into().ok()?));
    Some(match metafile_kind(bytes)? {
        Metafile::Emf => {
            // rclFrame, in hundredths of a millimetre.
            let (l, t, r, b) = (i32_at(24)?, i32_at(28)?, i32_at(32)?, i32_at(36)?);
            let px = |v: i64| ((v as f64 / 2540.0 * 96.0).round().abs() as i32).clamp(1, 1 << 20);
            Size { width: px(r as i64 - l as i64), height: px(b as i64 - t as i64) }
        }
        Metafile::Wmf { placeable: true } => {
            // Aldus header: bounding box in units of `inch` per inch.
            let (l, t, r, b, inch) = (i16_at(6)?, i16_at(8)?, i16_at(10)?, i16_at(12)?, u16_at(14)?.max(1) as f64);
            let px = |v: i32| ((v as f64 / inch * 96.0).round().abs() as i32).max(1);
            Size { width: px(r - l), height: px(b - t) }
        }
        Metafile::Wmf { placeable: false } => Size { width: 640, height: 480 },
    })
}

/// Longest side a drawing (SVG, WMF, EMF) is shown at before zooming, when it says it is
/// smaller: drawings are sharp at any size, so a 24-pixel icon fills the window.
pub const VECTOR_SIDE: i32 = 2048;

/// The size a drawing of `natural` size is offered at: scaled up, keeping its shape, until
/// its longer side is [`VECTOR_SIDE`]; never scaled down.
pub fn vector_size(natural: Size) -> Size {
    let (w, h) = (natural.width.max(1) as f64, natural.height.max(1) as f64);
    let scale = (VECTOR_SIDE as f64 / w.max(h)).max(1.0);
    Size { width: ((w * scale).round() as i32).max(1), height: ((h * scale).round() as i32).max(1) }
}

/// A WMF or EMF file, drawn by Windows (GDI+) at whatever size is shown. The file is mapped
/// for each drawing rather than kept in memory (up to `picture_decoding::METAFILE_BYTES`) for
/// the preview's life.
pub struct MetafileSource {
    path: std::path::PathBuf,
    size: Size,
    platform: &'static Platform,
}

impl MetafileSource {
    pub fn open(path: &Path, platform: &'static Platform) -> Result<Self, String> {
        super::picture_decoding::checked_len(path, super::picture_decoding::METAFILE_BYTES, "This drawing is too large to preview")?;
        let natural = super::with_file_bytes(path, metafile_size).map_err(|e| e.to_string())?;
        let natural = natural.ok_or("This is not a WMF or EMF drawing")?;
        Ok(MetafileSource { size: vector_size(natural), path: path.to_path_buf(), platform })
    }
}

impl Source for MetafileSource {
    fn size(&self) -> Size {
        self.size
    }

    fn decode(&mut self, max: Size, bg: Color) -> Result<Bitmap, String> {
        let full = fit_within(self.size, max);
        self.render_page(0, full, Rect::new(0, 0, full.width, full.height), bg)
    }

    fn render_page(&mut self, _index: usize, full: Size, src: Rect, bg: Color) -> Result<Bitmap, String> {
        let draw = |bytes: &[u8]| (self.platform.draw_metafile)(bytes, full, src);
        let b = super::with_file_bytes(&self.path, draw).map_err(|e| e.to_string())??;
        Ok(composite(b.width, b.height, b.bgrx, bg))
    }
}

/// WMF or EMF `bytes` (a picture inside a document) drawn to fill `max`, keeping its shape:
/// sharp at any size, so it is enlarged as well as shrunk. See-through where it draws
/// nothing, so a slide's background shows under it. Drawn by `platform`.
pub fn draw_metafile(bytes: &[u8], max: Size, platform: &Platform) -> Result<Bitmap, String> {
    let natural = metafile_size(bytes).ok_or("This picture is a damaged WMF or EMF")?;
    let big = Size { width: natural.width.max(1) * 64, height: natural.height.max(1) * 64 };
    let full = within_drawing_budget(fit_within(big, max));
    let (w, h) = (full.width.max(1), full.height.max(1));
    (platform.draw_metafile)(bytes, Size { width: w, height: h }, Rect::new(0, 0, w, h))
}

/// Most pixels a drawing (WMF or EMF) is drawn into at once: 64 MP, 256 MB. A picture in a
/// document asks for its box's size, which a damaged or hostile file can make huge.
pub const MAX_DRAWING_PIXELS: u64 = 64 * 1024 * 1024;

/// Bytes of a `w` x `h` BGRA drawing, or None when either side isn't positive or it is over
/// [`MAX_DRAWING_PIXELS`]. Worked out in 64 bits, so no size can wrap.
pub fn drawing_bytes(w: i32, h: i32) -> Option<usize> {
    let (w, h) = (u64::try_from(w).ok().filter(|&w| w > 0)?, u64::try_from(h).ok().filter(|&h| h > 0)?);
    let px = w.checked_mul(h).filter(|&px| px <= MAX_DRAWING_PIXELS)?;
    usize::try_from(px * 4).ok()
}

/// `size` shrunk, keeping its shape, until it holds at most [`MAX_DRAWING_PIXELS`]: a box
/// bigger than that gets a smaller drawing, stretched to fit.
pub fn within_drawing_budget(size: Size) -> Size {
    let (w, h) = (size.width.max(1) as f64, size.height.max(1) as f64);
    let scale = (MAX_DRAWING_PIXELS as f64 / (w * h)).sqrt().min(1.0);
    let px = |v: f64| ((v * scale).floor() as i32).max(1);
    Size { width: px(w), height: px(h) }
}

/// The size to decode an image of `native` size to so it fits inside `max`: same aspect ratio,
/// never larger than the image itself, at least 1x1.
pub fn fit_within(native: Size, max: Size) -> Size {
    let (w, h) = (native.width.max(1) as f64, native.height.max(1) as f64);
    let scale = (max.width as f64 / w).min(max.height as f64 / h).min(1.0);
    let px = |v: f64| ((v * scale).round() as i32).max(1);
    Size { width: px(w), height: px(h) }
}

/// The size a stand-in picture of `stand_in` size (an embedded thumbnail) is enlarged to so it
/// fills the `shown` box the real picture would have filled, keeping its own aspect ratio:
/// a thumbnail shaped differently from its photo is never stretched, only fitted inside.
pub fn stand_in_size(stand_in: Size, shown: Size) -> Size {
    let (w, h) = (stand_in.width.max(1) as f64, stand_in.height.max(1) as f64);
    let scale = (shown.width.max(1) as f64 / w).min(shown.height.max(1) as f64 / h);
    let px = |v: f64| ((v * scale).round() as i32).max(1);
    Size { width: px(w), height: px(h) }
}

/// An opaque picture blown up to `to` (bilinear), for a small stand-in picture shown at the
/// size the real one would have been. Smaller or equal sizes are returned as they are.
pub fn enlarge(src: Bitmap, to: Size) -> Bitmap {
    let (sw, sh) = (src.width.max(1) as usize, src.height.max(1) as usize);
    let (dw, dh) = (to.width.max(1) as usize, to.height.max(1) as usize);
    if dw <= sw || dh <= sh || src.bgrx.len() < sw * sh * 4 {
        return src;
    }
    // Source position of an output pixel's centre, in 1/256ths, clamped to the edge pixels.
    let map = |d: usize, dn: usize, sn: usize| -> (usize, usize, u32) {
        let x = ((2 * d + 1) * sn * 256 / (2 * dn)).saturating_sub(128).min((sn - 1) * 256);
        (x / 256, (x / 256 + 1).min(sn - 1), (x % 256) as u32)
    };
    let cols: Vec<_> = (0..dw).map(|x| map(x, dw, sw)).collect();
    let mut out = Vec::with_capacity(dw * dh * 4);
    for y in 0..dh {
        let (y0, y1, fy) = map(y, dh, sh);
        let (r0, r1) = (&src.bgrx[y0 * sw * 4..][..sw * 4], &src.bgrx[y1 * sw * 4..][..sw * 4]);
        for &(x0, x1, fx) in &cols {
            for c in 0..4 {
                let top = r0[x0 * 4 + c] as u32 * (256 - fx) + r0[x1 * 4 + c] as u32 * fx;
                let bottom = r1[x0 * 4 + c] as u32 * (256 - fx) + r1[x1 * 4 + c] as u32 * fx;
                out.push(((top * (256 - fy) + bottom * fy + 32768) >> 16) as u8);
            }
        }
    }
    Bitmap { alpha: src.alpha, width: dw as i32, height: dh as i32, bgrx: out }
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

    /// Where stored pixel (`sx`, `sy`) of an image stored `w` x `h` lands upright: the inverse
    /// of [`stored_point`](Self::stored_point).
    fn display_point(&self, sx: i32, sy: i32, w: i32, h: i32) -> (i32, i32) {
        match self.0 {
            2 => (w - 1 - sx, sy),
            3 => (w - 1 - sx, h - 1 - sy),
            4 => (sx, h - 1 - sy),
            5 => (sy, sx),
            6 => (h - 1 - sy, sx),
            7 => (h - 1 - sy, w - 1 - sx),
            8 => (sy, w - 1 - sx),
            _ => (sx, sy),
        }
    }

    /// Writes stored rows `y0..` (`rows`, 4 bytes a pixel, `w` wide) of an image stored `w` x
    /// `h` into `upright`, the whole image turned the right way up. A decoder can then hand
    /// over the stored image a band at a time, so it and its upright copy are never both held
    /// in full.
    pub fn place_rows(&self, rows: &[u8], y0: i32, w: i32, h: i32, upright: &mut [u8]) {
        let out_w = self.displayed(Size { width: w, height: h }).width;
        for (r, row) in rows.chunks_exact((w * 4) as usize).enumerate() {
            let sy = y0 + r as i32;
            for (sx, px) in row.chunks_exact(4).enumerate() {
                let (dx, dy) = self.display_point(sx as i32, sy, w, h);
                let i = ((dy * out_w + dx) * 4) as usize;
                upright[i..i + 4].copy_from_slice(px);
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn grey(w: i32, h: i32, f: impl Fn(i32, i32) -> u8 + Copy) -> Bitmap {
        let bgrx = (0..h).flat_map(|y| (0..w).flat_map(move |x| [f(x, y); 4])).collect::<Vec<_>>();
        Bitmap { alpha: false, width: w, height: h, bgrx }
    }

    #[test]
    fn enlarge_keeps_flat_colour_and_blends_edges() {
        let big = enlarge(grey(4, 3, |_, _| 77), Size { width: 40, height: 30 });
        assert_eq!((big.width, big.height), (40, 30));
        assert!(big.bgrx.iter().all(|&v| v == 77));
        // Black left half, white right half: the far edges keep their colour, the middle blends.
        let big = enlarge(grey(2, 1, |x, _| if x == 0 { 0 } else { 255 }), Size { width: 8, height: 4 });
        let row: Vec<u8> = big.bgrx.chunks(4).take(8).map(|p| p[0]).collect();
        assert_eq!((row[0], row[7]), (0, 255));
        assert!(row.windows(2).all(|w| w[0] <= w[1]), "{row:?}");
    }

    #[test]
    fn a_stand_in_fills_the_box_without_stretching() {
        let s = |width, height| Size { width, height };
        // Same shape as the photo: fills its box exactly.
        assert_eq!(stand_in_size(s(320, 240), s(1600, 1200)), s(1600, 1200));
        // A 4:3 thumbnail of a 16:9 photo: as wide as it can be, keeping 4:3.
        assert_eq!(stand_in_size(s(320, 240), s(1600, 900)), s(1200, 900));
        // An unturned landscape thumbnail of a portrait photo: fitted, not squeezed.
        assert_eq!(stand_in_size(s(320, 240), s(900, 1200)), s(900, 675));
    }

    #[test]
    fn enlarge_leaves_smaller_targets_alone() {
        let b = enlarge(grey(4, 3, |x, y| (x + y) as u8), Size { width: 2, height: 2 });
        assert_eq!((b.width, b.height), (4, 3));
    }
}
