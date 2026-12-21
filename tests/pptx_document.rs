//! PowerPoint decks, tested through the document layer: given a generated pptx package and a
//! viewport, which slides are placed where, and what text, fills and pictures each one shows.

mod support;

use qlite::documents::{self, platform::{Platform, PORTABLE}, Bitmap, Host, Brush, Color, Dash, FixedMeasure, Frame, Item, Nav, OpenContext, Pen, Rect, Seg, TextStyle, Vector, ViewMode, Viewport};
use qlite::preview::{Click, Preview};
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
    /// The layout's `<p:bg>` content and extra relationships.
    layout_bg: Option<&'static str>,
    layout_rels: Vec<(&'static str, &'static str, &'static str)>,
    master: String,
    /// The master's `<p:clrMap .../>` element, if any.
    clr_map: &'static str,
    tx_styles: String,
    theme_colors: String,
    /// The theme's `<a:fmtScheme>` content (fill and line style lists).
    theme_formats: String,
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
        let tree = |shapes: &str, bg: Option<&str>| format!(r#"<p:cSld>{}<p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>{shapes}</p:spTree></p:cSld>"#, bg.map(|b| format!("<p:bg>{b}</p:bg>")).unwrap_or_default());
        let layout = format!(r#"<?xml version="1.0" encoding="UTF-8"?><p:sldLayout {NS}>{}</p:sldLayout>"#, tree(&self.layout, self.layout_bg));
        entries.push(("ppt/slideLayouts/slideLayout1.xml".into(), layout.into_bytes()));
        entries.push((
            "ppt/slideLayouts/_rels/slideLayout1.xml.rels".into(),
            rels(
                &std::iter::once(r("rId1", "slideMaster", "../slideMasters/slideMaster1.xml"))
                    .chain(self.layout_rels.iter().map(|(a, b, c)| r(a, b, c)))
                    .collect::<Vec<_>>(),
            )
            .into_bytes(),
        ));
        let master = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><p:sldMaster {NS}>{}{}<p:txStyles>{}</p:txStyles></p:sldMaster>"#,
            tree(&self.master, None),
            self.clr_map,
            self.tx_styles
        );
        entries.push(("ppt/slideMasters/slideMaster1.xml".into(), master.into_bytes()));
        entries.push((
            "ppt/slideMasters/_rels/slideMaster1.xml.rels".into(),
            rels(&[r("rId1", "slideLayout", "../slideLayouts/slideLayout1.xml"), r("rId2", "theme", "../theme/theme1.xml")]).into_bytes(),
        ));
        let theme = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><a:theme {NS} name="T"><a:themeElements><a:clrScheme name="C">{}</a:clrScheme><a:fmtScheme name="F">{}</a:fmtScheme></a:themeElements></a:theme>"#,
            self.theme_colors, self.theme_formats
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
    documents::open(&p, &OpenContext { host: host(), ..OpenContext::default() })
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
    fills(f, qlite::documents::theme::Palette::LIGHT.edge)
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
    assert_eq!(documents::open(&p, &OpenContext { host: host(), ..OpenContext::default() }).kind(), "file-card");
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

/// Pictures whose bytes start with `FAKEIMG` decode to a 1 x 1 bitmap; everything else fails,
/// as it does off Windows.
static FAKE: Platform = Platform {
    decode_image: |bytes, _, _| {
        if bytes.starts_with(b"FAKEIMG") {
            Ok(Bitmap { alpha: false, width: 1, height: 1, bgrx: vec![0; 4] })
        } else {
            Err("not a fake image".into())
        }
    },
    ..PORTABLE
};

/// Documents opened with the fakes above; jobs run there and then.
fn host() -> Host {
    Host { platform: &FAKE, ..Host::INLINE }
}

/// The view once `n` pictures are decoded (on a background thread), or after a second.
fn view_with_bitmaps(doc: &mut Box<dyn documents::Document>, w: i32, h: i32, n: usize) -> Frame {
    let mut f = view(doc, w, h);
    for _ in 0..200 {
        if bitmaps(&f).len() >= n {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
        f = view(doc, w, h);
    }
    f
}

fn bitmaps(f: &Frame) -> Vec<Rect> {
    f.items
        .iter()
        .filter_map(|i| match i {
            Item::Bitmap { rect, .. } => Some(*rect),
            _ => None,
        })
        .collect()
}

#[test]
fn a_picture_background_set_on_the_layout_covers_slides_that_set_none() {
    let dir = TempDir::new("pptx");
    let own = r#"<p:bgPr><a:solidFill><a:srgbClr val="112233"/></a:solidFill></p:bgPr>"#;
    let deck = Pptx {
        layout_bg: Some(r#"<p:bgPr><a:blipFill><a:blip r:embed="rIdBg"/><a:stretch><a:fillRect/></a:stretch></a:blipFill></p:bgPr>"#),
        layout_rels: vec![("rIdBg", "image", "../media/bg.png")],
        parts: vec![("ppt/media/bg.png", b"FAKEIMG".to_vec())],
        ..Pptx::new(vec![slide(""), Slide { bg: Some(own), ..slide("") }])
    };
    let mut doc = open(&dir, &deck);
    let f = view_with_bitmaps(&mut doc, 976, 1600, 1);
    assert_eq!(bitmaps(&f), vec![Rect::new(8, 8, 960, 720)], "only the first slide shows the layout's picture");
    assert_eq!(fills(&f, Color::hex(0x112233)), vec![Rect::new(8, 736, 960, 720)], "the second sets its own colour");
}

#[test]
fn shaded_theme_colours_and_gradients_get_their_real_colour() {
    let dir = TempDir::new("pptx");
    // "Accent 1, lighter 40%" and "Accent 1, darker 50%", as PowerPoint writes them.
    let lighter = r#"<a:solidFill><a:schemeClr val="accent1"><a:lumMod val="60000"/><a:lumOff val="40000"/></a:schemeClr></a:solidFill>"#;
    let darker = r#"<a:solidFill><a:schemeClr val="accent1"><a:lumMod val="50000"/></a:schemeClr></a:solidFill>"#;
    let gradient = r#"<a:gradFill><a:gsLst><a:gs pos="0"><a:srgbClr val="000000"/></a:gs><a:gs pos="100000"><a:srgbClr val="FFFFFF"/></a:gs></a:gsLst><a:lin ang="5400000"/></a:gradFill>"#;
    let xml = [shape(0, 0, 100, 100, lighter, ""), shape(200, 0, 100, 100, darker, ""), shape(400, 0, 100, 100, gradient, "")].concat();
    let deck = Pptx { theme_colors: r#"<a:accent1><a:srgbClr val="4472C4"/></a:accent1>"#.into(), ..Pptx::new(vec![slide(xml)]) };
    let mut doc = open(&dir, &deck);
    let f = view(&mut doc, 976, 800);
    // PowerPoint shows 8FAADC and 203864; HSL rounding may differ by one step per channel.
    let near = |want: u32, at: Rect| {
        let w = Color::hex(want);
        let got = f.items.iter().find_map(|i| match i {
            Item::Fill { rect, color } if *rect == at => Some(*color),
            _ => None,
        });
        let got = got.unwrap_or_else(|| panic!("no fill at {at:?}"));
        let d = |a: u8, b: u8| (a as i32 - b as i32).abs();
        assert!(d(got.r, w.r) <= 1 && d(got.g, w.g) <= 1 && d(got.b, w.b) <= 1, "{got:?} is not {want:06X}");
    };
    near(0x8FAADC, Rect::new(8, 8, 100, 100));
    near(0x203864, Rect::new(208, 8, 100, 100));
    // 90 degrees: black at the top to white at the bottom.
    let (rect, v) = &shapes(&f)[0];
    assert_eq!(*rect, Rect::new(408, 8, 100, 100));
    let Some(Brush::Linear { from, to, stops }) = &v.fill else { panic!("a gradient is drawn as one: {v:?}") };
    let r = |p: (f32, f32)| (p.0.round(), p.1.round());
    assert_eq!((r(*from), r(*to)), ((50.0, 0.0), (50.0, 100.0)));
    assert_eq!(stops, &vec![(0.0, Color::BLACK), (1.0, Color::WHITE)]);
}

#[test]
fn embedded_objects_and_picture_filled_shapes_show_their_pictures() {
    let dir = TempDir::new("pptx");
    let ole = |pic: &str| {
        format!(
            r#"<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="5" name="G"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr>{}<a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/presentationml/2006/ole"><mc:AlternateContent xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"><mc:Choice Requires="v"><p:oleObj r:id="rIdOle"><p:embed/></p:oleObj></mc:Choice><mc:Fallback><p:oleObj r:id="rIdOle"><p:embed/>{pic}</p:oleObj></mc:Fallback></mc:AlternateContent></a:graphicData></a:graphic></p:graphicFrame>"#,
            emu_xfrm("p:xfrm", 10, 10, 200, 100)
        )
    };
    let preview = r#"<p:pic><p:nvPicPr><p:cNvPr id="0" name="O"/><p:cNvPicPr/><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed="rIdImg"/></p:blipFill><p:spPr/></p:pic>"#;
    let filled = shape(300, 10, 200, 100, r#"<a:blipFill><a:blip r:embed="rIdImg"/><a:stretch><a:fillRect/></a:stretch></a:blipFill>"#, "");
    let no_preview = ole("").replace(&emu_xfrm("p:xfrm", 10, 10, 200, 100), &emu_xfrm("p:xfrm", 600, 10, 200, 100));
    let shapes = [ole(preview), filled].concat();
    let deck = Pptx {
        parts: vec![("ppt/media/image1.png", b"FAKEIMG".to_vec())],
        ..Pptx::new(vec![Slide { rels: vec![("rIdImg", "image", "../media/image1.png")], ..slide(shapes + &no_preview) }])
    };
    let mut doc = open(&dir, &deck);
    let f = view_with_bitmaps(&mut doc, 976, 800, 2);
    assert_eq!(bitmaps(&f), vec![Rect::new(18, 18, 200, 100), Rect::new(308, 18, 200, 100)]);
    assert!(f.texts().contains(&"Embedded object"), "an object with no preview stays a labelled box: {:?}", f.texts());
}

fn shapes(f: &Frame) -> Vec<(Rect, &Vector)> {
    f.items
        .iter()
        .filter_map(|i| match i {
            Item::Shape { rect, shape } => Some((*rect, shape.as_ref())),
            _ => None,
        })
        .collect()
}

/// End points of each step, rounded to whole pixels.
fn points(v: &Vector) -> Vec<(i32, i32)> {
    v.segs
        .iter()
        .filter_map(|s| match *s {
            Seg::Move(x, y) | Seg::Line(x, y) => Some((x.round() as i32, y.round() as i32)),
            Seg::Cubic(c) => Some((c[4].round() as i32, c[5].round() as i32)),
            Seg::Close => None,
        })
        .collect()
}

/// A shape with a preset outline: `geom` is the `<a:prstGeom>` name, `xfrm_attrs` go on `<a:xfrm>`.
fn geom_shape(geom: &str, xfrm_attrs: &str, x: i64, y: i64, w: i64, h: i64, props: &str, rest: &str) -> String {
    format!(
        r#"<p:sp><p:nvSpPr><p:cNvPr id="7" name="G"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm{xfrm_attrs}><a:off x="{}" y="{}"/><a:ext cx="{}" cy="{}"/></a:xfrm><a:prstGeom prst="{geom}"><a:avLst/></a:prstGeom>{props}</p:spPr>{rest}</p:sp>"#,
        x * 9525,
        y * 9525,
        w * 9525,
        h * 9525
    )
}

#[test]
fn preset_shapes_are_drawn_with_their_outline_and_line() {
    let dir = TempDir::new("pptx");
    let red = r#"<a:solidFill><a:srgbClr val="FF0000"/></a:solidFill>"#;
    let line = r#"<a:ln w="19050"><a:solidFill><a:srgbClr val="0000FF"/></a:solidFill><a:prstDash val="dash"/></a:ln>"#;
    let shapes_xml = [
        geom_shape("ellipse", "", 100, 100, 200, 100, red, ""),
        geom_shape("rect", "", 400, 100, 200, 100, &format!("{red}{line}"), ""),
    ]
    .concat();
    let mut doc = open(&dir, &Pptx::new(vec![slide(shapes_xml)]));
    let f = view(&mut doc, 976, 800);
    let all = shapes(&f);
    assert_eq!(all.len(), 2, "{:?}", f.items);
    let (r, ellipse) = all[0];
    assert_eq!(r, Rect::new(108, 108, 200, 100));
    assert_eq!(points(ellipse), vec![(0, 50), (100, 0), (200, 50), (100, 100), (0, 50)], "an ellipse, in curves");
    assert!(ellipse.segs.iter().any(|s| matches!(s, Seg::Cubic(_))));
    assert_eq!((ellipse.fill.clone(), ellipse.pen), (Some(Brush::Solid(Color::hex(0xFF0000))), None));
    let (_, outlined) = all[1];
    assert_eq!(outlined.pen, Some(Pen { color: Color::hex(0x0000FF), width: 2.0, dash: Dash::Dash }), "1.5 pt is 2 px");
    assert!(fills(&f, Color::hex(0xFF0000)).is_empty(), "nothing falls back to a square fill");
}

#[test]
fn shapes_turn_and_flip_about_their_centre() {
    let dir = TempDir::new("pptx");
    let line = r#"<a:ln w="9525"><a:solidFill><a:srgbClr val="000000"/></a:solidFill></a:ln>"#;
    let shapes_xml = [
        geom_shape("rtTriangle", r#" rot="5400000""#, 100, 100, 200, 100, line, ""),
        geom_shape("line", r#" flipH="1""#, 400, 100, 200, 100, line, ""),
    ]
    .concat();
    let mut doc = open(&dir, &Pptx::new(vec![slide(shapes_xml)]));
    let f = view(&mut doc, 976, 800);
    let all = shapes(&f);
    // The right triangle's corners (0,100), (0,0), (200,100), turned 90 degrees clockwise
    // about (100, 50).
    assert_eq!(points(all[0].1), vec![(50, -50), (150, -50), (50, 150)]);
    assert_eq!(points(all[1].1), vec![(200, 0), (0, 100)], "flipped: top-right to bottom-left");
}

#[test]
fn theme_styles_give_unstyled_shapes_their_fill_line_and_text_colour() {
    let dir = TempDir::new("pptx");
    let style = r#"<p:style><a:lnRef idx="2"><a:schemeClr val="accent1"><a:shade val="50000"/></a:schemeClr></a:lnRef><a:fillRef idx="1"><a:schemeClr val="accent1"/></a:fillRef><a:effectRef idx="0"><a:schemeClr val="accent1"/></a:effectRef><a:fontRef idx="minor"><a:schemeClr val="lt1"/></a:fontRef></p:style><p:txBody><a:bodyPr/><a:p><a:r><a:t>On blue</a:t></a:r></a:p></p:txBody>"#;
    let deck = Pptx {
        theme_colors: r#"<a:dk1><a:srgbClr val="000000"/></a:dk1><a:lt1><a:srgbClr val="FFFFFF"/></a:lt1><a:accent1><a:srgbClr val="4472C4"/></a:accent1>"#.into(),
        theme_formats: r#"<a:fillStyleLst><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:fillStyleLst><a:lnStyleLst><a:ln w="6350"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln><a:ln w="19050"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln></a:lnStyleLst>"#.into(),
        ..Pptx::new(vec![slide(geom_shape("roundRect", "", 100, 100, 300, 100, "", style))])
    };
    let mut doc = open(&dir, &deck);
    let f = view(&mut doc, 976, 800);
    let (_, v) = shapes(&f)[0];
    assert_eq!(v.fill, Some(Brush::Solid(Color::hex(0x4472C4))), "fill style 1 in accent 1");
    let pen = v.pen.unwrap();
    assert_eq!((pen.width, pen.color), (2.0, Color::hex(0x223962)), "line style 2, accent 1 shaded 50%");
    assert_eq!(find(&f, "On blue").2.color, Color::WHITE, "the style's text colour");
}

#[test]
fn connectors_get_arrowheads_where_their_line_asks() {
    let dir = TempDir::new("pptx");
    let line = r#"<a:ln w="9525"><a:solidFill><a:srgbClr val="000000"/></a:solidFill><a:tailEnd type="triangle"/></a:ln>"#;
    let cxn = format!(
        r#"<p:cxnSp><p:nvCxnSpPr><p:cNvPr id="8" name="C"/><p:cNvCxnSpPr/><p:nvPr/></p:nvCxnSpPr><p:spPr><a:xfrm><a:off x="{}" y="{}"/><a:ext cx="{}" cy="0"/></a:xfrm><a:prstGeom prst="straightConnector1"><a:avLst/></a:prstGeom>{line}</p:spPr></p:cxnSp>"#,
        100 * 9525,
        100 * 9525,
        300 * 9525
    );
    let mut doc = open(&dir, &Pptx::new(vec![slide(cxn)]));
    let f = view(&mut doc, 976, 800);
    let all = shapes(&f);
    assert_eq!(all.len(), 2, "the arrowhead, then the line: {:?}", f.items);
    assert_eq!(points(all[0].1), vec![(300, 0), (294, 3), (294, -3)], "a 6 px head pointing right at the end");
    assert_eq!(all[0].1.fill, Some(Brush::Solid(Color::BLACK)));
    assert_eq!(points(all[1].1), vec![(0, 0), (300, 0)]);
}

#[test]
fn a_dark_master_maps_text_colours_to_the_light_ones() {
    let dir = TempDir::new("pptx");
    let body = r#"<a:p><a:r><a:rPr><a:solidFill><a:schemeClr val="tx1"/></a:solidFill></a:rPr><a:t>Light text</a:t></a:r></a:p>"#;
    let deck = Pptx {
        theme_colors: r#"<a:dk1><a:srgbClr val="000000"/></a:dk1><a:lt1><a:srgbClr val="FFFFFF"/></a:lt1>"#.into(),
        clr_map: r#"<p:clrMap bg1="dk1" tx1="lt1" bg2="dk2" tx2="lt2" accent1="accent1"/>"#,
        ..Pptx::new(vec![slide(text_box(0, 0, 400, 100, body))])
    };
    let mut doc = open(&dir, &deck);
    let f = view(&mut doc, 976, 800);
    assert_eq!(find(&f, "Light text").2.color, Color::WHITE);
}

#[test]
fn text_office_shrank_to_fit_keeps_its_shrunk_size() {
    let dir = TempDir::new("pptx");
    let body = r#"<a:p><a:r><a:rPr sz="2400"/><a:t>Shrunk</a:t></a:r></a:p>"#;
    let shape = text_box(0, 0, 960, 200, body).replace(
        r#"<a:bodyPr lIns="0" tIns="0" rIns="0" bIns="0"/>"#,
        r#"<a:bodyPr lIns="0" tIns="0" rIns="0" bIns="0"><a:normAutofit fontScale="50000" lnSpcReduction="20000"/></a:bodyPr>"#,
    );
    let mut doc = open(&dir, &Pptx::new(vec![slide(shape)]));
    let f = view(&mut doc, 976, 800);
    assert_eq!(find(&f, "Shrunk").2.size, 16, "24 pt at half scale is 16 px");
}

#[test]
fn one_picture_shown_at_two_sizes_settles_instead_of_decoding_forever() {
    let dir = TempDir::new("pptx");
    // PowerPoint stores a picture used twice once, so both shapes name the same part.
    let shapes = [picture("rIdImg", "", 10, 10, 40, 20), picture("rIdImg", "", 100, 100, 400, 200)].concat();
    let deck = Pptx {
        parts: vec![("ppt/media/image1.png", b"FAKEIMG".to_vec())],
        ..Pptx::new(vec![Slide { rels: vec![("rIdImg", "image", "../media/image1.png")], ..slide(shapes) }])
    };
    let mut doc = open(&dir, &deck);
    let decoded = |f: &Frame| -> Vec<std::sync::Arc<qlite::documents::Bitmap>> {
        f.items
            .iter()
            .filter_map(|i| match i {
                Item::Bitmap { bitmap, .. } => Some(bitmap.clone()),
                _ => None,
            })
            .collect()
    };
    let first = decoded(&view_with_bitmaps(&mut doc, 976, 800, 2));
    assert_eq!(first.len(), 2, "both shapes show the picture");
    for _ in 0..10 {
        let again = decoded(&view(&mut doc, 976, 800));
        assert_eq!(again.len(), 2, "a shape went back to loading: the picture was decoded again");
        assert!(first.iter().zip(&again).all(|(a, b)| std::sync::Arc::ptr_eq(a, b)), "decoded again");
    }
}

/// In Fit, the page scale depends on the window's height, so copying must read the text at the
/// same height the selection was made at, or it lands on text higher up the slide.
#[test]
fn copying_in_fit_returns_the_text_that_was_selected() {
    let dir = TempDir::new("pptx");
    let deck = Pptx::new(vec![slide(text_box(96, 72, 600, 60, &para("Top line here")) + &text_box(96, 500, 600, 60, &para("Lower words there")))]);
    let p = dir.join("deck.pptx");
    deck.write(&p);
    let mut pv = Preview::new(documents::open(&p, &OpenContext { host: host(), ..OpenContext::default() }));
    pv.set_mode(ViewMode::Fit);
    let _ = pv.paint(976, 400, &FixedMeasure);
    let vp = pv.viewport();
    let f = pv.document_mut().view(&vp.text(), &FixedMeasure);
    let (r, _, _) = find(&f, "Lower");
    let _ = pv.press(r.x + 1, r.y + r.h / 2, Click::Plain, &FixedMeasure);
    pv.drag(r.x + r.w - 1, r.y + r.h / 2, &FixedMeasure);
    pv.release();
    assert_eq!(pv.copy(&FixedMeasure).as_deref(), Some("Lower words there"));
}
