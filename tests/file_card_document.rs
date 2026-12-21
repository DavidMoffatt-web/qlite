//! The File card: name, type, size, date and why there is no preview.

mod support;

use qlite::documents::{self, file_card, Document, FixedMeasure, OpenContext, Viewport};
use std::time::{Duration, SystemTime};
use support::TempDir;

fn texts(doc: &mut Box<dyn Document>) -> String {
    doc.view(&Viewport::new(600, 400), &FixedMeasure).texts().join("\n")
}

#[test]
fn an_unsupported_file_shows_its_name_type_size_and_date() {
    let dir = TempDir::new("card");
    let p = dir.join("Budget.unknownext");
    std::fs::write(&p, vec![0u8; 2560]).unwrap(); // binary: text would open as text
    // 2021-03-04 12:00:00 UTC
    let when = SystemTime::UNIX_EPOCH + Duration::from_secs(1_614_859_200);
    std::fs::File::options().write(true).open(&p).unwrap().set_modified(when).unwrap();

    let mut doc = documents::open(&p, &OpenContext::default());
    assert_eq!(doc.kind(), "file-card");
    let t = texts(&mut doc);
    assert!(t.contains("Budget.unknownext"), "{t}");
    assert!(t.contains("UNKNOWNEXT file"), "type: {t}");
    assert!(t.contains("2.5 KB"), "size: {t}");
    assert!(t.contains("2021-03-04"), "date: {t}");
    assert!(t.contains("No preview for .unknownext files"), "reason: {t}");
}

#[test]
fn sizes_read_naturally() {
    let dir = TempDir::new("card");
    for (len, want) in [(0usize, "0 bytes"), (1, "1 byte"), (999, "999 bytes"), (1024 * 1024 * 3, "3.0 MB")] {
        let p = dir.join(&format!("f{len}.zzz"));
        std::fs::write(&p, vec![0u8; len]).unwrap();
        let t = texts(&mut documents::open(&p, &OpenContext::default()));
        assert!(t.contains(want), "{len}: {t}");
    }
}

#[test]
fn a_missing_file_says_so_and_still_names_it() {
    let dir = TempDir::new("card");
    let p = dir.join("gone.zzz");
    let t = texts(&mut documents::open(&p, &OpenContext::default()));
    assert!(t.contains("gone.zzz"), "{t}");
    assert!(t.contains("can't be found"), "{t}");
}

#[test]
fn a_file_without_extension_is_just_a_file() {
    let dir = TempDir::new("card");
    let p = dir.join("BLOB");
    std::fs::write(&p, b"\x00\x01").unwrap(); // binary: text would open as text
    let t = texts(&mut documents::open(&p, &OpenContext::default()));
    assert!(t.lines().any(|l| l == "File"), "{t}");
}

#[test]
fn a_file_that_crashed_the_viewer_gets_a_card_saying_it_couldnt_be_previewed() {
    let dir = TempDir::new("card");
    let p = dir.join("evil.pdf");
    std::fs::write(&p, b"%PDF-1.7 broken").unwrap();
    let mut doc = file_card::couldnt_preview(&p);
    assert_eq!(doc.kind(), "file-card");
    let t = texts(&mut doc);
    assert!(t.contains("evil.pdf") && t.contains("PDF file"), "{t}");
    assert!(t.contains("couldn't be previewed"), "{t}");
}

#[test]
fn a_pinned_file_that_was_moved_or_deleted_says_so() {
    let dir = TempDir::new("card-moved");
    let p = dir.join("gone.xlsx");
    let mut doc = file_card::moved_or_deleted(&p);
    let t = texts(&mut doc);
    assert!(t.contains("gone.xlsx") && t.contains("moved or deleted"), "{t}");
}

#[test]
fn a_refused_file_says_why_and_reads_nothing() {
    let card = file_card::refused(std::path::Path::new(r"C:\nowhere\secret.pdf"), "apps in an AppContainer can't read qlite.exe.");
    let _ = card;
    let text = file_card::refused_text("apps in an AppContainer can't read qlite.exe.");
    assert!(text.starts_with("Not opened"));
    assert!(text.ends_with("can't read qlite.exe."));
    assert!(!file_card::refused_text("").contains(": ."));
}
