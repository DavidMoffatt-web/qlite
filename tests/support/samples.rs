//! One small file of every kind qlite previews, for the tests that hold for all of them
//! (`tests/every_format.rs`, `tests/hostile_files.rs`). A format without one fails there.
//!
//! A sample is a `seed` and how a file is made around it. For a package the seed is the part
//! inside it, so a test that damages the seed reaches the reader, not only the unzipping.
#![allow(dead_code)]

use qlite::documents::{
    image::{fit_within, Source},
    platform::{Platform, PORTABLE},
    Bitmap, Color, Size,
};

use crate::support::{self, write_compound, write_zip, PNG_1X1, TempDir};

#[path = "build/archive.rs"]
pub mod archive;
#[path = "build/cert.rs"]
pub mod cert;
#[path = "build/doc.rs"]
pub mod doc;
#[path = "build/font.rs"]
pub mod font;
#[path = "build/heif.rs"]
pub mod heif;
#[path = "build/iso.rs"]
pub mod iso;
#[path = "build/media.rs"]
pub mod media;
#[path = "build/msg.rs"]
pub mod msg;
#[path = "build/picture.rs"]
pub mod picture;
#[path = "build/ppt.rs"]
pub mod ppt;
#[path = "build/program.rs"]
pub mod program;
#[path = "build/sqlite.rs"]
pub mod sqlite;

/// Windows' part in opening pictures, stood in for: a picture is as big as its header says, and
/// decodes to plain grey. (Photos, audio and video still end as a File card, off Windows.)
pub static PLATFORM: Platform = Platform {
    open_image: |p| Ok(Box::new(Grey(header(&std::fs::read(p).map_err(|e| e.to_string())?)?))),
    open_image_part: |p, at, len, _| {
        let all = std::fs::read(p).map_err(|e| e.to_string())?;
        let part = all.get(at as usize..).and_then(|b| b.get(..len as usize)).ok_or("past the end")?;
        Ok(Box::new(Grey(header(part)?)))
    },
    decode_image: |b, max, bg| Grey(header(b)?).decode(max, bg),
    ..PORTABLE
};

fn header(b: &[u8]) -> Result<Size, String> {
    let (width, height) = qlite::documents::codec::picture::size(b).ok_or("not a picture")?;
    Ok(Size { width, height })
}

struct Grey(Size);

impl Source for Grey {
    fn size(&self) -> Size {
        self.0
    }
    /// Half see-through, so what is under a picture shows.
    fn decode(&mut self, max: Size, bg: Color) -> Result<Bitmap, String> {
        let Size { width, height } = fit_within(self.0, max);
        let pixel = [bg.b, bg.g, bg.r, 0].map(|c| c / 2 + 0x40);
        Ok(Bitmap { alpha: false, width, height, bgrx: pixel.repeat(width.max(0) as usize * height.max(0) as usize) })
    }
}

type Wrap = Box<dyn Fn(&[u8]) -> Vec<u8> + Send + Sync>;

pub struct Sample {
    /// The registered format's name (`documents::formats()`).
    pub format: &'static str,
    /// What the file is called; its extension picks the format.
    pub file: String,
    /// The part of the file the seed is, for messages.
    pub part: &'static str,
    /// What `Document::kind` says once it is open.
    pub kind: &'static str,
    /// Words that show, for a document that shows text.
    pub shows: &'static str,
    pub seed: Vec<u8>,
    /// For a part that says how a package's parts are linked: what all such parts say.
    pub links: Vec<String>,
    wrap: Wrap,
}

impl Sample {
    /// The whole file around `seed`.
    pub fn bytes(&self, seed: &[u8]) -> Vec<u8> {
        (self.wrap)(seed)
    }
    pub fn name(&self) -> String {
        format!("{} ({})", self.file, self.part)
    }
}

fn plain(format: &'static str, file: &str, kind: &'static str, shows: &'static str, seed: impl Into<Vec<u8>>) -> Sample {
    Sample { format, file: file.into(), part: "the file", kind, shows, seed: seed.into(), links: Vec::new(), wrap: Box::new(|s| s.to_vec()) }
}

/// Reads back what a builder that writes to a path wrote.
fn written(write: impl Fn(&std::path::Path)) -> Vec<u8> {
    let dir = TempDir::new("sample");
    let p = dir.join("f");
    write(&p);
    std::fs::read(&p).unwrap()
}

/// Every value in a package's `.rels` parts, once.
fn links(parts: &Parts) -> Vec<String> {
    let rels = parts.iter().filter(|p| p.0.ends_with(".rels")).map(|p| String::from_utf8_lossy(&p.1).into_owned()).collect::<String>();
    let values = rels.split('"').skip(1).step_by(2).map(String::from);
    values.collect::<std::collections::BTreeSet<_>>().into_iter().collect()
}

type Parts = Vec<(&'static str, Vec<u8>)>;

/// A sample for each of `seeds`' parts of a package (the rest stay as they are).
fn package(format: &'static str, file: &str, kind: &'static str, shows: &'static str, parts: Parts, seeds: &[&'static str]) -> Vec<Sample> {
    in_container(format, file, kind, shows, parts, seeds, |p, e| write_zip(p, e))
}

