//! The shown file: swap, reload, pin and unpin on real files, and what a pinned window
//! ignores. Copy-vs-map is per Preview (in its `OpenContext`), so these run in parallel.

mod support;

use std::path::PathBuf;

use qlite::{
    documents::{FixedMeasure, Nav, OpenContext},
    handover::{How, Unpin, MAX_PINNED},
    host_frame::HostSpec,
    settings::WindowRect,
    shown::{Arrival, FrameChange, Left, Pin, ShownFile},
};
use support::TempDir;

fn lines(n: usize) -> String {
    (0..n).map(|i| format!("line {i}\n")).collect()
}

/// A Preview of `path` that has painted once and paged down, so it has a scroll position.
fn scrolled(path: &std::path::Path) -> ShownFile {
    let mut shown = ShownFile::open(path, OpenContext::default(), false);
    shown.preview_mut().paint(400, 300, &FixedMeasure);
    shown.preview_mut().navigate(Nav::PageDown);
    shown.preview_mut().paint(400, 300, &FixedMeasure);
    assert!(shown.preview().viewport().scroll_y > 0);
    shown
}

#[test]
fn opens_the_file_with_its_name_as_title() {
    let dir = TempDir::new("shown-open");
    let p = dir.join("notes.txt");
    std::fs::write(&p, "hello\n").unwrap();
    let shown = ShownFile::open(&p, OpenContext::default(), false);
    assert_eq!(shown.preview().document().kind(), "text");
    assert_eq!(shown.title(), "notes.txt");
    assert_eq!(shown.window_title(), "notes.txt - qlite");
    assert_eq!(shown.previews(), 1);
    assert!(!shown.pinned());
}

#[test]
fn after_a_failed_viewer_shows_a_card_instead() {
    let dir = TempDir::new("shown-failed");
    let p = dir.join("bad.txt");
    std::fs::write(&p, "hello\n").unwrap();
    let shown = ShownFile::open(&p, OpenContext::default(), true);
    assert_eq!(shown.preview().document().kind(), "file-card");
}

#[test]
fn swap_shows_the_new_file_at_the_top() {
    let dir = TempDir::new("shown-swap");
    let (a, b) = (dir.join("a.txt"), dir.join("b.txt"));
    std::fs::write(&a, lines(500)).unwrap();
    std::fs::write(&b, lines(500)).unwrap();
    let mut shown = scrolled(&a);
    assert!(shown.swap(&b));
    assert_eq!(shown.path(), b.as_path());
    assert_eq!(shown.title(), "b.txt");
    assert_eq!(shown.previews(), 2);
    assert_eq!(shown.preview().viewport().scroll_y, 0);
}

#[test]
fn reload_keeps_the_scroll_position_and_sees_the_new_contents() {
    let dir = TempDir::new("shown-reload");
    let p = dir.join("log.txt");
    std::fs::write(&p, lines(500)).unwrap();
    let mut shown = scrolled(&p);
    let at = shown.preview().viewport().scroll_y;
    std::fs::write(&p, lines(800)).unwrap();
    shown.reload();
    assert_eq!(shown.preview().viewport().scroll_y, at);
    assert_eq!(shown.previews(), 1, "a reload is the same Preview of the same file");
}

#[test]
fn reloading_a_deleted_file_says_it_was_moved_or_deleted() {
    let dir = TempDir::new("shown-gone");
    let p = dir.join("gone.txt");
    std::fs::write(&p, "soon gone\n").unwrap();
    let mut shown = ShownFile::open(&p, OpenContext::default(), false);
    assert_eq!(shown.pin(0), Pin::Pinned { reloaded: true });
    std::fs::remove_file(&p).unwrap();
    shown.reload();
    assert_eq!(shown.preview().document().kind(), "file-card");
    assert_eq!(shown.path(), p.as_path(), "the window keeps its file");
}

