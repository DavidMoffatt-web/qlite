//! The scrollbars of a Preview, driven the way the Win32 window drives them.

use qlite::{
    documents::{Color, Document, FixedMeasure, Frame, Item, Measure, Rect, Size, Steps, Viewport},
    preview::{Click, Pointer, Press, Preview},
};

const STEPS: Steps = Steps { line_x: 50, line_y: 20, page_y: 280, wheel_y: 60 };
const M: FixedMeasure = FixedMeasure;

struct Fake(Size, usize);

impl Document for Fake {
    fn kind(&self) -> &'static str {
        "fake"
    }
    fn view(&mut self, _: &Viewport, _: &dyn Measure) -> Frame {
        Frame::new(Color::WHITE, self.0, STEPS)
    }
    fn tabs(&self) -> Vec<String> {
        (0..self.1).map(|i| format!("Sheet{i}")).collect()
    }
}

fn preview(width: i32, height: i32, tabs: usize) -> Preview {
    Preview::new(Box::new(Fake(Size { width, height }, tabs)))
}

/// Paints a 400 x 300 window: the scrollbars' thumbs, told from the sheet tabs' thin lines by their size.
fn thumbs(p: &mut Preview) -> Vec<Rect> {
    let of = |i: &Item| match i {
        Item::Fill { rect, color } if [Color::hex(0x8A8A8A), Color::hex(0xB8B8B8), Color::hex(0x606060)].contains(color) && rect.w.min(rect.h) > 1 => Some(*rect),
        _ => None,
    };
    p.paint(400, 300, &M).0.items.iter().filter_map(of).collect()
}

#[test]
fn only_content_bigger_than_the_window_gets_a_bar() {
    assert_eq!(thumbs(&mut preview(400, 300, 0)), vec![]);
    let down = thumbs(&mut preview(400, 3000, 0));
    assert_eq!(down.len(), 1);
    assert!(down[0].h > down[0].w && down[0].right() <= 400, "{down:?}");
    let across = thumbs(&mut preview(4000, 300, 0));
    assert_eq!(across.len(), 1);
    assert!(across[0].w > across[0].h && across[0].bottom() <= 300, "{across:?}");
    assert_eq!(thumbs(&mut preview(4000, 3000, 0)).len(), 2);
}

#[test]
fn a_bar_widens_while_the_mouse_is_near() {
    let mut p = preview(400, 3000, 0);
    let slim = thumbs(&mut p)[0];
    assert!(!p.hover(200, 150));
    assert!(p.hover(390, 150), "near the edge, though not on the slim line's thumb");
    let wide = thumbs(&mut p)[0];
    assert!(wide.w >= 2 * slim.w, "{slim:?} {wide:?}");
    assert_eq!((wide.y, wide.h), (slim.y, slim.h));
    assert_eq!(p.pointer(390, 150, false, &M), Pointer::Arrow);
    assert!(p.hover(-1, -1));
    assert_eq!(thumbs(&mut p)[0], slim);
}

#[test]
fn dragging_the_thumb_scrolls_from_end_to_end() {
    let mut p = preview(400, 3000, 0);
    let t = thumbs(&mut p)[0];
    assert_eq!(p.press(395, t.y + 10, Click::Plain, &M), Press::Repaint);
    assert_eq!(p.viewport().scroll_y, 0, "taking hold moves nothing");
    assert!(p.panning());
    // The mouse may leave the bar, and the window, while it holds the thumb.
    assert!(p.drag(100, 5000, &M));
    assert_eq!(p.viewport().scroll_y, 2700);
    let t = thumbs(&mut p)[0];
    assert_eq!(t.bottom(), 300);
    assert!(p.drag(100, -5000, &M));
    assert_eq!(p.viewport().scroll_y, 0);
    assert!(p.release(), "slims again away from the bar");
    assert!(!p.panning());
    p.drag(395, 200, &M);
    assert_eq!(p.viewport().scroll_y, 0, "nothing is held any more");
}

#[test]
fn a_press_off_the_thumb_brings_it_there() {
    let mut p = preview(400, 3000, 0);
    thumbs(&mut p);
    assert_eq!(p.press(395, 150, Click::Double, &M), Press::Repaint, "a quick second press counts");
    let t = thumbs(&mut p)[0];
    assert!((t.y + t.h / 2 - 150).abs() <= 1, "{t:?}");
}

#[test]
fn the_bar_across_scrolls_sideways_and_leaves_the_corner() {
    let mut p = preview(4000, 3000, 0);
    thumbs(&mut p);
    let _ = p.press(395, 295, Click::Plain, &M);
    p.drag(5000, 295, &M);
    assert_eq!((p.viewport().scroll_x, p.viewport().scroll_y), (3600, 0));
}

#[test]
fn a_very_long_file_still_has_a_thumb_to_grab_and_reaches_its_end() {
    let mut p = preview(400, i32::MAX, 0);
    let t = thumbs(&mut p)[0];
    assert!(t.h >= 40, "{t:?}");
    let _ = p.press(395, t.y, Click::Plain, &M);
    p.drag(395, 300, &M);
    assert_eq!(p.viewport().scroll_y, i32::MAX - 300);
}

#[test]
fn another_file_lets_go_of_the_thumb() {
    let mut p = preview(400, 3000, 0);
    thumbs(&mut p);
    let _ = p.press(395, 5, Click::Plain, &M);
    p.swap(Box::new(Fake(Size { width: 400, height: 3000 }, 0)));
    thumbs(&mut p);
    p.drag(395, 200, &M);
    assert_eq!(p.viewport().scroll_y, 0);
}

#[test]
fn sheet_tabs_stay_clear_of_the_bars() {
    let mut p = preview(4000, 3000, 3);
    let all = thumbs(&mut p);
    assert_eq!(all.len(), 2);
    assert!(all.iter().all(|t| t.bottom() <= 274), "the bars end above the tabs: {all:?}");
}
