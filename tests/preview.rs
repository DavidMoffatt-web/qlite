//! The Preview between window messages: swap, keys and wheel, zoom, tab clicks and the
//! clamp-then-re-view paint step, driven the way the Win32 window drives it.

use std::{cell::RefCell, rc::Rc};

use qlite::{
    documents::{view_with_tabs, Color, Document, FixedMeasure, Frame, Measure, Nav, Rect, Size, Steps, Viewport},
    preview::{Click, Hit, PaintKind, Press, Preview},
};

const STEPS: Steps = Steps { line_x: 50, line_y: 20, page_y: 280, wheel_y: 60 };

/// A document of fixed extent that records every viewport it is asked to view.
struct Fake {
    extent: Size,
    tabs: usize,
    active: usize,
    viewed: Rc<RefCell<Vec<Viewport>>>,
}

impl Fake {
    fn plain(width: i32, height: i32) -> (Box<dyn Document>, Rc<RefCell<Vec<Viewport>>>) {
        Self::with_tabs(width, height, 0)
    }

    fn with_tabs(width: i32, height: i32, tabs: usize) -> (Box<dyn Document>, Rc<RefCell<Vec<Viewport>>>) {
        let viewed = Rc::new(RefCell::new(Vec::new()));
        let doc = Fake { extent: Size { width, height }, tabs, active: 0, viewed: viewed.clone() };
        (Box::new(doc), viewed)
    }
}

impl Document for Fake {
    fn kind(&self) -> &'static str {
        "fake"
    }

    fn view(&mut self, vp: &Viewport, _measure: &dyn Measure) -> Frame {
        self.viewed.borrow_mut().push(*vp);
        let mut frame = Frame::new(Color::WHITE, self.extent, STEPS);
        frame.fill(Rect::new(0, 0, 10, 10), Color::WHITE);
        frame
    }

    fn tabs(&self) -> Vec<String> {
        (0..self.tabs).map(|i| format!("Sheet{}", i + 1)).collect()
    }

    fn active_tab(&self) -> usize {
        self.active
    }

    fn select_tab(&mut self, index: usize) -> bool {
        if index >= self.tabs {
            return false;
        }
        self.active = index;
        true
    }
}

fn paint(p: &mut Preview) -> (Frame, PaintKind) {
    p.paint(400, 300, &FixedMeasure)
}

#[test]
fn a_paint_in_range_views_the_document_once() {
    let (doc, viewed) = Fake::plain(1000, 5000);
    let mut p = Preview::new(doc);
    paint(&mut p);
    let viewed = viewed.borrow();
    assert_eq!(viewed.len(), 1);
    assert_eq!((viewed[0].width, viewed[0].height), (400, 300), "the paint sets the window size");
}

#[test]
fn a_paint_out_of_range_clamps_and_views_again() {
    let (doc, viewed) = Fake::plain(1000, 5000);
    let mut p = Preview::new(doc);
    paint(&mut p);
    p.navigate(Nav::End);
    // The window grows taller: the old scroll position is now past the end.
    viewed.borrow_mut().clear();
    p.paint(400, 600, &FixedMeasure);
    let viewed = viewed.borrow();
    assert_eq!(viewed.len(), 2, "viewed at the old position, then at the clamped one");
    assert_eq!(viewed[0].scroll_y, 5000 - 300);
    assert_eq!(viewed[1].scroll_y, 5000 - 600);
    assert_eq!(p.viewport().scroll_y, 5000 - 600);
}

#[test]
fn navigation_uses_the_last_frames_steps_and_extent() {
    let (doc, _) = Fake::plain(1000, 5000);
    let mut p = Preview::new(doc);
    paint(&mut p);
    p.navigate(Nav::LineDown);
    assert_eq!(p.viewport().scroll_y, 20);
    p.navigate(Nav::PageDown);
    assert_eq!(p.viewport().scroll_y, 300);
    p.navigate(Nav::Wheel(-1));
    assert_eq!(p.viewport().scroll_y, 360);
    p.navigate(Nav::LineRight);
    assert_eq!(p.viewport().scroll_x, 50);
    p.navigate(Nav::End);
    assert_eq!(p.viewport().scroll_y, 5000 - 300, "clamped to the extent");
}

