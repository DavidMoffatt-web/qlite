//! Every button the Preview draws, pressed with every kind of click, in both places the buttons
//! can be: the window's own title bar, and over the content when it has none.

use qlite::{
    documents::{
        shield::Protection,
        show_all::{self, AllCost},
        title_bar::Caption,
        Color, Document, FixedMeasure, Frame, Item, Measure, Size, Steps, ViewMode, Viewport,
    },
    preview::{Click, Hit, Press, Preview},
};

const CLICKS: [Click; 4] = [Click::Plain, Click::Shift, Click::Ctrl, Click::Double];
const PAGE: i32 = 1000;

/// Three pages with Fill / Fit, cut short at a cap: a document with every button.
struct Everything(AllCost);

impl Document for Everything {
    fn kind(&self) -> &'static str {
        "everything"
    }

    fn view(&mut self, vp: &Viewport, _m: &dyn Measure) -> Frame {
        let steps = Steps { line_x: 50, line_y: 20, page_y: 280, wheel_y: 60 };
        Frame::new(Color::WHITE, Size { width: vp.width, height: 3 * PAGE }, steps)
    }

    fn view_key(&self) -> Option<&'static str> {
        Some("pdf")
    }

    fn show_all(&self) -> Option<AllCost> {
        Some(self.0)
    }

    fn page_count(&self) -> Option<usize> {
        Some(3)
    }

    fn page_at(&self, vp: &Viewport) -> Option<usize> {
        Some((vp.scroll_y / PAGE) as usize)
    }

    fn page_shape(&self, page: usize) -> Option<(f32, f32)> {
        (page < 3).then_some((3.0, 4.0))
    }

    fn page_scroll(&self, _vp: &Viewport, page: usize) -> Option<i32> {
        (page < 3).then_some(page as i32 * PAGE)
    }
}

fn preview(caption: bool, cost: AllCost) -> Preview {
    let mut p = Preview::new(Box::new(Everything(cost)));
    p.set_mode(ViewMode::Fill);
    p.set_pinned(Some(false));
    p.set_protection(Some(Protection::Contained));
    p.set_title("report.pdf", true);
    p.set_thumbnails(true);
    p.set_caption(caption.then(|| Caption { height: 32, reserve: 138, ..Caption::default() }));
    p.paint(1000, 700, &FixedMeasure);
    p
}

fn small() -> AllCost {
    AllCost::About(30 << 20)
}

/// A point on the first button that `wanted` picks, looking over the whole window.
fn find(p: &Preview, wanted: impl Fn(Hit) -> bool) -> Option<(i32, i32)> {
    (-32..700).step_by(2).flat_map(|y| (-p.strip_width()..1000).step_by(2).map(move |x| (x, y))).find(|&(x, y)| p.button_at(x, y).is_some_and(&wanted))
}

/// What pressing `wanted` answers for each kind of click, each on a fresh Preview.
fn answers(caption: bool, wanted: impl Fn(Hit) -> bool) -> [Press; 4] {
    CLICKS.map(|click| {
        let mut p = preview(caption, small());
        let (x, y) = find(&p, &wanted).expect("the button is drawn");
        let answer = p.press(x, y, click, &FixedMeasure);
        assert!(!p.panning(), "{click:?} on a button never moves the content");
        assert!(!p.drag(x + 200, y + 200, &FixedMeasure), "{click:?}: nor does a drag from it select");
        answer
    })
}

fn view(h: Hit) -> bool {
    matches!(h, Hit::View(None | Some(ViewMode::Fit)))
}

#[test]
fn every_button_answers_every_click_alike_in_both_places() {
    use Press::*;
    let fit = SaveView("pdf", ViewMode::Fit);
    for caption in [true, false] {
        assert_eq!(answers(caption, |h| h == Hit::Pin), [Pin, Pin, Pin, Nothing], "pin, title bar {caption}");
        assert_eq!(answers(caption, |h| h == Hit::Shield), [Nothing; 4], "shield, title bar {caption}");
        assert_eq!(answers(caption, view), [fit; 4], "fill/fit, title bar {caption}");
        assert_eq!(answers(caption, |h| h == Hit::ShowAll(show_all::Hit::ShowAll)), [ShowAll, ShowAll, ShowAll, Nothing], "show all, title bar {caption}");
        assert_eq!(answers(caption, |h| h == Hit::Strip(Some(1))), [Repaint, Repaint, Repaint, Nothing], "thumbnail, title bar {caption}");
    }
    assert_eq!(answers(true, |h| h == Hit::Open), [Open, Open, Open, Nothing]);
    assert_eq!(find(&preview(false, small()), |h| h == Hit::Open), None, "Open is only in the title bar");
}

