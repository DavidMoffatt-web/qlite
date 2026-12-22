//! Image documents, tested through the document layer with a stand-in decoder: fit-to-window
//! sizing, EXIF orientation and alpha. The WIC decoder itself is Windows-only (seam 2).

mod support;

use qlite::documents::{
    self, image, image::Orientation, Bitmap, Color, FixedMeasure, Frame, Item, OpenContext, Rect, Size, Viewport,
};
use qlite::{documents::thumb_pacing::Repaint, preview::Preview};
use std::{
    cell::{Cell, RefCell},
    path::Path,
    rc::Rc,
    time::{Duration, Instant},
};

#[test]
fn listed_image_types_get_a_preview() {
    for name in ["a.png", "B.JPG", "c.jpeg", "d.gif", "e.bmp", "f.tif", "g.tiff", "h.webp", "i.heic", "j.heif"] {
        assert!(documents::handles(Path::new(name)), "{name}");
    }
    assert_eq!(documents::format_for(Path::new("x.png")).unwrap().name, "image");
}

fn sz(width: i32, height: i32) -> Size {
    Size { width, height }
}

#[test]
fn large_images_decode_no_bigger_than_the_window_keeping_aspect() {
    // A 50-megapixel camera JPG in a 1200x800 window decodes to window size, not 200 MB.
    assert_eq!(image::fit_within(sz(8660, 5773), sz(1200, 800)), sz(1200, 800));
    assert_eq!(image::fit_within(sz(8000, 6000), sz(1200, 800)), sz(1067, 800));
    assert_eq!(image::fit_within(sz(3000, 4000), sz(1200, 800)), sz(600, 800));
}

#[test]
fn small_images_are_never_enlarged() {
    assert_eq!(image::fit_within(sz(300, 200), sz(1200, 800)), sz(300, 200));
}

#[test]
fn extreme_aspect_ratios_keep_at_least_one_pixel() {
    assert_eq!(image::fit_within(sz(10_000, 1), sz(100, 100)), sz(100, 1));
    assert_eq!(image::fit_within(sz(500, 500), sz(0, 0)), sz(1, 1));
}

/// A bitmap whose pixels are labelled by their blue byte, row by row.
fn labelled(width: i32, height: i32, labels: &[u8]) -> Bitmap {
    Bitmap { alpha: false, width, height, bgrx: labels.iter().flat_map(|&l| [l, 0, 0, 0]).collect() }
}

fn labels(b: &Bitmap) -> Vec<u8> {
    b.bgrx.chunks(4).map(|p| p[0]).collect()
}

#[test]
fn exif_orientation_turns_stored_pixels_the_right_way_up() {
    // Stored 2x2:  A B / C D. Expected display per the EXIF spec's eight orientations.
    let (a, b, c, d) = (1, 2, 3, 4);
    let cases: [(u16, [u8; 4]); 8] = [
        (1, [a, b, c, d]),
        (2, [b, a, d, c]),
        (3, [d, c, b, a]),
        (4, [c, d, a, b]),
        (5, [a, c, b, d]),
        (6, [c, a, d, b]),
        (7, [d, b, c, a]),
        (8, [b, d, a, c]),
    ];
    let stored = labelled(2, 2, &[a, b, c, d]);
    for (exif, want) in cases {
        let shown = Orientation::from_exif(exif).apply(&stored);
        assert_eq!(labels(&shown), want, "orientation {exif}");
    }
}

#[test]
fn portrait_phone_photo_is_shown_upright() {
    // Phones store a portrait shot as landscape pixels tagged "rotate 90 clockwise" (6).
    let o = Orientation::from_exif(6);
    assert_eq!(o.displayed(sz(4000, 3000)), sz(3000, 4000));
    let shown = o.apply(&labelled(3, 1, &[1, 2, 3]));
    assert_eq!((shown.width, shown.height, labels(&shown)), (1, 3, vec![1, 2, 3]));
    assert_eq!(Orientation::from_exif(0).displayed(sz(4000, 3000)), sz(4000, 3000), "unknown = as stored");
}

