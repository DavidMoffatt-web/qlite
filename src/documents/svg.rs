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
    linked::{Check, Trusted},
    Bitmap, Color, Document, Format, OpenContext, Rect, Size,
};

pub const EXTENSIONS: &[&str] = &["svg"];

pub const FORMAT: Format = Format { name: "svg", extensions: EXTENSIONS, folders: false, open };

fn open(path: &Path, ctx: &OpenContext) -> Result<Box<dyn Document>, String> {
    super::link_strip::open(path, ctx, |path, _ctx, links| super::image::open_picture(path, Box::new(Svg::open(path, Some(&links))?)))
}

/// An SVG drawing, parsed and ready to draw at any size.
pub struct Svg {
    tree: usvg::Tree,
    size: Size,
}

impl Svg {
    /// The drawing in `path`, its picture links judged by `links` (by the plain rule, with no
    /// server trusted, when `None`).
    pub fn open(path: &Path, links: Option<&Check>) -> Result<Self, String> {
        super::picture_decoding::checked_len(path, super::picture_decoding::SVG_BYTES, "This drawing is too large to preview")?;
        let own;
        let links = match links {
            Some(l) => l,
            None => {
                own = Check::for_file(path, Trusted::default());
                &own
            }
        };
        super::with_file_bytes(path, |bytes| Self::from_bytes(bytes, Some(links))).map_err(|e| e.to_string())?
    }

    /// Parses a drawing. `links` judges the pictures it links by path; with `None` (a drawing
    /// inside another file) no path is opened.
    pub fn from_bytes(bytes: &[u8], links: Option<&Check>) -> Result<Self, String> {
        let mut opt = usvg::Options { image_href_resolver: pictures(links), ..usvg::Options::default() };
        // Text needs fonts; scanning Windows' font folder costs time, so only when there is text.
        if memchr::memmem::find(bytes, b"<text").is_some() {
            let mut db = usvg::fontdb::Database::new();
            db.load_system_fonts();
            db.set_sans_serif_family("Segoe UI");
            opt.font_family = "Segoe UI".to_string();
            opt.fontdb = Arc::new(db);
        }
        if !noise_is_sound(bytes) {
            return Err("This SVG drawing is damaged".to_string());
        }
        let tree = usvg::Tree::from_data(bytes, &opt).map_err(|e| format!("This SVG drawing can't be read: {e}"))?;
        let s = tree.size();
        let natural = Size { width: (s.width().round() as i32).max(1), height: (s.height().round() as i32).max(1) };
        Ok(Svg { tree, size: vector_size(natural) })
    }
}

/// Whether every noise filter in a drawing has a frequency that is a number. usvg 0.50 panics on
/// one too big to be ("1E+309"), which would end the Viewer.
fn noise_is_sound(bytes: &[u8]) -> bool {
    // Read once more, and only where there is one: hardly any drawing has.
    if memchr::memmem::find(bytes, b"baseFrequency").is_none() {
        return true;
    }
    let Ok(text) = std::str::from_utf8(bytes) else { return true };
    let options = usvg::roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() };
    let Ok(xml) = usvg::roxmltree::Document::parse_with_options(text, options) else { return true };
    let sound = |v: &str| v.split([' ', ',', '\t', '\r', '\n']).filter(|n| !n.is_empty()).all(|n| n.parse::<f32>().is_ok_and(f32::is_finite));
    xml.descendants().filter_map(|n| n.attribute("baseFrequency")).all(sound)
}

/// How an `<image>` link is loaded: `data:` pictures as usvg does; a path only if `links`
/// allows it ([`super::linked`]), and then by its full path. usvg's own loader would open any
/// absolute path, `\\server\share` too, and Windows would sign in to that server with this
/// user's credentials.
fn pictures(links: Option<&Check>) -> usvg::ImageHrefResolver<'_> {
    let decode = usvg::ImageHrefResolver::default_data_resolver();
    let data_url = usvg::ImageHrefResolver::default_data_resolver();
    usvg::ImageHrefResolver {
        resolve_data: Box::new(move |mime, data, opt| {
            if noise_is_sound(&data) { data_url(mime, data, opt) } else { None }
        }),
        resolve_string: Box::new(move |href, opt| {
            let links = links?;
            let path = links.file(href)?;
            // Read here (through the check, so a Viewer in an AppContainer gets it from the
            // Helper), then decoded as usvg would: "text/plain" makes it look at the bytes.
            let bytes = links.read_picture(&path, u64::MAX)?;
            if noise_is_sound(&bytes) { decode("text/plain", Arc::new(bytes), opt) } else { None }
        }),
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
        if super::svg_work::too_much(self.tree.root(), t, w as f32, h as f32) {
            return Err("This drawing's effects would take too long to draw".to_string());
        }
        resvg::render(&self.tree, t, &mut pixmap.as_mut());
        // Premultiplied RGBA to premultiplied BGRA, in place.
        let mut px = pixmap.take();
        for p in px.chunks_exact_mut(4) {
            p.swap(0, 2);
        }
        Ok(composite(w, h, px, bg))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn images(tree: &usvg::Tree) -> usize {
        fn count(g: &usvg::Group) -> usize {
            g.children()
                .iter()
                .map(|n| match n {
                    usvg::Node::Image(_) => 1,
                    usvg::Node::Group(g) => count(g),
                    _ => 0,
                })
                .sum()
        }
        count(tree.root())
    }

    fn shown(href: &str, dir: Option<PathBuf>) -> usize {
        let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><image href="{href}" width="10" height="10"/></svg>"#);
        let links = dir.map(|d| Check::new(&d, Trusted::default()));
        images(&Svg::from_bytes(svg.as_bytes(), links.as_ref()).unwrap().tree)
    }

    #[test]
    fn only_relative_pictures_are_opened() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
        let pic = assets.join("screenshots").join("hero-light.webp");
        assert!(pic.is_file());
        let here = || Some(assets.clone());

        assert_eq!(shown("screenshots/hero-light.webp", here()), 1, "a picture beside the drawing is shown");
        assert_eq!(shown("screenshots%2Fhero-light.webp", here()), 1);
        // The same file named by an absolute path is never opened: on Windows that path could
        // be `\\server\share\pic.png`, and opening it signs in to the server.
        // An absolute path to a file on this computer is a drive path on Windows (loaded) and
        // means nothing elsewhere; a server is skipped.
        assert_eq!(shown(&format!("file://{}", pic.to_string_lossy()), here()), 0);
        assert_eq!(shown(r"\\server\share\pic.png", here()), 0);
        // A drawing inside another file has no folder, so it opens no path at all.
        assert_eq!(shown("screenshots/hero-light.webp", None), 0);
        assert_eq!(shown(&pic.to_string_lossy(), None), 0);
    }

    #[test]
    fn data_pictures_still_load() {
        // A 1x1 GIF.
        let gif = "R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7";
        assert_eq!(shown(&format!("data:image/gif;base64,{gif}"), None), 1);
    }
}
