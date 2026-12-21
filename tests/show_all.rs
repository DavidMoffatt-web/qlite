//! "Show all" on previews that stop at a cap: which documents offer it and at what cost, the
//! button and its question in the Preview, and the shown file opening again with every part
//! for that preview only.

mod support;

use std::io::Write;

use qlite::{
    documents::{self, show_all::AllCost, Color, Document, FixedMeasure, Frame, Host, Item, Measure, OpenContext, Rect, Size, Steps, Viewport},
    preview::Preview,
    shown::ShownFile,
};
use support::{write_xlsx, Cell::*, TempDir};

fn ctx(show_all: bool) -> OpenContext {
    OpenContext { host: Host::INLINE, show_all, ..OpenContext::default() }
}

/// Views `doc` at the top and at the very bottom (a sheet then has every row up to its cap).
fn view_all(doc: &mut dyn Document) -> Frame {
    let mut f = doc.view(&Viewport::new(800, 600), &FixedMeasure);
    // Until the end stays put: a sheet's extent grows once the rows read after the first
    // paint are in, and a flow's once it has laid out what it only estimated.
    for _ in 0..20 {
        let next = doc.view(&Viewport::new(800, 600).scrolled(0, (f.extent.height - 600).max(0)), &FixedMeasure);
        let settled = next.extent == f.extent;
        f = next;
        if settled {
            break;
        }
    }
    f
}

fn texts(f: &Frame) -> Vec<String> {
    f.texts().into_iter().map(str::to_string).collect()
}

/// The centre of the text item that starts with `start` in `f`.
fn find(f: &Frame, start: &str) -> Option<(i32, i32)> {
    f.items.iter().find_map(|i| match i {
        Item::Text { rect, text, .. } if text.starts_with(start) => Some((rect.x + rect.w / 2, rect.y + rect.h / 2)),
        _ => None,
    })
}

// ---------------------------------------------------------------------------------------------
// Which documents offer it.

#[test]
fn a_sheet_past_its_row_cap_offers_show_all_and_then_shows_every_row() {
    let dir = TempDir::new("all-sheet");
    let p = dir.join("long.xlsx");
    write_xlsx(&p, &[("S", (0..700).map(|r| vec![N(r as f64), S("text")]).collect())]);
    let capped = OpenContext { max_rows: 300, ..ctx(false) };
    let mut doc = documents::open(&p, &capped);
    view_all(doc.as_mut());
    assert!(doc.capped());
    let cost = doc.show_all().expect("a capped sheet offers Show all");
    assert!(cost.bytes() > 0 && !cost.asks(), "{cost:?}");

    let all = OpenContext { max_rows: 300, ..ctx(true) };
    let mut doc = documents::open(&p, &all);
    let t = texts(&view_all(doc.as_mut()));
    assert!(t.contains(&"699".to_string()), "the last row shows: {t:?}");
    assert!(!doc.capped() && doc.show_all().is_none());
}

#[test]
fn a_sheet_inside_its_cap_offers_nothing() {
    let dir = TempDir::new("all-sheet-small");
    let p = dir.join("short.xlsx");
    write_xlsx(&p, &[("S", (0..20).map(|r| vec![N(r as f64)]).collect())]);
    let mut doc = documents::open(&p, &ctx(false));
    view_all(doc.as_mut());
    assert!(doc.show_all().is_none());
}

fn calendar(events: usize) -> String {
    let mut s = String::from("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n");
    for i in 0..events {
        s.push_str(&format!("BEGIN:VEVENT\r\nSUMMARY:Meeting {i}\r\nDTSTART:20260101T100000Z\r\nEND:VEVENT\r\n"));
    }
    s + "END:VCALENDAR\r\n"
}

#[test]
fn a_calendar_past_its_first_events_offers_show_all_about_the_rest() {
    let dir = TempDir::new("all-ics");
    let p = dir.join("many.ics");
    std::fs::write(&p, calendar(1000)).unwrap();
    let mut doc = documents::open(&p, &ctx(false));
    let cost = doc.show_all().expect("a calendar cut at 200 events offers Show all");
    assert!(matches!(cost, AllCost::About(n) if n > 0), "the rest's size is worked out: {cost:?}");
    let t = texts(&view_all(doc.as_mut()));
    assert!(t.iter().any(|t| t.contains("Only the first 200 events")), "{t:?}");

    let mut doc = documents::open(&p, &ctx(true));
    assert!(doc.show_all().is_none());
    let t = texts(&view_all(doc.as_mut()));
    assert!(t.iter().any(|t| t.contains("Meeting 999")), "the last event shows: {t:?}");
    assert!(!t.iter().any(|t| t.contains("Only the first")), "{t:?}");
}