/// Stand-in for WIC: an image of a given upright size; records each size it is asked to decode to.
struct FakeSource {
    size: Size,
    decodes: Rc<RefCell<Vec<Size>>>,
    fail: bool,
}

impl image::Source for FakeSource {
    fn size(&self) -> Size {
        self.size
    }
    fn decode(&mut self, max: Size, _bg: Color) -> Result<Bitmap, String> {
        self.decodes.borrow_mut().push(max);
        if self.fail {
            return Err("No codec for this image".into());
        }
        let s = image::fit_within(self.size, max);
        Ok(Bitmap { alpha: false, width: s.width, height: s.height, bgrx: vec![0; (s.width * s.height * 4) as usize] })
    }
}

fn fake(width: i32, height: i32) -> (Box<dyn documents::Document>, Rc<RefCell<Vec<Size>>>) {
    let decodes = Rc::new(RefCell::new(Vec::new()));
    let src = FakeSource { size: sz(width, height), decodes: decodes.clone(), fail: false };
    (image::document(Box::new(src)), decodes)
}

fn bitmap_rects(f: &Frame) -> Vec<Rect> {
    f.items
        .iter()
        .filter_map(|i| match i {
            Item::Bitmap { rect, .. } => Some(*rect),
            _ => None,
        })
        .collect()
}

#[test]
fn image_is_fitted_and_centred_in_the_window() {
    let (mut doc, decodes) = fake(4000, 3000);
    assert_eq!(doc.kind(), "image");
    let f = doc.view(&Viewport::new(1200, 800), &FixedMeasure);
    assert_eq!(bitmap_rects(&f), vec![Rect::new(66, 0, 1067, 800)]);
    assert_eq!(f.extent, sz(1200, 800), "nothing to scroll");
    assert_eq!(*decodes.borrow(), vec![sz(1200, 800)], "decoded once, straight to window size");
}

#[test]
fn small_image_is_shown_at_its_own_size() {
    let (mut doc, _) = fake(200, 100);
    let f = doc.view(&Viewport::new(1200, 800), &FixedMeasure);
    assert_eq!(bitmap_rects(&f), vec![Rect::new(500, 350, 200, 100)]);
}

#[test]
fn shrinking_the_window_reuses_the_decode_and_growing_it_decodes_again() {
    let (mut doc, decodes) = fake(4000, 3000);
    doc.view(&Viewport::new(1200, 800), &FixedMeasure);
    let f = doc.view(&Viewport::new(600, 400), &FixedMeasure);
    assert_eq!(bitmap_rects(&f), vec![Rect::new(33, 0, 533, 400)]);
    doc.view(&Viewport::new(1200, 800), &FixedMeasure);
    assert_eq!(decodes.borrow().len(), 1, "same or smaller: paint scales the cached pixels");
    let f = doc.view(&Viewport::new(1600, 1200), &FixedMeasure);
    assert_eq!(decodes.borrow().len(), 2, "bigger: decode again for sharp pixels");
    assert_eq!(bitmap_rects(&f), vec![Rect::new(0, 0, 1600, 1200)]);
}

#[test]
fn a_failed_decode_says_why() {
    let decodes = Rc::new(RefCell::new(Vec::new()));
    let src = FakeSource { size: sz(10, 10), decodes, fail: true };
    let mut doc = image::document(Box::new(src));
    let f = doc.view(&Viewport::new(400, 300), &FixedMeasure);
    assert!(bitmap_rects(&f).is_empty());
    assert!(f.texts().contains(&"No codec for this image"), "{:?}", f.texts());
}

#[test]
fn without_a_decoder_an_image_file_gets_a_file_card() {
    // On Linux there is no WIC; on Windows a file WIC cannot read lands here too.
    let dir = support::TempDir::new("image");
    let p = dir.join("broken.png");
    std::fs::write(&p, b"not really a png").unwrap();
    let mut doc = documents::open(&p, &OpenContext::default());
    assert_eq!(doc.kind(), "file-card");
    let t = doc.view(&Viewport::new(600, 400), &FixedMeasure).texts().join("\n");
    assert!(t.contains("broken.png"), "{t}");
}

