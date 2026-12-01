//! PDF via pdfium (Windows-only): memory-mapped, pages scrolled continuously and fitted to
//! the window width, Ctrl+wheel zoom. The paged document, the tile loop and the tile cache
//! live in the platform-free [`page_stack`](super::page_stack); this module only asks
//! pdfium to render the tiles that are missing.

use std::{
    fs::File,
    io::Cursor,
    path::{Path, PathBuf},
    cell::OnceCell,
};

use pdfium_render::prelude::{PdfDocument, Pdfium, PdfiumLibraryBindings, FPDF_PAGE, FS_MATRIX, FS_RECTF};

use super::{
    page_stack::{self, PageSource, PageStack, PagedDocument, PlacedPage, TileCache},
    Bitmap, Color, Document, Format, Frame, Measure, OpenContext, Rect, Size, TextStyle,
};

pub const EXTENSIONS: &[&str] = &["pdf"];

pub const FORMAT: Format = Format { name: "pdf", extensions: EXTENSIONS, folders: false, open };

const BG: Color = Color::hex(0x303030);

/// Rendered tiles kept for scrolling back. Tiles on screen are kept even over this, and a
/// screen's worth is bounded by the tile size (see `page_stack::TILE_MAX_PIXELS`).
const CACHE_BYTES: usize = 4 * 1024 * 1024;

/// pdfium render flag: draw annotations (not form widgets).
const FPDF_ANNOT: i32 = 0x01;

pub struct PdfPages {
    pdfium: &'static Pdfium,
    doc: PdfDocument<'static>,
    cache: TileCache,
    /// The words of the last few pages whose text was asked for (selecting or copying), by
    /// page. Empty until the user selects.
    words: Vec<(usize, Vec<Word>)>,
}

/// Pages whose words are kept: a screen or two of them while a selection is painted.
const WORD_PAGES: usize = 6;

/// A run of non-space characters on one line, its box in page points (origin bottom-left).
struct Word {
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    text: String,
}

/// The words of a loaded page, from pdfium's text layer. A scanned page has none.
fn page_words(b: &dyn PdfiumLibraryBindings, page: FPDF_PAGE) -> Vec<Word> {
    let tp = b.FPDFText_LoadPage(page);
    if tp.is_null() {
        return Vec::new();
    }
    let mut words: Vec<Word> = Vec::new();
    let mut cur: Option<Word> = None;
    let n = b.FPDFText_CountChars(tp).max(0);
    for i in 0..n {
        let u = b.FPDFText_GetUnicode(tp, i);
        let c = char::from_u32(u).unwrap_or('\u{FFFD}');
        let mut r = FS_RECTF { left: 0.0, top: 0.0, right: 0.0, bottom: 0.0 };
        let boxed = b.FPDFText_GetLooseCharBox(tp, i, &mut r) != 0 && r.top > r.bottom;
        if c.is_whitespace() || c.is_control() || !boxed {
            words.extend(cur.take());
            continue;
        }
        let h = r.top - r.bottom;
        if let Some(w) = cur.as_mut() {
            let mid = (r.top + r.bottom) / 2.0;
            let same_line = mid < w.top && mid > w.bottom;
            // Letters placed apart with no space between them are still separate words.
            let touching = r.left >= w.right - h * 0.5 && r.left <= w.right + h * 0.3;
            if same_line && touching {
                w.right = w.right.max(r.right);
                w.top = w.top.max(r.top);
                w.bottom = w.bottom.min(r.bottom);
                w.text.push(c);
                continue;
            }
            words.extend(cur.take());
        }
        cur = Some(Word { left: r.left, top: r.top, right: r.right, bottom: r.bottom, text: c.to_string() });
    }
    words.extend(cur);
    b.FPDFText_ClosePage(tp);
    words
}

fn exe_dir() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_default()
}

// pdfium, bound on the first PDF and kept for the Viewer's life: a Preview swaps between
// files in place, and binding again for each would load the library again. Documents are
// opened on the Viewer's UI thread only, and the bindings are not `Sync`, hence per thread.
thread_local! {
    static PDFIUM: OnceCell<&'static Pdfium> = const { OnceCell::new() };
}

fn pdfium(ctx: &OpenContext) -> Result<&'static Pdfium, String> {
    if let Some(p) = PDFIUM.with(|c| c.get().copied()) {
        return Ok(p);
    }
    let lib = match &ctx.pdfium {
        Some(p) => p.clone(),
        None => exe_dir().join(Pdfium::pdfium_platform_library_name()),
    };
    let bindings = Pdfium::bind_to_library(&lib).map_err(|e| format!("Could not load {}: {e}", lib.display()))?;
    // Leaked once: it lives as long as the Viewer.
    let p: &'static Pdfium = Box::leak(Box::new(Pdfium::new(bindings)));
    PDFIUM.with(|c| c.set(p).ok());
    Ok(p)
}