#[test]
fn ctrl_wheel_zooms_around_the_cursor_and_the_paint_clamps() {
    let (doc, viewed) = Fake::plain(400, 300);
    let mut p = Preview::new(doc);
    paint(&mut p);
    p.zoom_wheel(1, 200, 150);
    let vp = p.viewport();
    assert!((vp.zoom - 1.2).abs() < 1e-6);
    assert_eq!((vp.scroll_x, vp.scroll_y), (40, 30), "the point under the cursor stays put");
    // The fake's content does not grow with zoom, so the paint pulls the scroll back.
    viewed.borrow_mut().clear();
    paint(&mut p);
    assert_eq!(viewed.borrow().len(), 2);
    assert_eq!((p.viewport().scroll_x, p.viewport().scroll_y), (0, 0));
}

#[test]
fn swap_opens_the_new_file_at_the_top_at_zoom_1_and_keeps_the_dpi_scale() {
    let (doc, _) = Fake::plain(1000, 5000);
    let mut p = Preview::new(doc);
    p.set_scale(1.5);
    paint(&mut p);
    p.navigate(Nav::PageDown);
    p.zoom_wheel(2, 0, 0);
    let (next, viewed) = Fake::plain(1000, 5000);
    p.swap(next);
    let vp = p.viewport();
    assert_eq!((vp.scroll_x, vp.scroll_y, vp.zoom, vp.scale), (0, 0, 1.0, 1.5));
    paint(&mut p);
    assert_eq!(viewed.borrow().len(), 1, "the paint views the new document");
}

#[test]
fn paints_report_first_after_swap_and_repeat() {
    let (doc, _) = Fake::plain(1000, 5000);
    let mut p = Preview::new(doc);
    assert_eq!(paint(&mut p).1, PaintKind::First);
    assert_eq!(paint(&mut p).1, PaintKind::Repeat);
    p.swap(Fake::plain(1000, 5000).0);
    assert_eq!(paint(&mut p).1, PaintKind::AfterSwap);
    assert_eq!(paint(&mut p).1, PaintKind::Repeat);
}

#[test]
fn a_swap_before_the_first_paint_still_counts_as_the_first_paint() {
    let (doc, _) = Fake::plain(1000, 5000);
    let mut p = Preview::new(doc);
    p.swap(Fake::plain(1000, 5000).0);
    assert_eq!(paint(&mut p).1, PaintKind::First);
    assert_eq!(paint(&mut p).1, PaintKind::Repeat);
}

/// Client point in the middle of tab `i`, from the same layout the Preview paints at 400x300.
fn tab_point(i: usize) -> (i32, i32) {
    let mut doc = Fake::with_tabs(1000, 5000, 3).0;
    let (_, strip) = view_with_tabs(doc.as_mut(), &Viewport::new(400, 300), &FixedMeasure);
    let r = strip.tab_rect(i).expect("tab drawn");
    (r.x + r.w / 2, r.y + r.h / 2)
}

#[test]
fn a_click_on_another_tab_switches_sheet_and_scrolls_to_the_top_left() {
    let (doc, _) = Fake::with_tabs(1000, 5000, 3);
    let mut p = Preview::new(doc);
    paint(&mut p);
    let (x, y) = tab_point(1);
    p.navigate(Nav::PageDown);
    p.navigate(Nav::LineRight);
    assert!(p.click(x, y, &FixedMeasure), "the window repaints");
    assert_eq!(p.document().active_tab(), 1);
    assert_eq!((p.viewport().scroll_x, p.viewport().scroll_y), (0, 0));
}

#[test]
fn a_click_on_the_active_tab_or_off_the_strip_does_nothing() {
    let (doc, _) = Fake::with_tabs(1000, 5000, 3);
    let mut p = Preview::new(doc);
    paint(&mut p);
    let (x, y) = tab_point(0);
    p.navigate(Nav::PageDown);
    assert!(!p.click(x, y, &FixedMeasure), "already showing that sheet");
    assert!(!p.click(200, 100, &FixedMeasure), "in the content, not on the strip");
    assert_eq!(p.document().active_tab(), 0);
    assert_eq!(p.viewport().scroll_y, 280, "the scroll position is kept");
}

