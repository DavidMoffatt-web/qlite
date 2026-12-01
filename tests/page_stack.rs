//! Pages stacked down the window (PDF pages and pptx slides): fit-width scale, zoom,
//! which pages are visible, the tiles to render, the render cache and the paged document.

use qlite::documents::{
    page_stack::{PageStack, RenderCache},
    Rect, Size, Viewport,
};

fn sz(width: i32, height: i32) -> Size {
    Size { width, height }
}

#[test]
fn a_page_opens_fitted_to_the_window_width() {
    // 8 px margin each side at 96 dpi: a 600x800 pt page in a 1000 px window is 984 px wide.
    let stack = PageStack::new([(600.0, 800.0)]);
    let l = stack.layout(&Viewport::new(1000, 700));
    assert_eq!(l.visible.len(), 1);
    assert_eq!(l.visible[0].index, 0);
    assert_eq!(l.visible[0].rect, Rect::new(8, 8, 984, 1312));
    assert_eq!(l.extent, sz(1000, 8 + 1312 + 8));
}

#[test]
fn pages_stack_with_a_gap_and_only_those_in_the_window_are_visible() {
    let stack = PageStack::new([(600.0, 800.0); 3]);
    // Page 1 spans 8..1320, page 2 1328..2640, page 3 2648..3960.
    let l = stack.layout(&Viewport::new(1000, 700).scrolled(0, 1400));
    assert_eq!(l.extent.height, 3968);
    let shown: Vec<usize> = l.visible.iter().map(|p| p.index).collect();
    assert_eq!(shown, [1]);
    assert_eq!(l.visible[0].rect, Rect::new(8, 1328 - 1400, 984, 1312));

    let l = stack.layout(&Viewport::new(1000, 700).scrolled(0, 2300));
    let shown: Vec<usize> = l.visible.iter().map(|p| p.index).collect();
    assert_eq!(shown, [1, 2]);
}

#[test]
fn a_500_page_document_lays_out_only_the_pages_in_view() {
    let stack = PageStack::new(vec![(600.0, 800.0); 500]);
    let l = stack.layout(&Viewport::new(1000, 700).scrolled(0, 250 * 1320 + 100));
    let shown: Vec<usize> = l.visible.iter().map(|p| p.index).collect();
    assert_eq!(shown, [250]);
}

#[test]
fn narrower_pages_are_centred_at_the_same_scale() {
    let stack = PageStack::new([(600.0, 800.0), (300.0, 400.0)]);
    let l = stack.layout(&Viewport::new(1000, 3000));
    assert_eq!(l.visible[1].rect, Rect::new(254, 1328, 492, 656));
}

#[test]
fn zoom_scales_pages_margins_and_gaps_together() {
    let stack = PageStack::new([(600.0, 800.0); 2]);
    let l = stack.layout(&Viewport::new(1000, 700).zoomed(2.0).scrolled(100, 0));
    assert_eq!(l.extent, sz(2000, 2 * 2648));
    assert_eq!(l.visible[0].rect, Rect::new(16 - 100, 16, 1968, 2624));

    // Zoomed out, the stack is narrower than the window and sits in its middle.
    let l = stack.layout(&Viewport::new(1000, 700).zoomed(0.5));
    assert_eq!(l.extent, sz(1000, 1324));
    assert_eq!(l.visible[0].rect, Rect::new(254, 4, 492, 656));
}

#[test]
fn dpi_scale_widens_the_margin() {
    let stack = PageStack::new([(600.0, 800.0)]);
    let l = stack.layout(&Viewport::new(1000, 700).scaled(2.0));
    assert_eq!(l.visible[0].rect, Rect::new(16, 16, 968, 1291));
}

#[test]
fn the_current_page_is_the_one_across_the_middle_of_the_window() {
    let stack = PageStack::new([(600.0, 800.0); 3]);
    assert_eq!(stack.layout(&Viewport::new(1000, 700)).current, 0);
    // Window 1000..1700, middle 1350: inside page 2.
    assert_eq!(stack.layout(&Viewport::new(1000, 700).scrolled(0, 1000)).current, 1);
    // Scrolled past the end (before the window clamps it): the last page.
    assert_eq!(stack.layout(&Viewport::new(1000, 700).scrolled(0, 99_999)).current, 2);
}

fn srcs(stack: &PageStack, vp: Viewport) -> Vec<Rect> {
    let l = stack.layout(&vp);
    l.visible.iter().flat_map(|p| p.tiles(sz(vp.width, vp.height))).map(|t| t.src).collect()
}

