//! Every flow format stops a file of blank or tiny lines at the same budget as a long one, and
//! offers "Show all" there. A blank paragraph is a block of memory like any other, so a format
//! that charged only for characters would let a small file fill memory.

mod support;

use std::path::PathBuf;

use qlite::documents::{self, FixedMeasure, OpenContext, Viewport};
use support::{write_compound, write_zip, TempDir};

/// More than the budget holds at 16 characters a line, fewer than it holds characters.
const MANY: usize = 100_000;

/// Opens `path`; true if the preview was cut off and offers the rest.
fn cut(path: PathBuf) -> bool {
    let mut doc = documents::open(&path, &OpenContext::default());
    doc.view(&Viewport::new(800, 600), &FixedMeasure);
    assert_ne!(doc.kind(), "file-card", "{}", path.display());
    let cut = doc.show_all().is_some();
    if cut {
        let all = documents::open(&path, &OpenContext { show_all: true, ..OpenContext::default() });
        assert!(all.show_all().is_none(), "Show all shows it all: {}", path.display());
    }
    cut
}

fn docx(dir: &TempDir, body: &str) -> PathBuf {
    let path = dir.join("a.docx");
    let xml = format!("<w:document xmlns:w=\"w\"><w:body>{body}</w:body></w:document>");
    write_zip(&path, &[("word/document.xml", xml.as_bytes())]);
    path
}

fn odt(dir: &TempDir, body: &str) -> PathBuf {
    let path = dir.join("a.odt");
    let xml = format!(
        "<office:document-content xmlns:office=\"o\" xmlns:text=\"t\" xmlns:table=\"b\"><office:body><office:text>{body}</office:text></office:body></office:document-content>"
    );
    write_zip(&path, &[("content.xml", xml.as_bytes())]);
    path
}

fn rtf(dir: &TempDir, body: &str) -> PathBuf {
    let path = dir.join("a.rtf");
    std::fs::write(&path, format!("{{\\rtf1 {body}}}")).unwrap();
    path
}

