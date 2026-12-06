//! Arrow-key browsing while a Preview is open, and recovery from a Viewer that died.

use qlite::helper::{Action, Event, Helper, Key, Selection, FIRST_SETTLE, RECHECK, RELEASE_SETTLE, SETTLE};
use std::path::PathBuf;

fn file(name: &str) -> PathBuf {
    PathBuf::from(format!("C:\\Users\\u\\Documents\\{name}"))
}

/// Space, then the shell answers with `sel`.
fn space(h: &mut Helper, sel: Selection) -> Vec<Action> {
    assert_eq!(h.handle(Event::Key(Key::Space)), vec![Action::ReadSelection]);
    h.handle(Event::Selected(sel))
}

/// A Preview of `name` is open.
fn previewing(name: &str) -> Helper {
    let mut h = Helper::new();
    assert_eq!(space(&mut h, Selection::One(file(name))), vec![Action::Show(file(name))]);
    h
}

/// An arrow key, the pause, then the shell answers with `sel`.
fn arrow(h: &mut Helper, sel: Selection) -> Vec<Action> {
    assert_eq!(h.handle(Event::Key(Key::Arrow)), vec![Action::Wait(FIRST_SETTLE)]);
    assert_eq!(h.handle(Event::Settled), vec![Action::ReadSelection]);
    h.handle(Event::Selected(sel))
}

#[test]
fn the_pause_is_about_100_ms() {
    assert!((80..=150).contains(&SETTLE.as_millis()), "{SETTLE:?}");
}

#[test]
fn the_first_read_comes_sooner_than_the_pause_and_holding_still_waits_the_full_pause() {
    assert!(FIRST_SETTLE < SETTLE && RELEASE_SETTLE < SETTLE && RECHECK < SETTLE);
    // Key repeat arrives about every 33 ms at the fastest setting; the first read must not
    // be so late that it is not worth it, nor the held pause so short that repeats slip past.
    assert!(SETTLE.as_millis() >= 3 * 33);
}

#[test]
fn arrowing_to_another_file_shows_it_in_the_open_preview() {
    let mut h = previewing("a.pdf");
    assert_eq!(arrow(&mut h, Selection::One(file("b.xlsx"))), vec![Action::Show(file("b.xlsx"))]);
    assert_eq!(arrow(&mut h, Selection::One(file("c.pdf"))), vec![Action::Show(file("c.pdf"))]);
    // Still open: Esc closes it.
    assert_eq!(h.handle(Event::Key(Key::Escape)), vec![Action::Close]);
}

#[test]
fn holding_an_arrow_only_shows_the_file_where_it_stops() {
    let mut h = previewing("a.pdf");
    // Key repeat: every press restarts the pause, and nothing is read or shown meanwhile.
    assert_eq!(h.handle(Event::Key(Key::Arrow)), vec![Action::Wait(FIRST_SETTLE)]);
    for _ in 0..10 {
        assert_eq!(h.handle(Event::ArrowRepeat), vec![Action::Wait(SETTLE)]);
    }
    assert_eq!(h.handle(Event::Settled), vec![Action::ReadSelection]);
    assert_eq!(h.handle(Event::Selected(Selection::One(file("k.pdf")))), vec![Action::Show(file("k.pdf"))]);
    // Let go: the file where it stopped is read once more, quickly, and nothing changes.
    assert_eq!(h.handle(Event::ArrowReleased), vec![Action::Wait(RELEASE_SETTLE)]);
    assert_eq!(h.handle(Event::Settled), vec![Action::ReadSelection]);
    assert_eq!(h.handle(Event::Selected(Selection::One(file("k.pdf")))), vec![]);
    // One pause, one read: a second Settled for the same pause does nothing.
    assert_eq!(h.handle(Event::Settled), vec![]);
}

#[test]
fn arrows_with_no_preview_open_are_left_to_explorer() {
    let mut h = Helper::new();
    assert_eq!(h.handle(Event::Key(Key::Arrow)), vec![]);
    assert_eq!(h.handle(Event::Settled), vec![]);
}

#[test]
fn arrowing_onto_the_same_file_or_off_any_single_file_keeps_the_preview() {
    let mut h = previewing("a.pdf");
    // e.g. the first item of the folder, arrowed upwards: selection unchanged.
    // The first read may have been too early for Explorer: it asks once more, then gives up.
    assert_eq!(arrow(&mut h, Selection::One(file("a.pdf"))), vec![Action::Wait(RECHECK)]);
    assert_eq!(h.handle(Event::Settled), vec![Action::ReadSelection]);
    assert_eq!(h.handle(Event::Selected(Selection::One(file("a.pdf")))), vec![]);
    assert_eq!(h.handle(Event::Settled), vec![]);
    // Shift-free arrowing cannot select several, but a stale or empty answer must not close it.
    assert_eq!(arrow(&mut h, Selection::Nothing), vec![]);
    assert_eq!(arrow(&mut h, Selection::Many), vec![]);
    assert_eq!(h.handle(Event::Key(Key::Escape)), vec![Action::Close]);
}