#[test]
fn pages_render_in_bands_and_only_the_bands_in_view() {
    // A 984x1312 px page splits into bands of at most ~512K pixels: 532 rows of 984.
    let stack = PageStack::new([(600.0, 800.0)]);
    let l = stack.layout(&Viewport::new(1000, 700));
    let tiles = l.visible[0].tiles(sz(1000, 700));
    assert_eq!(tiles.len(), 2);
    assert_eq!((tiles[0].src, tiles[0].dst), (Rect::new(0, 0, 984, 532), Rect::new(8, 8, 984, 532)));
    assert_eq!((tiles[1].src, tiles[1].dst), (Rect::new(0, 532, 984, 532), Rect::new(8, 540, 984, 532)));

    // Scrolled to the bottom of the page: the middle band and the short last one.
    assert_eq!(
        srcs(&stack, Viewport::new(1000, 700).scrolled(0, 608)),
        [Rect::new(0, 532, 984, 532), Rect::new(0, 1064, 984, 248)]
    );
}

#[test]
fn a_page_wider_than_the_window_renders_only_the_columns_in_view() {
    // Zoom 2: 1968 px wide, split into two 984-wide columns; scrolled to its right half.
    let stack = PageStack::new([(600.0, 800.0)]);
    let vp = Viewport::new(1000, 400).zoomed(2.0).scrolled(1000, 0);
    assert_eq!(srcs(&stack, vp), [Rect::new(984, 0, 984, 532)]);
}

#[test]
fn the_render_cache_drops_the_least_recently_used_renders_over_its_budget() {
    let mut cache = RenderCache::new(100);
    cache.insert("a", 1, 40);
    cache.insert("b", 2, 40);
    cache.end_frame();

    // Next paint shows a and a new c: b, unused longest, goes.
    assert_eq!(cache.get(&"a"), Some(1));
    cache.insert("c", 3, 40);
    cache.end_frame();
    assert_eq!(cache.get(&"b"), None);
    assert_eq!(cache.get(&"a"), Some(1));
    assert_eq!(cache.get(&"c"), Some(3));
    assert_eq!(cache.bytes(), 80);
}

#[test]
fn renders_on_screen_are_kept_even_over_budget() {
    let mut cache = RenderCache::new(100);
    cache.insert("a", 0, 60);
    cache.insert("b", 0, 60);
    cache.insert("c", 0, 60);
    cache.end_frame();
    assert_eq!(cache.bytes(), 180, "all three were drawn in that paint");

    cache.get(&"b");
    cache.end_frame();
    assert_eq!(cache.bytes(), 60);
    assert_eq!(cache.get(&"b"), Some(0));
}

// ---- the paged document and the tile loop, with fake formats --------------------------------

use qlite::documents::{
    page_stack::{draw_tiled, PageSource, PagedDocument, PlacedPage, TileCache},
    Bitmap, Color, Document, FixedMeasure, Frame, Item, Measure, Steps,
};
use std::ops::Range;

fn bitmap(w: i32, h: i32) -> Bitmap {
    Bitmap { width: w, height: h, bgrx: vec![0; (w * h * 4) as usize] }
}

fn bitmaps(f: &Frame) -> Vec<Rect> {
    f.items.iter().filter_map(|i| if let Item::Bitmap { rect, .. } = i { Some(*rect) } else { None }).collect()
}

#[test]
fn missing_tiles_are_rendered_once_and_then_drawn_from_the_cache() {
    let stack = PageStack::new([(600.0, 800.0)]);
    let vp = Viewport::new(1000, 700);
    let placed = stack.layout(&vp).visible[0];
    let mut cache = TileCache::new(64 << 20);
    let mut renders = Vec::new();
    let mut f = Frame::new(Color::WHITE, sz(1000, 700), Steps::for_viewport(&Viewport::new(1000, 700)));
    draw_tiled(&mut f, &mut cache, &placed, sz(1000, 700), |src| {
        renders.push(src);
        Some(bitmap(src.w, src.h))
    });
    cache.end_frame();
    assert_eq!(renders, [Rect::new(0, 0, 984, 532), Rect::new(0, 532, 984, 532)]);
    assert_eq!(bitmaps(&f), [Rect::new(8, 8, 984, 532), Rect::new(8, 540, 984, 532)]);

    let mut again = Frame::new(Color::WHITE, sz(1000, 700), Steps::for_viewport(&Viewport::new(1000, 700)));
    draw_tiled(&mut again, &mut cache, &placed, sz(1000, 700), |_| panic!("cached"));
    assert_eq!(bitmaps(&again), bitmaps(&f));
}