fn in_container(
    format: &'static str,
    file: &str,
    kind: &'static str,
    shows: &'static str,
    parts: Parts,
    seeds: &[&'static str],
    write: fn(&std::path::Path, &[(&str, &[u8])]),
) -> Vec<Sample> {
    seeds
        .iter()
        .map(|&part| {
            let parts = parts.clone();
            let at = parts.iter().position(|p| p.0 == part).unwrap_or_else(|| panic!("no part {part}"));
            Sample {
                format,
                file: file.into(),
                part,
                kind,
                shows,
                seed: parts[at].1.clone(),
                links: if part.ends_with(".rels") { links(&parts) } else { Vec::new() },
                wrap: Box::new(move |s| {
                    let all: Vec<(&str, &[u8])> = parts.iter().enumerate().map(|(i, (n, b))| (*n, if i == at { s } else { &b[..] })).collect();
                    written(|p| write(p, &all))
                }),
            }
        })
        .collect()
}

fn xml(s: &str) -> Vec<u8> {
    s.replace("NS", NAMESPACES).into_bytes()
}

const NAMESPACES: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture""#;

fn rels(list: &[(&str, &str, &str)]) -> Vec<u8> {
    let mut s = String::from(r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#);
    for (id, ty, target) in list {
        let mode = if target.starts_with(r"\\") || target.starts_with("http") { r#" TargetMode="External""# } else { "" };
        s.push_str(&format!(r#"<Relationship Id="{id}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/{ty}" Target="{target}"{mode}/>"#));
    }
    s.push_str("</Relationships>");
    s.into_bytes()
}

/// A picture on another computer, for formats that can name one. Opening it would sign the
/// user in there (`tests/every_format.rs` checks nothing does).
pub const ELSEWHERE: &str = r"\\elsewhere.example\share\pic.png";

fn word() -> Vec<Sample> {
    let para = |t: &str| format!("<w:p><w:r><w:t>{t}</w:t></w:r></w:p>");
    let drawing = |id: &str| {
        let link = if id == "rIdFar" { "link" } else { "embed" };
        format!(r#"<w:p><w:r><w:drawing><wp:inline><wp:extent cx="952500" cy="476250"/><a:graphic><a:graphicData uri="p"><pic:pic><pic:blipFill><a:blip r:{link}="{id}"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>"#)
    };
    let long = "A sentence long enough to go on past the edge of a narrow window, so that it has to wrap. ".repeat(3);
    let body = [
        r#"<w:p><w:pPr><w:pStyle w:val="H1"/></w:pPr><w:r><w:t>Harbour report</w:t></w:r></w:p>"#.to_string(),
        r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="1"/><w:numId w:val="1"/></w:numPr><w:ind w:left="720"/></w:pPr><w:r><w:rPr><w:b/><w:sz w:val="28"/><w:color w:val="C00000"/></w:rPr><w:t>Tides café</w:t></w:r></w:p>"#.to_string(),
        format!(r#"<w:tbl><w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="3000"/></w:tblGrid><w:tr><w:tc><w:tcPr><w:gridSpan w:val="1"/></w:tcPr>{}</w:tc><w:tc>{}</w:tc></w:tr></w:tbl>"#, para("Left"), para("Right")),
        drawing("rIdPic"),
        drawing("rIdFar"),
        para(&long),
        r#"<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:left="1440" w:right="1440"/></w:sectPr>"#.to_string(),
    ]
    .concat();
    let parts = vec![
        ("[Content_Types].xml", xml(r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"/>"#)),
        ("_rels/.rels", rels(&[("rId1", "officeDocument", "word/document.xml")])),
        ("word/document.xml", xml(&format!("<w:document NS><w:body>{body}</w:body></w:document>"))),
        ("word/styles.xml", xml(r#"<w:styles NS><w:docDefaults><w:rPrDefault><w:rPr><w:sz w:val="22"/></w:rPr></w:rPrDefault></w:docDefaults><w:style w:type="paragraph" w:styleId="Base"><w:rPr><w:b/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="H1"><w:basedOn w:val="Base"/><w:pPr><w:spacing w:before="240" w:after="120"/></w:pPr><w:rPr><w:sz w:val="40"/></w:rPr></w:style></w:styles>"#)),
        ("word/numbering.xml", xml(r#"<w:numbering NS><w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="upperRoman"/><w:lvlText w:val="%1."/></w:lvl><w:lvl w:ilvl="1"><w:start w:val="3"/><w:numFmt w:val="lowerLetter"/><w:lvlText w:val="%1.%2)"/></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num></w:numbering>"#)),
        ("word/_rels/document.xml.rels", rels(&[("rIdS", "styles", "styles.xml"), ("rIdN", "numbering", "numbering.xml"), ("rIdPic", "image", "media/p.png"), ("rIdFar", "image", ELSEWHERE)])),
        ("word/media/p.png", PNG_1X1.to_vec()),
    ];
    package("docx", "report.docx", "docx", "Harbour", parts, &["word/document.xml", "word/styles.xml", "word/numbering.xml", "word/_rels/document.xml.rels"])
}

fn slides() -> Vec<Sample> {
    let shape = |x: i32, text: &str| {
        format!(r#"<p:sp><p:nvSpPr><p:cNvPr id="2" name="s"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm rot="900000"><a:off x="{x}" y="914400"/><a:ext cx="3657600" cy="1828800"/></a:xfrm><a:prstGeom prst="roundRect"><a:avLst><a:gd name="adj" fmla="val 16667"/></a:avLst></a:prstGeom><a:gradFill><a:gsLst><a:gs pos="0"><a:srgbClr val="FF0000"/></a:gs><a:gs pos="100000"><a:schemeClr val="accent1"><a:lumMod val="50000"/></a:schemeClr></a:gs></a:gsLst></a:gradFill><a:ln w="12700"><a:solidFill><a:srgbClr val="00FF00"/></a:solidFill></a:ln></p:spPr><p:txBody><a:bodyPr/><a:p><a:pPr lvl="1" marL="342900"><a:buChar char="•"/></a:pPr><a:r><a:rPr sz="2400" b="1"/><a:t>{text}</a:t></a:r></a:p></p:txBody></p:sp>"#)
    };
    let custom = r#"<p:sp><p:spPr><a:xfrm><a:off x="100" y="100"/><a:ext cx="914400" cy="914400"/></a:xfrm><a:custGeom><a:gdLst><a:gd name="g1" fmla="*/ w 1 2"/><a:gd name="g2" fmla="+- g1 10 0"/></a:gdLst><a:pathLst><a:path w="100" h="100"><a:moveTo><a:pt x="0" y="g1"/></a:moveTo><a:lnTo><a:pt x="100" y="100"/></a:lnTo><a:arcTo wR="50" hR="50" stAng="0" swAng="5400000"/><a:close/></a:path></a:pathLst></a:custGeom><a:solidFill><a:srgbClr val="0000FF"/></a:solidFill></p:spPr></p:sp>"#;
    let group = |inner: &str| format!(r#"<p:grpSp><p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="9144000" cy="6858000"/><a:chOff x="0" y="0"/><a:chExt cx="9144000" cy="6858000"/></a:xfrm></p:grpSpPr>{inner}</p:grpSp>"#);
    let pic = r#"<p:pic><p:nvPicPr/><p:blipFill><a:blip r:embed="rIdPic"/></p:blipFill><p:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="914400"/></a:xfrm></p:spPr></p:pic><p:pic><p:nvPicPr/><p:blipFill><a:blip r:link="rIdFar"/></p:blipFill><p:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="914400"/></a:xfrm></p:spPr></p:pic>"#;
    let table = r#"<p:graphicFrame><p:xfrm><a:off x="0" y="3000000"/><a:ext cx="4000000" cy="800000"/></p:xfrm><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/table"><a:tbl><a:tblGrid><a:gridCol w="2000000"/><a:gridCol w="2000000"/></a:tblGrid><a:tr h="400000"><a:tc gridSpan="2"><a:txBody><a:p><a:r><a:t>Cell</a:t></a:r></a:p></a:txBody></a:tc></a:tr></a:tbl></a:graphicData></a:graphic></p:graphicFrame>"#;
    let tree = |s: &str| format!("<p:cSld><p:spTree><p:nvGrpSpPr/><p:grpSpPr/>{s}</p:spTree></p:cSld>");
    let slide = [shape(914400, "Harbour deck"), group(&shape(5000000, "Grouped")), custom.into(), pic.into(), table.into()].concat();
    let placeholder = r#"<p:sp><p:nvSpPr><p:cNvPr id="2" name="t"/><p:cNvSpPr/><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr><p:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="9144000" cy="900000"/></a:xfrm></p:spPr></p:sp>"#;
    let parts = vec![
        ("[Content_Types].xml", xml(r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"/>"#)),
        ("_rels/.rels", rels(&[("rId1", "officeDocument", "ppt/presentation.xml")])),
        ("ppt/presentation.xml", xml(r#"<p:presentation NS><p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rIdM"/></p:sldMasterIdLst><p:sldIdLst><p:sldId id="256" r:id="rId1"/><p:sldId id="257" r:id="rId1"/></p:sldIdLst><p:sldSz cx="9144000" cy="6858000"/></p:presentation>"#)),
        ("ppt/_rels/presentation.xml.rels", rels(&[("rIdM", "slideMaster", "slideMasters/slideMaster1.xml"), ("rId1", "slide", "slides/slide1.xml")])),
        ("ppt/slides/slide1.xml", xml(&format!("<p:sld NS>{}</p:sld>", tree(&slide)))),
        ("ppt/slides/_rels/slide1.xml.rels", rels(&[("rIdL", "slideLayout", "../slideLayouts/slideLayout1.xml"), ("rIdPic", "image", "../media/p.png"), ("rIdFar", "image", ELSEWHERE)])),
        ("ppt/slideLayouts/slideLayout1.xml", xml(&format!("<p:sldLayout NS>{}</p:sldLayout>", tree(placeholder)))),
        ("ppt/slideLayouts/_rels/slideLayout1.xml.rels", rels(&[("rId1", "slideMaster", "../slideMasters/slideMaster1.xml")])),
        ("ppt/slideMasters/slideMaster1.xml", xml(&format!(r#"<p:sldMaster NS>{}<p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1"/><p:txStyles><p:titleStyle><a:lvl1pPr algn="ctr"><a:defRPr sz="4400"/></a:lvl1pPr></p:titleStyle></p:txStyles></p:sldMaster>"#, tree(placeholder)))),
        ("ppt/slideMasters/_rels/slideMaster1.xml.rels", rels(&[("rId1", "slideLayout", "../slideLayouts/slideLayout1.xml"), ("rId2", "theme", "../theme/theme1.xml")])),
        ("ppt/theme/theme1.xml", xml(r#"<a:theme NS name="T"><a:themeElements><a:clrScheme name="C"><a:dk1><a:sysClr val="windowText" lastClr="000000"/></a:dk1><a:lt1><a:srgbClr val="FFFFFF"/></a:lt1><a:accent1><a:srgbClr val="4472C4"/></a:accent1></a:clrScheme><a:fmtScheme name="F"/></a:themeElements></a:theme>"#)),
        ("ppt/media/p.png", PNG_1X1.to_vec()),
    ];
    package("pptx", "deck.pptx", "pptx", "Harbour", parts, &["ppt/slides/slide1.xml", "ppt/presentation.xml", "ppt/slideMasters/slideMaster1.xml", "ppt/theme/theme1.xml", "ppt/slides/_rels/slide1.xml.rels", "ppt/slideMasters/_rels/slideMaster1.xml.rels"])
}

fn workbook() -> Vec<Sample> {
    let main = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    let sheet = format!(
        r#"<worksheet xmlns="{main}"><dimension ref="A1:D3"/><sheetViews><sheetView workbookViewId="0"/></sheetViews><cols><col min="1" max="2" width="18" customWidth="1"/></cols><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="inlineStr"><is><t>Café</t></is></c></row><row r="2" ht="30" customHeight="1"><c r="A2" s="1"><v>45000.5</v></c><c r="B2" s="2"><v>1234.5678</v></c><c r="C2"><v>0.1</v></c></row><row r="3"><c r="A3" t="b"><v>1</v></c><c r="B3" t="e"><v>#DIV/0!</v></c><c r="D3" s="3"><f>B2*2</f><v>-17</v></c></row></sheetData><mergeCells count="1"><mergeCell ref="C3:C4"/></mergeCells></worksheet>"#
    );
    let parts = vec![
        ("[Content_Types].xml", xml(r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/></Types>"#)),
        ("_rels/.rels", rels(&[("rId1", "officeDocument", "xl/workbook.xml")])),
        ("xl/workbook.xml", format!(r#"<workbook xmlns="{main}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Tides" sheetId="1" r:id="rId1"/><sheet name="Boats" sheetId="2" r:id="rId2"/></sheets></workbook>"#).into_bytes()),
        ("xl/_rels/workbook.xml.rels", rels(&[("rId1", "worksheet", "worksheets/sheet1.xml"), ("rId2", "worksheet", "worksheets/sheet2.xml"), ("rId3", "sharedStrings", "sharedStrings.xml"), ("rId4", "styles", "styles.xml")])),
        ("xl/worksheets/sheet1.xml", sheet.clone().into_bytes()),
        ("xl/worksheets/sheet2.xml", sheet.into_bytes()),
        ("xl/sharedStrings.xml", format!(r#"<sst xmlns="{main}" count="1" uniqueCount="1"><si><r><t>Harbour </t></r><r><t>tides</t></r></si></sst>"#).into_bytes()),
        ("xl/styles.xml", format!(r##"<styleSheet xmlns="{main}"><numFmts count="3"><numFmt numFmtId="164" formatCode="yyyy\-mm\-dd h:mm:ss.00 AM/PM"/><numFmt numFmtId="165" formatCode="[Red]#,##0.00_);[&gt;=100]&quot;é &quot;# ?/??;0.0E+00;@"/><numFmt numFmtId="166" formatCode="[$€-407]#,##0,.0%*-;000\-00\-0000"/></numFmts><fonts count="2"><font><sz val="11"/></font><font><b/><sz val="14"/><color rgb="FFC00000"/></font></fonts><fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="solid"><fgColor rgb="FFFFFF00"/></patternFill></fill></fills><borders count="1"><border/></borders><cellXfs count="4"><xf numFmtId="0"/><xf numFmtId="164" fontId="1" fillId="1" applyNumberFormat="1"/><xf numFmtId="165" applyNumberFormat="1"/><xf numFmtId="166" applyNumberFormat="1"/></cellXfs></styleSheet>"##).into_bytes()),
    ];
    package("sheet", "book.xlsx", "sheet", "Harbour", parts, &["xl/worksheets/sheet1.xml", "xl/styles.xml", "xl/sharedStrings.xml", "xl/workbook.xml"])
}

fn open_document() -> Vec<Sample> {
    let ns = r#"xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0" xmlns:xlink="http://www.w3.org/1999/xlink" xmlns:svg="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0" xmlns:presentation="urn:oasis:names:tc:opendocument:xmlns:presentation:1.0""#;
    let doc = |auto: &str, body: &str| format!(r#"<office:document-content {ns}><office:automatic-styles>{auto}</office:automatic-styles><office:body>{body}</office:body></office:document-content>"#).into_bytes();
    let text = doc(
        r##"<style:style style:name="P1" style:family="paragraph" style:parent-style-name="Big"><style:paragraph-properties fo:margin-left="1cm" fo:text-align="center"/></style:style><style:style style:name="T1" style:family="text"><style:text-properties fo:font-weight="bold" fo:font-size="14pt" fo:color="#c00000"/></style:style>"##,
        &format!(r#"<office:text><text:h text:outline-level="1">Harbour log</text:h><text:p text:style-name="P1">Tides <text:span text:style-name="T1">café</text:span><text:s text:c="3"/><text:tab/>end</text:p><text:list><text:list-item><text:p>one</text:p><text:list><text:list-item><text:p>two</text:p></text:list-item></text:list></text:list-item></text:list><table:table><table:table-column table:number-columns-repeated="2"/><table:table-row table:number-rows-repeated="2"><table:table-cell table:number-columns-spanned="1"><text:p>cell</text:p></table:table-cell><table:table-cell/></table:table-row></table:table><text:p><draw:frame svg:width="3cm" svg:height="2cm"><draw:image xlink:href="Pictures/p.png"/></draw:frame><draw:frame svg:width="3cm" svg:height="2cm"><draw:image xlink:href="{ELSEWHERE}"/></draw:frame></text:p></office:text>"#),
    );
    let styles = format!(r##"<office:document-styles {ns}><office:styles><style:default-style style:family="graphic"><style:graphic-properties draw:fill-color="#729fcf"/></style:default-style><style:style style:name="Big" style:family="paragraph"><style:text-properties fo:font-size="20pt"/></style:style></office:styles><office:automatic-styles><style:page-layout style:name="PM1"><style:page-layout-properties fo:page-width="28cm" fo:page-height="15.75cm"/></style:page-layout></office:automatic-styles><office:master-styles><style:master-page style:name="Default" style:page-layout-name="PM1"><draw:custom-shape svg:x="0cm" svg:y="15cm" svg:width="28cm" svg:height="0.75cm"><draw:enhanced-geometry draw:type="rectangle"/></draw:custom-shape></style:master-page></office:master-styles></office:document-styles>"##).into_bytes();
    let show = doc(
        r##"<style:style style:name="gr1" style:family="graphic"><style:graphic-properties draw:fill="solid" draw:fill-color="#00b050"/></style:style>"##,
        &format!(r#"<office:presentation><draw:page draw:name="One" draw:master-page-name="Default"><draw:g><draw:frame svg:x="1cm" svg:y="1cm" svg:width="26cm" svg:height="3cm"><draw:text-box><text:p>Harbour plan</text:p></draw:text-box></draw:frame></draw:g><draw:custom-shape draw:style-name="gr1" svg:x="17cm" svg:y="5cm" svg:width="8cm" svg:height="4cm"><draw:enhanced-geometry draw:type="ellipse"/><text:p>Goal</text:p></draw:custom-shape><draw:frame svg:x="1cm" svg:y="9cm" svg:width="4cm" svg:height="3cm"><draw:image xlink:href="{ELSEWHERE}"/></draw:frame></draw:page></office:presentation>"#),
    );
    let sheet = doc("", r#"<office:spreadsheet><table:table table:name="Tides"><table:table-column table:number-columns-repeated="3"/><table:table-row table:number-rows-repeated="2"><table:table-cell office:value-type="string"><text:p>Harbour</text:p></table:table-cell><table:table-cell table:number-columns-repeated="2" office:value-type="float" office:value="12.5"><text:p>12.5</text:p></table:table-cell></table:table-row></table:table></office:spreadsheet>"#);
    let manifest = || ("META-INF/manifest.xml", br#"<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0"/>"#.to_vec());
    let parts = |mime: &str, content: &Vec<u8>| -> Parts {
        vec![("mimetype", mime.as_bytes().to_vec()), ("content.xml", content.clone()), ("styles.xml", styles.clone()), ("Pictures/p.png", PNG_1X1.to_vec()), manifest()]
    };
    let mut all = package("odt", "log.odt", "odt", "Harbour", parts("application/vnd.oasis.opendocument.text", &text), &["content.xml", "styles.xml"]);
    all.extend(package("odp", "plan.odp", "odp", "Harbour", parts("application/vnd.oasis.opendocument.presentation", &show), &["content.xml", "styles.xml"]));
    all.extend(package("sheet", "tides.ods", "sheet", "Harbour", parts("application/vnd.oasis.opendocument.spreadsheet", &sheet), &["content.xml"]));
    all
}

fn epub() -> Vec<Sample> {
    let opf = r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata/><manifest><item id="c1" href="ch1.xhtml" media-type="application/xhtml+xml"/><item id="p" href="p.png" media-type="image/png"/></manifest><spine><itemref idref="c1"/><itemref idref="c1"/></spine></package>"#;
    let ch = format!(r##"<html xmlns="http://www.w3.org/1999/xhtml"><head><style>p {{ color: #c00; margin: 1em 2em }} .big {{ font-size: 150% }}</style></head><body><h1 class="big">Harbour tale</h1><p style="text-align:center">It was a <em>dark</em> night at the caf&eacute;.</p><ul><li>first</li><li>second<ul><li>in</li></ul></li></ul><table><tr><td colspan="1">a</td><td>b</td></tr></table><blockquote><div><p>quoted</p></div></blockquote><img src="p.png"/><img src="{ELSEWHERE}"/><pre>  code</pre></body></html>"##);
    let parts = vec![
        ("mimetype", b"application/epub+zip".to_vec()),
        ("META-INF/container.xml", br#"<?xml version="1.0"?><container xmlns="urn:oasis:names:tc:opendocument:xmlns:container" version="1.0"><rootfiles><rootfile full-path="content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#.to_vec()),
        ("content.opf", opf.as_bytes().to_vec()),
        ("ch1.xhtml", ch.into_bytes()),
        ("p.png", PNG_1X1.to_vec()),
    ];
    package("epub", "tale.epub", "epub", "Harbour", parts, &["ch1.xhtml", "content.opf"])
}

fn compound_files() -> Vec<Sample> {
    // The streams of a file a builder wrote, to damage one at a time.
    let streams = |bytes: Vec<u8>, names: &[&'static str]| -> Parts {
        use std::io::Read;
        let mut cf = cfb::CompoundFile::open(std::io::Cursor::new(bytes)).unwrap();
        names
            .iter()
            .map(|&n| {
                let mut v = Vec::new();
                cf.open_stream(n).unwrap().read_to_end(&mut v).unwrap();
                (n, v)
            })
            .collect()
    };
    let word = written(|p| doc::write_doc_in_pieces(p, b"Harbour log\rTides and a \x01 picture\rOne\x07Two\x07\x07end\r", &[doc::Run(11, &[0x35, 0x08, 1]), doc::Run(42, &[])], &[doc::Run(12, &[]), doc::Run(41, &[])]));
    let mut all = in_container("doc", "log.doc", "doc", "Harbour", streams(word, &["/WordDocument", "/1Table", "/Data"]), &["/WordDocument", "/1Table", "/Data"], |p, e| write_compound(p, e));
    let deck = written(ppt::write_ppt);
    all.extend(in_container("ppt", "deck.ppt", "ppt", "Quarterly", streams(deck, &["/Current User", "/PowerPoint Document"]), &["/PowerPoint Document", "/Current User"], |p, e| write_compound(p, e)));
    all.push(plain("mail", "planning.msg", "mail", "Planning", written(msg::write_msg)));
    let rtf = |s: &[u8]| {
        written(|p| {
            let mut cf = cfb::create(p).unwrap();
            msg::write_props(&mut cf, "/", 32, &[msg::Prop::Str(0x001A, "IPM.Note"), msg::Prop::Str(0x0037, "Harbour"), msg::Prop::Bin(0x1009, &msg::mela(s))]);
            cf.flush().unwrap();
        })
    };
    all.push(Sample { format: "mail", file: "note.msg".into(), part: "its RTF body", kind: "mail", shows: "Harbour", seed: RTF.as_bytes().to_vec(), links: Vec::new(), wrap: Box::new(rtf) });
    all
}

const RTF: &str = r"{\rtf1\ansi\ansicpg1252\deff0{\fonttbl{\f0\fswiss Arial;}{\f1\fmodern\fcharset128 MS Gothic;}}{\colortbl;\red192\green0\blue0;}{\stylesheet{\s1\b Heading;}}\pard\f0\fs24 Harbour log\par{\b bold \i both}\cf1 red\u233?caf\'e9\par\trowd\cellx2000\cellx4000\intbl left\cell right\cell\row\pard{\pict\pngblip\picw10\pich10 89504e47}{\field{\*\fldinst HYPERLINK x}{\fldrslt link}}\bin3 abc end\par}";

fn mail() -> Vec<Sample> {
    let eml = format!(
        "From: =?utf-8?B?SGFyYm91cg==?= <a@example.com>\r\nTo: \"Lee, B\" <lee@example.com>, c@example.com\r\nSubject: =?iso-8859-1?Q?Harbour_caf=E9?=\r\nDate: Tue, 04 Mar 2025 09:15:00 +0130\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"b1\"\r\n\r\n--b1\r\nContent-Type: multipart/alternative; boundary=b2\r\n\r\n--b2\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\nHello =C3=A9 there=\r\n and on\r\n--b2\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<html><body><div style=\"color:#c00;font-size:14px\"><p>Hello <b>there</b> &amp; caf&eacute; &#233;</p><table width=\"100%\"><tr><td colspan=2 width=50>cell</td></tr></table><ol start=3><li>one</li></ol><img src=\"cid:p1\" width=20 height=10><img src=\"https://elsewhere.example/a.png\"><img src=\"{ELSEWHERE}\"></div></body></html>\r\n--b2--\r\n--b1\r\nContent-Type: image/png; name=\"p.png\"\r\nContent-ID: <p1>\r\nContent-Disposition: attachment; filename*=utf-8''caf%C3%A9.png\r\nContent-Transfer-Encoding: base64\r\n\r\niVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==\r\n--b1\r\nContent-Type: text/csv; name=t.csv\r\nContent-Disposition: attachment; filename=t.csv\r\n\r\na,b\r\n1,2\r\n--b1--\r\n"
    );
    vec![plain("mail", "note.eml", "mail", "Harbour", eml)]
}

fn archives() -> Vec<Sample> {
    let mut rar5 = b"Rar!\x1a\x07\x01\x00".to_vec();
    archive::rar5_block(&mut rar5, 1, &archive::vint(0), &[], &[]);
    archive::rar5_file(&mut rar5, "docs", 0, true, None, &[]);
    archive::rar5_file(&mut rar5, "docs/harbour.pdf", 300, false, Some(1_600_000_000), &[]);
    archive::rar5_block(&mut rar5, 5, &archive::vint(0), &[], &[]);
    let mut rar4 = b"Rar!\x1a\x07\x00".to_vec();
    rar4.extend_from_slice(&[0, 0, 0x73, 0, 0, 13, 0, 0, 0, 0, 0, 0, 0]);
    archive::rar4_file(&mut rar4, b"old\\harbour.txt", 48, 0);
    archive::rar4_file(&mut rar4, b"caf?.txt\0\0\xAAc\0a\0f\0\xE9\0", 5, 0x200);
    rar4.extend_from_slice(&[0, 0, 0x7b, 0, 0x40, 7, 0]);
    let zip = written(|p| write_zip(p, &[("a/harbour.txt", &b"hello"[..]), ("a/b/caf\u{e9}.md", b"# hi"), ("pic.png", PNG_1X1)]));
    let sevenz = written(|p| {
        let mut w = sevenz_rust2::ArchiveWriter::create(p).unwrap();
        w.push_archive_entry::<&[u8]>(sevenz_rust2::ArchiveEntry::new_directory("trip"), None).unwrap();
        w.push_archive_entry(sevenz_rust2::ArchiveEntry::new_file("trip/harbour.md"), Some(&b"# hi"[..])).unwrap();
        w.finish().unwrap();
    });
    let gz = |s: &[u8]| {
        use std::io::Write;
        let mut z = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        z.write_all(s).unwrap();
        z.finish().unwrap()
    };
    vec![
        plain("zip", "files.zip", "zip", "harbour.txt", zip),
        plain("zip", "files.7z", "7z", "harbour.md", sevenz),
        plain("zip", "files.rar", "rar", "harbour.pdf", rar5),
        plain("zip", "old.rar", "rar", "harbour.txt", rar4),
        plain("zip", "files.tar", "tar", "readme.txt", archive::sample_tar()),
        Sample { format: "zip", file: "files.tar.gz".into(), part: "the tar in it", kind: "tar", shows: "readme.txt", seed: archive::sample_tar(), links: Vec::new(), wrap: Box::new(gz) },
        plain("zip", "disc.iso", "iso", "Read me first.txt", iso::iso(true)),
        plain("zip", "win.iso", "iso", "install.wim", iso::udf()),
    ]
}

fn pictures() -> Vec<Sample> {
    let red = ([1, 1, 3, 3], 255, true, vec![vec![255; 4], vec![0; 4], vec![0; 4]]);
    let blue = ([0, 2, 2, 4], 255, true, vec![vec![0; 4], vec![0; 4], vec![255; 4], vec![128; 4]]);
    let svg = format!(r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="200" height="100" viewBox="0 0 200 100"><defs><linearGradient id="g"><stop offset="0" stop-color="red"/><stop offset="1" stop-color="blue"/></linearGradient><filter id="f"><feGaussianBlur stdDeviation="2"/><feMorphology operator="dilate" radius="1"/><feTurbulence baseFrequency="0.05" numOctaves="1"/></filter><pattern id="p" width="10" height="10" patternUnits="userSpaceOnUse"><circle cx="5" cy="5" r="3"/></pattern><clipPath id="c"><rect width="50" height="50"/></clipPath></defs><g transform="translate(10,10) scale(1.5)" filter="url(#f)"><rect width="50" height="40" fill="url(#g)"/></g><circle id="o" cx="100" cy="50" r="30" fill="url(#p)" opacity="0.5"/><use xlink:href="#o" x="20"/><path d="M10 10 L90 90 C 20 20, 40 20, 50 10 Z" stroke="black" stroke-width="2" clip-path="url(#c)"/><image width="10" height="10" xlink:href="{ELSEWHERE}"/><text x="10" y="90">Harbour</text></svg>"##);
    let mut raw = picture::tiff(&[(273, 4, 1, 100), (274, 3, 1, 6), (279, 4, 1, 400)], 0);
    raw.resize(100, 0);
    raw.extend(picture::jpeg(0xC0, 600, 400, 400));
    vec![
        plain("image", "pic.png", "image", "", PNG_1X1),
        plain("image", "app.ico", "image", "", picture::ico(1, &[(16, 16, 32, picture::dib(16, 16, 32)), (0, 0, 32, picture::png_header(256, 256))])),
        plain("image", "photo.heic", "file-card", "", heif::grid_file(30, 14, None)),
        plain("image", "whole.heic", "file-card", "", heif::whole_file_items()),
        plain("psd", "art.psd", "image", "", picture::psd_with_layers(4, 3, &[red, blue])),
        plain("psd", "flat.psb", "image", "", picture::psb_file([2, 2, 2], &[0xFD, 7, 0xFD, 7, 0xFD, 7])),
        plain("raw", "photo.cr2", "image", "", raw),
        plain("svg", "drawing.svg", "image", "", svg),
        plain("eps", "logo.eps", "image", "", "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 4 2\n%%EndComments\n%%BeginPreview: 4 2 1 2\n% A0\n% 00\n%%EndPreview\nshowpage\n"),
    ]
}

fn cards() -> Vec<Sample> {
    let torrent = "d8:announce28:http://tracker.example/annou7:comment7:Harbour13:creation datei1700000000e4:infod5:filesld6:lengthi10e4:pathl3:dir5:a.txteed6:lengthi20e4:pathl5:b.txteee4:name5:Tides12:piece lengthi16384e6:pieces20:aaaaaaaaaaaaaaaaaaaaee";
    vec![
        plain("sqlite", "people.db", "sqlite", "people", sqlite::database()),
        plain("font", "harbour.ttf", "font", "Harbour", font::latin_font()),
        plain("font", "harbour.ttc", "font", "Harbour", font::collection()),
        plain("font", "harbour.woff", "font", "Harbour", font::to_woff(&font::latin_font())),
        plain("certificate", "site.p7b", "certificate", "example", support::der::signed_data(&[cert::leaf("271231235900Z"), cert::root()], None)),
        plain("certificate", "keys.pfx", "certificate", "Harbour", cert::pfx(&[1; 8])),
        plain("torrent", "tides.torrent", "torrent", "Tides", torrent),
        plain("program", "tides.exe", "program", "Harbour", program::pe_file(false, program::STRINGS, Some(&program::signature()), 1_700_000_000)),
        plain("audio", "song.mp3", "file-card", "", {
            let mut f = media::id3v23(&[(b"TIT2", b"\0Song".to_vec()), (b"APIC", media::apic(3, 1, b"\xFF\xD8\xFF\xE0fake-jpeg"))]);
            f.extend(b"\xFF\xFB audio frames");
            f
        }),
        plain("video", "clip.mp4", "file-card", "", [media::mp4_box(b"ftyp", b"isom\0\0\0\0"), media::mp4_box(b"mdat", &[1; 50])].concat()),
    ]
}

fn texts() -> Vec<Sample> {
    let far = ELSEWHERE.replace('\\', "/");
    let markdown = format!("# Harbour\n\nSome *words* and `code` at the café.\n\n- one\n  - two\n    1. three\n\n> quoted\n>> twice\n\n| a | b |\n|---|:-:|\n| 1 | 2 |\n\n```rust\nfn main() {{}}\n```\n\n![far]({far})\n[link](https://example.com)\n\n<b>html</b>\n");
    let notebook = r##"{"cells":[{"cell_type":"markdown","metadata":{},"source":["# Harbour\n","Some *notes*"]},{"cell_type":"code","execution_count":3,"metadata":{},"source":["print(\"café\")"],"outputs":[{"output_type":"stream","name":"stdout","text":["café\n"]},{"output_type":"display_data","data":{"image/png":"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==","text/plain":["<Figure>"]},"metadata":{}},{"output_type":"error","ename":"E","evalue":"v","traceback":["\u001b[0;31mE\u001b[0m: v"]}]}],"metadata":{"kernelspec":{"language":"python","name":"python3"}},"nbformat":4,"nbformat_minor":5}"##;
    let ics = "BEGIN:VCALENDAR\r\nBEGIN:VTIMEZONE\r\nTZID:X\r\nEND:VTIMEZONE\r\nBEGIN:VEVENT\r\nSUMMARY:Harbour caf\u{e9}\\, tide\r\nDTSTART;TZID=X:20250304T091500\r\nDTEND:20250304T101500Z\r\nRRULE:FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,TU;COUNT=5\r\nDURATION:PT1H30M\r\nATTENDEE;CN=\"Lee, B\":mailto:lee@example.com\r\nDESCRIPTION:Long line that \r\n folds\\nand breaks\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let vcf = "BEGIN:VCARD\r\nVERSION:3.0\r\nN:Lane;Ada;;Dr.;\r\nFN:Ada Harbour\r\nORG:Tides;Boats\r\nTEL;TYPE=WORK,VOICE:+1 555\r\nBDAY:1985-04-12\r\nADR;TYPE=HOME:;;1 Quay;Port;;X1;UK\r\nitem1.EMAIL:ada@example.com\r\nNOTE;ENCODING=QUOTED-PRINTABLE:caf=C3=A9\r\nPHOTO;ENCODING=b;TYPE=PNG:iVBORw0KGgo=\r\nEND:VCARD\r\n";
    vec![
        plain("text", "notes.txt", "text", "Harbour", "Harbour notes at the café\n\n\tindented, 日本語の文字 and a long line that goes on well past the edge of a narrow window until it has to wrap\nend\n"),
        plain("text", "data.json", "text", "Harbour", r#"{"name":"Harbour","list":[1,2.5e3,{"a":[[],{}]}],"text":"caf\u00e9 \"quoted\"","none":null}"#),
        plain("text", "main.rs", "text", "Harbour", "/// Harbour\nfn main() {\n    let s = r#\"café\"#; /* nested /* comment */ */\n    println!(\"{s} {}\", 'c');\n}\n"),
        plain("markdown", "read.md", "markdown", "Harbour", markdown),
        plain("csv", "tides.csv", "csv", "Harbour", "name,when,\"quoted, \"\"twice\"\"\"\nHarbour,2025-03-04,café\n\"two\nlines\",1,2,3\n"),
        plain("rtf", "log.rtf", "rtf", "Harbour", RTF),
        plain("ipynb", "work.ipynb", "ipynb", "Harbour", notebook),
        plain("ics", "tide.ics", "ics", "Harbour", ics),
        plain("vcf", "ada.vcf", "vcf", "Harbour", vcf),
    ]
}

/// Every sample. Folders have none: a folder is not a file to damage.
pub fn all() -> Vec<Sample> {
    [word(), slides(), workbook(), open_document(), epub(), compound_files(), mail(), archives(), pictures(), cards(), texts()].into_iter().flatten().collect()
}
