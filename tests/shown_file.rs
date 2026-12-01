//! The shown file: swap, reload, pin and unpin on real files, and what a pinned window
//! ignores. Copy-vs-map is per Preview (in its `OpenContext`), so these run in parallel.

mod support;

use qlite::{
    documents::{FixedMeasure, Nav, OpenContext},
    handover::{Unpin, MAX_PINNED},
    shown::{Pin, ShownFile},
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
