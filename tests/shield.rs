//! The shield in the Preview's corner: green when the Preview runs in the AppContainer,
//! crossed out when it doesn't, with a hint saying what that means and why.

use qlite::documents::shield::{cross_points, shield_rows, wrap, Protection, Shield};
use qlite::documents::{FixedMeasure, Frame, Size, Steps, TextStyle, Viewport};

#[test]
fn the_hint_says_protected_or_why_not() {
    assert!(Protection::Contained.hint().starts_with("Protected"));
    let locked = Protection::LockedDown("an AppContainer can't read qlite.exe in C:\\q.".into()).hint();
    assert!(locked.starts_with("Not protected"), "{locked}");
    assert!(locked.ends_with("Why: an AppContainer can't read qlite.exe in C:\\q."), "{locked}");
    assert!(!Protection::LockedDown(String::new()).hint().contains("Why"));
    assert!(Protection::Open("the safety lock is off".into()).hint().starts_with("Unprotected"));
}

#[test]
fn the_shield_is_square_at_the_top_and_pointed_at_the_bottom() {
    let rows = shield_rows(12, 14);
    assert_eq!(rows.len(), 14);
    assert_eq!(rows[0], (0, 0));
    let insets: Vec<i32> = rows.iter().map(|r| r.1).collect();
    assert!(insets.windows(2).all(|w| w[0] <= w[1]), "{insets:?}");
    assert_eq!(*insets.last().unwrap(), 5, "{insets:?}");
}

#[test]
fn the_cross_runs_corner_to_corner() {
    let pts = cross_points(12, 14);
    for corner in [(0, 0), (11, 0), (0, 13), (11, 13)] {
        assert!(pts.contains(&corner), "{corner:?}");
    }
}

#[test]
fn a_long_hint_wraps_at_spaces() {
    let style = TextStyle::sized(12);
    let lines = wrap(&Protection::LockedDown("x".into()).hint(), 200, &style, &FixedMeasure);
    assert!(lines.len() > 2);
    assert!(lines.iter().all(|l| FixedMeasure.text_width_ok(l, &style, 200)));
}

trait Fits {
    fn text_width_ok(&self, text: &str, style: &TextStyle, max: i32) -> bool;
}
impl Fits for FixedMeasure {
    fn text_width_ok(&self, text: &str, style: &TextStyle, max: i32) -> bool {
        use qlite::documents::Measure;
        !text.contains(' ') || self.text_width(text, style) <= max
    }
}

#[test]
fn the_shield_sits_left_of_the_pin_button_and_says_why_on_hover() {
    let vp = Viewport::new(800, 600);
    let shield = Shield::place(&vp, Some(700));
    assert!(!shield.is_empty());
    assert!(shield.hit(690, 15));
    assert!(!shield.hit(705, 15));
    let mut f = Frame::new(qlite::documents::Color::WHITE, Size::default(), Steps::for_viewport(&vp));
    shield.draw(&mut f, &vp, &Protection::LockedDown("because".into()), true, &FixedMeasure);
    assert!(f.texts().join(" ").contains("Why: because."));
    let mut quiet = Frame::new(qlite::documents::Color::WHITE, Size::default(), Steps::for_viewport(&vp));
    shield.draw(&mut quiet, &vp, &Protection::Contained, false, &FixedMeasure);
    assert!(quiet.texts().is_empty());
    // Too narrow a window: no shield.
    assert!(Shield::place(&Viewport::new(100, 600), None).is_empty());
}
