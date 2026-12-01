//! Word 97-2003 documents, tested with a minimal .doc built here: a FIB, a piece table, one
//! page each of character and paragraph runs (FKPs), and a picture in the Data stream.

mod support;

use qlite::documents::{self, Align, FixedMeasure, Frame, Item, OpenContext, Rect, TextStyle, Viewport};
use support::{write_compound, TempDir, PNG_1X1};

const TEXT_FC: u32 = 1024;
const CHPX_PAGE: u32 = 4; // x 512 = 2048
const PAPX_PAGE: u32 = 5; // x 512 = 2560

fn put16(b: &mut [u8], i: usize, v: u16) {
    b[i..i + 2].copy_from_slice(&v.to_le_bytes());
}
fn put32(b: &mut [u8], i: usize, v: u32) {
    b[i..i + 4].copy_from_slice(&v.to_le_bytes());
}

/// A character or paragraph run: its length in characters and its grpprl (paragraph runs
/// start with the style index, which is 0 here).
struct Run<'a>(usize, &'a [u8]);

/// An FKP page for runs over the text starting at TEXT_FC. `papx` picks the paragraph layout
/// (13-byte BX entries, PAPX with istd) over the character one (1-byte offsets, CHPX).
fn fkp(runs: &[Run], papx: bool) -> Vec<u8> {
    let mut page = vec![0u8; 512];
    let crun = runs.len();
    let mut fc = TEXT_FC;
    put32(&mut page, 0, fc);
    for (i, r) in runs.iter().enumerate() {
        fc += r.0 as u32;
        put32(&mut page, (i + 1) * 4, fc);
    }
    let table = (crun + 1) * 4;
    let mut top = 510usize; // properties are written downwards from the end, word aligned
    for (i, r) in runs.iter().enumerate() {
        let body: Vec<u8> = if papx {
            let mut b = vec![0u8, 0u8]; // istd 0
            b.extend_from_slice(r.1);
            if b.len() % 2 == 1 {
                b.push(0);
            }
            let mut out = vec![0u8, (b.len() / 2) as u8];
            out.extend(b);
            out
        } else {
            let mut out = vec![r.1.len() as u8];
            out.extend_from_slice(r.1);
            out
        };
        if r.1.is_empty() && !papx {
            continue; // offset 0: no properties
        }
        top = (top - body.len()) & !1;
        page[top..top + body.len()].copy_from_slice(&body);
        let slot = if papx { table + i * 13 } else { table + i };
        page[slot] = (top / 2) as u8;
    }
    page[511] = crun as u8;
    page
}

/// Writes a .doc whose main text is `text` (Windows-1252), with the given runs, and a PNG
/// picture at offset 0 of the Data stream.
fn write_doc(path: &std::path::Path, text: &[u8], chars: &[Run], paras: &[Run]) {
    write_doc_with(path, text, chars, paras, |_, _| {})
}

/// [`write_doc`], with `tweak` applied to the WordDocument stream before it is written.
fn write_doc_with(path: &std::path::Path, text: &[u8], chars: &[Run], paras: &[Run], tweak: impl Fn(&mut Vec<u8>, &mut Vec<u8>)) {
    let mut word = vec![0u8; 3072];
    put16(&mut word, 0, 0xA5EC);
    put16(&mut word, 2, 0x00C1);
    put16(&mut word, 0x0A, 0x0200); // the 1Table stream
    put16(&mut word, 32, 14); // csw
    put16(&mut word, 62, 22); // cslw
    put32(&mut word, 64 + 12, text.len() as u32); // ccpText
    put16(&mut word, 152, 93); // cbRgFcLcb
    let pair = |word: &mut Vec<u8>, i: usize, fc: u32, lcb: u32| {
        put32(word, 154 + i * 8, fc);
        put32(word, 154 + i * 8 + 4, lcb);
    };
    word[TEXT_FC as usize..TEXT_FC as usize + text.len()].copy_from_slice(text);
    word[2048..2560].copy_from_slice(&fkp(chars, false));
    word[2560..3072].copy_from_slice(&fkp(paras, true));

    let mut table = Vec::new();
    // CLX at 0: one piece, compressed (8-bit) text.
    table.push(2u8);
    table.extend_from_slice(&16u32.to_le_bytes());
    table.extend_from_slice(&0u32.to_le_bytes());
    table.extend_from_slice(&(text.len() as u32).to_le_bytes());
    table.extend_from_slice(&[0, 0]);
    table.extend_from_slice(&((TEXT_FC * 2) | 0x4000_0000).to_le_bytes());
    table.extend_from_slice(&[0, 0]);
    let clx_len = table.len() as u32;
    // Bin tables: one page each.
    let bte = |page: u32| -> Vec<u8> {
        let mut v = Vec::new();
        v.extend_from_slice(&TEXT_FC.to_le_bytes());
        v.extend_from_slice(&(TEXT_FC + text.len() as u32).to_le_bytes());
        v.extend_from_slice(&page.to_le_bytes());
        v
    };
    let chpx_at = table.len() as u32;
    table.extend(bte(CHPX_PAGE));
    let papx_at = table.len() as u32;
    table.extend(bte(PAPX_PAGE));
    pair(&mut word, 33, 0, clx_len);
    pair(&mut word, 12, chpx_at, 12);
    pair(&mut word, 13, papx_at, 12);

    // Data: a PICF (100 x 50 px goal size), then a BSE holding a PNG BLIP.
    let mut blip = vec![0u8; 8];
    put16(&mut blip, 0, 0x6E0 << 4);
    put16(&mut blip, 2, 0xF01E);
    put32(&mut blip, 4, (17 + PNG_1X1.len()) as u32);
    blip.extend_from_slice(&[0u8; 17]);
    blip.extend_from_slice(PNG_1X1);
    let mut bse = vec![0u8; 8 + 36];
    put16(&mut bse, 0, (6 << 4) | 2);
    put16(&mut bse, 2, 0xF007);
    put32(&mut bse, 4, (36 + blip.len()) as u32);
    bse.extend(blip);
    let mut data = vec![0u8; 68];
    put32(&mut data, 0, (68 + bse.len()) as u32);
    put16(&mut data, 4, 68);
    put16(&mut data, 6, 0x64);
    put16(&mut data, 28, 1500);
    put16(&mut data, 30, 750);
    put16(&mut data, 32, 1000);
    put16(&mut data, 34, 1000);
    data.extend(bse);

    tweak(&mut word, &mut table);
    write_compound(path, &[("/WordDocument", &word), ("/1Table", &table), ("/Data", &data)]);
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