#[test]
fn transparent_pixels_show_the_background() {
    // Premultiplied BGRA: opaque red, fully transparent, half-transparent white.
    let pbgra = vec![0, 0, 255, 255, 0, 0, 0, 0, 128, 128, 128, 128];
    let bg = Color::hex(0x204060);
    let b = image::composite(3, 1, pbgra, bg);
    assert_eq!((b.width, b.height), (3, 1));
    assert_eq!(&b.bgrx[0..3], &[0, 0, 255], "opaque pixel unchanged");
    assert_eq!(&b.bgrx[4..7], &[0x60, 0x40, 0x20], "transparent pixel = background");
    assert_eq!(&b.bgrx[8..11], &[128 + 0x30, 128 + 0x20, 128 + 0x10], "half = white over half background");
}

/// A multi-page image (a scanned TIFF) whose pages are `sizes`; records each tile rendered.
struct FakePages {
    sizes: Vec<Size>,
    rendered: Rc<RefCell<Vec<(usize, Rect)>>>,
}

impl image::Source for FakePages {
    fn size(&self) -> Size {
        self.sizes[0]
    }
    fn decode(&mut self, _max: Size, _bg: Color) -> Result<Bitmap, String> {
        unreachable!("a multi-page image renders pages")
    }
    fn pages(&self) -> usize {
        self.sizes.len()
    }
    fn page_size(&mut self, index: usize) -> Size {
        self.sizes[index]
    }
    fn render_page(&mut self, index: usize, _full: Size, src: Rect, _bg: Color) -> Result<Bitmap, String> {
        self.rendered.borrow_mut().push((index, src));
        Ok(Bitmap { alpha: false, width: src.w, height: src.h, bgrx: vec![0; (src.w * src.h * 4) as usize] })
    }
}

#[test]
fn a_multi_page_image_stacks_its_pages_and_renders_only_those_on_screen() {
    let rendered = Rc::new(RefCell::new(Vec::new()));
    let src = FakePages { sizes: vec![sz(1700, 2200); 40], rendered: rendered.clone() };
    let mut doc = image::pages_document(Box::new(src));
    assert_eq!(doc.kind(), "image-pages");
    let vp = Viewport::new(800, 600);
    let f = doc.view(&vp, &FixedMeasure);
    assert!(f.extent.height > 40 * 900, "all 40 pages are in the scroll extent: {:?}", f.extent);
    assert!(f.texts().contains(&"1 / 40"), "page label: {:?}", f.texts());
    let pages: Vec<usize> = rendered.borrow().iter().map(|(p, _)| *p).collect();
    assert!(!pages.is_empty() && pages.iter().all(|&p| p == 0), "only page 1 is on screen: {pages:?}");

    rendered.borrow_mut().clear();
    let end = vp.scrolled(0, i32::MAX).clamped(f.extent);
    let f = doc.view(&end, &FixedMeasure);
    assert!(f.texts().contains(&"40 / 40"), "{:?}", f.texts());
    assert!(rendered.borrow().iter().all(|(p, _)| *p >= 38), "{:?}", rendered.borrow());
}

