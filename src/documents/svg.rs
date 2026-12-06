//! SVG drawings, drawn as pictures by resvg (in software, no GPU) at whatever size is shown.
//!
//! The drawing is parsed once when it opens; each size or zoomed-in tile is drawn from that.
//! Windows' fonts are loaded only for a drawing with text in it. Pictures embedded in a
//! drawing (PNG, JPEG, GIF, WebP: Canva and Figma exports are mostly one) are decoded by
//! resvg itself. With the `svg` setting off, an .svg file shows
//! as XML text, as it did before qlite drew them.

use std::{path::Path, sync::Arc};

use resvg::{tiny_skia, usvg};

use super::{
    image::{composite, fit_within, vector_size, Source},
    Bitmap, Color, Document, Format, OpenContext, Rect, Size,
};

pub const EXTENSIONS: &[&str] = &["svg"];

pub const FORMAT: Format = Format { name: "svg", extensions: EXTENSIONS, folders: false, open };

/// Largest drawing read: real ones are rarely over a few MB.
const MAX_BYTES: u64 = 32 * 1024 * 1024;

fn open(path: &Path, ctx: &OpenContext) -> Result<Box<dyn Document>, String> {
    if !ctx.svg {
        return super::text::open_text(path, ctx).map(|d| Box::new(d) as Box<dyn Document>);
    }
    super::image::open_picture(path, Box::new(Svg::open(path)?))
}

/// An SVG drawing, parsed and ready to draw at any size.
pub struct Svg {
    tree: usvg::Tree,
    size: Size,
}

impl Svg {
    pub fn open(path: &Path) -> Result<Self, String> {
        if std::fs::metadata(path).map_err(|e| e.to_string())?.len() > MAX_BYTES {
            return Err("This drawing is too large to preview".to_string());
        }
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        let dir = path.parent().map(Path::to_path_buf);
        Self::from_bytes(&bytes, dir)
    }

    /// Parses a drawing; `dir` is where pictures it links by relative path are looked for.
    pub fn from_bytes(bytes: &[u8], dir: Option<std::path::PathBuf>) -> Result<Self, String> {
        let mut opt = usvg::Options { resources_dir: dir, ..usvg::Options::default() };
        // Text needs fonts; scanning Windows' font folder costs time, so only when there is text.
        if memchr::memmem::find(bytes, b"<text").is_some() {
            let mut db = usvg::fontdb::Database::new();
            db.load_system_fonts();
            db.set_sans_serif_family("Segoe UI");
            opt.font_family = "Segoe UI".to_string();
            opt.fontdb = Arc::new(db);
        }
        let tree = usvg::Tree::from_data(bytes, &opt).map_err(|e| format!("This SVG drawing can't be read: {e}"))?;
        let s = tree.size();
        let natural = Size { width: (s.width().round() as i32).max(1), height: (s.height().round() as i32).max(1) };
        Ok(Svg { tree, size: vector_size(natural) })
    }
}

impl Source for Svg {
    fn size(&self) -> Size {
        self.size
    }

    fn decode(&mut self, max: Size, bg: Color) -> Result<Bitmap, String> {
        let full = fit_within(self.size, max);
        self.render_page(0, full, Rect::new(0, 0, full.width, full.height), bg)
    }

    fn render_page(&mut self, _index: usize, full: Size, src: Rect, bg: Color) -> Result<Bitmap, String> {
        let (w, h) = (src.w.max(1), src.h.max(1));
        let mut pixmap = tiny_skia::Pixmap::new(w as u32, h as u32).ok_or("This drawing is too large to show")?;
        let s = self.tree.size();
        let (sx, sy) = (full.width as f32 / s.width(), full.height as f32 / s.height());
        let t = tiny_skia::Transform::from_row(sx, 0.0, 0.0, sy, -src.x as f32, -src.y as f32);
        resvg::render(&self.tree, t, &mut pixmap.as_mut());
        // Premultiplied RGBA to premultiplied BGRA, in place.
        let mut px = pixmap.take();
        for p in px.chunks_exact_mut(4) {
            p.swap(0, 2);
        }
        Ok(composite(w, h, px, bg))
    }
}