#[test]
fn a_click_before_the_first_paint_does_nothing() {
    let (doc, _) = Fake::with_tabs(1000, 5000, 3);
    let mut p = Preview::new(doc);
    let (x, y) = tab_point(1);
    assert!(!p.click(x, y, &FixedMeasure), "no tabs drawn yet");
}

#[test]
fn reload_keeps_the_scroll_position_and_zoom() {
    let (doc, _) = Fake::plain(1000, 5000);
    let mut p = Preview::new(doc);
    paint(&mut p);
    p.navigate(Nav::PageDown);
    p.zoom_wheel(1, 0, 0);
    paint(&mut p);
    let before = p.viewport();
    let (next, viewed) = Fake::plain(1000, 5000);
    p.reload(next);
    let after = p.viewport();
    assert_eq!((after.scroll_x, after.scroll_y, after.zoom), (before.scroll_x, before.scroll_y, before.zoom));
    assert!(before.scroll_y > 0);
    paint(&mut p);
    assert_eq!(viewed.borrow().len(), 1, "the paint views the reloaded document");
}

mod fill_fit {
    use qlite::documents::{
        page_stack::{PageSource, PageStack, PagedDocument, PlacedPage},
        Color, Document, FixedMeasure, Frame, Measure, Nav, Size, ViewMode,
    };
    use qlite::preview::{Click, Hit, Press, Preview};

    struct Pages;

    impl PageSource for Pages {
        const KIND: &'static str = "pages";
        const VIEW_KEY: &'static str = "pdf";
        fn draw_page(&mut self, f: &mut Frame, placed: &PlacedPage, _scale: f64, _window: Size, _m: &dyn Measure) {
            f.fill(placed.rect, Color::WHITE);
        }
    }

    /// Ten 600x800 pages in a 1000x700 window: in Fit each is 684 tall, a page every 692 px.
    fn preview(mode: ViewMode) -> Preview {
        let doc: Box<dyn Document> = Box::new(PagedDocument::new(PageStack::new(vec![(600.0, 800.0); 10]), Pages));
        let mut p = Preview::new(doc);
        p.set_mode(mode);
        p.paint(1000, 700, &FixedMeasure);
        p
    }

    fn texts(p: &mut Preview) -> Vec<String> {
        p.paint(1000, 700, &FixedMeasure).0.texts().into_iter().map(str::to_string).collect()
    }

    #[test]
    fn the_toggle_is_drawn_top_right_with_both_choices() {
        let mut p = preview(ViewMode::Fill);
        let t = texts(&mut p);
        assert!(t.contains(&"Fill".to_string()) && t.contains(&"Fit".to_string()), "{t:?}");
        assert_eq!(p.button_at(1000 - 9, 9), Some(Hit::View(Some(ViewMode::Fit))), "top-right corner");
        assert_eq!(p.button_at(500, 300), None);
    }

    #[test]
    fn clicking_fit_switches_and_asks_the_window_to_save_it() {
        let mut p = preview(ViewMode::Fill);
        assert_eq!(p.press(1000 - 12, 12, Click::Plain, &FixedMeasure), Press::SaveView("pdf", ViewMode::Fit), "the Fit half");
        assert_eq!(p.viewport().mode, ViewMode::Fit);
        // Clicking the lit half again changes nothing.
        p.paint(1000, 700, &FixedMeasure);
        assert_eq!(p.press(1000 - 12, 12, Click::Plain, &FixedMeasure), Press::Nothing);
    }

    #[test]
    fn f_toggles_resets_zoom_and_keeps_the_page() {
        let mut p = preview(ViewMode::Fill);
        // Zoomed in and partway down page 4 (index 3; in Fill pages are 1312 tall, 8 apart).
        p.zoom_wheel(1, 0, 0);
        p.paint(1000, 700, &FixedMeasure);
        let zoomed = p.viewport();
        let page3 = p.document().page_scroll(&zoomed, 3).unwrap();
        p.scroll_by(page3 + 100);
        p.paint(1000, 700, &FixedMeasure);
        assert_eq!(p.document().page_at(&p.viewport()), Some(3));
        assert_eq!(p.toggle_view(), Press::SaveView("pdf", ViewMode::Fit));
        assert_eq!((p.viewport().zoom, p.viewport().mode), (1.0, ViewMode::Fit));
        assert_eq!(p.viewport().scroll_y, 3 * 692, "page 4 at the top");
        assert_eq!(p.toggle_view(), Press::SaveView("pdf", ViewMode::Fill));
        assert_eq!(p.viewport().mode, ViewMode::Fill);
        assert_eq!(p.viewport().scroll_y, 3 * 1320, "still page 4");
    }