fn epub(dir: &TempDir, body: &str) -> PathBuf {
    let path = dir.join("a.epub");
    let page = format!("<html><body>{body}</body></html>");
    write_zip(
        &path,
        &[
            ("META-INF/container.xml", br#"<container><rootfiles><rootfile full-path="c.opf"/></rootfiles></container>"# as &[u8]),
            ("c.opf", br#"<package><manifest><item id="a" href="a.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="a"/></spine></package>"#),
            ("a.xhtml", page.as_bytes()),
        ],
    );
    path
}

/// A .doc of 8-bit text with no formatting: a FIB, the text at 1024 and its piece table.
fn doc(dir: &TempDir, text: &[u8]) -> PathBuf {
    let mut word = vec![0u8; 1024];
    let len = text.len() as u32;
    for (at, v) in [(0, 0xA5ECu16), (2, 0x00C1), (10, 0x0200), (32, 14), (62, 22), (152, 93)] {
        word[at..at + 2].copy_from_slice(&v.to_le_bytes());
    }
    let mut table = vec![2u8];
    for v in [16, 0, len] {
        table.extend_from_slice(&u32::to_le_bytes(v));
    }
    table.extend_from_slice(&[0, 0]);
    table.extend_from_slice(&(2048u32 | 0x4000_0000).to_le_bytes());
    table.extend_from_slice(&[0, 0]);
    // ccpText, and the piece table's length (it starts at 0).
    word[76..80].copy_from_slice(&len.to_le_bytes());
    word[154 + 33 * 8 + 4..154 + 33 * 8 + 8].copy_from_slice(&(table.len() as u32).to_le_bytes());
    word.extend_from_slice(text);
    let path = dir.join("a.doc");
    write_compound(&path, &[("/WordDocument", &word), ("/1Table", &table)]);
    path
}

#[test]
fn blank_paragraphs_are_cut_in_every_format() {
    let dir = TempDir::new("flow-budget-blank");
    assert!(cut(doc(&dir, &vec![b'\r'; MANY])), "doc");
    assert!(cut(docx(&dir, &"<w:p/>".repeat(MANY))), "docx");
    assert!(cut(odt(&dir, &"<text:p/>".repeat(MANY))), "odt");
    assert!(cut(rtf(&dir, &"\\par\n".repeat(MANY))), "rtf");
}

#[test]
fn one_letter_lines_are_cut_in_every_format() {
    let dir = TempDir::new("flow-budget-short");
    assert!(cut(doc(&dir, &b"a\r".repeat(MANY))), "doc");
    // A tab: 65,000 one-letter paragraphs are over the 2 MB a Word part may have at first.
    assert!(cut(docx(&dir, &"<w:p><w:r><w:tab/></w:r></w:p>".repeat(65_000))), "docx");
    assert!(cut(odt(&dir, &"<text:p>a</text:p>".repeat(MANY))), "odt");
    assert!(cut(rtf(&dir, &"a\\par\n".repeat(MANY))), "rtf");
    assert!(cut(epub(&dir, &"<p>a</p>".repeat(MANY))), "epub");
}

#[test]
fn line_breaks_are_cut_in_every_format() {
    let dir = TempDir::new("flow-budget-breaks");
    assert!(cut(doc(&dir, &[0x0B].repeat(MANY))), "doc");
    assert!(cut(docx(&dir, &format!("<w:p><w:r>{}</w:r></w:p>", "<w:br/>".repeat(MANY)))), "docx");
    assert!(cut(odt(&dir, &format!("<text:p>{}</text:p>", "<text:line-break/>".repeat(MANY)))), "odt");
    assert!(cut(rtf(&dir, &"\\line\n".repeat(MANY))), "rtf");
    assert!(cut(epub(&dir, &"<br/>".repeat(MANY))), "epub breaks");
    assert!(cut(epub(&dir, &"<hr/>".repeat(MANY))), "epub rules");
    assert!(cut(epub(&dir, &format!("<pre>{}</pre>", "\n".repeat(MANY)))), "epub preformatted");
}

#[test]
fn empty_cells_are_cut_even_when_repeated() {
    let dir = TempDir::new("flow-budget-cells");
    assert!(cut(docx(&dir, &format!("<w:tbl><w:tr>{}</w:tr></w:tbl>", "<w:tc/>".repeat(MANY)))), "docx");
    assert!(cut(epub(&dir, &format!("<table border=\"1\"><tr>{}</tr></table>", "<td></td>".repeat(MANY)))), "epub");
    // Tables inside one another, each cell repeated 64 x 64 times: 16 million empty cells.
    let table = |inside: &str| {
        format!("<table:table><table:table-row table:number-rows-repeated=\"64\"><table:table-cell table:number-columns-repeated=\"64\">{inside}</table:table-cell></table:table-row></table:table>")
    };
    assert!(cut(odt(&dir, &table(&table("")))), "odt");
}

#[test]
fn ordinary_paragraphs_cost_only_their_text() {
    let dir = TempDir::new("flow-budget-prose");
    let line = "The quick brown fox jumps over the lazy dog, then rests."; // 56 characters
    let n = 17_000; // 952,000 characters: just inside the budget
    assert!(!cut(doc(&dir, format!("{line}\r").repeat(n).as_bytes())), "doc");
    assert!(!cut(docx(&dir, &format!("<w:p><w:r><w:t>{line}</w:t></w:r></w:p>").repeat(n))), "docx");
    assert!(!cut(odt(&dir, &format!("<text:p>{line}</text:p>").repeat(n))), "odt");
    assert!(!cut(rtf(&dir, &format!("{line}\\par\n").repeat(n))), "rtf");
    assert!(!cut(epub(&dir, &format!("<p>{line}</p>").repeat(n))), "epub");
}
