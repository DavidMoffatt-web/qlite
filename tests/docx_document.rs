//! Word documents, tested through the document layer: given a generated docx package and a
//! viewport, what text, boxes and pictures are laid out where.

mod support;

use qlite::documents::{self, ooxml, Color, Family, FixedMeasure, Frame, Item, OpenContext, Rect, TextStyle, Viewport, theme::Palette};
use support::{write_zip, TempDir};

const W: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture" xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:v="urn:schemas-microsoft-com:vml""#;

/// A docx package: `body` goes inside `<w:body>`; optional styles, numbering and extra
/// relationships (id, type suffix, target) and parts.
struct Docx<'a> {
    body: &'a str,
    styles: Option<&'a str>,
    numbering: Option<&'a str>,
    rels: Vec<(&'a str, &'a str, &'a str)>,
    parts: Vec<(&'a str, &'a [u8])>,
}

impl<'a> Docx<'a> {
    fn new(body: &'a str) -> Self {
        Docx { body, styles: None, numbering: None, rels: Vec::new(), parts: Vec::new() }
    }

    fn write(&self, path: &std::path::Path) {
        let ct = r#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#;
        let root = r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#;
        let doc = format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document {W}><w:body>{}</w:body></w:document>"#, self.body);
        let mut rels = String::from(r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#);
        let rel = |id: &str, ty: &str, target: &str| {
            format!(r#"<Relationship Id="{id}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/{ty}" Target="{target}"/>"#)
        };
        let mut entries: Vec<(String, Vec<u8>)> = vec![
            ("[Content_Types].xml".into(), ct.into()),
            ("_rels/.rels".into(), root.into()),
            ("word/document.xml".into(), doc.into_bytes()),
        ];
        if let Some(s) = self.styles {
            rels.push_str(&rel("rIdS", "styles", "styles.xml"));
            entries.push(("word/styles.xml".into(), format!(r#"<?xml version="1.0"?><w:styles {W}>{s}</w:styles>"#).into_bytes()));
        }
        if let Some(n) = self.numbering {
            rels.push_str(&rel("rIdN", "numbering", "numbering.xml"));
            entries.push(("word/numbering.xml".into(), format!(r#"<?xml version="1.0"?><w:numbering {W}>{n}</w:numbering>"#).into_bytes()));
        }
        for (id, ty, target) in &self.rels {
            rels.push_str(&rel(id, ty, target));
        }
        rels.push_str("</Relationships>");
        entries.push(("word/_rels/document.xml.rels".into(), rels.into_bytes()));
        for (name, body) in &self.parts {
            entries.push((name.to_string(), body.to_vec()));
        }
        let refs: Vec<(&str, &[u8])> = entries.iter().map(|(n, b)| (n.as_str(), b.as_slice())).collect();
        write_zip(path, &refs);
    }
}

fn open(dir: &TempDir, docx: &Docx) -> Box<dyn documents::Document> {
    let p = dir.join("doc.docx");
    docx.write(&p);
    documents::open(&p, &OpenContext::default())
}

fn para(text: &str) -> String {
    format!(r#"<w:p><w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:p>"#)
}

fn view(doc: &mut Box<dyn documents::Document>, w: i32, h: i32) -> Frame {
    doc.view(&Viewport::new(w, h), &FixedMeasure)
}

/// Every text item with its rect and style, in paint order.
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
fn paragraphs_flow_top_to_bottom() {
    let dir = TempDir::new("docx");
    let mut doc = open(&dir, &Docx::new(&[para("First paragraph."), para("Second &amp; last.")].concat()));
    assert_eq!(doc.kind(), "docx");
    let f = view(&mut doc, 800, 600);
    assert_eq!(f.texts(), vec!["First paragraph.", "Second & last."]);
    let (a, b) = (find(&f, "First").0, find(&f, "Second").0);
    assert!(b.y > a.bottom() - 1, "second below first: {a:?} {b:?}");
    assert_eq!(a.x, b.x, "same left margin");
}

#[test]
fn legacy_doc_and_other_word_types() {
    assert!(documents::handles(std::path::Path::new("a.docx")));
    assert!(documents::handles(std::path::Path::new("a.DOCM")));
    let dir = TempDir::new("docx");
    let p = dir.join("old.doc");
    std::fs::write(&p, b"\xD0\xCF\x11\xE0 not a zip").unwrap();
    assert_eq!(documents::open(&p, &OpenContext::default()).kind(), "file-card");
}

#[test]
fn a_document_part_too_big_to_lay_out_within_the_budget_gets_a_file_card() {
    let dir = TempDir::new("docx-big");
    let n = ooxml::MAX_XML_PART as usize / para("Some words in a paragraph.").len() + 1;
    let mut doc = open(&dir, &Docx::new(&para("Some words in a paragraph.").repeat(n)));
    assert_eq!(doc.kind(), "file-card");
    let f = view(&mut doc, 800, 600);
    assert!(f.texts().iter().any(|t| t.contains("too large")), "{:?}", f.texts());
}

#[test]
fn a_document_part_just_under_the_limit_opens() {
    let dir = TempDir::new("docx-under");
    let n = ooxml::MAX_XML_PART as usize / para("Some words in a paragraph.").len() / 2;
    let doc = open(&dir, &Docx::new(&para("Some words in a paragraph.").repeat(n)));
    assert_eq!(doc.kind(), "docx");
}

#[test]
fn long_paragraphs_wrap_to_the_window_width() {
    let dir = TempDir::new("docx");
    let words = "lorem ipsum dolor sit amet ".repeat(20);
    let mut doc = open(&dir, &Docx::new(&para(words.trim())));
    let narrow = view(&mut doc, 400, 2000);
    let wide = view(&mut doc, 1200, 2000);
    assert!(narrow.texts().len() > wide.texts().len(), "{} vs {} lines", narrow.texts().len(), wide.texts().len());
    for (r, _, _) in texts(&narrow) {
        assert!(r.right() <= 400, "line inside the window: {r:?}");
    }
    assert!(narrow.extent.height > wide.extent.height);
    assert_eq!(narrow.extent.width, 400, "no sideways scrolling");
}

#[test]
fn runs_keep_bold_italic_underline_size_and_colour() {
    let dir = TempDir::new("docx");
    let body = r#"<w:p><w:r><w:t xml:space="preserve">plain </w:t></w:r><w:r><w:rPr><w:b/><w:i/><w:u w:val="single"/><w:sz w:val="48"/><w:color w:val="FF0000"/></w:rPr><w:t>loud</w:t></w:r><w:r><w:rPr><w:b w:val="0"/><w:rFonts w:ascii="Courier New"/></w:rPr><w:t xml:space="preserve"> code</w:t></w:r></w:p>"#;
    let mut doc = open(&dir, &Docx::new(body));
    let f = view(&mut doc, 800, 600);
    let (pr, _, plain) = find(&f, "plain");
    let (lr, _, loud) = find(&f, "loud");
    let (_, _, code) = find(&f, "code");
    assert!(!plain.bold && !plain.italic && !plain.underline);
    assert!(loud.bold && loud.italic && loud.underline);
    assert_eq!(loud.color, Color::hex(0xFF0000));
    assert_eq!(loud.size, 32, "24 pt is 32 px at 96 dpi");
    assert_eq!(plain.size, 15, "11 pt default");
    assert_eq!(code.family, Family::Mono);
    assert!(lr.x > pr.x, "same line, after 'plain'");
    assert_eq!(lr.bottom(), pr.bottom(), "runs share the line's bottom edge");
}

#[test]
fn headings_use_their_paragraph_styles() {
    let dir = TempDir::new("docx");
    let styles = r#"<w:docDefaults><w:rPrDefault><w:rPr><w:sz w:val="20"/></w:rPr></w:rPrDefault></w:docDefaults>
        <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
        <w:style w:type="paragraph" w:styleId="Big"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:pPr><w:jc w:val="center"/></w:pPr><w:rPr><w:sz w:val="40"/><w:color w:val="112233"/></w:rPr></w:style>"#;
    let body = r#"<w:p><w:pPr><w:pStyle w:val="Big"/></w:pPr><w:r><w:t>Report</w:t></w:r></w:p>
        <w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>Built-in look</w:t></w:r></w:p>
        <w:p><w:r><w:t>Body</w:t></w:r></w:p>"#;
    let mut doc = open(&dir, &Docx { styles: Some(styles), ..Docx::new(body) });
    let f = view(&mut doc, 800, 600);
    let (hr, _, h) = find(&f, "Report");
    let (_, _, h2) = find(&f, "Built-in");
    let (br, _, b) = find(&f, "Body");
    assert_eq!(h.size, 27, "20 pt from the style");
    assert!(h.bold, "heading 1 is bold even when the style leaves it out");
    assert_eq!(h.color, Color::hex(0x112233));
    assert!(hr.x > br.x + 100, "centred: {hr:?} vs {br:?}");
    assert!(h2.bold && h2.size > b.size, "Heading2 without a styles entry still looks like a heading");
    assert_eq!(b.size, 13, "10 pt document default");
}

const NUMBERING: &str = r#"<w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/><w:lvlText w:val="&#xF0B7;"/><w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr></w:lvl></w:abstractNum>
    <w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl><w:lvl w:ilvl="1"><w:start w:val="1"/><w:numFmt w:val="lowerLetter"/><w:lvlText w:val="%2)"/></w:lvl></w:abstractNum>
    <w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num><w:num w:numId="2"><w:abstractNumId w:val="1"/></w:num>"#;

fn item(num: u32, lvl: u32, text: &str) -> String {
    format!(r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="{lvl}"/><w:numId w:val="{num}"/></w:numPr></w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>"#)
}

#[test]
fn bulleted_and_numbered_lists_get_labels_and_indents() {
    let dir = TempDir::new("docx");
    let body = [
        para("Intro"),
        item(1, 0, "apples"),
        item(1, 0, "pears"),
        item(2, 0, "first"),
        item(2, 1, "sub one"),
        item(2, 1, "sub two"),
        item(2, 0, "second"),
        item(2, 1, "sub again"),
    ]
    .concat();
    let mut doc = open(&dir, &Docx { numbering: Some(NUMBERING), ..Docx::new(&body) });
    let f = view(&mut doc, 800, 800);
    let t = f.texts();
    let labels: Vec<&str> = t.iter().copied().filter(|s| ["•", "1.", "2.", "a)", "b)"].contains(s)).collect();
    assert_eq!(labels, vec!["•", "•", "1.", "a)", "b)", "2.", "a)"], "{t:?}");
    let (intro, _, _) = find(&f, "Intro");
    let (apples, _, _) = find(&f, "apples");
    let (sub, _, _) = find(&f, "sub one");
    assert_eq!(apples.x - intro.x, 48, "720 twips = 48 px indent");
    assert!(sub.x > apples.x, "level 2 indents further");
    let bullet = texts(&f).into_iter().find(|(_, s, _)| *s == "•").unwrap().0;
    assert!(bullet.x < apples.x && bullet.y <= apples.y + apples.h, "bullet hangs left of the text on its line");
}

#[test]
fn tables_lay_cells_out_in_a_grid() {
    let dir = TempDir::new("docx");
    let cell = |s: &str| format!("<w:tc>{}</w:tc>", para(s));
    let body = format!(
        r#"{}<w:tbl><w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid><w:tr>{}{}</w:tr><w:tr>{}{}</w:tr><w:tr><w:tc><w:tcPr><w:gridSpan w:val="2"/></w:tcPr>{}</w:tc></w:tr></w:tbl>{}"#,
        para("Before"),
        cell("Name"),
        cell("Qty"),
        cell("Apple"),
        cell("3"),
        para("Total across both"),
        para("After")
    );
    let mut doc = open(&dir, &Docx::new(&body));
    let f = view(&mut doc, 800, 800);
    let (name, qty, apple, three) = (find(&f, "Name").0, find(&f, "Qty").0, find(&f, "Apple").0, find(&f, "3").0);
    assert_eq!(name.y, qty.y, "same row");
    assert_eq!(name.x, apple.x, "same column");
    assert_eq!(qty.x, three.x);
    assert_eq!(qty.x - name.x, 200, "3000 twips = 200 px columns");
    assert!(apple.y > name.bottom());
    let total = find(&f, "Total").0;
    assert_eq!(total.x, name.x, "spanning cell starts in column 1");
    assert!(find(&f, "After").0.y > total.bottom(), "the flow continues below the table");
    let fills = f.items.iter().filter(|i| matches!(i, Item::Fill { .. })).count();
    assert!(fills >= 4 * 5, "cell borders drawn: {fills}");
}

fn drawing(uri: &str, inner: &str) -> String {
    format!(
        r#"<w:p><w:r><w:drawing><wp:inline><wp:extent cx="1905000" cy="952500"/><a:graphic><a:graphicData uri="{uri}">{inner}</a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>"#
    )
}

fn placeholder_boxes(f: &Frame) -> Vec<Rect> {
    f.items
        .iter()
        .filter_map(|i| match i {
            Item::Fill { rect, color } if *color == Palette::LIGHT.edge => Some(*rect),
            _ => None,
        })
        .collect()
}

#[test]
fn pictures_are_inline_boxes_and_unsupported_parts_are_labelled() {
    let dir = TempDir::new("docx");
    let pic = drawing(
        "http://schemas.openxmlformats.org/drawingml/2006/picture",
        r#"<pic:pic><pic:blipFill><a:blip r:embed="rIdImg"/></pic:blipFill></pic:pic>"#,
    );
    let chart = drawing("http://schemas.openxmlformats.org/drawingml/2006/chart", r#"<c:chart r:id="rIdC"/>"#);
    let smart = drawing("http://schemas.openxmlformats.org/drawingml/2006/diagram", "");
    let object = r#"<w:p><w:r><w:object><v:shape style="width:150pt;height:75pt"/></w:object></w:r></w:p>"#;
    let body = [para("Above"), pic, chart, smart, object.to_string(), para("Below")].concat();
    let not_an_image: &[u8] = b"not really a png";
    let docx = Docx {
        rels: vec![("rIdImg", "image", "media/image1.png")],
        parts: vec![("word/media/image1.png", not_an_image)],
        ..Docx::new(&body)
    };
    let mut doc = open(&dir, &docx);
    // The picture is decoded on a background thread: its box is empty until that is done.
    let mut f = view(&mut doc, 800, 2000);
    for _ in 0..200 {
        if f.texts().contains(&"Picture") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
        f = view(&mut doc, 800, 2000);
    }
    // Off Windows (and for this corrupt image everywhere) the picture is a labelled box.
    let labels: Vec<&str> = f.texts().into_iter().filter(|s| !["Above", "Below"].contains(s)).collect();
    assert_eq!(labels, vec!["Picture", "Chart", "SmartArt", "Embedded object"]);
    // 1905000 x 952500 EMU = 200 x 100 px; the box is that big and sits between the paragraphs.
    let boxes = placeholder_boxes(&f);
    assert_eq!(boxes.len(), 4);
    assert_eq!((boxes[0].w, boxes[0].h), (200, 100));
    assert_eq!((boxes[3].w, boxes[3].h), (200, 100), "VML size 150 x 75 pt");
    assert!(boxes[0].y > find(&f, "Above").0.bottom() && boxes[3].bottom() < find(&f, "Below").0.y);
}

#[test]
fn wide_pictures_shrink_to_the_column() {
    let dir = TempDir::new("docx");
    let big = r#"<w:p><w:r><w:drawing><wp:inline><wp:extent cx="9525000" cy="4762500"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/chart"/></a:graphic></wp:inline></w:drawing></w:r></w:p>"#;
    let mut doc = open(&dir, &Docx::new(big));
    let f = view(&mut doc, 500, 800);
    let r = placeholder_boxes(&f)[0];
    assert!(r.right() <= 500 && r.w > 300, "{r:?}");
    assert_eq!(r.w, r.h * 2, "aspect kept");
}

#[test]
fn scrolling_shows_only_what_is_in_view() {
    let dir = TempDir::new("docx");
    let body: String = (0..300).map(|i| para(&format!("Paragraph {i}"))).collect();
    let mut doc = open(&dir, &Docx::new(&body));
    let top = view(&mut doc, 600, 400);
    assert!(top.texts().contains(&"Paragraph 0"));
    assert!(!top.texts().contains(&"Paragraph 200"));
    assert!(top.texts().len() < 40, "only visible paragraphs are drawn");
    let end = Viewport::new(600, 400).scrolled(0, i32::MAX).clamped(top.extent);
    let bottom = doc.view(&end, &FixedMeasure);
    assert!(bottom.texts().contains(&"Paragraph 299"), "{:?}", bottom.texts());
    assert!(!bottom.texts().contains(&"Paragraph 0"));
    for (r, _, _) in texts(&bottom) {
        assert!(r.bottom() > 0 && r.y < 400, "{r:?}");
    }
}

#[test]
fn zoom_scales_text() {
    let dir = TempDir::new("docx");
    let mut doc = open(&dir, &Docx::new(&para("Zoomed")));
    let a = find(&view(&mut doc, 800, 600), "Zoomed").2.size;
    let f = doc.view(&Viewport::new(800, 600).zoomed(2.0), &FixedMeasure);
    assert!((find(&f, "Zoomed").2.size - a * 2).abs() <= 1, "twice the size");
}

#[test]
fn a_typical_document_opens_and_lays_out_quickly() {
    // Budget: under 150 ms to first pixel. A few pages of headings, paragraphs and lists open
    // and lay out here well inside that, even in a debug build.
    let dir = TempDir::new("docx");
    let mut body = String::new();
    for s in 0..10 {
        body += &format!(r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Section {s}</w:t></w:r></w:p>"#);
        for _ in 0..8 {
            body += &para(&"Business text that runs on for a while to fill the line. ".repeat(4));
        }
        for i in 0..5 {
            body += &item(1, 0, &format!("point {i}"));
        }
    }
    let p = dir.join("typical.docx");
    Docx { numbering: Some(NUMBERING), ..Docx::new(&body) }.write(&p);
    let t = std::time::Instant::now();
    let mut doc = documents::open(&p, &OpenContext::default());
    let f = doc.view(&Viewport::new(1000, 800), &FixedMeasure);
    let ms = t.elapsed().as_secs_f64() * 1000.0;
    assert!(f.texts().contains(&"Section 0"));
    assert!(ms < 150.0, "{ms:.1} ms");
}
