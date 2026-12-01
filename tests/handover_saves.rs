//! What a Viewer may ask the Helper to save in the settings file, and what the Helper refuses.

use qlite::documents::ViewMode;
use qlite::handover::{parse_view, parse_window, view_message, window_message};
use qlite::settings::{WindowRect, VIEWS};

#[test]
fn a_placement_survives_the_trip() {
    for r in [WindowRect { x: 10, y: 20, width: 800, height: 600 }, WindowRect { x: -1920, y: -40, width: 1, height: 1 }] {
        assert_eq!(parse_window(&window_message(r)), Some(r));
    }
}

#[test]
fn a_placement_that_is_not_four_sensible_numbers_is_refused() {
    for bad in ["", "1,2,3", "1,2,3,4,5", "1,2,0,4", "1,2,3,-4", "9999999,0,10,10", "0,0,10,2000000", "a,b,c,d", "1,2,3,4\n[types]", "1, 2, 3, 4"] {
        assert_eq!(parse_window(bad), None, "{bad:?}");
    }
}

#[test]
fn every_view_choice_survives_the_trip() {
    for &(key, _) in VIEWS {
        for mode in [ViewMode::Fill, ViewMode::Fit] {
            assert_eq!(parse_view(&view_message(key, mode)), Some((key, mode)));
        }
    }
}

#[test]
fn a_view_choice_for_anything_else_is_refused() {
    for bad in ["", "pdf", "pdf=", "pdf=wide", "theme=fill", "sandbox=fill", "pdf=fill\nsandbox = false", "=fit"] {
        assert_eq!(parse_view(bad), None, "{bad:?}");
    }
}
