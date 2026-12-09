//! OpenDocument presentations, drawn by the PowerPoint renderer. Packages are built here.

mod support;

use qlite::documents::{self, Color, Document, FixedMeasure, Frame, Item, OpenContext, Viewport};
use support::{write_zip, TempDir};

const STYLES: &str = r##"<?xml version="1.0"?>
<office:document-styles xmlns:office="o" xmlns:style="s" xmlns:fo="f" xmlns:draw="d" xmlns:svg="v" xmlns:presentation="p" xmlns:text="t">
<office:styles>
  <style:default-style style:family="graphic"><style:graphic-properties draw:fill-color="#729fcf" svg:stroke-color="#3465a4"/></style:default-style>
  <style:style style:name="Default-title" style:family="presentation"><style:graphic-properties draw:textarea-vertical-align="middle"/><style:paragraph-properties fo:text-align="center"/><style:text-properties fo:font-size="44pt" fo:color="#1f3864"/></style:style>
  <style:style style:name="Default-outline1" style:family="presentation"><style:text-properties fo:font-size="32pt"/></style:style>
</office:styles>
<office:automatic-styles>
  <style:page-layout style:name="PM1"><style:page-layout-properties fo:page-width="28cm" fo:page-height="15.75cm"/></style:page-layout>
  <style:style style:name="Mdp1" style:family="drawing-page"><style:drawing-page-properties draw:fill="solid" draw:fill-color="#fff2cc"/></style:style>
  <style:style style:name="Mgr1" style:family="graphic"><style:graphic-properties draw:fill="solid" draw:fill-color="#c00000" draw:stroke="none"/></style:style>
</office:automatic-styles>
<office:master-styles>
  <style:master-page style:name="Default" style:page-layout-name="PM1" draw:style-name="Mdp1">
    <draw:custom-shape draw:style-name="Mgr1" svg:x="0cm" svg:y="15cm" svg:width="28cm" svg:height="0.75cm"><draw:enhanced-geometry draw:type="rectangle"/></draw:custom-shape>
    <draw:frame presentation:class="title" presentation:style-name="Default-title" svg:x="1cm" svg:y="1cm" svg:width="26cm" svg:height="3cm"><draw:text-box><text:p>Click to add Title</text:p></draw:text-box></draw:frame>
  </style:master-page>
</office:master-styles>
</office:document-styles>"##;

const CONTENT: &str = r##"<?xml version="1.0"?>
<office:document-content xmlns:office="o" xmlns:style="s" xmlns:fo="f" xmlns:draw="d" xmlns:svg="v" xmlns:presentation="p" xmlns:text="t" xmlns:xlink="x" xmlns:table="tb">
<office:automatic-styles>
  <style:style style:name="pr1" style:family="presentation" style:parent-style-name="Default-title"/>
  <style:style style:name="pr2" style:family="presentation" style:parent-style-name="Default-outline1"/>
  <style:style style:name="gr1" style:family="graphic"><style:graphic-properties draw:fill="solid" draw:fill-color="#00b050" draw:textarea-horizontal-align="center"/></style:style>
  <style:style style:name="T1" style:family="text"><style:text-properties fo:font-weight="bold"/></style:style>