#[test]
fn pinning_a_mapped_file_reopens_it_as_a_copy_so_editors_can_save() {
    let dir = TempDir::new("shown-pin-copy");
    let p = dir.join("notes.txt");
    std::fs::write(&p, lines(500)).unwrap();
    let mut shown = scrolled(&p);
    let at = shown.preview().viewport().scroll_y;
    assert_eq!(shown.pin(0), Pin::Pinned { reloaded: true });
    assert!(shown.pinned());
    assert_eq!(shown.window_title(), "Pinned: notes.txt - qlite");
    assert_eq!(shown.preview().viewport().scroll_y, at, "pinning keeps the position");
    // Reloads while pinned stay copies: pinning again would have nothing to reopen.
    shown.reload();
    assert_eq!(shown.unpin(false), Unpin::BecomeLive);
    assert_eq!(shown.pin(0), Pin::Pinned { reloaded: false });
}

#[test]
fn pinning_a_file_that_was_never_mapped_reopens_nothing() {
    let dir = TempDir::new("shown-pin-unmapped");
    let p = dir.join("empty.txt");
    std::fs::write(&p, "").unwrap();
    let mut shown = ShownFile::open(&p, OpenContext::default(), false);
    assert_eq!(shown.pin(0), Pin::Pinned { reloaded: false });
}

#[test]
fn a_pinned_window_maps_nothing_until_unpinned() {
    let dir = TempDir::new("shown-unpin-map");
    let (a, b) = (dir.join("a.txt"), dir.join("b.txt"));
    std::fs::write(&a, lines(50)).unwrap();
    std::fs::write(&b, lines(50)).unwrap();
    let mut shown = ShownFile::open(&a, OpenContext::default(), false);
    shown.pin(0);
    assert_eq!(shown.unpin(false), Unpin::BecomeLive);
    assert!(!shown.pinned());
    // Live again: the next file is mapped, so pinning it reopens it as a copy.
    assert!(shown.swap(&b));
    assert_eq!(shown.pin(0), Pin::Pinned { reloaded: true });
}

#[test]
fn the_pin_cap_refuses_a_fourth_window() {
    let dir = TempDir::new("shown-cap");
    let p = dir.join("a.txt");
    std::fs::write(&p, "a\n").unwrap();
    let mut shown = ShownFile::open(&p, OpenContext::default(), false);
    assert_eq!(shown.pin(MAX_PINNED), Pin::Refused);
    assert!(!shown.pinned());
    assert_eq!(shown.window_title(), "a.txt - qlite");
    assert!(matches!(shown.pin(MAX_PINNED - 1), Pin::Pinned { .. }));
}

#[test]
fn a_pinned_window_keeps_its_file_and_ignores_the_selection() {
    let dir = TempDir::new("shown-pinned-rules");
    let (a, b) = (dir.join("a.txt"), dir.join("b.txt"));
    std::fs::write(&a, "a\n").unwrap();
    std::fs::write(&b, "b\n").unwrap();
    let mut shown = ShownFile::open(&a, OpenContext::default(), false);
    assert!(shown.closes_on_space() && shown.remembers_place());
    assert!(!shown.reloads_on_change() && !shown.trims_when_inactive());
    assert!(!shown.shows_pinned(&a), "the live Preview is not a pinned window");

    shown.pin(0);
    assert!(!shown.swap(&b), "a pinned window takes no hand-over");
    assert_eq!(shown.path(), a.as_path());
    assert_eq!(shown.previews(), 1);
    assert!(!shown.closes_on_space() && !shown.remembers_place());
    assert!(shown.reloads_on_change() && shown.trims_when_inactive());
    let upper = std::path::PathBuf::from(a.to_string_lossy().to_uppercase());
    assert!(shown.shows_pinned(&upper), "paths compare as Windows does, ignoring case");
    assert!(!shown.shows_pinned(&b));
}

