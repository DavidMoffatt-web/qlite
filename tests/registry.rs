//! Dispatch by file type, and the File card for anything without a format.

mod support;

use qlite::documents::{self, FixedMeasure, OpenContext, Viewport};
use std::path::Path;
use support::TempDir;

#[test]
fn unknown_type_opens_a_file_card_naming_the_file() {
    let dir = TempDir::new("reg");
    let p = dir.join("notes.unknownext");
    std::fs::write(&p, b"\x00\x01binary\x02").unwrap();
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

#[test]
fn a_file_of_no_known_type_that_looks_like_text_opens_as_text() {
    let dir = TempDir::new("sniff");
    let cases: &[(&str, &[u8])] = &[
        ("README", b"# Project\n\nSome words.\n"),
        (".bashrc", b"export PATH=$PATH:~/bin\n"),
        ("App.astro", b"---\nconst a = 1;\n---\n<div/>\n"),
        ("build.sbt", "plugins { id 'java' } // caf\u{e9}\n".as_bytes()),
        ("ansi.unknownext", b"caf\xe9 cr\xe8me\r\n\tindented\n"),
        ("colour.out", b"\x1b[31mred\x1b[0m\n"),
        ("utf16.unknownext", b"\xff\xfeh\x00i\x00"),
    ];
    for (name, bytes) in cases {
        let p = dir.join(name);
        std::fs::write(&p, bytes).unwrap();
        assert_eq!(documents::type_of(&p), "other", "{name}: the Helper goes by the name alone");
        assert_eq!(documents::open(&p, &OpenContext::default()).kind(), "text", "{name}");
        let off = OpenContext { types: qlite::settings::TypeSet::default().without("text"), ..OpenContext::default() };
        assert_eq!(documents::open(&p, &off).kind(), "file-card", "{name}: text switched off");
    }
}

#[test]
fn binary_and_empty_files_of_no_known_type_stay_file_cards() {
    let dir = TempDir::new("sniff-bin");
    let mut noisy = b"MZ".to_vec();
    noisy.extend((0u8..=255).cycle().take(4000).filter(|&c| c != 0));
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("tool.bin", b"MZ\x90\x00\x03\x00".to_vec()),
        ("noisy.dat", noisy),
        ("empty", Vec::new()),
    ];
    for (name, bytes) in cases {
        let p = dir.join(name);
        std::fs::write(&p, bytes).unwrap();
        assert_eq!(documents::open(&p, &OpenContext::default()).kind(), "file-card", "{name}");
    }
    // A folder named like a file is a folder.
    let d = dir.join("folder.unknownext");
    std::fs::create_dir(&d).unwrap();
    assert_eq!(documents::open(&d, &OpenContext::default()).kind(), "folder");
}

#[test]
fn text_is_told_from_binary_by_its_start() {
    assert!(documents::looks_like_text(b"plain words\r\n"));
    assert!(documents::looks_like_text("\u{feff}bom".as_bytes()));
    assert!(!documents::looks_like_text(b""));
    assert!(!documents::looks_like_text(b"PK\x03\x04\x14\x00"));
    let mut mostly = vec![b'a'; 990];
    mostly.extend_from_slice(&[0x01; 10]);
    assert!(documents::looks_like_text(&mostly), "1% control characters is still text");
    mostly.push(0x02);
    mostly.push(0x02);
    assert!(!documents::looks_like_text(&mostly));
}