#[test]
fn a_short_calendar_offers_nothing() {
    let dir = TempDir::new("all-ics-short");
    let p = dir.join("few.ics");
    std::fs::write(&p, calendar(5)).unwrap();
    assert!(documents::open(&p, &ctx(false)).show_all().is_none());
}

#[test]
fn an_address_book_past_its_first_contacts_offers_show_all() {
    let dir = TempDir::new("all-vcf");
    let p = dir.join("many.vcf");
    let s: String = (0..700).map(|i| format!("BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Person {i}\r\nEND:VCARD\r\n")).collect();
    std::fs::write(&p, s).unwrap();
    assert!(documents::open(&p, &ctx(false)).show_all().is_some());
    let mut doc = documents::open(&p, &ctx(true));
    assert!(doc.show_all().is_none());
    let t = texts(&view_all(doc.as_mut()));
    assert!(t.iter().any(|t| t.contains("Person 699")), "{t:?}");
}

#[test]
fn a_long_rtf_offers_show_all_and_then_shows_its_end() {
    let dir = TempDir::new("all-rtf");
    let p = dir.join("long.rtf");
    let mut s = String::from("{\\rtf1\\ansi ");
    for i in 0..15_000 {
        s.push_str(&format!("Paragraph {i}, long enough that fifteen thousand of them pass a million characters.\\par\n"));
    }
    s.push('}');
    std::fs::write(&p, &s).unwrap();
    let doc = documents::open(&p, &ctx(false));
    assert!(doc.capped());
    let cost = doc.show_all().expect("a cut-off RTF offers Show all");
    assert!(matches!(cost, AllCost::About(n) if n > 0), "{cost:?}");

    let mut doc = documents::open(&p, &ctx(true));
    assert!(!doc.capped() && doc.show_all().is_none());
    let t = texts(&view_all(doc.as_mut()));
    assert!(t.iter().any(|t| t.contains("Paragraph 14999")), "the last paragraph shows: {t:?}");
}

#[test]
fn a_big_compressed_log_offers_show_all_and_then_shows_its_end() {
    let dir = TempDir::new("all-gz");
    let p = dir.join("server.log.gz");
    let mut gz = flate2::write::GzEncoder::new(std::fs::File::create(&p).unwrap(), flate2::Compression::fast());
    let line = "2026-12-15 10:00:00 INFO request served in 12 ms from the cache\n";
    let lines = (5 << 20) / line.len() + 1000;
    for _ in 0..lines {
        gz.write_all(line.as_bytes()).unwrap();
    }
    gz.write_all(b"the very last line\n").unwrap();
    gz.finish().unwrap();

    let doc = documents::open(&p, &ctx(false));
    let cost = doc.show_all().expect("a log cut at 4 MB offers Show all");
    // The gzip trailer gives the size: about 1 MB more than the 4 MB shown.
    assert!(matches!(cost, AllCost::About(n) if (1 << 19..2 << 20).contains(&n)), "{cost:?}");

    let mut doc = documents::open(&p, &ctx(true));
    assert!(doc.show_all().is_none());
    let t = texts(&view_all(doc.as_mut()));
    assert!(t.iter().any(|t| t.contains("the very last line")), "{t:?}");
}

// ---------------------------------------------------------------------------------------------
// The button in the Preview.

const STEPS: Steps = Steps { line_x: 50, line_y: 20, page_y: 280, wheel_y: 60 };

/// A document that stopped at a cap and says what the rest would cost.
struct Capped(AllCost);

impl Document for Capped {
    fn kind(&self) -> &'static str {
        "capped"
    }

    fn view(&mut self, _vp: &Viewport, _m: &dyn Measure) -> Frame {
        Frame::new(Color::WHITE, Size { width: 800, height: 2000 }, STEPS)
    }

    fn show_all(&self) -> Option<AllCost> {
        Some(self.0)
    }
}

#[test]
fn the_button_says_the_cost_and_a_click_asks_for_every_part() {
    let mut p = Preview::new(Box::new(Capped(AllCost::About(30 << 20))));
    let (f, _) = p.paint(800, 600, &FixedMeasure);
    let (x, y) = find(&f, "Show all, may use about 30 MB").expect("the button shows the cost");
    assert!(y > 500, "at the bottom of the window: {y}");
    assert!(p.press(x, y, false, &FixedMeasure));
    assert!(p.take_show_all(), "under 200 MB a click is enough");
    assert!(!p.take_show_all(), "taken once");
}

#[test]
fn a_ctrl_click_on_the_button_is_a_click() {
    let mut p = Preview::new(Box::new(Capped(AllCost::About(30 << 20))));
    let (f, _) = p.paint(800, 600, &FixedMeasure);
    let (x, y) = find(&f, "Show all, may use").unwrap();
    assert!(p.ctrl_press(x, y, &FixedMeasure));
    assert!(p.take_show_all());
}