    #[test]
    fn page_down_in_fit_goes_one_page_at_a_time() {
        let mut p = preview(ViewMode::Fit);
        p.navigate(Nav::PageDown);
        assert_eq!(p.viewport().scroll_y, 692);
        p.navigate(Nav::PageDown);
        assert_eq!(p.viewport().scroll_y, 2 * 692);
        p.navigate(Nav::LineDown);
        p.navigate(Nav::PageUp);
        assert_eq!(p.viewport().scroll_y, 2 * 692, "back to the top of the page first");
        p.navigate(Nav::PageUp);
        assert_eq!(p.viewport().scroll_y, 692);
        p.navigate(Nav::End);
        p.navigate(Nav::PageDown);
        p.paint(1000, 700, &FixedMeasure);
        assert_eq!(p.document().page_at(&p.viewport()), Some(9), "stays on the last page");
    }

    #[test]
    fn with_page_wheel_on_a_notch_in_fit_turns_one_page() {
        let mut p = preview(ViewMode::Fit);
        p.set_page_wheel(true);
        p.navigate(Nav::Wheel(-1));
        assert_eq!(p.viewport().scroll_y, 692);
        p.navigate(Nav::Wheel(-2));
        assert_eq!(p.viewport().scroll_y, 3 * 692, "two notches at once, two pages");
        p.navigate(Nav::Wheel(1));
        assert_eq!(p.viewport().scroll_y, 2 * 692);
        p.navigate(Nav::Wheel(-40));
        assert_eq!(p.viewport().scroll_y, 5 * 692, "a fast spin turns at most three pages");
        p.navigate(Nav::LineDown);
        p.navigate(Nav::Wheel(1));
        assert_eq!(p.viewport().scroll_y, 5 * 692, "back to the top of the page first");
    }

    #[test]
    fn with_page_wheel_on_a_page_taller_than_the_window_is_shown_whole_before_the_next() {
        // Fill: pages 1312 tall in a 700 tall window, tops every 1320; a window step is 660.
        let mut p = preview(ViewMode::Fill);
        p.set_page_wheel(true);
        p.navigate(Nav::Wheel(-1));
        assert_eq!(p.viewport().scroll_y, 620, "the page's end at the window's bottom");
        p.navigate(Nav::Wheel(-1));
        assert_eq!(p.viewport().scroll_y, 1320, "then the next page's top");
        p.navigate(Nav::Wheel(1));
        assert_eq!(p.viewport().scroll_y, 620, "up onto a tall page shows its end");
        p.navigate(Nav::Wheel(1));
        assert_eq!(p.viewport().scroll_y, 0);
    }

    #[test]
    fn page_wheel_is_off_by_default_and_after_a_swap() {
        let mut p = preview(ViewMode::Fit);
        p.navigate(Nav::Wheel(-1));
        assert_eq!(p.viewport().scroll_y, 120, "three lines");
        p.set_page_wheel(true);
        p.swap(Box::new(PagedDocument::new(PageStack::new(vec![(600.0, 800.0); 10]), Pages)));
        p.paint(1000, 700, &FixedMeasure);
        p.navigate(Nav::Wheel(-1));
        assert_eq!(p.viewport().scroll_y, 120, "the window sets it again for each file");
    }

    #[test]
    fn a_drag_from_the_toggle_selects_nothing() {
        let mut p = preview(ViewMode::Fill);
        let _ = p.press(1000 - 50, 12, Click::Plain, &FixedMeasure);
        assert!(!p.drag(300, 400, &FixedMeasure));
        assert_eq!(p.copy(&FixedMeasure), None);
    }

