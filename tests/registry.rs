//! Dispatch by file type, and the File card for anything without a format.

mod support;

use qlite::documents::{self, FixedMeasure, OpenContext, Viewport};
use std::path::Path;
use support::TempDir;

#[test]
fn unknown_type_opens_a_file_card_naming_the_file() {
    let dir = TempDir::new("reg");
    let p = dir.join("notes.unknownext");
    std::fs::write(&p, b"hello").unwrap();
    let mut doc = documents::open(&p, &OpenContext::default());
    assert_eq!(doc.kind(), "file-card");
    let t = doc.view(&Viewport::new(600, 400), &FixedMeasure).texts().join("\n");
    assert!(t.contains("notes.unknownext"), "{t}");
}

#[test]
fn unreadable_file_opens_a_file_card_with_the_reason() {
    let dir = TempDir::new("reg");
    let p = dir.join("gone.xlsx");
    let mut doc = documents::open(&p, &OpenContext::default());
    assert_eq!(doc.kind(), "file-card");
    let f = doc.view(&Viewport::new(600, 400), &FixedMeasure);
    let t = f.texts();
    assert!(t.contains(&"gone.xlsx"), "{t:?}");
    assert!(t.len() >= 2, "a reason follows the name: {t:?}");
}

#[test]
fn handles_reports_which_files_get_a_real_preview() {
    assert!(documents::handles(Path::new("C:/x/Book.XLSX")));
    assert!(documents::handles(Path::new("a.ods")));
    assert!(!documents::handles(Path::new("a.unknownext")));
    assert!(!documents::handles(Path::new("noext")));
}

#[test]
fn format_names_are_unique_and_extensions_unclaimed_twice() {
    let fs = documents::formats();
    let mut names: Vec<_> = fs.iter().map(|f| f.name).collect();
    let n = names.len();
    names.sort();
    names.dedup();
    assert_eq!(names.len(), n, "duplicate format name");
    let mut exts: Vec<_> = fs.iter().flat_map(|f| f.extensions.iter().copied()).collect();
    let n = exts.len();
    exts.sort();
    exts.dedup();
    assert_eq!(exts.len(), n, "an extension is claimed by two formats");
}
