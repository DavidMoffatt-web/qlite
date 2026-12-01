//! PowerPoint decks, tested through the document layer: given a generated pptx package and a
//! viewport, which slides are placed where, and what text, fills and pictures each one shows.

mod support;

use qlite::documents::{self, flow, Color, FixedMeasure, Frame, Item, Nav, OpenContext, Rect, TextStyle, Viewport};
use support::{write_zip, TempDir};

const NS: &str = r#"xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main""#;
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

/// 10 x 7.5 inch slides: 960 x 720 px at 96 dpi.
const CX: i64 = 9_144_000;
const CY: i64 = 6_858_000;

/// One generated slide: the shapes inside `<p:spTree>`, extra relationships (id, type, target)
/// and an optional `<p:bg>`.
#[derive(Default)]
struct Slide {
    shapes: String,
    rels: Vec<(&'static str, &'static str, &'static str)>,
    bg: Option<&'static str>,
}

fn slide(shapes: impl Into<String>) -> Slide {
    Slide { shapes: shapes.into(), ..Slide::default() }
}

/// A pptx package. Every slide uses one layout whose shapes are `layout`, under one master
/// whose shapes are `master` and whose text styles are `tx_styles`; the theme's colours
/// come from `theme_colors` (inside `<a:clrScheme>`).
#[derive(Default)]
struct Pptx {
    /// `cx`, `cy` of `<p:sldSz>`, if not the default 4:3.
    size: Option<(&'static str, &'static str)>,
    slides: Vec<Slide>,
    layout: String,
    master: String,
    tx_styles: String,
    theme_colors: String,
    parts: Vec<(&'static str, Vec<u8>)>,
}

fn rels(list: &[(String, String, String)]) -> String {
    let mut s = String::from(r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#);
    for (id, ty, target) in list {
        s.push_str(&format!(r#"<Relationship Id="{id}" Type="{REL}/{ty}" Target="{target}"/>"#));
    }
    s.push_str("</Relationships>");
    s
}

fn r(id: &str, ty: &str, target: &str) -> (String, String, String) {
    (id.into(), ty.into(), target.into())
}

impl Pptx {
    fn new(slides: Vec<Slide>) -> Self {
        Pptx { slides, ..Pptx::default() }
    }

    fn write(&self, path: &std::path::Path) {
        let ct = r#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/></Types>"#;
        let mut ids = String::new();
        let mut pres_rels = vec![r("rIdM", "slideMaster", "slideMasters/slideMaster1.xml")];
        let mut entries: Vec<(String, Vec<u8>)> = vec![
            ("[Content_Types].xml".into(), ct.into()),
            ("_rels/.rels".into(), rels(&[r("rId1", "officeDocument", "ppt/presentation.xml")]).into_bytes()),
        ];
        for (i, s) in self.slides.iter().enumerate() {
            let n = i + 1;
            ids.push_str(&format!(r#"<p:sldId id="{}" r:id="rIdS{n}"/>"#, 255 + n));
            pres_rels.push(r(&format!("rIdS{n}"), "slide", &format!("slides/slide{n}.xml")));
            let bg = s.bg.map(|b| format!("<p:bg>{b}</p:bg>")).unwrap_or_default();
            let xml = format!(
                r#"<?xml version="1.0" encoding="UTF-8"?><p:sld {NS}><p:cSld>{bg}<p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>{}</p:spTree></p:cSld></p:sld>"#,
                s.shapes
            );
            entries.push((format!("ppt/slides/slide{n}.xml"), xml.into_bytes()));
            let mut sr = vec![r("rIdL", "slideLayout", "../slideLayouts/slideLayout1.xml")];
            sr.extend(s.rels.iter().map(|(a, b, c)| r(a, b, c)));
            entries.push((format!("ppt/slides/_rels/slide{n}.xml.rels"), rels(&sr).into_bytes()));
        }
        let pres = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><p:presentation {NS}><p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rIdM"/></p:sldMasterIdLst><p:sldIdLst>{ids}</p:sldIdLst><p:sldSz cx="{}" cy="{}"/></p:presentation>"#,
            self.size.map_or(CX.to_string(), |s| s.0.to_string()),
            self.size.map_or(CY.to_string(), |s| s.1.to_string())
        );
        entries.push(("ppt/presentation.xml".into(), pres.into_bytes()));
        entries.push(("ppt/_rels/presentation.xml.rels".into(), rels(&pres_rels).into_bytes()));
        let tree = |shapes: &str| format!(r#"<p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>{shapes}</p:spTree></p:cSld>"#);
        let layout = format!(r#"<?xml version="1.0" encoding="UTF-8"?><p:sldLayout {NS}>{}</p:sldLayout>"#, tree(&self.layout));
        entries.push(("ppt/slideLayouts/slideLayout1.xml".into(), layout.into_bytes()));
        entries.push((
            "ppt/slideLayouts/_rels/slideLayout1.xml.rels".into(),
            rels(&[r("rId1", "slideMaster", "../slideMasters/slideMaster1.xml")]).into_bytes(),
        ));
        let master = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><p:sldMaster {NS}>{}<p:txStyles>{}</p:txStyles></p:sldMaster>"#,
            tree(&self.master),
            self.tx_styles
        );
        entries.push(("ppt/slideMasters/slideMaster1.xml".into(), master.into_bytes()));
        entries.push((
            "ppt/slideMasters/_rels/slideMaster1.xml.rels".into(),
            rels(&[r("rId1", "slideLayout", "../slideLayouts/slideLayout1.xml"), r("rId2", "theme", "../theme/theme1.xml")]).into_bytes(),
        ));
        let theme = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><a:theme {NS} name="T"><a:themeElements><a:clrScheme name="C">{}</a:clrScheme></a:themeElements></a:theme>"#,
            self.theme_colors
        );
        entries.push(("ppt/theme/theme1.xml".into(), theme.into_bytes()));
        for (name, body) in &self.parts {
            entries.push((name.to_string(), body.clone()));
        }
        let refs: Vec<(&str, &[u8])> = entries.iter().map(|(n, b)| (n.as_str(), b.as_slice())).collect();
        write_zip(path, &refs);
    }
}

fn open(dir: &TempDir, pptx: &Pptx) -> Box<dyn documents::Document> {
    let p = dir.join("deck.pptx");
    pptx.write(&p);
    documents::open(&p, &OpenContext::default())
}

/// A text box at (x, y) sized w x h, in 96-dpi pixels, holding `paras` (inner XML of `<p:txBody>` after the body properties).
fn text_box(x: i64, y: i64, w: i64, h: i64, body: &str) -> String {
    format!(
        r#"<p:sp><p:nvSpPr><p:cNvPr id="2" name="T"/><p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="{}" y="{}"/><a:ext cx="{}" cy="{}"/></a:xfrm></p:spPr><p:txBody><a:bodyPr lIns="0" tIns="0" rIns="0" bIns="0"/>{body}</p:txBody></p:sp>"#,
        x * 9525,
        y * 9525,
        w * 9525,
        h * 9525
    )
}

fn para(text: &str) -> String {
    format!(r#"<a:p><a:r><a:t>{text}</a:t></a:r></a:p>"#)
}

/// Fit-width at this window: 8 px margin each side.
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

fn fills(f: &Frame, color: Color) -> Vec<Rect> {
    f.items
        .iter()
        .filter_map(|i| match i {
            Item::Fill { rect, color: c } if *c == color => Some(*rect),
            _ => None,
        })
        .collect()
}

#[test]
fn slides_stack_down_the_window_fitted_to_its_width() {
    let dir = TempDir::new("pptx");
    let deck = Pptx::new(vec![
        slide(text_box(96, 72, 400, 100, &para("First slide"))),
        slide(text_box(96, 72, 400, 100, &para("Second slide"))),
    ]);
    let mut doc = open(&dir, &deck);
    assert_eq!(doc.kind(), "pptx");
    // 976 px window: 960 px of slide between 8 px margins, so 1 px per 96-dpi px.
    let f = view(&mut doc, 976, 1600);
    let pages = fills(&f, Color::WHITE);
    assert_eq!(pages, vec![Rect::new(8, 8, 960, 720), Rect::new(8, 736, 960, 720)]);
    assert_eq!(f.extent.height, 8 + 720 + 8 + 720 + 8);
    let (a, _, _) = find(&f, "First slide");
    let (b, _, _) = find(&f, "Second slide");
    assert_eq!((a.x, a.y), (8 + 96, 8 + 72));
    assert_eq!((b.x, b.y), (8 + 96, 736 + 72));
}

#[test]
fn runs_keep_size_weight_colour_and_font_and_scale_with_the_slide() {
    let dir = TempDir::new("pptx");
    let body = r#"<a:p><a:r><a:rPr sz="2400" b="1" i="1" u="sng"><a:solidFill><a:srgbClr val="FF0000"/></a:solidFill><a:latin typeface="Courier New"/></a:rPr><a:t>Loud</a:t></a:r><a:r><a:rPr sz="1200" b="0"/><a:t xml:space="preserve"> quiet</a:t></a:r></a:p>"#;
    let mut doc = open(&dir, &Pptx::new(vec![slide(text_box(0, 0, 960, 200, body))]));
    let f = view(&mut doc, 976, 800);
    let (_, _, loud) = find(&f, "Loud");
    let (_, _, quiet) = find(&f, "quiet");
    assert!(loud.bold && loud.italic && loud.underline);
    assert_eq!(loud.color, Color::hex(0xFF0000));
    assert_eq!(loud.family, documents::Family::Mono);
    assert_eq!(loud.size, 32, "24 pt is 32 px at full size");
    assert!(!quiet.bold);
    assert_eq!(quiet.size, 16);
    // A window half as wide shows the slide at half size, text included.
    let half = view(&mut doc, 8 + 480 + 8, 800);
    assert_eq!(find(&half, "Loud").2.size, 16);
}

#[test]
fn paragraphs_align_and_wrap_inside_their_box() {
    let dir = TempDir::new("pptx");
    let body = [
        r#"<a:p><a:pPr algn="ctr"/><a:r><a:t>Middle</a:t></a:r></a:p>"#.to_string(),
        r#"<a:p><a:pPr algn="r"/><a:r><a:t>Right</a:t></a:r></a:p>"#.to_string(),
        para(&"word ".repeat(40)),
    ]
    .concat();
    let mut doc = open(&dir, &Pptx::new(vec![slide(text_box(100, 100, 400, 600, &body))]));
    let f = view(&mut doc, 976, 800);
    let (m, _, _) = find(&f, "Middle");
    let (r, _, _) = find(&f, "Right");
    assert!((m.x + m.w / 2 - (8 + 100 + 200)).abs() <= 1, "centred in the box: {m:?}");
    assert_eq!(r.right(), 8 + 100 + 400, "right edge of the box: {r:?}");
    let words: Vec<Rect> = texts(&f).into_iter().filter(|(_, t, _)| t.starts_with("word")).map(|t| t.0).collect();
    assert!(words.len() > 1, "wrapped");
    assert!(words.iter().all(|w| w.x == 108 && w.right() <= 508), "{words:?}");
    assert!(words[0].y > r.y, "paragraphs flow down");
}

fn shape(x: i64, y: i64, w: i64, h: i64, fill: &str, body: &str) -> String {
    format!(
        r#"<p:sp><p:nvSpPr><p:cNvPr id="3" name="S"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="{}" y="{}"/><a:ext cx="{}" cy="{}"/></a:xfrm><a:prstGeom prst="rect"/>{fill}</p:spPr>{body}</p:sp>"#,
        x * 9525,
        y * 9525,
        w * 9525,
        h * 9525
    )
}

#[test]
fn backgrounds_and_shape_fills_use_their_colours_and_the_theme() {
    let dir = TempDir::new("pptx");
    let shapes = [
        shape(100, 100, 200, 100, r#"<a:solidFill><a:srgbClr val="00FF00"/></a:solidFill>"#, ""),
        shape(400, 100, 200, 100, r#"<a:solidFill><a:schemeClr val="accent1"/></a:solidFill>"#, ""),
        shape(700, 100, 200, 100, "<a:noFill/>", ""),
    ]
    .concat();
    let bg = r#"<p:bgPr><a:solidFill><a:srgbClr val="112233"/></a:solidFill><a:effectLst/></p:bgPr>"#;
    let deck = Pptx {
        theme_colors: r#"<a:dk1><a:sysClr val="windowText" lastClr="000000"/></a:dk1><a:lt1><a:sysClr val="window" lastClr="FFFFFF"/></a:lt1><a:accent1><a:srgbClr val="4472C4"/></a:accent1>"#.into(),
        ..Pptx::new(vec![Slide { bg: Some(bg), ..slide(shapes) }, slide("")])
    };
    let mut doc = open(&dir, &deck);
    let f = view(&mut doc, 976, 1600);
    assert_eq!(fills(&f, Color::hex(0x112233)), vec![Rect::new(8, 8, 960, 720)], "slide background");
    assert_eq!(fills(&f, Color::WHITE), vec![Rect::new(8, 736, 960, 720)], "second slide is plain white");
    assert_eq!(fills(&f, Color::hex(0x00FF00)), vec![Rect::new(108, 108, 200, 100)]);
    assert_eq!(fills(&f, Color::hex(0x4472C4)), vec![Rect::new(408, 108, 200, 100)], "theme accent");
    assert_eq!(f.items.len(), 4 + 2, "nothing drawn for the unfilled shape, then the page label: {:?}", f.items);
}

#[test]
fn text_sits_inside_the_body_insets_and_anchors() {
    let dir = TempDir::new("pptx");
    let centred = r#"<p:txBody><a:bodyPr anchor="ctr"/><a:p><a:r><a:rPr sz="1500"/><a:t>Mid</a:t></a:r></a:p></p:txBody>"#;
    let bottom = r#"<p:txBody><a:bodyPr anchor="b" lIns="0" bIns="0"/><a:p><a:r><a:rPr sz="1500"/><a:t>Low</a:t></a:r></a:p></p:txBody>"#;
    let top = r#"<p:txBody><a:bodyPr/><a:p><a:r><a:t>High</a:t></a:r></a:p></p:txBody>"#;
    let shapes = [shape(0, 0, 400, 200, "", centred), shape(0, 300, 400, 200, "", bottom), shape(500, 0, 400, 200, "", top)].concat();
    let mut doc = open(&dir, &Pptx::new(vec![slide(shapes)]));
    let f = view(&mut doc, 976, 800);
    // 15 pt is 20 px, a 25 px line with FixedMeasure.
    let (mid, _, _) = find(&f, "Mid");
    assert_eq!(mid.x, 8 + 10, "default inset 0.1 in left");
    assert!((mid.y * 2 + mid.h - 2 * (8 + 100)).abs() <= 1, "centred: {mid:?}");
    let (low, _, _) = find(&f, "Low");
    assert_eq!((low.x, low.bottom()), (8, 8 + 500));
    let (high, _, _) = find(&f, "High");
    assert_eq!((high.x, high.y), (8 + 500 + 10, 8 + 5), "0.05 in top inset");
}

fn emu_xfrm(tag: &str, x: i64, y: i64, w: i64, h: i64) -> String {
    format!(r#"<{tag}><a:off x="{}" y="{}"/><a:ext cx="{}" cy="{}"/></{tag}>"#, x * 9525, y * 9525, w * 9525, h * 9525)
}

fn picture(embed: &str, nv: &str, x: i64, y: i64, w: i64, h: i64) -> String {
    format!(
        r#"<p:pic><p:nvPicPr><p:cNvPr id="4" name="P"/><p:cNvPicPr/><p:nvPr>{nv}</p:nvPr></p:nvPicPr><p:blipFill><a:blip r:embed="{embed}"/></p:blipFill><p:spPr>{}</p:spPr></p:pic>"#,
        emu_xfrm("a:xfrm", x, y, w, h)
    )
}

fn frame(uri: &str, x: i64, y: i64, w: i64, h: i64) -> String {
    format!(
        r#"<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="5" name="G"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr>{}<a:graphic><a:graphicData uri="{uri}"/></a:graphic></p:graphicFrame>"#,
        emu_xfrm("p:xfrm", x, y, w, h)
    )
}

fn placeholder_boxes(f: &Frame) -> Vec<Rect> {
    fills(f, flow::PLACEHOLDER_BORDER)
}

#[test]
fn pictures_sit_where_placed_and_charts_smartart_tables_and_media_are_labelled() {
    let dir = TempDir::new("pptx");
    let shapes = [
        picture("rIdImg", "", 10, 10, 200, 100),
        frame("http://schemas.openxmlformats.org/drawingml/2006/chart", 300, 10, 200, 100),
        frame("http://schemas.openxmlformats.org/drawingml/2006/diagram", 600, 10, 200, 100),
        frame("http://schemas.openxmlformats.org/drawingml/2006/table", 10, 300, 200, 100),
        picture("rIdImg", r#"<a:videoFile r:link="rIdV"/>"#, 300, 300, 200, 100),
        frame("http://schemas.openxmlformats.org/presentationml/2006/ole", 600, 300, 200, 100),
    ]
    .concat();
    let deck = Pptx {
        parts: vec![("ppt/media/image1.png", b"not really a png".to_vec())],
        ..Pptx::new(vec![Slide { rels: vec![("rIdImg", "image", "../media/image1.png")], ..slide(shapes) }])
    };
    let mut doc = open(&dir, &deck);
    let f = support::view_until(|| view(&mut doc, 976, 800), |f| f.texts().contains(&"Picture"));
    // Off Windows (and for this corrupt image everywhere) the picture is a labelled box too.
    assert_eq!(f.texts(), vec!["Picture", "Chart", "SmartArt", "Table", "Video", "Embedded object", "1 / 1"]);
    let boxes = placeholder_boxes(&f);
    assert_eq!(boxes[0], Rect::new(18, 18, 200, 100));
    assert_eq!(boxes[1], Rect::new(308, 18, 200, 100));
    assert_eq!(boxes[4], Rect::new(308, 308, 200, 100));
}

/// A placeholder shape: `ph` is the `<p:ph .../>` element, `xfrm` may be empty to inherit.
fn ph(ph: &str, xfrm: &str, body: &str) -> String {
    format!(
        r#"<p:sp><p:nvSpPr><p:cNvPr id="6" name="Ph"/><p:cNvSpPr/><p:nvPr>{ph}</p:nvPr></p:nvSpPr><p:spPr>{xfrm}</p:spPr><p:txBody>{body}</p:txBody></p:sp>"#
    )
}

#[test]
fn placeholders_take_their_place_and_text_style_from_the_layout_and_master() {
    let dir = TempDir::new("pptx");
    let insets = r#"lIns="0" tIns="0" rIns="0" bIns="0""#;
    let deck = Pptx {
        master: [
            ph(r#"<p:ph type="title"/>"#, &emu_xfrm("a:xfrm", 50, 20, 860, 100), &format!(r#"<a:bodyPr {insets} anchor="b"/><a:p><a:r><a:t>Click to edit Master title style</a:t></a:r></a:p>"#)),
            ph(r#"<p:ph type="body" idx="1"/>"#, &emu_xfrm("a:xfrm", 50, 150, 860, 500), &format!(r#"<a:bodyPr {insets}/><a:p><a:r><a:t>Master text</a:t></a:r></a:p>"#)),
            // Decoration on the master shows on every slide.
            shape(0, 700, 960, 20, r#"<a:solidFill><a:srgbClr val="0000AA"/></a:solidFill>"#, ""),
        ]
        .concat(),
        tx_styles: r#"<p:titleStyle><a:lvl1pPr algn="ctr"><a:defRPr sz="4400" b="1"/></a:lvl1pPr></p:titleStyle><p:bodyStyle><a:lvl1pPr><a:defRPr sz="2800"/></a:lvl1pPr><a:lvl2pPr><a:defRPr sz="2400"/></a:lvl2pPr></p:bodyStyle><p:otherStyle/>"#.into(),
        // The layout moves the body down and makes its text red.
        layout: ph(r#"<p:ph idx="1"/>"#, &emu_xfrm("a:xfrm", 50, 300, 860, 300), r#"<a:bodyPr/><a:lstStyle><a:lvl1pPr><a:defRPr><a:solidFill><a:srgbClr val="CC0000"/></a:solidFill></a:defRPr></a:lvl1pPr></a:lstStyle><a:p><a:r><a:t>Layout text</a:t></a:r></a:p>"#),
        ..Pptx::new(vec![slide(
            [
                ph(r#"<p:ph type="title"/>"#, "", r#"<a:bodyPr/><a:p><a:r><a:t>Deck title</a:t></a:r></a:p>"#),
                ph(r#"<p:ph idx="1"/>"#, "", r#"<a:bodyPr/><a:p><a:r><a:t>Point</a:t></a:r></a:p><a:p><a:pPr lvl="1"/><a:r><a:t>Sub point</a:t></a:r></a:p>"#),
            ]
            .concat(),
        )])
    };
    let mut doc = open(&dir, &deck);
    let f = view(&mut doc, 976, 800);
    let shown = f.texts();
    assert!(!shown.iter().any(|t| t.contains("Master") || t.contains("Layout")), "template prompts are not drawn: {shown:?}");
    let (title, _, ts) = find(&f, "Deck title");
    assert_eq!((ts.size, ts.bold), (59, true), "44 pt bold from the master's title style");
    assert!((title.x + title.w / 2 - (8 + 50 + 430)).abs() <= 1, "centred in the master's title box: {title:?}");
    assert_eq!(title.bottom(), 8 + 120, "anchored to the bottom by the master's body properties");
    let (point, _, ps) = find(&f, "Point");
    assert_eq!((point.x, point.y), (8 + 50, 8 + 300), "the layout's position, the master's insets");
    assert_eq!((ps.size, ps.color), (37, Color::hex(0xCC0000)), "28 pt from the master, red from the layout");
    let (_, _, sub) = find(&f, "Sub point");
    assert_eq!(sub.size, 32, "second level is 24 pt");
    assert_eq!(fills(&f, Color::hex(0x0000AA)), vec![Rect::new(8, 708, 960, 20)]);
}

#[test]
fn grouped_shapes_are_placed_through_the_group_transform() {
    let dir = TempDir::new("pptx");
    // Children are laid out in a 100 x 100 space that the group draws at (200, 100), twice as big.
    let group = format!(
        r#"<p:grpSp><p:nvGrpSpPr><p:cNvPr id="7" name="G"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x="{}" y="{}"/><a:ext cx="{}" cy="{}"/><a:chOff x="0" y="0"/><a:chExt cx="{}" cy="{}"/></a:xfrm></p:grpSpPr>{}</p:grpSp>"#,
        200 * 9525,
        100 * 9525,
        200 * 9525,
        200 * 9525,
        100 * 9525,
        100 * 9525,
        shape(50, 0, 50, 50, r#"<a:solidFill><a:srgbClr val="ABCDEF"/></a:solidFill>"#, ""),
    );
    let mut doc = open(&dir, &Pptx::new(vec![slide(group)]));
    let f = view(&mut doc, 976, 800);
    assert_eq!(fills(&f, Color::hex(0xABCDEF)), vec![Rect::new(8 + 300, 8 + 100, 100, 100)]);
}

#[test]
fn scrolling_wheel_and_zoom_work_like_pdf_pages() {
    let dir = TempDir::new("pptx");
    let slides = (1..=200).map(|i| slide(text_box(96, 72, 400, 100, &para(&format!("Slide {i}"))))).collect();
    let mut doc = open(&dir, &Pptx::new(slides));
    let vp = Viewport::new(976, 600);
    let top = doc.view(&vp, &FixedMeasure);
    assert_eq!(top.steps, documents::page_stack::steps(&vp), "same steps as PDF");
    assert!(top.texts().contains(&"Slide 1"));
    assert!(top.texts().contains(&"1 / 200"), "page label like PDF: {:?}", top.texts());
    assert!(!top.texts().iter().any(|t| t.starts_with("Slide 2")), "only visible slides are drawn");

    let end = vp.navigate(Nav::End, &top.steps, top.extent);
    let bottom = doc.view(&end, &FixedMeasure);
    assert!(bottom.texts().contains(&"Slide 200"), "{:?}", bottom.texts());
    assert!(bottom.texts().contains(&"200 / 200"));

    let wheeled = vp.navigate(Nav::Wheel(-1), &top.steps, top.extent);
    assert_eq!(wheeled.scroll_y, top.steps.wheel_y);

    // Ctrl+wheel zoom makes the slides wider than the window, so they scroll sideways too.
    let zoomed = doc.view(&vp.zoom_wheel(3, 0, 0), &FixedMeasure);
    assert!(zoomed.extent.width > 976);
    assert!(find(&zoomed, "Slide 1").2.size > find(&top, "Slide 1").2.size);
}

#[test]
fn every_powerpoint_package_type_is_claimed_and_legacy_ppt_gets_a_file_card() {
    for ext in ["pptx", "pptm", "ppsx", "potx"] {
        assert!(documents::handles(std::path::Path::new(&format!("a.{ext}"))), "{ext}");
    }
    let dir = TempDir::new("pptx");
    let p = dir.join("old.ppt");
    std::fs::write(&p, b"\xD0\xCF\x11\xE0 not a zip").unwrap();
    assert_eq!(documents::open(&p, &OpenContext::default()).kind(), "file-card");
    let broken = dir.join("broken.pptx");
    std::fs::write(&broken, b"not a zip").unwrap();
    assert_eq!(documents::open(&broken, &OpenContext::default()).kind(), "file-card");
}

#[test]
fn an_impossible_slide_size_falls_back_to_the_default() {
    let dir = TempDir::new("pptx-size");
    let deck = || Pptx::new(vec![slide(text_box(10, 10, 200, 40, &para("Hi")))]);
    let normal = view(&mut open(&dir, &deck()), 800, 600).extent;
    // PowerPoint allows 1 to 56 inches a side; a damaged file can say anything.
    for size in [("9144000", "1e308"), ("1", "6858000"), ("99999999999", "6858000")] {
        let extent = view(&mut open(&dir, &Pptx { size: Some(size), ..deck() }), 800, 600).extent;
        assert_eq!(extent, normal, "{size:?}");
    }
}
