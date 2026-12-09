//! E-books: chapters in spine order as one flow, pictures sized from the book, DRM refused.

mod support;

use qlite::documents::{self, Document, FixedMeasure, Frame, Item, OpenContext, Rect, Viewport};
use support::{write_zip, TempDir};

const CONTAINER: &str = r#"<?xml version="1.0"?><container xmlns="urn:oasis:names:tc:opendocument:xmlns:container" version="1.0"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;

const OPF: &str = r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata/><manifest>
<item id="c2" href="text/ch2.xhtml" media-type="application/xhtml+xml"/>
<item id="c1" href="text/ch1.xhtml" media-type="application/xhtml+xml"/>
<item id="css" href="style.css" media-type="text/css"/>
<item id="pic" href="images/My%20pic.png" media-type="image/png"/>
</manifest><spine><itemref idref="c1"/><itemref idref="c2"/></spine></package>"#;

/// A tiny but valid PNG header (only its size is read off Windows).
fn png(w: u32, h: u32) -> Vec<u8> {
    let mut v = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    v.extend(w.to_be_bytes());
    v.extend(h.to_be_bytes());
    v.extend([8, 2, 0, 0, 0, 0, 0, 0, 0]);
    v
}

fn book(dir: &TempDir, name: &str, extra: &[(&str, &[u8])]) -> std::path::PathBuf {
    let p = dir.join(name);
    let ch1 = r#"<?xml version="1.0" encoding="utf-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>Skip me</title><link rel="stylesheet" href="../style.css"/></head><body><h1>Chapter One</h1><p>It was a <em>dark</em> night.</p><p>Above</p><img src="../images/My%20pic.png" alt="pic"/><p>Below</p></body></html>"#;
    let ch2 = r#"<html><body><h1>Chapter Two</h1><ul><li>first</li><li>second</li></ul></body></html>"#;
    let png = png(300, 150);
    let mut entries: Vec<(&str, &[u8])> = vec![
        ("mimetype", b"application/epub+zip"),
        ("META-INF/container.xml", CONTAINER.as_bytes()),
        ("OEBPS/content.opf", OPF.as_bytes()),
        ("OEBPS/text/ch1.xhtml", ch1.as_bytes()),
        ("OEBPS/text/ch2.xhtml", ch2.as_bytes()),
        ("OEBPS/images/My pic.png", &png),
    ];
    entries.extend_from_slice(extra);
    write_zip(&p, &entries);
    p
}

fn view(doc: &mut Box<dyn Document>) -> Frame {
    doc.view(&Viewport::new(800, 4000), &FixedMeasure)
}

fn rect_of(f: &Frame, needle: &str) -> Rect {
    f.items
        .iter()
        .find_map(|i| match i {
            Item::Text { rect, text, .. } if text.contains(needle) => Some(*rect),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no {needle:?} in {:?}", f.texts()))
}

#[test]
fn chapters_show_in_reading_order_with_pictures_sized_from_the_book() {
    let dir = TempDir::new("epub");
    let p = book(&dir, "novel.epub", &[]);
    assert_eq!(documents::type_of(&p), "epub");
    let mut doc = documents::open(&p, &OpenContext::default());
    assert_eq!(doc.kind(), "epub");
    let f = view(&mut doc);
    let t = f.texts().join("|");
    for want in ["Chapter One", "dark", "Chapter Two", "first", "second"] {
        assert!(t.contains(want), "{want} in {t}");
    }
    assert!(!t.contains("Skip me"), "the head's title is not shown: {t}");
    assert!(rect_of(&f, "Chapter One").y < rect_of(&f, "Chapter Two").y, "spine order, not manifest order");
    assert!(rect_of(&f, "Below").y >= rect_of(&f, "Above").bottom() + 150, "the picture's 150 px height from the file: {t}");
}

#[test]
fn copy_protected_books_and_non_books_say_so() {
    let dir = TempDir::new("epub-drm");
    let enc = br#"<encryption xmlns="urn:oasis:names:tc:opendocument:xmlns:container" xmlns:enc="http://www.w3.org/2001/04/xmlenc#"><enc:EncryptedData><enc:EncryptionMethod Algorithm="http://www.w3.org/2001/04/xmlenc#aes128-cbc"/></enc:EncryptedData></encryption>"#;
    let p = book(&dir, "drm.epub", &[("META-INF/encryption.xml", enc)]);
    assert_eq!(documents::open(&p, &OpenContext::default()).kind(), "file-card");
    // Obfuscated fonts alone are not protection.
    let fonts = br#"<encryption><EncryptedData><EncryptionMethod Algorithm="http://www.idpf.org/2008/embedding"/></EncryptedData></encryption>"#;
    let p = book(&dir, "fonts.epub", &[("META-INF/encryption.xml", fonts)]);
    assert_eq!(documents::open(&p, &OpenContext::default()).kind(), "epub");
    let p = dir.join("not.epub");
    std::fs::write(&p, b"plain text").unwrap();
    assert_eq!(documents::open(&p, &OpenContext::default()).kind(), "file-card");
}