#[test]
fn over_200_mb_a_click_asks_first_and_cancel_puts_the_button_back() {
    let mut p = Preview::new(Box::new(Capped(AllCost::About(900 << 20))));
    let (f, _) = p.paint(800, 600, &FixedMeasure);
    let (x, y) = find(&f, "Show all, may use about 900 MB").unwrap();
    p.press(x, y, false, &FixedMeasure);
    assert!(!p.take_show_all(), "it asks first");
    let (f, _) = p.paint(800, 600, &FixedMeasure);
    assert!(find(&f, "Showing all of it may use about 900 MB of memory.").is_some(), "{:?}", f.texts());
    let (cx, cy) = find(&f, "Cancel").unwrap();
    p.press(cx, cy, false, &FixedMeasure);
    assert!(!p.take_show_all());
    let (f, _) = p.paint(800, 600, &FixedMeasure);
    assert!(find(&f, "Cancel").is_none());

    let (x, y) = find(&f, "Show all, may use").unwrap();
    p.press(x, y, false, &FixedMeasure);
    let (f, _) = p.paint(800, 600, &FixedMeasure);
    let (x, y) = f
        .items
        .iter()
        .find_map(|i| match i {
            Item::Text { rect, text, .. } if text == "Show all" => Some((rect.x + rect.w / 2, rect.y + rect.h / 2)),
            _ => None,
        })
        .unwrap();
    p.press(x, y, false, &FixedMeasure);
    assert!(p.take_show_all(), "the answer reads the rest");
}

#[test]
fn a_document_that_shows_everything_has_no_button() {
    struct Whole;
    impl Document for Whole {
        fn kind(&self) -> &'static str {
            "whole"
        }
        fn view(&mut self, _vp: &Viewport, _m: &dyn Measure) -> Frame {
            Frame::new(Color::WHITE, Size { width: 800, height: 600 }, STEPS)
        }
    }
    let mut p = Preview::new(Box::new(Whole));
    let (f, _) = p.paint(800, 600, &FixedMeasure);
    assert!(find(&f, "Show all").is_none());
    let _ = Rect::default();
}

// ---------------------------------------------------------------------------------------------
// The shown file.

#[test]
fn show_all_lasts_for_this_file_only() {
    let dir = TempDir::new("all-shown");
    let many = dir.join("many.ics");
    std::fs::write(&many, calendar(500)).unwrap();
    let other = dir.join("other.ics");
    std::fs::write(&other, calendar(500)).unwrap();

    let mut shown = ShownFile::open(&many, ctx(false), false);
    assert!(shown.preview().document().show_all().is_some());
    shown.show_all();
    assert!(shown.shows_all());
    assert!(shown.preview().document().show_all().is_none(), "opened again with every event");
    shown.reload();
    assert!(shown.preview().document().show_all().is_none(), "a reload keeps it");

    shown.swap(&other);
    assert!(!shown.shows_all());
    assert!(shown.preview().document().show_all().is_some(), "the next file opens capped");
}

#[test]
fn a_word_document_too_large_to_preview_quickly_offers_show_all() {
    let dir = TempDir::new("all-docx");
    let p = dir.join("long.docx");
    let para = r#"<w:p><w:r><w:t xml:space="preserve">A paragraph of a long report, written out many times over.</w:t></w:r></w:p>"#;
    let body: String = std::iter::repeat_n(para, (3 << 20) / para.len()).collect::<String>() + r#"<w:p><w:r><w:t>The end.</w:t></w:r></w:p>"#;
    let doc = format!(r#"<?xml version="1.0" encoding="UTF-8"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>{body}</w:body></w:document>"#);
    let ct = r#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#;
    let root = r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#;
    support::write_zip(&p, &[("[Content_Types].xml", ct.as_bytes()), ("_rels/.rels", root.as_bytes()), ("word/document.xml", doc.as_bytes())]);

    let mut card = documents::open(&p, &ctx(false));
    assert_eq!(card.kind(), "file-card");
    let t = texts(&card.view(&Viewport::new(800, 600), &FixedMeasure));
    assert!(t.iter().any(|t| t.contains("too large to preview quickly")), "{t:?}");
    let cost = card.show_all().expect("the card offers Show all");
    // About fifteen times the 3 MB part.
    assert!(matches!(cost, AllCost::About(n) if (40 << 20..50 << 20).contains(&n)), "{cost:?}");

    let mut doc = documents::open(&p, &ctx(true));
    assert_eq!(doc.kind(), "docx");
    assert!(doc.show_all().is_none());
    let t = texts(&view_all(doc.as_mut()));
    assert!(t.iter().any(|t| t == "The end."), "{t:?}");
}
