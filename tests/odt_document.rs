//! OpenDocument text, tested through the document layer: given a generated .odt package and
//! a viewport, what text, boxes and tables are laid out where.

mod support;

use qlite::documents::{self, Color, FixedMeasure, Frame, Item, OpenContext, Rect, TextStyle, Viewport};
use support::{write_zip, TempDir};

const NS: &str = r#"xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0" xmlns:xlink="http://www.w3.org/1999/xlink" xmlns:svg="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0""#;

/// Writes an .odt whose content.xml has `auto` automatic styles and `body` inside
/// office:text, with optional styles.xml `styles` and extra parts.
fn write(path: &std::path::Path, auto: &str, body: &str, styles: Option<&str>, parts: &[(&str, &[u8])]) {
    let content = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><office:document-content {NS}><office:automatic-styles>{auto}</office:automatic-styles><office:body><office:text>{body}</office:text></office:body></office:document-content>"#
    );
    let mut entries: Vec<(String, Vec<u8>)> = vec![
        ("mimetype".into(), b"application/vnd.oasis.opendocument.text".to_vec()),
        ("content.xml".into(), content.into_bytes()),
    ];
    if let Some(s) = styles {
        entries.push((
            "styles.xml".into(),
            format!(r#"<?xml version="1.0"?><office:document-styles {NS}><office:styles>{s}</office:styles></office:document-styles>"#).into_bytes(),
        ));
    }
    for (n, b) in parts {
        entries.push((n.to_string(), b.to_vec()));
    }
    let refs: Vec<(&str, &[u8])> = entries.iter().map(|(n, b)| (n.as_str(), b.as_slice())).collect();
    write_zip(path, &refs);
}

fn open(dir: &TempDir, auto: &str, body: &str, styles: Option<&str>) -> Box<dyn documents::Document> {
    let p = dir.join("doc.odt");
    write(&p, auto, body, styles, &[]);
    documents::open(&p, &OpenContext::default())
}

fn view(doc: &mut Box<dyn documents::Document>, w: i32, h: i32) -> Frame {
    doc.view(&Viewport::new(w, h), &FixedMeasure)
}

fn texts(f: &Frame) -> Vec<(Rect, &str, TextStyle)> {
    f.items
        .iter()
        .filter_map(|i| match i {
            Item::Text { rect, text, style } => Some((*rect, text.as_str(), *style)),
            _ => None,
        })
        .collect()
}

fn find<'f>(f: &'f Frame, needle: &str) -> (Rect, &'f str, TextStyle) {
    texts(f).into_iter().find(|(_, t, _)| t.contains(needle)).unwrap_or_else(|| panic!("no {needle:?} in {:?}", f.texts()))
}

#[test]
fn odt_and_ott_are_claimed_and_ods_stays_a_sheet() {
    use std::path::Path;
    assert_eq!(documents::type_of(Path::new("a.odt")), "odt");
    assert_eq!(documents::type_of(Path::new("a.OTT")), "odt");
    assert_eq!(documents::type_of(Path::new("a.ods")), "sheet");
}

#[test]
fn paragraphs_flow_top_to_bottom_with_collapsed_whitespace() {
    let dir = TempDir::new("odt");
    let body = "<text:p>First   paragraph,\n  wrapped.</text:p><text:p>Two<text:s text:c=\"3\"/>spaces &amp; more</text:p>";
    let mut doc = open(&dir, "", body, None);
    assert_eq!(doc.kind(), "odt");
    let f = view(&mut doc, 800, 600);
    assert_eq!(f.texts(), vec!["First paragraph, wrapped.", "Two   spaces & more"]);
    let (a, b) = (find(&f, "First").0, find(&f, "Two").0);
    assert!(b.y >= a.bottom(), "second below first: {a:?} {b:?}");
    assert_eq!(a.x, b.x);
}

#[test]
fn automatic_and_named_styles_set_bold_italic_size_and_colour() {
    let dir = TempDir::new("odt");
    let styles = r#"<style:style style:name="Strong" style:family="text"><style:text-properties fo:font-weight="bold"/></style:style>
        <style:style style:name="Big" style:family="paragraph"><style:text-properties fo:font-size="24pt"/></style:style>"#;
    let auto = r##"<style:style style:name="T1" style:family="text" style:parent-style-name="Strong"><style:text-properties fo:font-style="italic" fo:color="#ff0000"/></style:style>
        <style:style style:name="P1" style:family="paragraph" style:parent-style-name="Big"><style:text-properties fo:font-size="50%"/></style:style>"##;
    let body = r#"<text:p>plain <text:span text:style-name="T1">loud</text:span></text:p><text:p text:style-name="Big">big</text:p><text:p text:style-name="P1">half</text:p>"#;
    let mut doc = open(&dir, auto, body, Some(styles));
    let f = view(&mut doc, 800, 600);
    let loud = find(&f, "loud").2;
    assert!(loud.bold && loud.italic, "{loud:?}");
    assert_eq!(loud.color, Color::hex(0xFF0000));
    assert!(!find(&f, "plain").2.bold);
    let (big, half) = (find(&f, "big").2.size, find(&f, "half").2.size);
    assert_eq!(big, 32, "24 pt at 96 dpi");
    assert_eq!(half, 16, "50% of the parent's 24 pt");
}