    #[test]
    fn the_pin_button_sits_left_of_the_toggle() {
        let mut p = preview(ViewMode::Fill);
        p.set_pinned(Some(false));
        p.paint(1000, 700, &FixedMeasure);
        assert_eq!(p.button_at(1000 - 12, 12), Some(Hit::View(Some(ViewMode::Fit))));
        // The toggle is 2 x 34 wide from 8 px in; the button ends 6 px left of it.
        assert_eq!(p.button_at(1000 - 8 - 68 - 6 - 2, 12), Some(Hit::Pin));
        // The press goes to the window (it pins), and changes no view.
        assert_eq!(p.press(1000 - 8 - 68 - 6 - 2, 12, Click::Plain, &FixedMeasure), Press::Pin);
    }

    #[test]
    fn hovering_lights_the_toggle_once() {
        let mut p = preview(ViewMode::Fill);
        assert!(p.hover(1000 - 12, 12));
        assert!(!p.hover(1000 - 14, 12), "still over it");
        assert!(p.hover(-1, -1));
    }
}

#[test]
fn documents_without_a_view_choice_have_no_toggle() {
    let (doc, _) = Fake::plain(1000, 5000);
    let mut p = Preview::new(doc);
    let (f, _) = paint(&mut p);
    assert!(!f.texts().contains(&"Fit"));
    assert_eq!(p.toggle_view(), Press::Nothing);
    assert_eq!(p.button_at(400 - 9, 9), None);
}

/// Moving the content with the mouse: a left drag off the text of a page or picture bigger
/// than the window, or a middle drag anywhere.
mod pan {
    use qlite::documents::{
        page_stack::{PageSource, PageStack, PagedDocument, PlacedPage},
        Color, Document, FixedMeasure, Frame, Measure, Nav, Rect, Size, TextStyle, ViewMode,
    };
    use qlite::preview::{Click, Pointer, Preview};

    /// Pages with one line of text near the top of each: "Hello world" at (100, 100) of the page.
    struct Pages;

    impl PageSource for Pages {
        const KIND: &'static str = "pages";
        const VIEW_KEY: &'static str = "pdf";
        fn draw_page(&mut self, f: &mut Frame, placed: &PlacedPage, _scale: f64, _window: Size, _m: &dyn Measure) {
            f.fill(placed.rect, Color::WHITE);
        }
        fn draw_text(&mut self, f: &mut Frame, placed: &PlacedPage, _scale: f64, _m: &dyn Measure) {
            let r = placed.rect;
            f.text(Rect::new(r.x + 100, r.y + 100, 200, 20), "Hello world", TextStyle::sized(16));
        }
    }

    /// Three 600x800 pages in Fit, zoomed in twice: wider and taller than the 1000x700 window.
    fn zoomed() -> Preview {
        let doc: Box<dyn Document> = Box::new(PagedDocument::new(PageStack::new(vec![(600.0, 800.0); 3]), Pages));
        let mut p = Preview::new(doc);
        p.set_mode(ViewMode::Fit);
        p.paint(1000, 700, &FixedMeasure);
        p.zoom_wheel(4, 0, 0);
        p.paint(1000, 700, &FixedMeasure);
        p.navigate(Nav::Home);
        p.navigate(Nav::LineRight);
        p.navigate(Nav::LineDown);
        p.paint(1000, 700, &FixedMeasure);
        p
    }

    /// Window point of the page's text (the first page, scrolled as now).
    fn text_point(p: &mut Preview) -> (i32, i32) {
        let (frame, _) = p.paint(1000, 700, &FixedMeasure);
        let page = frame
            .items
            .iter()
            .find_map(|i| match i {
                qlite::documents::Item::Fill { rect, .. } if rect.w > 500 => Some(*rect),
                _ => None,
            })
            .expect("a page");
        (page.x + 110, page.y + 105)
    }

