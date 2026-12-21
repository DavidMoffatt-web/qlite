//! Rich Text Format files, tested through the document layer with hand-written RTF.

mod support;

use qlite::documents::{self, Align, Color, Document, FixedMeasure, Frame, Item, OpenContext, Rect, TextStyle, Viewport};
use support::TempDir;

fn open(dir: &TempDir, rtf: &str) -> Box<dyn Document> {
    let p = dir.join("doc.rtf");
    std::fs::write(&p, rtf).unwrap();
    documents::open(&p, &OpenContext::default())
}

fn view(doc: &mut Box<dyn Document>) -> Frame {
    doc.view(&Viewport::new(800, 2000), &FixedMeasure)
}

fn find<'f>(f: &'f Frame, needle: &str) -> (Rect, &'f str, TextStyle) {
    f.items
        .iter()
        .find_map(|i| match i {
            Item::Text { rect, text, style } if text.contains(needle) => Some((*rect, text.as_str(), *style)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no {needle:?} in {:?}", f.texts()))
}

const HEAD: &str = r"{\rtf1\ansi\ansicpg1252\deff0{\fonttbl{\f0\fswiss\fcharset0 Arial;}{\f1\fmodern\fcharset0 Courier New;}{\f2\fnil\fcharset2 Symbol;}{\f3\fnil\fcharset204 Arial Cyr;}}{\colortbl;\red192\green0\blue0;}{\*\generator Test;}{\info{\title Secret title}}";

#[test]
fn runs_keep_bold_italic_size_colour_and_font() {
    let dir = TempDir::new("rtf");
    let rtf = format!(r"{HEAD}\pard\plain\f0\fs24 Plain {{\b bold}} {{\i italic}} {{\ul under}} {{\cf1 red}} {{\fs48 big}} {{\f1 mono}}\par}}");
    let mut doc = open(&dir, &rtf);
    assert_eq!(doc.kind(), "rtf");
    let f = view(&mut doc);
    assert!(find(&f, "bold").2.bold);
    assert!(find(&f, "italic").2.italic);
    assert!(find(&f, "under").2.underline);
    assert_eq!(find(&f, "red").2.color, Color { r: 192, g: 0, b: 0 });
    assert!(find(&f, "big").2.size > find(&f, "Plain").2.size);
    assert_eq!(find(&f, "mono").2.family, documents::Family::Mono);
    assert!(!f.texts().iter().any(|t| t.contains("Secret") || t.contains("Arial") || t.contains("Test")), "{:?}", f.texts());
}

#[test]
fn escapes_unicode_and_code_pages_come_out_as_text() {
    let dir = TempDir::new("rtf2");
    let rtf = format!(r"{HEAD}\pard caf\'e9 \u8364? na\uc0\u239 ve \{{x\}} {{\f3 \'cf\'f0\'e8\'e2\'e5\'f2}}\par}}");
    let mut doc = open(&dir, &rtf);
    let t = view(&mut doc).texts().join("");
    assert!(t.contains("café €"), "{t}");
    assert!(t.contains("naïve"), "{t}");
    assert!(t.contains("{x}"), "{t}");
    // Cyrillic needs the OS code page off Windows; at least the bytes became one run.
    assert!(!t.contains('?'), "{t}");
}

#[test]
fn paragraphs_align_and_list_labels_hang() {
    let dir = TempDir::new("rtf3");
    let rtf = format!(
        r"{HEAD}\pard\qc Centred\par\pard\li720\fi-360{{\listtext\pard\plain\f2 \'b7\tab}}First item\par\pard\li720\fi-360{{\listtext\pard\plain 2.\tab}}Second item\par}}"
    );
    let mut doc = open(&dir, &rtf);
    let f = view(&mut doc);
    let centred = find(&f, "Centred");
    assert!(centred.0.x > 200, "centred: {:?}", centred.0);
    let bullet = find(&f, "\u{2022}");
    let first = find(&f, "First item");
    assert!(bullet.0.x < first.0.x && bullet.0.y == first.0.y, "{:?} {:?}", bullet.0, first.0);
    assert!(first.0.x >= 40, "indented: {:?}", first.0);
    assert!(f.texts().contains(&"2."), "{:?}", f.texts());
    assert_eq!(find(&f, "Centred").2.align, Align::Left, "alignment moves the text, not the style");
}

#[test]
fn tables_become_rows_of_cells() {
    let dir = TempDir::new("rtf4");
    let rtf = format!(
        r"{HEAD}\pard Before\par\trowd\cellx2000\cellx6000\pard\intbl Region\cell Sales\cell\row\trowd\cellx2000\cellx6000\pard\intbl North\cell 1,200\cell\row\pard After\par}}"
    );
    let mut doc = open(&dir, &rtf);
    let f = view(&mut doc);
    let (region, sales, north, num) = (find(&f, "Region").0, find(&f, "Sales").0, find(&f, "North").0, find(&f, "1,200").0);
    assert!(region.y == sales.y && sales.x > region.x, "{region:?} {sales:?}");
    assert!(north.y > region.y && north.x == region.x && num.x == sales.x, "{north:?} {num:?}");
    assert!(find(&f, "Before").0.y < region.y && find(&f, "After").0.y > north.y);
}

#[test]
fn pictures_are_kept_in_the_file_and_fields_show_their_result() {
    let dir = TempDir::new("rtf5");
    // A PNG header is enough to place the picture; off Windows it draws as a labelled box.
    let rtf = format!(
        r#"{HEAD}\pard {{\*\shppict{{\pict\pngblip\picw10\pich5\picwgoal1500\pichgoal750
89504e470d0a1a0a
0000000d49484452}}}}{{\nonshppict{{\pict\wmetafile8 0102}}}} {{\field{{\*\fldinst HYPERLINK "http://x"}}{{\fldrslt link text}}}}\par}}"#
    );
    let mut doc = open(&dir, &rtf);
    let f = support::view_until(|| view(&mut doc), |f| f.texts().contains(&"Picture"));
    let t = f.texts();
    assert_eq!(t.iter().filter(|s| **s == "Picture").count(), 1, "one picture, not its fallback too: {t:?}");
    assert!(t.iter().any(|s| s.contains("link text")) && !t.iter().any(|s| s.contains("HYPERLINK")), "{t:?}");
    let pic = f.items.iter().find_map(|i| match i {
        Item::Fill { rect, .. } if rect.w == 100 && rect.h == 50 => Some(*rect),
        _ => None,
    });
    assert!(pic.is_some(), "1500 x 750 twips is 100 x 50 px: {:?}", f.items);
}