#[test]
fn headings_without_styles_still_look_like_headings() {
    let dir = TempDir::new("odt");
    let mut doc = open(&dir, "", r#"<text:h text:outline-level="1">Title</text:h><text:p>Body</text:p>"#, None);
    let f = view(&mut doc, 800, 600);
    let (h, b) = (find(&f, "Title").2, find(&f, "Body").2);
    assert!(h.bold && h.size > b.size, "{h:?} vs {b:?}");
}

#[test]
fn lists_get_bullets_and_numbers_from_their_list_style() {
    let dir = TempDir::new("odt");
    let auto = r#"<text:list-style style:name="N"><text:list-level-style-number text:level="1" style:num-format="1" style:num-suffix="."/><text:list-level-style-number text:level="2" style:num-format="a" style:num-suffix=")"/></text:list-style>
        <text:list-style style:name="B"><text:list-level-style-bullet text:level="1" text:bullet-char="-"/></text:list-style>"#;
    let body = r#"<text:list text:style-name="N">
        <text:list-item><text:p>one</text:p></text:list-item>
        <text:list-item><text:p>two</text:p><text:list><text:list-item><text:p>sub</text:p></text:list-item></text:list></text:list-item>
        <text:list-item><text:p>three</text:p></text:list-item></text:list>
        <text:list text:style-name="B"><text:list-item><text:p>dash</text:p></text:list-item></text:list>
        <text:list><text:list-item><text:p>plain</text:p></text:list-item></text:list>"#;
    let mut doc = open(&dir, auto, body, None);
    let f = view(&mut doc, 800, 600);
    let t = f.texts();
    for label in ["1.", "2.", "a)", "3.", "-", "\u{2022}"] {
        assert!(t.iter().any(|s| *s == label), "label {label:?} in {t:?}");
    }
    assert!(find(&f, "sub").0.x > find(&f, "two").0.x, "nested list indents further");
}

#[test]
fn tables_lay_out_cells_side_by_side() {
    let dir = TempDir::new("odt");
    let auto = r##"<style:style style:name="C1" style:family="table-cell"><style:table-cell-properties fo:background-color="#ffff00"/></style:style>"##;
    let body = r#"<table:table><table:table-column table:number-columns-repeated="2"/>
        <table:table-header-rows><table:table-row><table:table-cell table:style-name="C1"><text:p>Name</text:p></table:table-cell><table:table-cell><text:p>Qty</text:p></table:table-cell></table:table-row></table:table-header-rows>
        <table:table-row><table:table-cell><text:p>Apples</text:p></table:table-cell><table:table-cell><text:p>3</text:p></table:table-cell></table:table-row>
        </table:table>"#;
    let mut doc = open(&dir, auto, body, None);
    let f = view(&mut doc, 800, 600);
    let (name, qty, apples) = (find(&f, "Name").0, find(&f, "Qty").0, find(&f, "Apples").0);
    assert_eq!(name.y, qty.y);
    assert!(qty.x > name.x);
    assert!(apples.y > name.y && apples.x == name.x);
    let yellow = f.items.iter().any(|i| matches!(i, Item::Fill { color, .. } if *color == Color::hex(0xFFFF00)));
    assert!(yellow, "cell shading drawn");
}

#[test]
fn pictures_and_objects_are_sized_boxes() {
    let dir = TempDir::new("odt");
    let body = r#"<text:p>Above</text:p><text:p><draw:frame svg:width="2in" svg:height="1in"><draw:image xlink:href="Pictures/a.png"/></draw:frame></text:p><text:p><draw:frame svg:width="1in" svg:height="1in"><draw:object xlink:href="./Object 1"/></draw:frame></text:p><text:p>Below</text:p>"#;
    let p = dir.join("pics.odt");
    write(&p, "", body, None, &[("Pictures/a.png", b"not really a png")]);
    let mut doc = documents::open(&p, &OpenContext::default());
    let f = support::view_until(|| view(&mut doc, 800, 2000), |f| f.texts().contains(&"Picture"));
    let labels: Vec<&str> = f.texts().into_iter().filter(|s| !["Above", "Below"].contains(s)).collect();
    assert_eq!(labels, vec!["Picture", "Embedded object"]);
    assert!(find(&f, "Below").0.y > find(&f, "Above").0.bottom() + 96 + 96 - 1, "2in x 1in picture and 1in object boxes between them");
}

#[test]
fn links_notes_and_fields_show_their_text() {
    let dir = TempDir::new("odt");
    let body = r#"<text:p>See <text:a xlink:href="https://example.com">the site</text:a><text:note><text:note-citation>1</text:note-citation><text:note-body><text:p>hidden note</text:p></text:note-body></text:note> on <text:date>1 Dec</text:date>.</text:p>"#;
    let mut doc = open(&dir, "", body, None);
    let f = view(&mut doc, 800, 600);
    let all = f.texts().concat();
    assert!(all.contains("the site") && all.contains("1 Dec"), "{all}");
    assert!(!all.contains("hidden note"));
    assert!(find(&f, "the site").2.underline);
}

#[test]
fn not_a_package_gets_a_file_card() {
    let dir = TempDir::new("odt");
    let p = dir.join("bad.odt");
    std::fs::write(&p, b"plain text, not a zip").unwrap();
    assert_eq!(documents::open(&p, &OpenContext::default()).kind(), "file-card");
}