    #[test]
    fn a_drag_off_the_text_moves_the_content_with_the_mouse() {
        let mut p = zoomed();
        let before = p.viewport();
        assert!(before.scroll_x > 0 && before.scroll_y > 0);
        assert_eq!(p.pointer(900, 650, false, &FixedMeasure), Pointer::Hand);
        let _ = p.press(900, 650, Click::Plain, &FixedMeasure);
        assert!(p.panning());
        assert_eq!(p.pointer(900, 650, false, &FixedMeasure), Pointer::Grab);
        assert!(!p.drag(902, 648, &FixedMeasure), "inside the drag threshold: nothing moves");
        assert!(p.drag(880, 690, &FixedMeasure));
        let after = p.viewport();
        assert_eq!((after.scroll_x, after.scroll_y), (before.scroll_x + 20, before.scroll_y - 40), "1:1 with the mouse");
        p.release();
        assert!(!p.panning());
        assert_eq!(p.copy(&FixedMeasure), None, "nothing selected");
    }

    #[test]
    fn a_pan_stops_at_the_edges() {
        let mut p = zoomed();
        let _ = p.press(900, 650, Click::Plain, &FixedMeasure);
        p.drag(5000, 5000, &FixedMeasure);
        assert_eq!((p.viewport().scroll_x, p.viewport().scroll_y), (0, 0));
    }

    #[test]
    fn a_drag_from_the_text_still_selects_it() {
        let mut p = zoomed();
        let (x, y) = text_point(&mut p);
        assert_eq!(p.pointer(x, y, false, &FixedMeasure), Pointer::Text);
        let before = p.viewport();
        let _ = p.press(x - 10, y, Click::Plain, &FixedMeasure);
        assert!(!p.panning());
        p.drag(x + 200, y, &FixedMeasure);
        assert_eq!(p.viewport(), before, "selecting does not move the content");
        assert_eq!(p.copy(&FixedMeasure).as_deref(), Some("Hello world"));
    }

    #[test]
    fn a_middle_drag_moves_the_content_even_over_text_and_keeps_the_selection() {
        let mut p = zoomed();
        p.select_all();
        let (x, y) = text_point(&mut p);
        let before = p.viewport();
        p.pan_press(x, y);
        assert!(p.drag(x + 30, y + 30, &FixedMeasure));
        assert_eq!((p.viewport().scroll_x, p.viewport().scroll_y), (before.scroll_x - 30, before.scroll_y - 30));
        p.release();
        assert!(p.copy(&FixedMeasure).is_some(), "the selection is still there");
    }

    #[test]
    fn a_ctrl_drag_from_the_text_moves_the_content() {
        let mut p = zoomed();
        let (x, y) = text_point(&mut p);
        assert_eq!(p.pointer(x, y, true, &FixedMeasure), Pointer::Hand);
        let before = p.viewport();
        let _ = p.press(x, y, Click::Ctrl, &FixedMeasure);
        assert!(p.drag(x + 30, y + 30, &FixedMeasure));
        assert_eq!((p.viewport().scroll_x, p.viewport().scroll_y), (before.scroll_x - 30, before.scroll_y - 30));
        p.release();
        assert_eq!(p.copy(&FixedMeasure), None, "nothing selected");
    }

    #[test]
    fn a_ctrl_press_on_the_toggle_still_switches_the_view() {
        let mut p = zoomed();
        let _ = p.press(1000 - 50, 12, Click::Ctrl, &FixedMeasure);
        assert!(!p.panning());
        assert_eq!(p.viewport().mode, ViewMode::Fill);
    }

    #[test]
    fn the_toggle_never_pans() {
        let mut p = zoomed();
        assert_eq!(p.pointer(1000 - 12, 12, false, &FixedMeasure), Pointer::Arrow);
        let _ = p.press(1000 - 50, 12, Click::Plain, &FixedMeasure);
        assert!(!p.panning());
    }

    #[test]
    fn a_page_that_fits_the_window_does_not_pan() {
        let doc: Box<dyn Document> = Box::new(PagedDocument::new(PageStack::new(vec![(600.0, 800.0)]), Pages));
        let mut p = Preview::new(doc);
        p.set_mode(ViewMode::Fit);
        p.paint(1000, 700, &FixedMeasure);
        assert!(!p.pans_from(900, 650, &FixedMeasure));
        assert_eq!(p.pointer(900, 650, false, &FixedMeasure), Pointer::Text);
    }