#[test]
fn only_title_bar_buttons_keep_windows_from_dragging_the_window() {
    let p = preview(true, small());
    let (x, y) = find(&p, |h| h == Hit::Pin).unwrap();
    assert!(p.over_title_button(x, y));
    let (x, y) = find(&p, |h| matches!(h, Hit::ShowAll(_))).unwrap();
    assert!(!p.over_title_button(x, y));
}

#[test]
fn buttons_leave_with_the_title_bar_and_show_over_the_content() {
    let mut p = preview(true, small());
    let (x, y) = find(&p, |h| h == Hit::Pin).unwrap();
    assert!(y < 0);
    p.set_caption(None);
    p.paint(1000, 700, &FixedMeasure);
    assert_eq!(p.button_at(x, y), None);
    assert!(find(&p, |h| h == Hit::Pin).unwrap().1 >= 0);
}

#[test]
fn a_button_no_longer_offered_is_not_hit_even_before_the_next_paint() {
    for caption in [true, false] {
        let mut p = preview(caption, small());
        let at = find(&p, |h| h == Hit::Pin).unwrap();
        p.set_pinned(None);
        assert_eq!(p.button_at(at.0, at.1), None);
    }
}

#[test]
fn ctrl_clicking_show_all_leaves_nothing_for_the_next_click() {
    let mut p = preview(true, small());
    let (x, y) = find(&p, |h| matches!(h, Hit::ShowAll(show_all::Hit::ShowAll))).unwrap();
    assert_eq!(p.press(x, y, Click::Ctrl, &FixedMeasure), Press::ShowAll);
    assert_ne!(p.press(500, 300, Click::Plain, &FixedMeasure), Press::ShowAll);
}

#[test]
fn a_double_click_does_not_answer_the_question_it_raised() {
    let mut p = preview(true, AllCost::About(900 << 20));
    let show = |h| h == Hit::ShowAll(show_all::Hit::ShowAll);
    let (x, y) = find(&p, show).unwrap();
    assert_eq!(p.press(x, y, Click::Plain, &FixedMeasure), Press::Repaint, "it asks");
    p.paint(1000, 700, &FixedMeasure);
    let (x, y) = find(&p, show).unwrap();
    assert_eq!(p.press(x, y, Click::Double, &FixedMeasure), Press::Nothing);
    assert_eq!(p.press(x, y, Click::Plain, &FixedMeasure), Press::ShowAll);
}

#[test]
fn two_quick_clicks_on_the_title_bars_fill_fit_end_where_they_began() {
    let mut p = preview(true, small());
    let (x, y) = find(&p, view).unwrap();
    assert_eq!(p.press(x, y, Click::Plain, &FixedMeasure), Press::SaveView("pdf", ViewMode::Fit));
    assert_eq!(p.press(x, y, Click::Double, &FixedMeasure), Press::SaveView("pdf", ViewMode::Fill));
}

#[test]
fn each_button_lights_once_and_thumbnails_do_not() {
    for caption in [true, false] {
        let mut p = preview(caption, small());
        for wanted in [Hit::Pin, Hit::Shield, Hit::ShowAll(show_all::Hit::ShowAll)] {
            let (x, y) = find(&p, |h| h == wanted).unwrap();
            assert!(p.hover(x, y), "{wanted:?} lights");
            assert!(!p.hover(x, y), "once");
        }
        assert!(p.hover(-1, -1) || caption);
        let (x, y) = find(&p, |h| h == Hit::Strip(Some(1))).unwrap();
        p.hover(500, 300);
        assert!(!p.hover(x, y));
    }
}

#[test]
fn hovering_pin_names_its_key_in_both_places() {
    for caption in [true, false] {
        let mut p = preview(caption, small());
        let (x, y) = find(&p, |h| h == Hit::Pin).unwrap();
        p.hover(x, y);
        let (f, _) = p.paint(1000, 700, &FixedMeasure);
        assert!(f.items.iter().any(|i| matches!(i, Item::Text { text, .. } if text.contains("(P)"))));
    }
}
