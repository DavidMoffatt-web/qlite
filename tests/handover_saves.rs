//! What a Viewer may ask the Helper to save in the settings file, and what the Helper refuses.

use qlite::documents::{theme::Choice, ViewMode};
use qlite::handover::{parse_save, save_message};
use qlite::settings::{Change, Settings, WindowRect, VIEWS};

#[test]
fn a_placement_survives_the_trip() {
    for r in [WindowRect { x: 10, y: 20, width: 800, height: 600 }, WindowRect { x: -1920, y: -40, width: 1, height: 1 }] {
        let change = Change::Window(r);
        assert_eq!(parse_save(&save_message(&change).unwrap()), Some(change));
    }
}

#[test]
fn a_placement_that_is_not_four_sensible_numbers_is_refused() {
    for bad in ["", "1,2,3", "1,2,3,4,5", "1,2,0,4", "1,2,3,-4", "9999999,0,10,10", "0,0,10,2000000", "a,b,c,d", "1,2,3,4\n[types]", "1, 2, 3, 4"] {
        assert_eq!(parse_save(&format!("window:{bad}")), None, "{bad:?}");
    }
}

#[test]
fn every_view_choice_survives_the_trip() {
    for &(key, _) in VIEWS {
        for mode in [ViewMode::Fill, ViewMode::Fit] {
            let change = Change::View(key, mode);
            assert_eq!(parse_save(&save_message(&change).unwrap()), Some(change));
        }
    }
}

#[test]
fn a_view_choice_for_anything_else_is_refused() {
    for bad in ["", "pdf", "pdf=", "pdf=wide", "theme=fill", "sandbox=fill", "pdf=fill\nsandbox = false", "=fit"] {
        assert_eq!(parse_save(&format!("view:{bad}")), None, "{bad:?}");
    }
}

#[test]
fn a_viewer_never_changes_the_theme() {
    // Only the tray changes the theme, so it never travels from a Viewer.
    assert_eq!(save_message(&Change::Theme(Choice::Dark)), None);
    for bad in ["theme:dark", "theme:\"dark\"", "", "window", "view", "pdf=fit", "1,2,3,4", "Window:1,2,3,4"] {
        assert_eq!(parse_save(bad), None, "{bad:?}");
    }
}

#[test]
fn a_volume_survives_the_trip() {
    for v in [0, 1, 37, 100] {
        let change = Change::Volume(v);
        assert_eq!(parse_save(&save_message(&change).unwrap()), Some(change));
    }
}

#[test]
fn a_volume_that_is_not_0_to_100_is_refused() {
    for bad in ["", "101", "255", "-1", "+5", " 5", "5 ", "50%", "0.5", "5\n[security]\nsandbox = false", "loud"] {
        assert_eq!(parse_save(&format!("volume:{bad}")), None, "{bad:?}");
    }
}

#[test]
fn the_settings_a_preview_goes_by_survive_the_trip() {
    use qlite::handover::{parse_settings, settings_message};
    use qlite::settings::Settings;
    let text = "[types]\nsheet = false\n[sheet]\nmax_rows = 7\nmax_cols = 8\n\
        [view]\ntheme = \"dark\"\npdf = \"fit\"\nthumbnails = false\n[wheel_turns_pages]\npptx = true\n\
        [media]\nautoplay = false\nvolume = 20\n[program]\nhash = true\nvirustotal = true\n\
        [keys]\npreview = \"ctrl+space\"\n[security]\nshield = true\ntrusted_servers = [\"fs01\", \"*.corp.local\"]\n";
    let loaded = Settings::parse(text);
    assert_eq!(loaded.problems, Vec::<String>::new());
    assert_eq!(parse_settings(&settings_message(&loaded.settings)), Some(loaded.settings));
    // All defaults is a message too, not an empty one.
    let defaults = settings_message(&Settings::default());
    assert!(!defaults.is_empty());
    assert_eq!(parse_settings(&defaults), Some(Settings::default()));
}

#[test]
fn what_isnt_a_previews_business_isnt_sent() {
    use qlite::handover::{parse_settings, settings_message};
    use qlite::settings::Settings;
    let s = Settings::parse("[security]\nsandbox = false\n[debug]\nenabled = true\n[window]\nx = 1\ny = 1\nwidth = 9\nheight = 9\n").settings;
    assert_eq!(parse_settings(&settings_message(&s)), Some(Settings::default()));
    for bad in ["", "[view]\ntheme = \"dark\"\n", "view:pdf=fit"] {
        assert_eq!(parse_settings(bad), None, "{bad:?}");
    }
}

#[test]
fn a_viewer_never_saves_a_page_wheel_switch() {
    assert_eq!(parse_save("wheel:pdf=true"), None);
}

#[test]
fn a_panes_choices_are_its_own() {
    use qlite::pane::{Host, HOSTS};
    for host in HOSTS {
        for change in [Change::PaneView(host, "pdf", ViewMode::Fit), Change::PaneThumbnails(host, false)] {
            assert_eq!(parse_save(&save_message(&change).unwrap()), Some(change));
        }
    }
    for bad in ["view-word:pdf=fit", "view-:pdf=fit", "view-outlook:theme=fit", "volume-outlook:5", "window-outlook:1,2,300,400", "thumbnails-outlook:maybe"] {
        assert_eq!(parse_save(bad), None, "{bad}");
    }

    let text = Change::PaneView(Host::Outlook, "pdf", ViewMode::Fit).apply(qlite::settings::DEFAULT_FILE);
    let text = Change::PaneThumbnails(Host::Outlook, false).apply(&text);
    let s = Settings::parse(&text).settings;
    assert_eq!(s.view_mode("pdf"), ViewMode::Fill, "Space keeps its own");
    assert!(s.thumbnails);
    assert_eq!(s.clone().in_pane(Host::Explorer).view_mode("pdf"), ViewMode::Fill);
    let outlook = s.clone().in_pane(Host::Outlook);
    assert_eq!((outlook.view_mode("pdf"), outlook.thumbnails), (ViewMode::Fit, false));

    let mut made = Settings::parse(qlite::settings::DEFAULT_FILE).settings;
    assert!(made.make(&Change::PaneView(Host::Outlook, "pdf", ViewMode::Fit), &[]));
    assert!(made.make(&Change::PaneThumbnails(Host::Outlook, false), &[]));
    assert_eq!(made, s, "as the file reads afterwards");
}