    #[test]
    fn sideways_wheel_scrolls_only_content_wider_than_the_window() {
        let mut p = zoomed();
        let x = p.viewport().scroll_x;
        p.navigate(Nav::WheelSideways(1));
        assert!(p.viewport().scroll_x > x, "to the right");
        p.navigate(Nav::WheelSideways(-20));
        assert_eq!(p.viewport().scroll_x, 0, "kept inside the content");

        let doc: Box<dyn Document> = Box::new(PagedDocument::new(PageStack::new(vec![(600.0, 800.0); 3]), Pages));
        let mut fitted = Preview::new(doc);
        fitted.set_mode(ViewMode::Fit);
        fitted.paint(1000, 700, &FixedMeasure);
        fitted.navigate(Nav::WheelSideways(1));
        assert_eq!((fitted.viewport().scroll_x, fitted.viewport().scroll_y), (0, 0), "nothing to scroll sideways");
    }
}

#[test]
fn documents_without_a_view_choice_do_not_pan_on_a_left_drag_but_do_on_a_middle_drag() {
    let (doc, _) = Fake::plain(1000, 5000);
    let mut p = Preview::new(doc);
    paint(&mut p);
    let _ = p.press(200, 200, Click::Plain, &FixedMeasure);
    assert!(!p.panning());
    p.drag(200, 100, &FixedMeasure);
    assert_eq!(p.viewport().scroll_y, 0, "the drag selects, it does not move the content");
    p.release();
    p.pan_press(200, 200);
    assert!(p.drag(200, 100, &FixedMeasure));
    assert_eq!(p.viewport().scroll_y, 100);
}

/// The Pin button: drawn when the window shows one, beside the Fill / Fit toggle or in the
/// corner, "Pinned" while pinned, with a hint naming the P key on hover.
mod pin_button {
    use super::*;
    use qlite::documents::pin_button::{PIN_HINT, UNPIN_HINT};

    fn texts(p: &mut Preview) -> Vec<String> {
        p.paint(1000, 700, &FixedMeasure).0.texts().into_iter().map(str::to_string).collect()
    }

    fn pinnable() -> Preview {
        let (doc, _) = Fake::plain(1000, 5000);
        let mut p = Preview::new(doc);
        p.set_pinned(Some(false));
        p.paint(1000, 700, &FixedMeasure);
        p
    }

    #[test]
    fn no_button_unless_the_window_asks_for_one() {
        let (doc, _) = Fake::plain(1000, 5000);
        let mut p = Preview::new(doc);
        assert!(!texts(&mut p).contains(&"Pin".to_string()));
        assert_eq!(p.button_at(1000 - 20, 12), None);
    }

    #[test]
    fn the_button_sits_in_the_corner_and_shows_the_pinned_state() {
        let mut p = pinnable();
        assert!(texts(&mut p).contains(&"Pin".to_string()));
        assert_eq!(p.button_at(1000 - 12, 12), Some(Hit::Pin), "top-right corner");
        assert_eq!(p.button_at(500, 300), None);
        p.set_pinned(Some(true));
        assert!(texts(&mut p).contains(&"Pinned".to_string()));
    }

    #[test]
    fn hovering_shows_a_hint_with_the_key() {
        let mut p = pinnable();
        assert!(!texts(&mut p).contains(&PIN_HINT.to_string()));
        assert!(p.hover(1000 - 12, 12));
        assert!(texts(&mut p).contains(&PIN_HINT.to_string()));
        p.set_pinned(Some(true));
        assert!(texts(&mut p).contains(&UNPIN_HINT.to_string()));
        assert!(p.hover(-1, -1));
        assert!(!texts(&mut p).contains(&UNPIN_HINT.to_string()));
    }

    #[test]
    fn a_press_on_it_selects_nothing_and_drags_nothing() {
        let mut p = pinnable();
        assert_eq!(p.press(1000 - 12, 12, Click::Plain, &FixedMeasure), Press::Pin);
        assert!(!p.drag(300, 400, &FixedMeasure));
        assert_eq!(p.copy(&FixedMeasure), None);
        assert_eq!(p.press(1000 - 12, 12, Click::Double, &FixedMeasure), Press::Nothing);
    }
}