#[test]
fn escape_during_the_pause_closes_and_the_pause_is_forgotten() {
    let mut h = previewing("a.pdf");
    h.handle(Event::Key(Key::Arrow));
    assert_eq!(h.handle(Event::Key(Key::Escape)), vec![Action::Close]);
    assert_eq!(h.handle(Event::Settled), vec![]);
}

#[test]
fn space_during_the_pause_acts_on_the_selection_now() {
    let mut h = previewing("a.pdf");
    h.handle(Event::Key(Key::Arrow));
    // Space after arrowing onto b: b is shown at once, not closed.
    assert_eq!(space(&mut h, Selection::One(file("b.pdf"))), vec![Action::Show(file("b.pdf"))]);
    assert_eq!(h.handle(Event::Settled), vec![]);
}

#[test]
fn the_preview_closed_by_the_user_stops_browsing() {
    let mut h = previewing("a.pdf");
    h.handle(Event::ViewerGone);
    assert_eq!(h.handle(Event::Key(Key::Arrow)), vec![]);
}

mod crash_recovery {
    //! A crash is seen the moment the Viewer's process ends, so the Preview comes straight
    //! back as a File card for the file that broke it.
    use super::*;

    #[test]
    fn a_crash_brings_the_preview_back_as_a_card_for_the_file_at_once() {
        let mut h = previewing("evil.pdf");
        assert_eq!(h.handle(Event::ViewerCrashed), vec![Action::ShowFailed(file("evil.pdf"))]);
        // That card is the open Preview: Space on the same file closes it.
        assert_eq!(space(&mut h, Selection::One(file("evil.pdf"))), vec![Action::Close]);
        // And afterwards the file is tried for real again.
        assert_eq!(space(&mut h, Selection::One(file("evil.pdf"))), vec![Action::Show(file("evil.pdf"))]);
    }

    #[test]
    fn the_card_follows_the_selection_like_any_preview() {
        let mut h = previewing("evil.pdf");
        h.handle(Event::ViewerCrashed);
        assert_eq!(arrow(&mut h, Selection::One(file("next.pdf"))), vec![Action::Show(file("next.pdf"))]);
        assert_eq!(h.handle(Event::Key(Key::Escape)), vec![Action::Close]);
    }

    #[test]
    fn a_second_crash_on_the_same_file_puts_up_no_card_so_nothing_respawns_in_a_loop() {
        let mut h = previewing("evil.pdf");
        h.handle(Event::ViewerCrashed);
        // The card's own Viewer dies too (or the file is tried again and kills another).
        assert_eq!(h.handle(Event::ViewerCrashed), vec![]);
        // The next Space reports it instead.
        assert_eq!(space(&mut h, Selection::One(file("evil.pdf"))), vec![Action::ShowFailed(file("evil.pdf"))]);
    }

    #[test]
    fn after_a_repeated_crash_another_file_previews_normally() {
        let mut h = previewing("evil.pdf");
        h.handle(Event::ViewerCrashed);
        h.handle(Event::ViewerCrashed);
        assert_eq!(space(&mut h, Selection::One(file("ok.pdf"))), vec![Action::Show(file("ok.pdf"))]);
    }

    #[test]
    fn arrowing_back_onto_the_file_after_a_repeated_crash_shows_its_card() {
        let mut h = previewing("evil.pdf");
        h.handle(Event::ViewerCrashed);
        h.handle(Event::ViewerCrashed);
        assert_eq!(arrow(&mut h, Selection::One(file("evil.pdf"))), vec![Action::ShowFailed(file("evil.pdf"))]);
    }

    #[test]
    fn a_crash_of_a_different_file_still_gets_its_card() {
        let mut h = previewing("evil.pdf");
        h.handle(Event::ViewerCrashed);
        arrow(&mut h, Selection::One(file("worse.pdf")));
        assert_eq!(h.handle(Event::ViewerCrashed), vec![Action::ShowFailed(file("worse.pdf"))]);
    }

    #[test]
    fn a_crash_with_no_preview_open_does_nothing() {
        let mut h = Helper::new();
        assert_eq!(h.handle(Event::ViewerCrashed), vec![]);
        assert_eq!(h.handle(Event::Key(Key::Arrow)), vec![]);
    }
}

#[test]
fn a_slow_explorer_is_caught_by_the_recheck() {
    let mut h = previewing("a.pdf");
    // The first read still sees a.pdf (Explorer had not moved yet); the recheck sees b.pdf.
    assert_eq!(arrow(&mut h, Selection::One(file("a.pdf"))), vec![Action::Wait(RECHECK)]);
    assert_eq!(h.handle(Event::Settled), vec![Action::ReadSelection]);
    assert_eq!(h.handle(Event::Selected(Selection::One(file("b.pdf")))), vec![Action::Show(file("b.pdf"))]);
}

#[test]
fn releasing_with_no_preview_open_does_nothing() {
    let mut h = Helper::new();
    assert_eq!(h.handle(Event::ArrowRepeat), vec![]);
    assert_eq!(h.handle(Event::ArrowReleased), vec![]);
}
