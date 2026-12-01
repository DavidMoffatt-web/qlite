//! Text documents, tested through the document layer: given a file and a viewport,
//! which lines (or wrapped pieces of lines) are visible.

mod support;

use qlite::documents::{self, FixedMeasure, Measure, Nav, OpenContext, Viewport};
use support::TempDir;

fn open(dir: &TempDir, name: &str, bytes: &[u8]) -> Box<dyn documents::Document> {
    let p = dir.join(name);
    std::fs::write(&p, bytes).unwrap();
    documents::open(&p, &OpenContext::default())
}

#[test]
fn small_utf8_file_shows_its_lines() {
    let dir = TempDir::new("text");
    let mut doc = open(&dir, "notes.txt", "first line\nsecond line\r\nthird\n".as_bytes());
    assert_eq!(doc.kind(), "text");
    let f = doc.view(&Viewport::new(800, 400), &FixedMeasure);
    assert_eq!(f.texts(), vec!["first line", "second line", "third"]);
}

const ACCENTED: [&str; 3] = ["café crème", "naïve façade", "Øresund – 10 €"];

fn utf16(text: &str, big_endian: bool) -> Vec<u8> {
    let mut out = if big_endian { vec![0xFE, 0xFF] } else { vec![0xFF, 0xFE] };
    for u in text.encode_utf16() {
        out.extend(if big_endian { u.to_be_bytes() } else { u.to_le_bytes() });
    }
    out
}

fn shows_accented(bytes: &[u8]) {
    let dir = TempDir::new("text");
    let mut doc = open(&dir, "enc.txt", bytes);
    assert_eq!(doc.view(&Viewport::new(800, 400), &FixedMeasure).texts(), ACCENTED);
}

#[test]
fn utf8_without_bom() {
    shows_accented(ACCENTED.join("\n").as_bytes());
}

#[test]
fn utf8_with_bom() {
    shows_accented(&[b"\xEF\xBB\xBF", ACCENTED.join("\r\n").as_bytes()].concat());
}

#[test]
fn utf16_little_endian() {
    shows_accented(&utf16(&ACCENTED.join("\r\n"), false));
}

#[test]
fn utf16_big_endian() {
    shows_accented(&utf16(&(ACCENTED.join("\n") + "\n"), true));
}

#[test]
fn invalid_utf8_falls_back_to_the_ansi_codepage() {
    // Windows-1252 bytes, as Notepad saves "ANSI" on a Western-European system.
    let ansi: &[u8] = b"caf\xE9 cr\xE8me\r\nna\xEFve fa\xE7ade\r\n\xD8resund \x96 10 \x80\r\n";
    shows_accented(ansi);
}

/// Whether every text item fits its rect's width.
fn rows_fit(f: &documents::Frame) -> bool {
    f.items.iter().all(|i| match i {
        documents::Item::Text { rect, text, style } => FixedMeasure.text_width(text.trim_end(), style) <= rect.w,
        _ => true,
    })
}

const LONG: &str = "the quick brown fox jumps over the lazy dog and keeps running far beyond the edge of any window";

#[test]
fn long_lines_wrap_at_word_boundaries_and_rewrap_on_resize() {
    let dir = TempDir::new("text");
    let mut doc = open(&dir, "wrap.txt", format!("{LONG}\nafter\n").as_bytes());

    let wide = doc.view(&Viewport::new(2000, 400), &FixedMeasure);
    assert_eq!(wide.texts(), vec![LONG, "after"]);

    let narrow = doc.view(&Viewport::new(300, 400), &FixedMeasure);
    let t = narrow.texts();
    assert!(t.len() > 3, "wrapped into several rows: {t:?}");
    assert_eq!(t.last(), Some(&"after"));
    assert!(rows_fit(&narrow), "every row fits the window: {t:?}");
    let words: Vec<&str> = t[..t.len() - 1].iter().flat_map(|r| r.split_whitespace()).collect();
    assert_eq!(words, LONG.split(' ').collect::<Vec<_>>(), "rows break between words, none lost");

    let narrower = doc.view(&Viewport::new(200, 400), &FixedMeasure);
    assert!(narrower.texts().len() > t.len(), "resizing narrower re-wraps into more rows");
    assert!(rows_fit(&narrower));
}

#[test]
fn a_word_longer_than_the_window_is_broken() {
    let dir = TempDir::new("text");
    let word = "x".repeat(200);
    let mut doc = open(&dir, "word.txt", word.as_bytes());
    let f = doc.view(&Viewport::new(300, 400), &FixedMeasure);
    assert!(f.texts().len() > 1 && rows_fit(&f), "{:?}", f.texts());
    assert_eq!(f.texts().concat(), word);
}