#[test]
fn unpinning_with_a_live_preview_open_closes_the_window() {
    let dir = TempDir::new("shown-unpin-close");
    let p = dir.join("a.txt");
    std::fs::write(&p, "a\n").unwrap();
    let mut shown = ShownFile::open(&p, OpenContext::default(), false);
    shown.pin(0);
    assert_eq!(shown.unpin(true), Unpin::Close);
    assert!(shown.pinned(), "a window about to close changes nothing");
}

#[test]
fn reload_stays_on_the_sheet_that_was_shown() {
    use support::Cell;
    let dir = TempDir::new("shown-reload-sheet");
    let p = dir.join("book.xlsx");
    let sheet = |t: &'static str| vec![vec![Cell::S(t)]];
    support::write_xlsx(&p, &[("One", sheet("a")), ("Two", sheet("b")), ("Three", sheet("c"))]);
    let mut shown = ShownFile::open(&p, OpenContext::default(), false);
    assert!(shown.preview_mut().document_mut().select_tab(2));
    shown.reload();
    assert_eq!(shown.preview().document().active_tab(), 2, "same sheet after F5");
    // A sheet added in front of it: found again by its name.
    support::write_xlsx(&p, &[("New", sheet("n")), ("One", sheet("a")), ("Two", sheet("b")), ("Three", sheet("c"))]);
    assert!(matches!(shown.pin(0), Pin::Pinned { .. }));
    shown.reload();
    assert_eq!(shown.preview().document().active_tab(), 3, "same sheet name after a save");
}

mod settings {
    //! Settings changed while a Preview runs: what takes effect at once, and what waits for the
    //! next open.
    use super::*;
    use qlite::documents::{shield::Protection, theme::Choice, ViewMode};
    use qlite::preview::{Hit, Press};
    use qlite::settings::Settings;

    fn parse(text: &str) -> Settings {
        Settings::parse(text).settings
    }

    /// A Preview started with the settings in `text`, as the Viewer starts one.
    fn started(path: &std::path::Path, text: &str) -> ShownFile {
        let settings = parse(text);
        let ctx = settings.open_context(None);
        ShownFile::open(path, ctx, false).with_settings(settings, Some(Protection::Contained))
    }