#[test]
fn a_tile_that_fails_to_render_is_left_out_and_tried_again_next_paint() {
    let stack = PageStack::new([(600.0, 300.0)]);
    let placed = stack.layout(&Viewport::new(1000, 700)).visible[0];
    let mut cache = TileCache::new(64 << 20);
    let mut f = Frame::new(Color::WHITE, sz(1000, 700), Steps::for_viewport(&Viewport::new(1000, 700)));
    draw_tiled(&mut f, &mut cache, &placed, sz(1000, 700), |_| None);
    assert!(bitmaps(&f).is_empty());
    let mut tries = 0;
    draw_tiled(&mut f, &mut cache, &placed, sz(1000, 700), |src| {
        tries += 1;
        Some(bitmap(src.w, src.h))
    });
    assert_eq!(tries, 1);
}

#[derive(Default)]
struct FakePages {
    drawn: Vec<usize>,
    changes: Vec<Range<usize>>,
    frames: usize,
}

impl PageSource for FakePages {
    const VIEW_KEY: &'static str = "fake";
    const KIND: &'static str = "fake";
    const BG: Color = Color::hex(0x303030);
    fn draw_page(&mut self, f: &mut Frame, placed: &PlacedPage, _scale: f64, _window: Size, _m: &dyn Measure) {
        self.drawn.push(placed.index);
        f.fill(placed.rect, Color::WHITE);
    }
    fn visible_changed(&mut self, pages: Range<usize>) {
        self.changes.push(pages);
    }
    fn end_frame(&mut self) {
        self.frames += 1;
    }
}

#[test]
fn a_paged_document_draws_only_visible_pages_and_reports_when_they_change() {
    let mut doc = PagedDocument::new(PageStack::new(vec![(600.0, 800.0); 50]), FakePages::default());
    assert_eq!(doc.kind(), "fake");
    let vp = Viewport::new(1000, 700);
    let f = doc.view(&vp, &FixedMeasure);
    assert_eq!(doc.source().drawn, [0]);
    assert!(f.texts().contains(&"1 / 50"), "page label");
    doc.view(&vp.scrolled(0, 10), &FixedMeasure);
    assert_eq!(doc.source().changes, [0..1], "same pages: no change reported");
    doc.view(&vp.scrolled(0, 1000), &FixedMeasure);
    assert_eq!(doc.source().changes, [0..1, 0..2]);
    assert_eq!(doc.source().frames, 3);
}

#[test]
fn fit_puts_a_whole_page_in_the_window() {
    use qlite::documents::ViewMode;
    // 600x800 pt in 1000x700: fit-width would be 984 wide; fit-page is 684 tall (8 px margins).
    let stack = PageStack::new([(600.0, 800.0); 3]);
    let mut vp = Viewport::new(1000, 700);
    vp.mode = ViewMode::Fit;
    let l = stack.layout(&vp);
    assert_eq!(l.visible[0].rect.h, 684);
    assert_eq!(l.visible[0].rect.w, 513);
    assert_eq!(l.visible[0].rect.x, (1000 - 513) / 2, "centred");

    // A wide page in a tall window is still limited by the width.
    let wide = PageStack::new([(800.0, 600.0)]);
    let mut tall = Viewport::new(500, 2000);
    tall.mode = ViewMode::Fit;
    assert_eq!(wide.layout(&tall).visible[0].rect.w, 484);
}

#[test]
fn page_scroll_and_page_at_find_page_tops() {
    use qlite::documents::ViewMode;
    let stack = PageStack::new([(600.0, 800.0); 3]);
    let mut vp = Viewport::new(1000, 700);
    vp.mode = ViewMode::Fit;
    // Pages are 684 tall with an 8 px gap: tops at 8, 700, 1392.
    assert_eq!(stack.page_scroll(&vp, 0), Some(0));
    assert_eq!(stack.page_scroll(&vp, 1), Some(692));
    assert_eq!(stack.page_scroll(&vp, 3), None);
    assert_eq!(stack.page_at(&vp), Some(0));
    assert_eq!(stack.page_at(&vp.scrolled(0, 692)), Some(1));
    assert_eq!(stack.page_at(&vp.scrolled(0, 900)), Some(1));
    assert_eq!(stack.page_at(&vp.scrolled(0, 691)), Some(1), "a pixel of rounding slack");
    assert_eq!(PageStack::new(Vec::<(f32, f32)>::new()).page_at(&vp), None);
}