#[test]
fn scrolling_counts_wrapped_rows() {
    let dir = TempDir::new("text");
    // 1000 lines that each wrap into several rows at 300 px, then a marker.
    let body: String = (0..1000).map(|i| format!("{i} {LONG}\n")).collect::<String>() + "THE END\n";
    let mut doc = open(&dir, "wrapped.log", body.as_bytes());
    let vp = Viewport::new(300, 400);
    let mut f = doc.view(&vp, &FixedMeasure);
    let rows_per_line = f.texts().iter().position(|r| r.starts_with("1 ")).unwrap() as i32;
    assert!(rows_per_line > 1);

    // Scrolling down by the rows of 500 lines brings line 500 to the top.
    f = doc.view(&vp.scrolled(0, f.steps.line_y * rows_per_line * 500), &FixedMeasure);
    assert!(f.texts()[..2].iter().any(|r| r.starts_with("500 ")), "{:?}", f.texts());
    for _ in 0..4 {
        let end = vp.navigate(Nav::End, &f.steps, f.extent);
        f = doc.view(&end, &FixedMeasure);
    }
    assert_eq!(f.texts().last(), Some(&"THE END"));
}

#[test]
fn a_huge_file_shows_its_first_lines_without_reading_the_rest() {
    let dir = TempDir::new("text");
    let p = dir.join("huge.log");
    std::fs::write(&p, "first\nsecond\n").unwrap();
    // 8 GB, sparse: reading it all would take far longer than the test is allowed.
    std::fs::OpenOptions::new().write(true).open(&p).unwrap().set_len(8 << 30).unwrap();
    let mut doc = documents::open(&p, &OpenContext::default());
    assert_eq!(doc.kind(), "text");
    let vp = Viewport::new(800, 600);
    let f = doc.view(&vp, &FixedMeasure);
    assert_eq!(&f.texts()[..2], ["first", "second"]);
    assert!(f.extent.height > 100 * vp.height, "the extent estimates the unseen rest: {:?}", f.extent);
    let next = doc.view(&vp.navigate(Nav::PageDown, &f.steps, f.extent), &FixedMeasure);
    assert!(!next.texts().is_empty());
}

#[test]
fn a_huge_line_is_shown_in_pieces_without_decoding_all_of_it() {
    let dir = TempDir::new("text");
    // 4 MB on one line (a log with no breaks, say), with an accented letter on every chunk.
    let line = "é,abc ".repeat((4 << 20) / 7);
    let mut doc = open(&dir, "min.log", format!("{line}\nlast\n").as_bytes());
    let vp = Viewport::new(800, 600);
    let f = doc.view(&vp, &FixedMeasure);
    assert!(f.texts()[0].starts_with("é,abc é,abc"), "{:?}", f.texts()[0]);
    assert!(rows_fit(&f));
    let mut f = f;
    for _ in 0..4 {
        f = doc.view(&vp.navigate(Nav::End, &f.steps, f.extent), &FixedMeasure);
    }
    assert_eq!(f.texts().last(), Some(&"last"));
    assert!(!f.texts().concat().contains('\u{FFFD}'), "no character split between pieces");
}

fn numbered(n: usize) -> String {
    (0..n).map(|i| format!("line {i}\n")).collect()
}

#[test]
fn scrolling_down_moves_the_visible_lines() {
    let dir = TempDir::new("text");
    let mut doc = open(&dir, "big.log", numbered(10_000).as_bytes());
    let vp = Viewport::new(600, 300);
    let top = doc.view(&vp, &FixedMeasure);
    assert_eq!(top.texts()[0], "line 0");
    assert!(!top.texts().contains(&"line 100"));

    let f = doc.view(&vp.scrolled(0, top.steps.line_y * 5_000), &FixedMeasure);
    let t = f.texts();
    // Line 5000 is at the top, give or take the page margin peeking out a sliver of the line above.
    assert!(t[..2].contains(&"line 5000"), "{t:?}");
    assert!(t.contains(&"line 5005") && !t.contains(&"line 4998") && !t.contains(&"line 5100"), "{t:?}");
}

#[test]
fn end_shows_the_last_line_and_nothing_after_it() {
    let dir = TempDir::new("text");
    let mut doc = open(&dir, "big.log", numbered(10_000).as_bytes());
    let vp = Viewport::new(600, 300);
    let mut f = doc.view(&vp, &FixedMeasure);
    // Extent may be an estimate until the end has been seen; End converges within a few paints.
    let mut end = vp;
    for _ in 0..4 {
        end = vp.navigate(Nav::End, &f.steps, f.extent);
        f = doc.view(&end, &FixedMeasure);
    }
    let t = f.texts();
    assert_eq!(t.last(), Some(&"line 9999"), "{t:?}");
    assert_eq!(end.navigate(Nav::End, &f.steps, f.extent), end, "extent is exact once the end is seen");
}