#[test]
fn a_file_that_is_not_rtf_gets_a_file_card() {
    let dir = TempDir::new("rtf6");
    assert_eq!(open(&dir, "plain text").kind(), "file-card");
}

#[test]
fn a_huge_document_stops_at_the_cap_and_says_so() {
    let dir = TempDir::new("rtf7");
    let line = "Lorem ipsum dolor sit amet, consectetur adipiscing elit.\\par\n";
    let rtf = format!("{HEAD}\\pard {}}}", line.repeat(20_000));
    let mut doc = open(&dir, &rtf);
    let f = doc.view(&Viewport::new(800, 600), &FixedMeasure);
    let end = Viewport::new(800, 600).scrolled(0, i32::MAX).clamped(f.extent);
    // As the window does: when the answer says the end moved, view again at the real end.
    let f = doc.view(&end, &FixedMeasure);
    let t = doc.view(&end.clamped(f.extent), &FixedMeasure).texts().join(" ");
    assert!(t.contains("Only the first part of this document is shown"), "{t}");
}

#[test]
fn a_long_document_lays_out_the_first_screen_first_and_the_rest_over_later_views() {
    let dir = TempDir::new("rtf8");
    let line = "Lorem ipsum dolor sit amet.\\par\n";
    let rtf = format!("{HEAD}\\pard {}Last line\\par}}", line.repeat(5_000));
    let mut doc = open(&dir, &rtf);
    let vp = Viewport::new(800, 600);
    let first = doc.view(&vp, &FixedMeasure);
    assert!(doc.busy(), "a long document isn't laid out in full for the first view");
    let mut views = 0;
    while doc.busy() && views < 10_000 {
        doc.view(&vp, &FixedMeasure);
        views += 1;
    }
    assert!(!doc.busy());
    let full = doc.view(&vp, &FixedMeasure);
    assert_eq!(first.texts(), full.texts(), "the first screen is the same either way");
    let end = vp.scrolled(0, i32::MAX).clamped(full.extent);
    assert!(doc.view(&end, &FixedMeasure).texts().iter().any(|t| t.contains("Last line")));
}

#[test]
fn a_backslash_line_break_starts_a_new_paragraph_and_emoji_are_whole() {
    let dir = TempDir::new("rtf-break");
    // TextEdit writes a paragraph break as a backslash then a line feed; an emoji is two \u units.
    let rtf = format!("{HEAD}\\pard\\plain\\f0\\fs24 First line\\\nSecond line \\u-10179?\\u-8704? done\\par}}");
    let mut doc = open(&dir, &rtf);
    let f = view(&mut doc);
    let (a, _, _) = find(&f, "First line");
    let (b, _, _) = find(&f, "Second line");
    assert!(b.y > a.y, "two paragraphs: {:?}", f.texts());
    assert!(f.texts().iter().any(|t| t.contains('\u{1F600}')), "{:?}", f.texts());
    assert!(!f.texts().iter().any(|t| t.contains('\u{FFFD}')), "{:?}", f.texts());
}
