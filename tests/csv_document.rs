//! CSV/TSV documents, tested through the document layer: given a file and a viewport,
//! which row/column labels and cell strings are visible.

mod support;

use std::{
    io::Write,
    time::{Duration, Instant},
};

use qlite::documents::{self, FixedMeasure, Nav, OpenContext, Viewport};
use support::TempDir;

fn open(dir: &TempDir, name: &str, bytes: &[u8]) -> Box<dyn documents::Document> {
    let p = dir.join(name);
    std::fs::write(&p, bytes).unwrap();
    documents::open(&p, &OpenContext::default())
}

fn texts(doc: &mut Box<dyn documents::Document>, vp: Viewport) -> Vec<String> {
    doc.view(&vp, &FixedMeasure).texts().into_iter().map(String::from).collect()
}

fn has(t: &[String], want: &str) -> bool {
    t.iter().any(|s| s == want)
}

#[test]
fn small_csv_shows_headers_and_cells() {
    let dir = TempDir::new("csv");
    let mut doc = open(&dir, "fruit.csv", b"name,qty\napple,3\npear,12.5\n");
    assert_eq!(doc.kind(), "csv");
    let t = texts(&mut doc, Viewport::new(800, 400));
    for want in ["A", "B", "1", "2", "3", "name", "qty", "apple", "pear", "12.5"] {
        assert!(has(&t, want), "missing {want:?} in {t:?}");
    }
    assert!(!has(&t, "4"), "row 4 does not exist: {t:?}");
    assert!(!has(&t, "C"), "column C does not exist: {t:?}");
}

#[test]
fn quoted_fields_keep_commas_quotes_and_line_breaks() {
    let dir = TempDir::new("csv");
    let csv = "id,note,after\r\n\
               1,\"Smith, John\",x\r\n\
               2,\"say \"\"hi\"\"\",y\r\n\
               3,\"line one\r\nline two\",z\r\n\
               4,plain,w\r\n";
    let mut doc = open(&dir, "quoted.csv", csv.as_bytes());
    let t = texts(&mut doc, Viewport::new(800, 400));
    for want in ["Smith, John", "say \"hi\"", "line one line two", "x", "y", "z", "plain", "w"] {
        assert!(has(&t, want), "missing {want:?} in {t:?}");
    }
    // The line break inside the quotes does not start a new row: 5 records, so no row 6.
    assert!(has(&t, "5") && !has(&t, "6"), "{t:?}");
    assert!(!has(&t, "line two\",z"), "{t:?}");
}

#[test]
fn tsv_splits_on_tabs_not_commas() {
    let dir = TempDir::new("csv");
    let mut doc = open(&dir, "table.tsv", b"city\tpopulation\nParis, France\t2102650\n");
    let t = texts(&mut doc, Viewport::new(800, 400));
    assert!(has(&t, "Paris, France") && has(&t, "2102650") && has(&t, "population"), "{t:?}");
    assert!(!has(&t, "C"), "two columns only: {t:?}");
}

fn numbered(rows: usize) -> String {
    (0..rows).map(|i| format!("row{i},{}\n", i * 10)).collect()
}

#[test]
fn scrolling_down_shows_the_rows_at_that_position() {
    let dir = TempDir::new("csv");
    let mut doc = open(&dir, "tall.csv", numbered(20_000).as_bytes());
    let vp = Viewport::new(500, 300);
    let top = doc.view(&vp, &FixedMeasure);
    assert!(top.texts().contains(&"row0"));
    assert!(!top.texts().contains(&"row100"));

    // 12,345 rows down: record 12,345 (row number 12,346) is the first visible row.
    let t = texts(&mut doc, vp.scrolled(0, top.steps.line_y * 12_345));
    assert!(has(&t, "row12345") && has(&t, "123450") && has(&t, "12346"), "{t:?}");
    assert!(has(&t, "row12355"), "{t:?}");
    assert!(!has(&t, "row12344") && !has(&t, "row0") && !has(&t, "row12400"), "{t:?}");

    // And back up again, through the index rather than a rescan.
    let t = texts(&mut doc, vp.scrolled(0, top.steps.line_y * 300));
    assert!(has(&t, "row300") && !has(&t, "row299"), "{t:?}");
}

#[test]
fn end_shows_the_last_row_and_nothing_after_it() {
    let dir = TempDir::new("csv");
    let mut doc = open(&dir, "tall.csv", numbered(5_000).as_bytes());
    let vp = Viewport::new(500, 300);
    let mut f = doc.view(&vp, &FixedMeasure);
    // The row count is an estimate until the end has been seen; End converges in a few paints.
    let mut end = vp;
    for _ in 0..4 {
        end = vp.navigate(Nav::End, &f.steps, f.extent);
        f = doc.view(&end, &FixedMeasure);
    }
    let t: Vec<&str> = f.texts();
    assert!(t.contains(&"row4999") && t.contains(&"5000") && !t.contains(&"5001"), "{t:?}");
    assert_eq!(end.navigate(Nav::End, &f.steps, f.extent), end, "extent is exact once the end is seen");
}

#[test]
fn a_1gb_csv_shows_its_first_rows_without_reading_the_file() {
    let dir = TempDir::new("csv");
    let p = dir.join("huge.csv");
    let mut f = std::fs::File::create(&p).unwrap();
    f.write_all(numbered(1_000).as_bytes()).unwrap();
    // The rest is a sparse 1 GB tail: reading it would take seconds, scanning ahead minutes.
    f.set_len(1 << 30).unwrap();
    drop(f);

    let started = Instant::now();
    let mut doc = documents::open(&p, &OpenContext::default());
    let t = texts(&mut doc, Viewport::new(1000, 700));
    let took = started.elapsed();
    assert_eq!(doc.kind(), "csv");
    assert!(has(&t, "row0") && has(&t, "row30") && has(&t, "300"), "{t:?}");
    assert!(took < Duration::from_millis(500), "first rows took {took:?}");
}

#[test]
fn empty_csv_opens_as_an_empty_grid() {
    let dir = TempDir::new("csv");
    let mut doc = open(&dir, "empty.csv", b"");
    assert_eq!(doc.kind(), "csv");
    let t = texts(&mut doc, Viewport::new(400, 300));
    assert!(!has(&t, "A") && !has(&t, "1"), "{t:?}");
}

#[test]
fn first_view_fills_the_window_even_when_the_header_is_long() {
    let dir = TempDir::new("csv");
    let mut body = format!("{},b\n", "h".repeat(400));
    for i in 0..30 {
        body += &format!("r{i},{i}\n");
    }
    let mut doc = open(&dir, "long-header.csv", body.as_bytes());
    let t = texts(&mut doc, Viewport::new(800, 400));
    // 400 px holds the header row plus about 18 rows of 20 px.
    assert!(has(&t, "r15") && has(&t, "17"), "{t:?}");
}

#[test]
fn copy_all_of_a_big_csv_stops_at_the_cell_cap() {
    let dir = TempDir::new("csv");
    let mut body = String::new();
    for r in 0..200_000 {
        body.push_str(&format!("{r},x\n"));
    }
    let mut pv = qlite::preview::Preview::new(open(&dir, "big.csv", body.as_bytes()));
    pv.paint(800, 400, &FixedMeasure);
    assert!(pv.select_all());
    let text = pv.copy(&FixedMeasure).unwrap();
    assert!(text.starts_with("0\tx\r\n1\tx\r\n"));
    assert_eq!(text.lines().count(), documents::grid::MAX_COPY_CELLS / 2);
}
