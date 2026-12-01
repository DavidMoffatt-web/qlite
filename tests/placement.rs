//! Where a Preview opens: where it was left, or (first time) beside Explorer, or centred on
//! Explorer's monitor.

use qlite::placement::{place, Monitor, DEFAULT_SIZE};
use qlite::settings::WindowRect;

fn r(x: i32, y: i32, width: i32, height: i32) -> WindowRect {
    WindowRect { x, y, width, height }
}

/// A 1920x1080 monitor at 100% with a 40 px taskbar at the bottom.
fn primary() -> Monitor {
    Monitor { area: r(0, 0, 1920, 1080), work: r(0, 0, 1920, 1040), scale: 1.0 }
}

/// A 2560x1440 monitor at 150%, to the right of the primary.
fn second() -> Monitor {
    Monitor { area: r(1920, 0, 2560, 1440), work: r(1920, 0, 2560, 1400), scale: 1.5 }
}

#[test]
fn the_default_size_is_1100_by_800_at_100_percent() {
    assert_eq!(DEFAULT_SIZE, (1100, 800));
}

#[test]
fn a_preview_reopens_where_it_was_left() {
    let saved = r(300, 120, 900, 700);
    assert_eq!(place(Some(saved), Some(r(0, 0, 700, 900)), &[primary(), second()]), saved);
    let on_second = r(2500, 200, 1200, 900);
    assert_eq!(place(Some(on_second), None, &[primary(), second()]), on_second);
}

#[test]
fn a_placement_on_a_monitor_that_is_gone_is_treated_as_a_first_run() {
    let saved = r(2500, 200, 1200, 900);
    let explorer = r(0, 100, 700, 900);
    assert_eq!(place(Some(saved), Some(explorer), &[primary()]), r(700, 100, 1100, 800));
}

#[test]
fn the_first_preview_opens_to_the_right_of_explorer_when_there_is_room() {
    let explorer = r(0, 100, 700, 900);
    assert_eq!(place(None, Some(explorer), &[primary()]), r(700, 100, 1100, 800));
}

#[test]
fn it_opens_to_the_left_when_only_the_left_has_room() {
    let explorer = r(1200, 50, 720, 900);
    assert_eq!(place(None, Some(explorer), &[primary()]), r(100, 50, 1100, 800));
}

#[test]
fn beside_explorer_it_is_moved_up_to_stay_above_the_taskbar() {
    let explorer = r(0, 600, 700, 400);
    assert_eq!(place(None, Some(explorer), &[primary()]), r(700, 240, 1100, 800));
}

#[test]
fn with_no_room_beside_a_maximised_explorer_it_is_centred_on_that_monitor() {
    let explorer = r(-8, -8, 1936, 1056);
    assert_eq!(place(None, Some(explorer), &[primary(), second()]), r(410, 120, 1100, 800));
}

#[test]
fn it_opens_on_explorers_monitor_at_that_monitors_scale() {
    // Maximised on the 150% monitor: 1650x1200 device pixels, centred there.
    let explorer = r(1920, 0, 2560, 1400);
    assert_eq!(place(None, Some(explorer), &[primary(), second()]), r(1920 + 455, 100, 1650, 1200));
}

#[test]
fn on_a_small_screen_the_preview_shrinks_to_fit() {
    let small = Monitor { area: r(0, 0, 1024, 768), work: r(0, 0, 1024, 728), scale: 1.0 };
    assert_eq!(place(None, None, &[small]), r(0, 0, 1024, 728));
}

#[test]
fn with_no_explorer_window_it_is_centred_on_the_primary_monitor() {
    assert_eq!(place(None, None, &[primary(), second()]), r(410, 120, 1100, 800));
}

#[test]
fn a_new_preview_steps_off_a_pinned_window_on_its_spot() {
    use qlite::placement::cascade;
    let at = r(100, 100, 1100, 800);
    // Nothing pinned, or pinned elsewhere: unchanged.
    assert_eq!(cascade(at, &[], 30), at);
    assert_eq!(cascade(at, &[r(500, 300, 900, 700)], 30), at);
    // Pinned on the spot (or a pixel off it): 30 down and right.
    assert_eq!(cascade(at, &[r(100, 100, 1100, 800)], 30), r(130, 130, 1100, 800));
    assert_eq!(cascade(at, &[r(102, 99, 1100, 800)], 30), r(130, 130, 1100, 800));
    // Two pinned windows already cascaded: past both, whatever order they're listed in.
    assert_eq!(cascade(at, &[r(130, 130, 1100, 800), r(100, 100, 1100, 800)], 30), r(160, 160, 1100, 800));
}
