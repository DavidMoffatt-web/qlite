//! Word 97-2003 documents, tested with a minimal .doc built here: a FIB, a piece table, one
//! page each of character and paragraph runs (FKPs), and a picture in the Data stream.

mod support;
#[path = "support/build/doc.rs"]
mod build;

use qlite::documents::{self, Align, FixedMeasure, Frame, Item, OpenContext, Rect, TextStyle, Viewport};
use build::*;
use support::{write_compound, TempDir};

fn find<'f>(f: &'f Frame, needle: &str) -> (Rect, &'f str, TextStyle) {
    f.items
        .iter()
        .find_map(|i| match i {
            Item::Text { rect, text, style } if text.contains(needle) => Some((*rect, text.as_str(), *style)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no {needle:?} in {:?}", f.texts()))
}

#[test]
fn text_runs_tables_and_pictures() {
    let dir = TempDir::new("doc");
    let p = dir.join("old.doc");
    let text = b"Hello caf\xe9 bold\rA\x07B\x07\x07Pic \x01\rAfter\r";
    // sprmCFBold on; sprmCFSpec + sprmCPicLocation 0 for the picture character.
    let pic: &[u8] = &[0x55, 0x08, 0x01, 0x03, 0x6A, 0, 0, 0, 0];
    let chars = [Run(11, &[]), Run(4, &[0x35, 0x08, 0x01]), Run(10, &[]), Run(1, pic), Run(7, &[])];
    // sprmPFInTable, sprmPFTtp, sprmPJc centre.
    let paras = [
        Run(16, &[]),
        Run(2, &[0x16, 0x24, 1]),
        Run(2, &[0x16, 0x24, 1]),
        Run(1, &[0x16, 0x24, 1, 0x17, 0x24, 1]),
        Run(6, &[0x03, 0x24, 1]),
        Run(6, &[]),
    ];
    write_doc(&p, text, &chars, &paras);
    let mut doc = documents::open(&p, &OpenContext::default());
    assert_eq!(doc.kind(), "doc", "{:?}", doc.view(&Viewport::new(800, 600), &FixedMeasure).texts());
    let f = doc.view(&Viewport::new(800, 600), &FixedMeasure);
    assert!(!find(&f, "Hello caf\u{e9}").2.bold);
    assert!(find(&f, "bold").2.bold, "{:?}", f.texts());
    let (a, b) = (find(&f, "A").0, find(&f, "B").0);
    assert!(a.y == b.y && b.x > a.x, "one row, two cells: {a:?} {b:?}");
    let pic = f.items.iter().find_map(|i| match i {
        Item::Fill { rect, .. } if rect.w == 100 && rect.h == 50 => Some(*rect),
        _ => None,
    });
    let pic = pic.unwrap_or_else(|| panic!("a 100 x 50 picture box: {:?}", f.items));
    assert!(pic.x > 300, "centred: {pic:?}");
    assert!(find(&f, "After").0.y > pic.y);
    assert_eq!(find(&f, "After").2.align, Align::Left);
}

#[test]
fn fields_show_their_result_not_their_code() {
    let dir = TempDir::new("doc2");
    let p = dir.join("field.doc");
    let text = b"See \x13 HYPERLINK \"http://x\" \x14the site\x15.\r";
    write_doc(&p, text, &[Run(text.len(), &[])], &[Run(text.len(), &[])]);
    let mut doc = documents::open(&p, &OpenContext::default());
    let t = doc.view(&Viewport::new(800, 600), &FixedMeasure).texts().join("");
    assert!(t.contains("See the site.") && !t.contains("HYPERLINK"), "{t}");
}

#[test]
fn files_that_are_not_word_documents_get_a_file_card() {
    let dir = TempDir::new("doc3");
    let p = dir.join("x.doc");
    std::fs::write(&p, b"plain text pretending").unwrap();
    assert_eq!(documents::open(&p, &OpenContext::default()).kind(), "file-card");
    // A compound file without a WordDocument stream.
    let q = dir.join("y.doc");
    write_compound(&q, &[("/Other", b"x")]);
    assert_eq!(documents::open(&q, &OpenContext::default()).kind(), "file-card");
}

#[test]
fn a_run_page_claiming_too_many_runs_is_read_not_a_crash() {
    let dir = TempDir::new("doc-crun");
    let text = b"Hello there\r";
    // Each FKP page's last byte is its run count; 255 runs cannot fit in 512 bytes.
    for page in [CHPX_PAGE, PAPX_PAGE] {
        let p = dir.join(&format!("crun{page}.doc"));
        write_doc_with(&p, text, &[Run(text.len(), &[])], &[Run(text.len(), &[])], |w, _| w[page as usize * 512 + 511] = 255);
        let mut doc = documents::open(&p, &OpenContext::default());
        let t = doc.view(&Viewport::new(800, 600), &FixedMeasure).texts().join("");
        assert!(t.contains("Hello there"), "{t}");
    }
}

/// Replaces the piece table with one whose character positions are `cps` (one piece between
/// each pair, all pointing at the text), claiming `lcb` bytes (`None`: its true length).
fn piece_table(word: &mut Vec<u8>, table: &mut Vec<u8>, cps: &[u32], lcb: Option<u32>) {
    let at = table.len() as u32;
    let n = cps.len().saturating_sub(1);
    table.push(2u8);
    table.extend_from_slice(&lcb.unwrap_or((cps.len() * 4 + n * 8) as u32).to_le_bytes());
    for cp in cps {
        table.extend_from_slice(&cp.to_le_bytes());
    }
    for _ in 0..n {
        table.extend_from_slice(&[0, 0]);
        table.extend_from_slice(&((TEXT_FC * 2) | 0x4000_0000).to_le_bytes());
        table.extend_from_slice(&[0, 0]);
    }
    put32(word, 154 + 33 * 8, at);
    put32(word, 154 + 33 * 8 + 4, table.len() as u32 - at);
}

#[test]
fn pieces_that_go_back_over_the_same_text_are_read_once() {
    let dir = TempDir::new("doc-pieces");
    let text = b"Hello there\r";
    let n = text.len() as u32;
    let p = dir.join("again.doc");
    // Positions that go up and back down: every other piece would repeat the whole text.
    let cps = [0, n, 0, n, 0, n, 0, n];
    write_doc_with(&p, text, &[Run(text.len(), &[])], &[Run(text.len(), &[])], |w, t| {
        put32(w, 64 + 12, 1000); // the text is said to be longer than it is
        piece_table(w, t, &cps, None)
    });
    let mut doc = documents::open(&p, &OpenContext::default());
    let t = doc.view(&Viewport::new(800, 600), &FixedMeasure).texts().join("");
    assert_eq!(t.matches("Hello there").count(), 1, "{t}");
}

#[test]
fn a_piece_table_too_short_to_hold_anything_gets_a_file_card() {
    let dir = TempDir::new("doc-lcb");
    let text = b"Hello there\r";
    for lcb in 0..4 {
        let p = dir.join(&format!("lcb{lcb}.doc"));
        write_doc_with(&p, text, &[Run(text.len(), &[])], &[Run(text.len(), &[])], |w, t| piece_table(w, t, &[0, 0], Some(lcb)));
        assert_eq!(documents::open(&p, &OpenContext::default()).kind(), "file-card");
    }
}