fn open(path: &Path, ctx: &OpenContext) -> Result<Box<dyn Document>, String> {
    let pdfium = pdfium(ctx)?;
    // Memory-map instead of copying the whole file into a Vec/MemoryStream. The document owns
    // the map (through the reader), so swapping to another file unmaps and unlocks this one.
    let file = File::open(path).map_err(|e| e.to_string())?;
    let map = crate::documents::map_file(&file, ctx).map_err(|e| e.to_string())?;
    let doc = pdfium.load_pdf_from_reader(Cursor::new(map), None).map_err(|e| format!("PDF error: {e}"))?;
    // Page sizes come from the page tree without loading or parsing any page.
    let sizes = doc.pages().page_sizes().map_err(|e| format!("PDF error: {e}"))?;
    let stack = PageStack::new(sizes.iter().map(|r| (r.width().value, r.height().value)));
    Ok(Box::new(PagedDocument::new(stack, PdfPages { pdfium, doc, cache: TileCache::new(CACHE_BYTES), words: Vec::new() })))
}

/// Renders `src` (in page pixels at `scale` pixels per point) of a loaded page.
fn render_tile(b: &dyn PdfiumLibraryBindings, page: FPDF_PAGE, scale: f64, src: Rect) -> Option<Bitmap> {
    let bmp = b.FPDFBitmap_Create(src.w, src.h, 0);
    if bmp.is_null() {
        return None;
    }
    let _ = b.FPDFBitmap_FillRect(bmp, 0, 0, src.w, src.h, 0xFFFF_FFFF);
    // pdfium first maps the page to 1 px per point, top-left origin; this scales and
    // shifts it so the tile's corner lands on the bitmap's.
    let s = scale as f32;
    let matrix = FS_MATRIX { a: s, b: 0.0, c: 0.0, d: s, e: -src.x as f32, f: -src.y as f32 };
    let clip = FS_RECTF { left: 0.0, top: 0.0, right: src.w as f32, bottom: src.h as f32 };
    b.FPDF_RenderPageBitmapWithMatrix(bmp, page, &matrix, &clip, FPDF_ANNOT);

    // FPDFBitmap_Create without alpha is BGRx, which is what GDI wants.
    let stride = b.FPDFBitmap_GetStride(bmp) as usize;
    let row = src.w as usize * 4;
    let buf = b.FPDFBitmap_GetBuffer(bmp) as *const u8;
    let mut bgrx = Vec::with_capacity(row * src.h as usize);
    if !buf.is_null() {
        for y in 0..src.h as usize {
            bgrx.extend_from_slice(unsafe { std::slice::from_raw_parts(buf.add(y * stride), row) });
        }
    }
    b.FPDFBitmap_Destroy(bmp);
    (bgrx.len() == row * src.h as usize).then_some(Bitmap { width: src.w, height: src.h, bgrx })
}

impl PageSource for PdfPages {
    const KIND: &'static str = "pdf";
    const VIEW_KEY: &'static str = "pdf";
    const BG: Color = BG;

    fn draw_page(&mut self, f: &mut Frame, placed: &PlacedPage, scale: f64, window: Size, _m: &dyn Measure) {
        // White under the page, so a tile that fails or is still missing shows as paper.
        f.fill(placed.rect, Color::WHITE);
        let PdfPages { pdfium, doc, cache, .. } = self;
        let b = pdfium.bindings();
        let mut page = None;
        page_stack::draw_tiled(f, cache, placed, window, |src| {
            // Load (parse) the page once per paint, only if a tile is missing.
            if page.is_none() {
                page = doc.pages().get(placed.index as u16).ok();
            }
            page.as_ref().and_then(|p| render_tile(b, b.get_handle_from_page(p), scale, src))
        });
    }

    fn end_frame(&mut self) {
        self.cache.end_frame();
    }

    fn draw_text(&mut self, f: &mut Frame, placed: &PlacedPage, scale: f64, _m: &dyn Measure) {
        let i = placed.index;
        if !self.words.iter().any(|(p, _)| *p == i) {
            let b = self.pdfium.bindings();
            let words = match self.doc.pages().get(i as u16) {
                Ok(page) => page_words(b, b.get_handle_from_page(&page)),
                Err(_) => Vec::new(),
            };
            if self.words.len() >= WORD_PAGES {
                self.words.remove(0);
            }
            self.words.push((i, words));
        }
        let Some((_, words)) = self.words.iter().find(|(p, _)| *p == i) else { return };
        let r = placed.rect;
        let page_h = r.h as f64 / scale;
        let x = |v: f32| r.x + (v as f64 * scale).round() as i32;
        let y = |v: f32| r.y + ((page_h - v as f64) * scale).round() as i32;
        for w in words {
            let (x0, y0, x1, y1) = (x(w.left), y(w.top), x(w.right), y(w.bottom));
            let style = TextStyle { size: (y1 - y0).max(1), hidden: true, ..TextStyle::default() };
            f.text(Rect::new(x0, y0, (x1 - x0).max(1), (y1 - y0).max(1)), w.text.clone(), style);
        }
    }
}
