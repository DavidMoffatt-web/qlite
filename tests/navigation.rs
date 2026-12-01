//! Keys and wheel move the viewport by the document's steps, clamped to its extent.

use qlite::documents::{Nav, Size, Steps, Viewport, MAX_ZOOM, MIN_ZOOM};

const EXTENT: Size = Size { width: 1000, height: 5000 };
const STEPS: Steps = Steps { line_x: 50, line_y: 20, page_y: 280, wheel_y: 60 };

fn go(vp: Viewport, nav: Nav) -> Viewport {
    vp.navigate(nav, &STEPS, EXTENT)
}

#[test]
fn lines_pages_and_wheel_use_the_documents_steps() {
    let vp = Viewport::new(400, 300);
    assert_eq!(go(vp, Nav::LineDown).scroll_y, 20);
    assert_eq!(go(vp, Nav::PageDown).scroll_y, 280);
    assert_eq!(go(vp, Nav::Wheel(-2)).scroll_y, 120, "wheel towards the user scrolls down");
    assert_eq!(go(vp, Nav::LineRight).scroll_x, 50);
}

#[test]
fn scrolling_is_clamped_to_the_extent() {
    let vp = Viewport::new(400, 300);
    assert_eq!(go(vp, Nav::LineUp).scroll_y, 0);
    assert_eq!(go(vp, Nav::End).scroll_y, 5000 - 300);
    assert_eq!(go(go(vp, Nav::End), Nav::Home).scroll_y, 0);
    let far = vp.scrolled(10_000, 10_000).clamped(EXTENT);
    assert_eq!((far.scroll_x, far.scroll_y), (600, 4700));
}

#[test]
fn content_smaller_than_the_window_does_not_scroll() {
    let small = Size { width: 100, height: 100 };
    let vp = Viewport::new(400, 300).navigate(Nav::PageDown, &STEPS, small);
    assert_eq!((vp.scroll_x, vp.scroll_y), (0, 0));
}

#[test]
fn left_right_step_vertically_when_nothing_to_scroll_sideways() {
    // e.g. a PDF fitted to the window: right/left turn the page.
    let narrow = Size { width: 400, height: 5000 };
    let vp = Viewport::new(400, 300);
    assert_eq!(vp.navigate(Nav::LineRight, &STEPS, narrow).scroll_y, 20);
    assert_eq!(vp.scrolled(0, 100).navigate(Nav::LineLeft, &STEPS, narrow).scroll_y, 80);
}

#[test]
fn zooming_keeps_the_content_under_the_cursor_still() {
    // Content point (200, 150) is under the cursor at (200, 50); at double zoom it is at
    // (400, 300), so the scroll moves to put it back under the cursor.
    let vp = Viewport::new(400, 300).scrolled(0, 100).zoom_at(2.0, 200, 50);
    assert_eq!(vp.zoom, 2.0);
    assert_eq!((vp.scroll_x, vp.scroll_y), (200, 250));

    let back = vp.zoom_at(1.0, 200, 50);
    assert_eq!((back.scroll_x, back.scroll_y), (0, 100));
}

#[test]
fn ctrl_wheel_zooms_in_steps_within_limits() {
    let vp = Viewport::new(400, 300);
    let zin = vp.zoom_wheel(1, 0, 0).zoom;
    assert!(zin > 1.0 && zin < 1.5, "one notch away from the user zooms in a little: {zin}");
    assert!((vp.zoom_wheel(1, 0, 0).zoom_wheel(-1, 0, 0).zoom - 1.0).abs() < 1e-6);
    assert_eq!(vp.zoom_wheel(100, 0, 0).zoom, MAX_ZOOM);
    assert_eq!(vp.zoom_wheel(-100, 0, 0).zoom, MIN_ZOOM);
}