/// A TIFF's pages, as WIC renders them: which calls were for the view and which for thumbnails.
/// Each takes 75 ms of `clock`.
struct RolePages {
    calls: Rc<RefCell<Vec<(&'static str, usize)>>>,
    clock: Rc<Cell<Instant>>,
}

impl RolePages {
    fn render(&mut self, role: &'static str, index: usize, src: Rect) -> Result<Bitmap, String> {
        self.calls.borrow_mut().push((role, index));
        self.clock.set(self.clock.get() + Duration::from_millis(75));
        Ok(Bitmap { alpha: false, width: src.w, height: src.h, bgrx: vec![0; (src.w * src.h * 4) as usize] })
    }
}

impl image::Source for RolePages {
    fn size(&self) -> Size {
        sz(1654, 2339)
    }
    fn decode(&mut self, _max: Size, _bg: Color) -> Result<Bitmap, String> {
        unreachable!("a multi-page image renders pages")
    }
    fn pages(&self) -> usize {
        12
    }
    fn render_page(&mut self, index: usize, _full: Size, src: Rect, _bg: Color) -> Result<Bitmap, String> {
        self.render("view", index, src)
    }
    fn render_thumbnail(&mut self, index: usize, _full: Size, src: Rect, _bg: Color) -> Result<Bitmap, String> {
        self.render("thumbnail", index, src)
    }
}

#[test]
fn a_page_source_is_told_view_or_thumbnail_whatever_the_size() {
    let calls = Rc::new(RefCell::new(Vec::new()));
    let src = RolePages { calls: calls.clone(), clock: Rc::new(Cell::new(Instant::now())) };
    let mut doc = image::pages_document(Box::new(src));
    // An A4 thumbnail on a 300% screen, over 400 px tall.
    let mut f = Frame::new(Color::WHITE, sz(300, 424), doc.view(&Viewport::new(200, 150), &FixedMeasure).steps);
    assert!(calls.borrow().iter().all(|(role, _)| *role == "view"), "a small page of the view: {:?}", calls.borrow());
    calls.borrow_mut().clear();
    doc.draw_thumbnail(&mut f, 3, Rect::new(0, 0, 300, 424), &FixedMeasure);
    assert_eq!(*calls.borrow(), [("thumbnail", 3)]);
}

#[test]
fn a_tiffs_thumbnails_wait_a_second_come_one_a_paint_and_then_the_strip_goes_quiet() {
    let calls = Rc::new(RefCell::new(Vec::new()));
    let clock = Rc::new(Cell::new(Instant::now()));
    let src = RolePages { calls: calls.clone(), clock: clock.clone() };
    let mut p = Preview::new(image::pages_document(Box::new(src)));
    p.set_thumbnails(true);
    let now = || clock.get();
    let thumbnails = || calls.borrow().iter().filter(|(role, _)| *role == "thumbnail").count();
    p.paint_by(1000, 700, &FixedMeasure, &now);
    assert!(p.strip_width() > 0);
    assert_eq!((p.repaint(), thumbnails()), (Repaint::In(1000), 0));
    clock.set(clock.get() + Duration::from_millis(1000));
    let mut paints = 0;
    loop {
        let before = thumbnails();
        p.paint_by(1000, 700, &FixedMeasure, &now);
        paints += 1;
        assert!(thumbnails() <= before + 1, "one page's decode a paint");
        if p.repaint() == Repaint::No {
            break;
        }
        assert_eq!(p.repaint(), Repaint::Now);
        assert!(paints < 20, "the strip never goes quiet");
    }
    let drawn = thumbnails();
    assert!(drawn > 1, "{drawn}");
    p.paint_by(1000, 700, &FixedMeasure, &now);
    assert_eq!((p.repaint(), thumbnails()), (Repaint::No, drawn), "all of them cached");
}

#[test]
fn an_image_file_that_fails_to_decode_shows_its_file_card() {
    // Off Windows every image fails to open, so a real file shows the File card with the reason.
    let dir = support::TempDir::new("img-card");
    let p = dir.join("photo.heic");
    std::fs::write(&p, b"not really").unwrap();
    let mut doc = documents::open(&p, &OpenContext::default());
    assert_eq!(doc.kind(), "file-card");
    let t = doc.view(&Viewport::new(600, 400), &FixedMeasure).texts().join("\n");
    assert!(t.contains("photo.heic"), "{t}");
}

/// A single picture that can render tiles (as WIC can); records each tile.
struct TiledSource {
    size: Size,
    rendered: Rc<RefCell<Vec<Rect>>>,
}

impl image::Source for TiledSource {
    fn size(&self) -> Size {
        self.size
    }
    fn decode(&mut self, max: Size, _bg: Color) -> Result<Bitmap, String> {
        let s = image::fit_within(self.size, max);
        Ok(Bitmap { alpha: false, width: s.width, height: s.height, bgrx: vec![0; (s.width * s.height * 4) as usize] })
    }
    fn render_page(&mut self, _index: usize, _full: Size, src: Rect, _bg: Color) -> Result<Bitmap, String> {
        self.rendered.borrow_mut().push(src);
        Ok(Bitmap { alpha: false, width: src.w, height: src.h, bgrx: vec![0; (src.w * src.h * 4) as usize] })
    }
}

fn filled(vp: Viewport) -> Viewport {
    Viewport { mode: documents::ViewMode::Fill, ..vp }
}

fn fitted(vp: Viewport) -> Viewport {
    Viewport { mode: documents::ViewMode::Fit, ..vp }
}

#[test]
fn fill_scrolls_a_tall_screenshot_at_window_width() {
    let rendered = Rc::new(RefCell::new(Vec::new()));
    let mut doc = image::document(Box::new(TiledSource { size: sz(1000, 6000), rendered: rendered.clone() }));
    assert_eq!(doc.view_key(), Some("image"));
    let vp = filled(Viewport::new(800, 600));
    let f = doc.view(&vp, &FixedMeasure);
    assert_eq!(f.extent, sz(800, 4800), "800 wide, scrolls");
    let rects = bitmap_rects(&f);
    assert!(rects.iter().all(|r| r.bottom() > 0 && r.y < 600), "only tiles on screen: {rects:?}");
    assert!(rendered.borrow().iter().all(|t| t.y < 600), "{:?}", rendered.borrow());

    rendered.borrow_mut().clear();
    doc.view(&vp.scrolled(0, 4200), &FixedMeasure);
    assert!(rendered.borrow().iter().all(|t| t.bottom() > 4200), "{:?}", rendered.borrow());

    // Fit shows the whole picture: 100 x 600, nothing to scroll.
    let f = doc.view(&fitted(Viewport::new(800, 600)), &FixedMeasure);
    assert_eq!(f.extent, sz(800, 600));
    assert_eq!(bitmap_rects(&f), vec![Rect::new(350, 0, 100, 600)]);
}

#[test]
fn fill_never_enlarges_a_small_picture() {
    assert_eq!(image::fill_width(sz(300, 2000), 800), sz(300, 2000));
    assert_eq!(image::fill_width(sz(1600, 900), 800), sz(800, 450));
}

#[test]
fn fill_without_tile_decoding_shows_the_fitted_picture() {
    // A photo decoded by the HEIC child process can't render tiles.
    let (mut doc, _) = fake(1000, 6000);
    let f = doc.view(&filled(Viewport::new(800, 600)), &FixedMeasure);
    assert_eq!(f.extent, sz(800, 600));
    assert_eq!(bitmap_rects(&f), vec![Rect::new(350, 0, 100, 600)]);
}

#[test]
fn a_tile_of_a_turned_photo_comes_from_the_matching_stored_pixels() {
    // Stored 3 wide x 2 tall, labelled 1..6; every orientation, every 1-, 2- and full-size tile.
    let stored = labelled(3, 2, &[1, 2, 3, 4, 5, 6]);
    for exif in 1..=8u16 {
        let o = Orientation::from_exif(exif);
        let shown = o.apply(&stored);
        let full = sz(shown.width, shown.height);
        for (x, y, w, h) in [(0, 0, 1, 1), (1, 0, 1, 2), (0, 1, full.width, 1), (0, 0, full.width, full.height)] {
            if x + w > full.width || y + h > full.height {
                continue;
            }
            let tile = Rect::new(x, y, w, h);
            let s = o.stored_rect(tile, full);
            let mut part = Vec::new();
            for sy in s.y..s.bottom() {
                for sx in s.x..s.right() {
                    part.push(labels(&stored)[(sy * 3 + sx) as usize]);
                }
            }
            let got = o.apply(&labelled(s.w, s.h, &part));
            let mut want = Vec::new();
            for dy in y..y + h {
                for dx in x..x + w {
                    want.push(labels(&shown)[(dy * full.width + dx) as usize]);
                }
            }
            assert_eq!(labels(&got), want, "orientation {exif}, tile {tile:?}");
        }
    }
}

#[test]
fn zooming_into_a_picture_decodes_only_the_tiles_on_screen_at_the_zoomed_size() {
    let rendered = Rc::new(RefCell::new(Vec::new()));
    let mut doc = image::document(Box::new(TiledSource { size: sz(4000, 3000), rendered: rendered.clone() }));
    // Fitted, 1067 x 800 in a 1200 x 800 window; zoomed 3 times: about 3200 x 2400.
    let vp = fitted(Viewport::new(1200, 800)).zoomed(3.0);
    let f = doc.view(&vp, &FixedMeasure);
    assert_eq!(f.extent, sz(3201, 2400), "scrolls both ways");
    let rects = bitmap_rects(&f);
    assert!(!rects.is_empty());
    assert!(rects.iter().all(|r| r.x < 1200 && r.y < 800 && r.right() > 0 && r.bottom() > 0), "{rects:?}");
    let pixels: i32 = rendered.borrow().iter().map(|t| t.w * t.h).sum();
    assert!(pixels < 3 * 1200 * 800, "about a window's worth decoded, not the whole picture: {pixels}");

    // Scrolled to the bottom-right corner: tiles from there.
    rendered.borrow_mut().clear();
    doc.view(&vp.scrolled(2000, 1600), &FixedMeasure);
    assert!(rendered.borrow().iter().all(|t| t.right() > 2000 && t.bottom() > 1600), "{:?}", rendered.borrow());
}

#[test]
fn zooming_out_shrinks_the_fitted_picture() {
    let (mut doc, decodes) = fake(4000, 3000);
    let f = doc.view(&Viewport::new(1200, 800).zoomed(0.5), &FixedMeasure);
    assert_eq!(f.extent, sz(1200, 800));
    assert_eq!(bitmap_rects(&f), vec![Rect::new(333, 200, 534, 400)]);
    assert_eq!(decodes.borrow().len(), 1);
}

#[test]
fn zooming_a_photo_without_tiles_enlarges_the_fitted_pixels_on_screen_only() {
    // A HEIC photo from the decoder process: decoded once at window size, never again.
    let (mut doc, decodes) = fake(4000, 3000);
    let vp = filled(Viewport::new(1200, 800)).zoomed(2.0);
    let f = doc.view(&vp, &FixedMeasure);
    assert_eq!(f.extent, sz(2134, 1600));
    let bitmaps: Vec<_> = f
        .items
        .iter()
        .filter_map(|i| match i {
            Item::Bitmap { rect, bitmap } => Some((*rect, bitmap.width, bitmap.height)),
            _ => None,
        })
        .collect();
    assert_eq!(bitmaps.len(), 1);
    let (rect, w, h) = bitmaps[0];
    assert!(w <= 1200 / 2 + 2 && h <= 800 / 2 + 2 && w < 1067, "only the part on screen: {w} x {h}");
    assert!(rect.x <= 0 && rect.y <= 0 && rect.right() >= 1200 && rect.bottom() >= 800, "{rect:?}");
    doc.view(&vp.scrolled(900, 800), &FixedMeasure);
    assert_eq!(*decodes.borrow(), vec![sz(1200, 800)], "no bigger decode");
}

/// A drawing's buffer size is worked out without wrapping, and refused past the budget; a
/// huge box (a damaged pptx picture size) is shrunk to the budget instead.
#[test]
fn drawing_sizes_never_wrap() {
    use qlite::documents::image::{drawing_bytes, within_drawing_budget, MAX_DRAWING_PIXELS};
    use qlite::documents::Size;
    assert_eq!(drawing_bytes(100, 50), Some(100 * 50 * 4));
    assert_eq!(drawing_bytes(32769, 32769), None);
    assert_eq!(drawing_bytes(i32::MAX, i32::MAX), None);
    assert_eq!(drawing_bytes(0, 10), None);
    assert_eq!(drawing_bytes(-5, 10), None);
    let s = within_drawing_budget(Size { width: 1 << 26, height: 1 << 26 });
    assert!((s.width as u64 * s.height as u64) <= MAX_DRAWING_PIXELS);
    assert!(drawing_bytes(s.width, s.height).is_some());
    let small = Size { width: 800, height: 600 };
    assert_eq!(within_drawing_budget(small), small);
}
