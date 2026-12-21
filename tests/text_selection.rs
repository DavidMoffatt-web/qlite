//! Selecting and copying text in a Preview: drag, Shift+click, double-click, Ctrl+A and Ctrl+C,
//! driven the way the window drives them, on real text, RTF and sheet documents.

mod support;

use qlite::{
    documents::{self, select::{Kind, COPY_CAP}, FixedMeasure, Frame, Item, Measure, Nav, OpenContext, Viewport},
    preview::{Click, Press, Preview},
};
use support::TempDir;

const W: i32 = 600;
const H: i32 = 300;

fn preview(dir: &TempDir, name: &str, bytes: &[u8]) -> Preview {
    let p = dir.join(name);
    std::fs::write(&p, bytes).unwrap();
    let mut pv = Preview::new(documents::open(&p, &OpenContext::default()));
    pv.paint(W, H, &FixedMeasure);
    pv
}

/// Window point of the boundary before character `k` of the first text item containing `needle`.
fn at(f: &Frame, needle: &str, k: usize) -> (i32, i32) {
    let (rect, text, style) = f
        .items
        .iter()
        .find_map(|i| match i {
            Item::Text { rect, text, style } if text.contains(needle) => Some((*rect, text.as_str(), *style)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no {needle:?} in {:?}", f.texts()));
    let start = text.find(needle).unwrap();
    let prefix: String = text[..start].chars().chain(needle.chars().take(k)).collect();
    (rect.x + FixedMeasure.text_width(&prefix, &style), rect.y + rect.h / 2)
}

fn drag(pv: &mut Preview, from: (i32, i32), to: (i32, i32)) {
    let _ = pv.press(from.0, from.1, Click::Plain, &FixedMeasure);
    pv.drag(to.0, to.1, &FixedMeasure);
}

fn frame(pv: &mut Preview) -> Frame {
    pv.paint(W, H, &FixedMeasure).0
}

#[test]
fn nothing_is_selected_or_copied_at_first() {
    let dir = TempDir::new("sel");
    let mut pv = preview(&dir, "a.txt", b"hello world\n");
    assert!(frame(&mut pv).marks.is_empty());
    assert_eq!(pv.copy(&FixedMeasure), None);
}

#[test]
fn dragging_within_a_line_copies_those_characters() {
    let dir = TempDir::new("sel");
    let mut pv = preview(&dir, "a.txt", b"hello brave new world\nsecond\n");
    let f = frame(&mut pv);
    drag(&mut pv, at(&f, "brave", 0), at(&f, "brave new", 9));
    assert_eq!(pv.copy(&FixedMeasure).as_deref(), Some("brave new"));
    // The highlight covers just those characters, on that line.
    let marks = frame(&mut pv).marks;
    assert_eq!(marks.len(), 1);
    let (x0, _) = at(&f, "brave", 0);
    let (x1, _) = at(&f, "brave new", 9);
    assert_eq!((marks[0].x, marks[0].right()), (x0, x1));
}

#[test]
fn dragging_backwards_selects_the_same_text() {
    let dir = TempDir::new("sel");
    let mut pv = preview(&dir, "a.txt", b"one two three\nfour five six\n");
    let f = frame(&mut pv);
    drag(&mut pv, at(&f, "five", 4), at(&f, "two", 0));
    assert_eq!(pv.copy(&FixedMeasure).as_deref(), Some("two three\r\nfour five"));
}

#[test]
fn shift_click_extends_the_selection() {
    let dir = TempDir::new("sel");
    let mut pv = preview(&dir, "a.txt", b"alpha beta\ngamma delta\n");
    let f = frame(&mut pv);
    let _ = pv.press(at(&f, "beta", 0).0, at(&f, "beta", 0).1, Click::Plain, &FixedMeasure);
    let (x, y) = at(&f, "gamma", 5);
    assert_eq!(pv.press(x, y, Click::Shift, &FixedMeasure), Press::Repaint);
    assert_eq!(pv.copy(&FixedMeasure).as_deref(), Some("beta\r\ngamma"));
}

#[test]
fn a_plain_click_clears_the_selection() {
    let dir = TempDir::new("sel");
    let mut pv = preview(&dir, "a.txt", b"alpha beta\n");
    let f = frame(&mut pv);
    drag(&mut pv, at(&f, "alpha", 0), at(&f, "beta", 4));
    let (x, y) = at(&f, "beta", 2);
    assert_eq!(pv.press(x, y, Click::Plain, &FixedMeasure), Press::Repaint, "repaints to clear the highlight");
    assert_eq!(pv.copy(&FixedMeasure), None);
    assert!(frame(&mut pv).marks.is_empty());
}

#[test]
fn double_click_selects_a_word() {
    let dir = TempDir::new("sel");
    let mut pv = preview(&dir, "a.txt", b"call foo_bar(42) now\n");
    let f = frame(&mut pv);
    let (x, y) = at(&f, "foo_bar", 3);
    assert_eq!(pv.press(x + 1, y, Click::Double, &FixedMeasure), Press::Repaint);
    assert_eq!(pv.copy(&FixedMeasure).as_deref(), Some("foo_bar"));
    let (x, y) = at(&f, "(", 0);
    assert_eq!(pv.press(x + 1, y, Click::Double, &FixedMeasure), Press::Repaint);
    assert_eq!(pv.copy(&FixedMeasure).as_deref(), Some("("));
}

#[test]
fn wrapped_lines_copy_back_as_one_line() {
    let dir = TempDir::new("sel");
    let long = "word ".repeat(60);
    let mut pv = preview(&dir, "a.txt", format!("{}\nnext\n", long.trim_end()).as_bytes());
    assert!(pv.select_all());
    assert_eq!(pv.copy(&FixedMeasure).unwrap(), format!("{}\r\nnext", long.trim_end()));
}

#[test]
fn ctrl_a_copies_a_long_file_past_the_screen_and_keeps_blank_lines() {
    let dir = TempDir::new("sel");
    let lines: Vec<String> = (0..3000).map(|i| if i % 10 == 5 { String::new() } else { format!("line {i}") }).collect();
    let mut pv = preview(&dir, "a.txt", lines.join("\n").as_bytes());
    assert!(pv.select_all());
    assert_eq!(pv.copy(&FixedMeasure).unwrap(), lines.join("\r\n"));
    // Everything on screen is highlighted.
    assert!(!frame(&mut pv).marks.is_empty());
}

#[test]
fn a_selection_survives_scrolling_and_copies_text_scrolled_away() {
    let dir = TempDir::new("sel");
    let lines: Vec<String> = (0..200).map(|i| format!("row {i}")).collect();
    let mut pv = preview(&dir, "a.txt", lines.join("\n").as_bytes());
    let f = frame(&mut pv);
    let (x, y) = at(&f, "row 2", 0);
    let _ = pv.press(x, y, Click::Plain, &FixedMeasure);
    for _ in 0..5 {
        pv.navigate(Nav::PageDown);
    }
    let f = frame(&mut pv);
    // Shift+click at the end of the second row on screen.
    let last = f.texts()[1].to_string();
    let (x, y) = at(&f, &last, last.len());
    let _ = pv.press(x, y, Click::Shift, &FixedMeasure);
    let n: usize = last.trim_start_matches("row ").parse().unwrap();
    assert!(n > 20);
    assert_eq!(pv.copy(&FixedMeasure).unwrap(), lines[2..=n].join("\r\n"));
}

#[test]
fn dragging_past_the_bottom_scrolls_and_keeps_selecting() {
    let dir = TempDir::new("sel");
    let lines: Vec<String> = (0..200).map(|i| format!("row {i}")).collect();
    let mut pv = preview(&dir, "a.txt", lines.join("\n").as_bytes());
    let f = frame(&mut pv);
    let _ = pv.press(at(&f, "row 0", 0).0, at(&f, "row 0", 0).1, Click::Plain, &FixedMeasure);
    // What the window does on each timer tick while the mouse is below it.
    for _ in 0..10 {
        pv.scroll_by(40);
        pv.drag(W / 2, H - 1, &FixedMeasure);
    }
    assert!(pv.viewport().scroll_y > 0);
    let text = pv.copy(&FixedMeasure).unwrap();
    assert!(text.starts_with("row 0\r\nrow 1\r\n"), "{text:?}");
    assert!(text.lines().count() > H as usize / 16, "{text:?}");
}

#[test]
fn zooming_drops_the_selection() {
    let dir = TempDir::new("sel");
    let mut pv = preview(&dir, "a.txt", b"alpha beta\n");
    let f = frame(&mut pv);
    drag(&mut pv, at(&f, "alpha", 0), at(&f, "beta", 4));
    pv.zoom_wheel(1, 10, 10);
    assert!(frame(&mut pv).marks.is_empty());
    assert_eq!(pv.copy(&FixedMeasure), None);
}

#[test]
fn a_copy_stops_at_the_cap() {
    let dir = TempDir::new("sel");
    let line = "x".repeat(99);
    let body: String = (0..COPY_CAP / 100 + 500).map(|_| format!("{line}\n")).collect();
    let mut pv = preview(&dir, "big.log", body.as_bytes());
    pv.select_all();
    let text = pv.copy(&FixedMeasure).unwrap();
    assert_eq!(text.len(), COPY_CAP);
}

const RTF_HEAD: &str = r"{\rtf1\ansi\deff0{\fonttbl{\f0\fswiss Arial;}}";

#[test]
fn word_paragraphs_rejoin_their_wrapped_lines_and_tables_split_by_tabs() {
    let dir = TempDir::new("sel");
    let para = "The quick brown fox jumps over the lazy dog again and again and again until the paragraph wraps onto more lines.";
    let rtf = format!(
        r"{RTF_HEAD}\pard {para}\par\trowd\cellx2000\cellx6000\pard\intbl Region\cell Sales\cell\row\trowd\cellx2000\cellx6000\pard\intbl North\cell 1,200\cell\row\pard After\par}}"
    );
    let mut pv = preview(&dir, "doc.rtf", rtf.as_bytes());
    assert!(frame(&mut pv).texts().len() > 6, "the paragraph wraps at this width");
    pv.select_all();
    assert_eq!(pv.copy(&FixedMeasure).unwrap(), format!("{para}\r\nRegion\tSales\r\nNorth\t1,200\r\nAfter"));
}

#[test]
fn sheets_keep_their_cell_selection() {
    let dir = TempDir::new("sel");
    let p = dir.join("a.csv");
    std::fs::write(&p, "a,b\nc,d\n").unwrap();
    let mut pv = Preview::new(documents::open(&p, &OpenContext::default()));
    pv.paint(W, H, &FixedMeasure);
    assert_eq!(pv.selects(), Kind::Cells);
    pv.select_all();
    let text = pv.copy(&FixedMeasure).unwrap().replace("\r\n", "\n");
    assert_eq!(text.trim_end(), "a\tb\nc\td");
}

#[test]
fn a_text_only_view_leaves_out_what_is_not_text() {
    let dir = TempDir::new("sel");
    let p = dir.join("a.txt");
    std::fs::write(&p, "hi\n").unwrap();
    let mut doc = documents::open(&p, &OpenContext::default());
    let f = doc.view(&Viewport::new(W, H).text(), &FixedMeasure);
    assert!(f.items.iter().all(|i| matches!(i, Item::Text { .. })));
}

#[test]
fn an_email_copies_its_headers_and_body() {
    let dir = TempDir::new("sel");
    let eml = "From: Ann <ann@example.com>\r\nTo: Bob <bob@example.com>\r\nSubject: Lunch\r\nContent-Type: text/plain\r\n\r\nSee you at noon.\r\nBring the report.\r\n";
    let mut pv = preview(&dir, "a.eml", eml.as_bytes());
    pv.select_all();
    let text = pv.copy(&FixedMeasure).unwrap();
    assert!(text.contains("Lunch"), "{text:?}");
    assert!(text.contains("See you at noon.\r\nBring the report."), "{text:?}");
}

#[test]
fn coloured_json_and_xml_copy_back_exactly() {
    let dir = TempDir::new("sel");
    let json = "{\n  \"name\": \"qlite\",\n  \"n\": [1, 2.5, true, null]\n}";
    let mut pv = preview(&dir, "a.json", json.as_bytes());
    assert!(pv.select_all());
    assert_eq!(pv.copy(&FixedMeasure).unwrap(), json.replace('\n', "\r\n"));
    let xml = "<a x=\"1\">\n  <!-- c -->\n  <b>t &amp; u</b>\n</a>";
    let mut pv = preview(&dir, "a.xml", xml.as_bytes());
    assert!(pv.select_all());
    assert_eq!(pv.copy(&FixedMeasure).unwrap(), xml.replace('\n', "\r\n"));
}

#[test]
fn markdown_copies_its_text_without_the_markup() {
    let dir = TempDir::new("sel");
    let mut pv = preview(&dir, "a.md", b"# Title\n\nSome **bold** text.\n");
    assert!(pv.select_all());
    let copied = pv.copy(&FixedMeasure).unwrap();
    assert!(copied.contains("Title") && copied.contains("Some bold text."), "{copied:?}");
    assert!(!copied.contains('*') && !copied.contains('#'), "{copied:?}");
}

/// A csv Preview of `rows` rows "r,0" .. painted at W x H. Grid metrics at zoom 1: 44 px row
/// numbers, 110 px columns, 20 px rows under a 20 px header.
fn csv(dir: &TempDir, rows: usize) -> Preview {
    let body: String = (0..rows).map(|r| format!("{r},x\n")).collect();
    preview(dir, "a.csv", body.as_bytes())
}

#[test]
fn a_cell_selection_is_drawn_under_the_text() {
    let dir = TempDir::new("sel");
    let mut pv = csv(&dir, 5);
    let shade = documents::Color::hex(0xCCE4F7);
    let shaded = |f: &Frame| f.items.iter().any(|i| matches!(i, Item::Fill { color, .. } if *color == shade));
    assert!(!shaded(&frame(&mut pv)), "nothing selected yet");
    assert_eq!(pv.press(50, 25, Click::Plain, &FixedMeasure), Press::Repaint, "A1");
    assert!(shaded(&frame(&mut pv)));
    assert!(frame(&mut pv).marks.is_empty(), "cells are not marked like text");
}

#[test]
fn dragging_cells_past_the_bottom_scrolls_and_keeps_selecting() {
    let dir = TempDir::new("sel");
    let mut pv = csv(&dir, 500);
    frame(&mut pv);
    let _ = pv.press(50, 25, Click::Plain, &FixedMeasure); // A1
    // What the window does on each timer tick while the mouse is below it.
    for _ in 0..10 {
        pv.scroll_by(40);
        pv.drag(50, H + 30, &FixedMeasure);
        frame(&mut pv);
    }
    assert!(pv.viewport().scroll_y > 0);
    let text = pv.copy(&FixedMeasure).unwrap();
    assert!(text.starts_with("0\r\n1\r\n"), "{text:?}");
    assert!(text.lines().count() > (H / 20) as usize, "reaches past the first screen: {text:?}");
}

#[test]
fn dragging_cells_past_the_top_selects_the_first_row_shown_not_the_header() {
    let dir = TempDir::new("sel");
    let mut pv = csv(&dir, 500);
    frame(&mut pv);
    pv.scroll_by(400); // row 20 at the top
    frame(&mut pv);
    let _ = pv.press(50, 25 + 5 * 20, Click::Plain, &FixedMeasure); // row 26
    pv.drag(50, -30, &FixedMeasure);
    let text = pv.copy(&FixedMeasure).unwrap();
    assert!(text.starts_with("20\r\n"), "{text:?}");
    assert!(text.ends_with("25\r\n"), "{text:?}");
}

#[test]
fn reloading_or_swapping_clears_a_cell_selection() {
    let dir = TempDir::new("sel");
    let mut pv = csv(&dir, 5);
    assert!(pv.select_all());
    let p = dir.join("a.csv");
    pv.reload(documents::open(&p, &OpenContext::default()));
    assert_eq!(pv.copy(&FixedMeasure), None);
    pv.select_all();
    pv.swap(documents::open(&p, &OpenContext::default()));
    assert_eq!(pv.copy(&FixedMeasure), None);
}

#[test]
fn pictures_and_file_cards_select_nothing() {
    let dir = TempDir::new("sel");
    // A 1x1 PNG.
    let png: &[u8] = b"\x89\x50\x4e\x47\x0d\x0a\x1a\x0a\x00\x00\x00\x0d\x49\x48\x44\x52\x00\x00\x00\x01\x00\x00\x00\x01\x08\x02\x00\x00\x00\x90\x77\x53\xde\x00\x00\x00\x0c\x49\x44\x41\x54\x78\x9c\x63\xf8\xcf\xc0\x00\x00\x03\x01\x01\x00\xc9\xfe\x92\xef\x00\x00\x00\x00\x49\x45\x4e\x44\xae\x42\x60\x82";
    for (name, bytes) in [("pic.png", &png[..]), ("blob.unknownext", b"\x00\x01\x02".as_slice())] {
        let mut pv = preview(&dir, name, bytes);
        assert_eq!(pv.selects(), Kind::Nothing, "{name}");
        assert_eq!(pv.press(20, 20, Click::Plain, &FixedMeasure), Press::Nothing, "{name}");
        assert!(!pv.drag(80, 80, &FixedMeasure), "{name}");
        assert!(!pv.select_all(), "{name}");
        assert_eq!(pv.press(20, 20, Click::Double, &FixedMeasure), Press::Nothing, "{name}");
        assert_eq!(pv.copy(&FixedMeasure), None, "{name}");
    }
}

#[test]
fn text_documents_say_they_select_text() {
    let dir = TempDir::new("sel");
    assert_eq!(preview(&dir, "a.txt", b"hello").selects(), Kind::Text);
}

#[test]
fn an_email_with_an_attached_sheet_copies_no_column_letters_or_row_numbers() {
    let dir = TempDir::new("sel");
    let csv = "alpha,beta\ngamma,delta\n";
    let eml = format!(
        "From: Ann <ann@example.com>\r\nSubject: Data\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"mix\"\r\n\r\n--mix\r\nContent-Type: text/plain\r\n\r\nSee attached.\r\n--mix\r\nContent-Type: text/csv\r\nContent-Disposition: attachment; filename=\"data.csv\"\r\n\r\n{csv}\r\n--mix--\r\n"
    );
    let mut pv = preview(&dir, "a.eml", eml.as_bytes());
    // Let the attachment open (one per paint, never during the first).
    for _ in 0..5 {
        pv.paint(W, 2000, &FixedMeasure);
    }
    pv.select_all();
    let text = pv.copy(&FixedMeasure).unwrap();
    assert!(text.contains("alpha") && text.contains("delta"), "{text:?}");
    let lines: Vec<&str> = text.split("\r\n").map(str::trim).collect();
    assert!(!lines.iter().any(|l| *l == "A" || l.starts_with("A\tB") || l.starts_with("A B")), "column letters copied: {text:?}");
    assert!(!lines.iter().any(|l| *l == "1" || l.starts_with("1\t") || l.starts_with("1 ")), "row numbers copied: {text:?}");
}