    fn csv(dir: &TempDir, name: &str) -> std::path::PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, "a,b\n1,2\n").unwrap();
        p
    }

    /// Eight empty slides.
    fn slides(dir: &TempDir, name: &str) -> std::path::PathBuf {
        let ns = r#"xmlns:office="o" xmlns:style="s" xmlns:fo="f" xmlns:draw="d" xmlns:svg="v" xmlns:presentation="p" xmlns:text="t""#;
        let pages = (0..8).map(|n| format!(r#"<draw:page draw:name="{n}"/>"#)).collect::<String>();
        let content = format!("<office:document-content {ns}><office:body><office:presentation>{pages}</office:presentation></office:body></office:document-content>");
        let p = dir.join(name);
        support::write_zip(&p, &[("mimetype", b"application/vnd.oasis.opendocument.presentation"), ("content.xml", content.as_bytes())]);
        p
    }

    #[test]
    fn the_next_file_opens_with_the_new_settings_and_this_one_stays() {
        let dir = TempDir::new("shown-settings-swap");
        let (a, b) = (csv(&dir, "a.csv"), csv(&dir, "b.csv"));
        let mut shown = started(&a, "");
        let kind = shown.preview().document().kind();
        assert!(!shown.apply_settings(parse("[types]\ncsv = false\n")), "nothing on screen changes");
        assert_eq!(shown.preview().document().kind(), kind);
        assert!(shown.swap(&b));
        assert_eq!(shown.preview().document().kind(), "file-card");
        // And back on.
        shown.apply_settings(parse(""));
        assert!(shown.swap(&a));
        assert_eq!(shown.preview().document().kind(), kind);
    }

    #[test]
    fn opening_the_same_file_again_takes_the_new_settings() {
        let dir = TempDir::new("shown-settings-reload");
        let a = csv(&dir, "a.csv");
        let off = "[types]\ncsv = false\n";
        let mut shown = started(&a, "");
        shown.apply_settings(parse(off));
        shown.reload();
        assert_eq!(shown.preview().document().kind(), "file-card", "F5");
        let mut shown = started(&a, "");
        assert!(matches!(shown.pin(0), Pin::Pinned { .. }));
        shown.apply_settings(parse(off));
        shown.reload();
        assert_eq!(shown.preview().document().kind(), "file-card", "a pinned window's file was saved");
        assert!(shown.pinned());
    }

    #[test]
    fn a_pinned_window_still_copies_files_after_a_settings_change() {
        let dir = TempDir::new("shown-settings-pinned");
        let a = dir.join("a.txt");
        std::fs::write(&a, lines(5)).unwrap();
        let mut shown = started(&a, "");
        shown.pin(0);
        shown.apply_settings(parse("[sheet]\nmax_rows = 5\n"));
        shown.reload();
        // Not mapped: an editor can cut it short in place, and unpinning finds a copy.
        shown.unpin(false);
        assert_eq!(shown.pin(0), Pin::Pinned { reloaded: false });
    }

    #[test]
    fn the_shield_shows_and_goes_at_once() {
        let dir = TempDir::new("shown-settings-shield");
        let a = csv(&dir, "a.csv");
        let on = "[security]\nshield = true\n";
        let mut shown = started(&a, "");
        let shield_seen = |s: &mut ShownFile| {
            s.preview_mut().paint(400, 300, &FixedMeasure);
            (0..400).any(|x| s.preview().button_at(x, 12) == Some(Hit::Shield))
        };
        assert!(!shield_seen(&mut shown));
        assert!(shown.apply_settings(parse(on)), "repaints");
        assert!(shield_seen(&mut shown));
        assert!(!shown.apply_settings(parse(on)), "already there");
        assert!(shown.apply_settings(parse("")));
        assert!(!shield_seen(&mut shown));
        // A bench run or a refusal has no shield to show.
        let mut bare = ShownFile::open(&a, OpenContext::default(), false).with_settings(Settings::default(), None);
        bare.apply_settings(parse(on));
        assert!(!shield_seen(&mut bare));
    }

    #[test]
    fn the_window_keeps_its_own_place_and_knows_the_new_theme() {
        let dir = TempDir::new("shown-settings-window");
        let a = csv(&dir, "a.csv");
        let mut shown = started(&a, "[window]\nx = 1\ny = 2\nwidth = 300\nheight = 400\n");
        let place = shown.settings().window;
        assert!(place.is_some());
        shown.apply_settings(parse("[view]\ntheme = \"dark\"\n"));
        assert_eq!((shown.settings().window, shown.settings().theme), (place, Choice::Dark));
    }

    #[test]
    fn fill_or_fit_and_thumbnails_wait_for_the_next_open() {
        let dir = TempDir::new("shown-settings-view");
        let (a, b) = (slides(&dir, "a.odp"), slides(&dir, "b.odp"));
        for f5 in [true, false] {
            let mut shown = started(&a, "[view]\npptx = \"fit\"\n");
            assert_eq!(shown.preview().document().view_key(), Some("pptx"));
            shown.apply_settings(parse("[view]\npptx = \"fill\"\nthumbnails = false\n"));
            assert_eq!(shown.preview().viewport().mode, ViewMode::Fit, "the slides on show stay");
            if f5 {
                shown.reload();
            } else {
                assert!(shown.swap(&b));
            }
            assert_eq!(shown.preview().viewport().mode, ViewMode::Fill);
            assert_eq!(shown.toggle_thumbnails(), Some(true), "they were off");
        }
    }

    #[test]
    fn a_reload_that_changes_fill_or_fit_stays_on_the_same_page() {
        let dir = TempDir::new("shown-settings-page");
        let mut shown = started(&slides(&dir, "a.odp"), "[view]\npptx = \"fit\"\n");
        for _ in 0..3 {
            shown.preview_mut().paint(900, 400, &FixedMeasure);
            shown.preview_mut().navigate(Nav::PageDown);
        }
        shown.preview_mut().paint(900, 400, &FixedMeasure);
        let page = |s: &ShownFile| s.preview().document().page_at(&s.preview().viewport());
        let at = page(&shown);
        assert!(at.is_some_and(|p| p > 0), "{at:?}");
        shown.apply_settings(parse("[view]\npptx = \"fill\"\n"));
        shown.reload();
        assert_eq!(shown.preview().viewport().mode, ViewMode::Fill);
        shown.preview_mut().paint(900, 400, &FixedMeasure);
        assert_eq!(page(&shown), at);
    }

    #[test]
    fn line_wrap_follows_the_settings_from_the_next_open_and_w_holds_for_the_next_file() {
        let dir = TempDir::new("shown-settings-wrap");
        let write = |name: &str| {
            let p = dir.join(name);
            std::fs::write(&p, (0..500).map(|i| format!("{i} {}\n", "word ".repeat(60))).collect::<String>()).unwrap();
            p
        };
        let (a, b) = (write("a.txt"), write("b.txt"));
        let mut shown = started(&a, "");
        shown.preview_mut().paint(400, 300, &FixedMeasure);
        for _ in 0..20 {
            shown.preview_mut().navigate(Nav::PageDown);
        }
        let first = |s: &mut ShownFile| s.preview_mut().paint(400, 300, &FixedMeasure).0.texts().iter().find_map(|t| t.split(' ').next().unwrap().parse::<i32>().ok());
        shown.apply_settings(parse("[view]\nwrap = false\n"));
        assert!(shown.preview().viewport().wrap, "the text on show stays");
        shown.reload();
        assert!(!shown.preview().viewport().wrap);
        assert!(first(&mut shown).is_some_and(|n| n > 20), "and at the same place");
        assert_eq!(shown.preview_mut().toggle_wrap(), Press::SaveWrap(true));
        shown.note_wrap(true);
        assert!(shown.swap(&b));
        assert!(shown.preview().viewport().wrap);
    }

    #[test]
    fn a_choice_made_in_this_window_holds_for_its_next_file() {
        let dir = TempDir::new("shown-settings-own");
        let (a, b) = (slides(&dir, "a.odp"), slides(&dir, "b.odp"));
        let mut shown = started(&a, "");
        let Press::SaveView(key, mode) = shown.preview_mut().toggle_view() else { panic!("a choice to save") };
        shown.note_view(key, mode);
        assert_eq!(shown.toggle_thumbnails(), Some(false));
        shown.swap(&b);
        assert_eq!((key, shown.preview().viewport().mode), ("pptx", mode));
        assert!(!shown.settings().thumbnails);
    }
}

/// A Preview of `name` in a new folder, and the paths of it and another file there.
fn two_files(name: &str) -> (TempDir, ShownFile, PathBuf, PathBuf) {
    let dir = TempDir::new(name);
    let (a, b) = (dir.join("a.txt"), dir.join("b.txt"));
    std::fs::write(&a, "a\n").unwrap();
    std::fs::write(&b, "b\n").unwrap();
    let shown = ShownFile::open(&a, OpenContext::default(), false);
    (dir, shown, a, b)
}

const PLACE: WindowRect = WindowRect { x: 10, y: 20, width: 800, height: 600 };
const FRAME: WindowRect = WindowRect { x: 500, y: 50, width: 400, height: 300 };

fn wisp() -> HostSpec {
    HostSpec::parse(r"frame=500,50,400,300;theme=dark;ready=Local\wisp-ready;closed=Local\wisp-closed")
}

#[test]
fn a_host_gets_the_preview_in_its_frame_moves_it_and_hears_it_close_once() {
    let (_dir, mut shown, a, b) = two_files("shown-host-life");
    // Opened with the spec on its command line.
    assert_eq!(shown.enter_host(wisp(), PLACE), None);
    assert_eq!(shown.host().and_then(|h| h.ready.as_deref()), Some(r"Local\wisp-ready"));
    // The launcher's selection moves, with a spec and without: the same frame, and no `closed`.
    assert_eq!(shown.arrive(How::Switch, &b, Some(wisp())), Arrival::Show(FrameChange::Enter(wisp())));
    assert_eq!(shown.enter_host(wisp(), FRAME), None);
    assert!(shown.swap(&b));
    assert_eq!(shown.arrive(How::Switch, &a, None), Arrival::Show(FrameChange::Stay));
    assert!(shown.swap(&a));
    // Its key again on the same file closes it.
    assert_eq!(shown.arrive(How::Toggle, &a, Some(wisp())), Arrival::Close);
    shown.retire();
    let left = shown.leave_host();
    assert_eq!(left, Some(Left { closed: Some(r"Local\wisp-closed".into()), before: PLACE }));
    assert_eq!(shown.leave_host(), None, "closed is said once");
    // Closed: a switch does nothing, a toggle on the same file opens it again.
    assert_eq!(shown.arrive(How::Switch, &b, None), Arrival::Ignore);
    assert_eq!(shown.arrive(How::Toggle, &a, Some(wisp())), Arrival::Show(FrameChange::Enter(wisp())));
}

#[test]
fn a_hosted_preview_has_no_pin_no_place_and_the_hosts_theme() {
    let (_dir, mut shown, _, b) = two_files("shown-host-rules");
    assert!(shown.can_pin() && shown.remembers_place() && shown.follows_theme());
    shown.enter_host(wisp(), PLACE);
    assert!(!shown.can_pin() && !shown.remembers_place() && !shown.follows_theme());
    assert!(shown.lingers(), "the next file reuses its Viewer");
    assert_eq!(shown.pin(0), Pin::Refused);
    shown.leave_host();
    assert!(shown.can_pin() && shown.remembers_place() && shown.follows_theme());
    assert!(shown.swap(&b));
    assert!(matches!(shown.pin(0), Pin::Pinned { .. }));
}

#[test]
fn a_file_from_explorer_takes_the_preview_out_of_the_frame_and_tells_the_host() {
    let (_dir, mut shown, _, b) = two_files("shown-host-explorer");
    shown.enter_host(wisp(), PLACE);
    assert_eq!(shown.arrive(How::Show, &b, None), Arrival::Show(FrameChange::Leave));
    let left = shown.leave_host().unwrap();
    assert_eq!(left.closed.as_deref(), Some(r"Local\wisp-closed"));
    assert_eq!(left.before, PLACE);
}

#[test]
fn another_hosts_frame_tells_the_first_host() {
    let (_dir, mut shown, ..) = two_files("shown-host-other");
    shown.enter_host(wisp(), PLACE);
    let other = HostSpec::parse(r"frame=0,0,300,300;closed=Local\other-closed");
    assert_eq!(shown.enter_host(other, FRAME).as_deref(), Some(r"Local\wisp-closed"));
    assert_eq!(shown.leave_host().unwrap().before, PLACE, "back to where it was before any host");
}

#[test]
fn a_host_asking_for_the_file_already_in_an_ordinary_preview_gets_it_in_its_frame() {
    let (_dir, shown, a, _) = two_files("shown-host-same");
    assert_eq!(shown.arrive(How::Toggle, &a, Some(wisp())), Arrival::Show(FrameChange::Enter(wisp())));
    assert_eq!(shown.arrive(How::Toggle, &a, None), Arrival::Close, "without a host it closes");
}

#[test]
fn a_bench_run_never_pins_waits_or_remembers_its_place() {
    let (_dir, mut shown, ..) = two_files("shown-bench");
    shown.set_bench();
    assert!(!shown.can_pin() && !shown.lingers() && !shown.remembers_place());
}
