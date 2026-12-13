//! Zip archives: the files inside listed like a folder, read from the central directory only.

mod support;

use std::io::Write;

use qlite::documents::{self, Document, FixedMeasure, OpenContext, Viewport};
use support::TempDir;

fn open(p: &std::path::Path) -> Box<dyn Document> {
    documents::open(p, &OpenContext::default())
}

fn texts(doc: &mut Box<dyn Document>, vp: Viewport) -> Vec<String> {
    doc.view(&vp, &FixedMeasure).texts().into_iter().map(str::to_string).collect()
}

#[test]
fn a_zip_lists_its_files_with_paths_sizes_and_dates() {
    let dir = TempDir::new("zip");
    let p = dir.join("bundle.zip");
    let f = std::fs::File::create(&p).unwrap();
    let mut z = zip::ZipWriter::new(f);
    let when = zip::DateTime::from_date_and_time(2021, 3, 4, 12, 30, 0).unwrap();
    let opts = zip::write::SimpleFileOptions::default().last_modified_time(when);
    z.add_directory("docs/", opts).unwrap();
    z.start_file("docs/Readme.txt", opts).unwrap();
    z.write_all(&vec![b'x'; 2560]).unwrap();
    z.start_file("a.csv", opts.compression_method(zip::CompressionMethod::Deflated)).unwrap();
    z.write_all(b"a,b").unwrap();
    z.start_file("caf\u{e9}.txt", opts).unwrap();
    z.finish().unwrap();

    let mut doc = open(&p);
    assert_eq!(doc.kind(), "zip");
    let t = texts(&mut doc, Viewport::new(600, 400));
    let pos = |name: &str| t.iter().position(|s| s == name).unwrap_or_else(|| panic!("{name} missing: {t:?}"));
    assert!(pos("docs") < pos("Readme.txt"), "a folder above what it holds: {t:?}");
    assert!(pos("Readme.txt") < pos("a.csv"), "folders first: {t:?}");
    assert!(pos("a.csv") < pos("caf\u{e9}.txt"), "{t:?}");
    assert_eq!(t.iter().filter(|s| *s == "docs").count(), 1, "{t:?}");
    assert_eq!(t.first().map(String::as_str), Some("3 files in 1 folder, 2.5 KB"), "{t:?}");
    assert!(t.iter().any(|s| s == "2.5 KB"), "uncompressed size: {t:?}");
    assert!(t.iter().any(|s| s == "3 bytes"), "{t:?}");
    assert!(t.iter().any(|s| s == "2021-03-04 12:30"), "the stored local date as is: {t:?}");
}

#[test]
fn an_empty_zip_says_so() {
    let dir = TempDir::new("zip-empty");
    let p = dir.join("empty.zip");
    zip::ZipWriter::new(std::fs::File::create(&p).unwrap()).finish().unwrap();
    let mut doc = open(&p);
    assert_eq!(texts(&mut doc, Viewport::new(600, 400)), vec!["This zip file is empty"]);
}

#[test]
fn a_big_zip_shows_500_entries_and_counts_the_rest() {
    let dir = TempDir::new("zip-big");
    let p = dir.join("big.zip");
    let mut z = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
    let opts = zip::write::SimpleFileOptions::default();
    for i in 0..1203 {
        z.start_file(format!("f{i:04}.txt"), opts).unwrap();
    }
    z.finish().unwrap();
    let mut doc = open(&p);
    let all = texts(&mut doc, Viewport::new(600, 1_000_000));
    assert_eq!(all.iter().filter(|s| s.ends_with(".txt")).count(), 500);
    for _ in 0..200 {
        let t = texts(&mut doc, Viewport::new(600, 1_000_000));
        if t.last().map(String::as_str) == Some("and 703 more") {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("never counted: {:?}", texts(&mut doc, Viewport::new(600, 1_000_000)).last());
}

#[test]
fn a_file_that_is_not_a_zip_gets_a_file_card() {
    let dir = TempDir::new("zip-bad");
    let p = dir.join("fake.zip");
    std::fs::write(&p, b"not a zip at all").unwrap();
    let mut doc = open(&p);
    assert_eq!(doc.kind(), "file-card");
    let t = texts(&mut doc, Viewport::new(600, 400)).join("\n");
    assert!(t.contains("isn't an archive"), "{t}");
}
