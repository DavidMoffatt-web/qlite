//! Tests only: a document shown in another's place keeps every ability, whichever wrapper it
//! is in (see [`Document::front`]).

use super::{media::PlayKey, show_all::AllCost, *};

/// Answers every question of [`Document`] with something no default says.
pub struct Probe;

/// How many pages the [`Probe`] says it has.
const PAGES: usize = 7;

thread_local! {
    /// The row cap in the settings the [`Probe`] was last told of (0 for none).
    static TOLD: Cell<usize> = const { Cell::new(0) };
}

impl Document for Probe {
    fn kind(&self) -> &'static str {
        "probe"
    }
    fn view(&mut self, vp: &Viewport, _m: &dyn Measure) -> Frame {
        Frame::new(Color::WHITE, Size { width: vp.width, height: 100 }, Steps::for_viewport(vp))
    }
    fn tabs(&self) -> Vec<String> {
        vec!["a".into(), "b".into(), "c".into()]
    }
    fn active_tab(&self) -> usize {
        2
    }
    fn select_tab(&mut self, index: usize) -> bool {
        index == 1
    }
    fn click_with(&mut self, vp: &Viewport, _m: &dyn Measure, x: i32, y: i32, ctrl: bool, shift: bool) -> Option<Viewport> {
        (ctrl && shift).then(|| vp.scrolled(x, y))
    }
    fn clickable_at(&mut self, _vp: &Viewport, _m: &dyn Measure, x: i32, y: i32) -> bool {
        (x, y) == (3, 4)
    }
    fn selectable(&mut self) -> Selectable<'_> {
        Selectable::Nothing
    }
    fn busy(&self) -> bool {
        true
    }
    fn capped(&self) -> bool {
        true
    }
    fn show_all(&self) -> Option<AllCost> {
        Some(AllCost::About(5))
    }
    fn show_all_here(&mut self) -> bool {
        true
    }
    fn inside_path(&self) -> Vec<String> {
        vec!["deep.txt".into()]
    }
    fn view_key(&self) -> Option<&'static str> {
        Some("pdf")
    }
    fn stop_before_exit(&self) -> bool {
        true
    }
    fn can_wrap(&self) -> bool {
        true
    }
    fn wrap_scroll(&mut self, vp: &Viewport, on: bool) -> Option<i32> {
        Some(vp.scroll_y + on as i32)
    }
    fn page_at(&self, vp: &Viewport) -> Option<usize> {
        Some(vp.scroll_y as usize)
    }
    fn page_count(&self) -> Option<usize> {
        Some(PAGES)
    }
    fn page_shape(&self, page: usize) -> Option<(f32, f32)> {
        Some((page as f32, 2.0))
    }
    fn draw_thumbnail(&mut self, f: &mut Frame, page: usize, rect: Rect, _m: &dyn Measure) {
        f.text(rect, format!("thumbnail {page}"), TextStyle::sized(10));
    }
    fn thumbnails_costly(&self) -> bool {
        true
    }
    fn page_scroll(&self, _vp: &Viewport, page: usize) -> Option<i32> {
        Some(page as i32 * 10)
    }
    fn media_key(&mut self, _key: PlayKey) -> bool {
        true
    }
    fn drag(&mut self, _vp: &Viewport, x: i32, y: i32) -> bool {
        (x, y) == (5, 6)
    }
    fn take_volume(&mut self) -> Option<u8> {
        Some(33)
    }
    fn settings_changed(&mut self, settings: &crate::settings::Settings) {
        TOLD.set(settings.max_rows);
    }
    fn repaint_after(&self) -> Option<u32> {
        Some(44)
    }
    fn servers_answered(&mut self, ask: u32, yes: bool) -> bool {
        ask == 9 && yes
    }
}