</office:automatic-styles>
<office:body><office:presentation>
  <draw:page draw:name="One" draw:master-page-name="Default">
    <draw:frame presentation:style-name="pr1" presentation:class="title" svg:x="1cm" svg:y="1cm" svg:width="26cm" svg:height="3cm"><draw:text-box><text:p>Plan for <text:span text:style-name="T1">2027</text:span></text:p></draw:text-box></draw:frame>
    <draw:frame presentation:style-name="pr2" presentation:class="outline" svg:x="1cm" svg:y="4.5cm" svg:width="14cm" svg:height="8cm"><draw:text-box><text:list><text:list-item><text:p>Grow sales</text:p><text:list><text:list-item><text:p>In Europe</text:p></text:list-item></text:list></text:list-item></text:list></draw:text-box></draw:frame>
    <draw:custom-shape draw:style-name="gr1" svg:x="17cm" svg:y="5cm" svg:width="8cm" svg:height="4cm"><draw:enhanced-geometry draw:type="ellipse"/><text:p>Goal</text:p></draw:custom-shape>
    <draw:frame svg:x="17cm" svg:y="10cm" svg:width="4cm" svg:height="3cm"><draw:image xlink:href="Pictures/missing.png"/></draw:frame>
    <draw:frame svg:x="22cm" svg:y="10cm" svg:width="4cm" svg:height="3cm"><table:table/></draw:frame>
  </draw:page>
  <draw:page draw:name="Two" draw:master-page-name="Default"><draw:frame presentation:style-name="pr1" presentation:class="title" presentation:placeholder="true" svg:x="1cm" svg:y="1cm" svg:width="26cm" svg:height="3cm"><draw:text-box/></draw:frame></draw:page>
</office:presentation></office:body></office:document-content>"##;

fn view(doc: &mut Box<dyn Document>) -> Frame {
    doc.view(&Viewport::new(1000, 1200), &FixedMeasure)
}

#[test]
fn slides_show_text_shapes_and_the_master_decoration() {
    let dir = TempDir::new("odp");
    let p = dir.join("plan.odp");
    write_zip(&p, &[("mimetype", b"application/vnd.oasis.opendocument.presentation"), ("content.xml", CONTENT.as_bytes()), ("styles.xml", STYLES.as_bytes())]);
    assert_eq!(documents::type_of(&p), "odp");
    let mut doc = documents::open(&p, &OpenContext::default());
    assert_eq!(doc.kind(), "odp");
    let f = view(&mut doc);
    let t = f.texts();
    for want in ["Plan for ", "2027", "Grow sales", "In Europe", "Goal", "Picture", "Table"] {
        assert!(t.contains(&want), "{want} in {t:?}");
    }
    assert!(!t.iter().any(|s| s.contains("Click to add")), "the master's placeholders are not drawn: {t:?}");
    let style_of = |needle: &str| {
        f.items.iter().find_map(|i| match i {
            Item::Text { text, style, .. } if text == needle => Some(*style),
            _ => None,
        })
    };
    let title = style_of("Plan for ").unwrap();
    assert_eq!(title.color, Color::hex(0x1F3864), "colour from the presentation style's parent");
    assert!(style_of("2027").unwrap().bold, "span style");
    assert!(title.size > style_of("Grow sales").unwrap().size, "44pt title over 32pt outline");
    let fills: Vec<Color> = f.items.iter().filter_map(|i| if let Item::Fill { color, .. } = i { Some(*color) } else { None }).collect();
    assert!(fills.contains(&Color::hex(0xFFF2CC)), "the master's background: {fills:?}");
    assert!(fills.contains(&Color::hex(0xC00000)), "the master's decoration bar: {fills:?}");
    // 28 x 15.75 cm: 16:9 slides.
    let page = f.items.iter().find_map(|i| if let Item::Fill { rect, .. } = i { Some(*rect) } else { None }).unwrap();
    assert!((page.w as f32 / page.h as f32 - 16.0 / 9.0).abs() < 0.02, "{page:?}");
}

#[test]
fn a_file_that_isnt_a_presentation_gets_a_card() {
    let dir = TempDir::new("odp-bad");
    let p = dir.join("x.odp");
    std::fs::write(&p, b"nope").unwrap();
    assert_eq!(documents::open(&p, &OpenContext::default()).kind(), "file-card");
    let p = dir.join("empty.odp");
    write_zip(&p, &[("content.xml", b"<office:document-content xmlns:office=\"o\"><office:body><office:presentation/></office:body></office:document-content>")]);
    assert_eq!(documents::open(&p, &OpenContext::default()).kind(), "file-card");
}