/// Checks that `doc`, a wrapper with a [`Probe`] in its place, answers as the probe does.
/// `own` names what the wrapper answers itself.
pub fn answers_as_the_probe(mut doc: Box<dyn Document>, own: &[&str]) {
    let vp = Viewport::new(800, 600).scrolled(0, 3);
    let m = &FixedMeasure;
    let of = |what: &str| !own.contains(&what);
    assert_eq!(doc.kind(), "probe");
    assert_eq!((doc.tabs().len(), doc.active_tab(), doc.select_tab(1)), (3, 2, true));
    let to = doc.click_with(&vp, m, 11, 12, true, true).expect("Ctrl and Shift go along");
    assert_eq!((to.scroll_x, to.scroll_y, to.width, to.height), (11, 12, 800, 600));
    assert!(doc.click(&vp, m, 11, 12).is_none());
    assert!(doc.clickable_at(&vp, m, 3, 4) && !doc.clickable_at(&vp, m, 4, 4));
    assert!(matches!(doc.selectable(), Selectable::Nothing));
    assert!(doc.busy() && doc.capped() && doc.stop_before_exit() && doc.thumbnails_costly());
    if of("show_all") {
        assert_eq!(doc.show_all(), Some(AllCost::About(5)));
    }
    assert!(doc.show_all_here());
    assert_eq!(doc.inside_path().last().map(String::as_str), Some("deep.txt"));
    assert_eq!(doc.view_key(), Some("pdf"));
    assert_eq!((doc.page_at(&vp), doc.page_count(), doc.page_shape(4)), (Some(3), Some(PAGES), Some((4.0, 2.0))));
    assert_eq!(doc.page_scroll(&vp, 6), Some(60));
    assert_eq!((doc.can_wrap(), doc.wrap_scroll(&vp, true), doc.wrap_scroll(&vp, false)), (true, Some(4), Some(3)));
    let mut f = Frame::new(Color::WHITE, Size::default(), Steps::for_viewport(&vp));
    doc.draw_thumbnail(&mut f, 5, Rect::new(0, 0, 9, 9), m);
    assert_eq!(f.texts(), ["thumbnail 5"]);
    assert!(doc.media_key(PlayKey::Toggle));
    assert!(doc.drag(&vp, 5, 6) && !doc.drag(&vp, 0, 0));
    assert_eq!((doc.take_volume(), doc.repaint_after()), (Some(33), Some(44)));
    TOLD.set(0);
    doc.settings_changed(&crate::settings::Settings { max_rows: 77, ..Default::default() });
    assert_eq!(TOLD.get(), 77);
    assert!(doc.servers_answered(9, true) && !doc.servers_answered(8, true));
}

#[test]
fn a_card_offering_show_all_answers_as_its_document() {
    answers_as_the_probe(show_all::offering(Box::new(Probe), AllCost::About(1)), &["show_all"]);
}

#[test]
fn the_linked_pictures_strip_answers_as_its_document() {
    let strip = link_strip::wrap(Box::new(Probe), vec!["\\\\nas".into()], false, Box::new(|_| Ok(link_strip::Reopened::Refused)));
    answers_as_the_probe(strip, &[]);
}

/// A method added to [`Document`] fails here until the probe answers it, and then (once it is
/// checked above) in each wrapper that doesn't pass it on.
#[test]
fn the_probe_answers_every_method() {
    let source = |s: &str, from: &str| -> Vec<String> {
        let body = &s[s.find(from).unwrap()..];
        let body = &body[..body.find("\n}\n").unwrap()];
        body.lines().filter_map(|l| l.strip_prefix("    fn ")).map(|l| l.split('(').next().unwrap().to_string()).collect()
    };
    let probe = source(include_str!("wrapped.rs"), "impl Document for Probe {");
    // How wrapping itself works, `click` (always `click_with`), and what is put back in place
    // of a file opened again (tests/archive_inside.rs).
    let not_asked = ["front", "front_mut", "front_viewport", "click", "take_inside", "put_inside"];
    for name in source(include_str!("mod.rs"), "pub trait Document {") {
        assert!(probe.contains(&name) || not_asked.contains(&name.as_str()), "Probe doesn't answer {name}");
    }
}
