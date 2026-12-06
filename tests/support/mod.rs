//! Shared helpers for document tests. Test inputs are generated here, never committed.
#![allow(dead_code)]

pub mod der;
pub mod media_engine;

use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
};

/// A fresh, empty directory under the system temp dir, removed on drop.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new(tag: &str) -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let p = std::env::temp_dir().join(format!("qlite-test-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        TempDir(p)
    }
    pub fn path(&self) -> &Path {
        &self.0
    }
    pub fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Writes a zip package (xlsx, docx, pptx...) from (entry name, contents) pairs.
pub fn write_zip(path: &Path, entries: &[(&str, &[u8])]) {
    let f = std::fs::File::create(path).unwrap();
    let mut z = zip::ZipWriter::new(f);
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (name, body) in entries {
        z.start_file(*name, opts).unwrap();
        z.write_all(body).unwrap();
    }
    z.finish().unwrap();
}

/// One generated cell: a number or an inline string.
pub enum Cell<'a> {
    N(f64),
    S(&'a str),
}

/// Writes a minimal xlsx with the given sheets, each a grid of cells starting at A1.
pub fn write_xlsx(path: &Path, sheets: &[(&str, Vec<Vec<Cell>>)]) {
    let mut ct = String::from(
        r#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>"#,
    );
    let mut wb = String::from(
        r#"<?xml version="1.0" encoding="UTF-8"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets>"#,
    );
    let mut rels = String::from(
        r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
    );
    let mut parts: Vec<(String, String)> = Vec::new();
    for (i, (name, rows)) in sheets.iter().enumerate() {
        let n = i + 1;
        ct.push_str(&format!(r#"<Override PartName="/xl/worksheets/sheet{n}.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>"#));
        wb.push_str(&format!(r#"<sheet name="{name}" sheetId="{n}" r:id="rId{n}"/>"#));
        rels.push_str(&format!(r#"<Relationship Id="rId{n}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet{n}.xml"/>"#));
        let mut ws = String::from(
            r#"<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>"#,
        );
        for (r, row) in rows.iter().enumerate() {
            ws.push_str(&format!(r#"<row r="{}">"#, r + 1));
            for (c, cell) in row.iter().enumerate() {
                let rf = format!("{}{}", col_letters(c), r + 1);
                match cell {
                    Cell::N(v) => ws.push_str(&format!(r#"<c r="{rf}"><v>{v}</v></c>"#)),
                    Cell::S(s) => ws.push_str(&format!(r#"<c r="{rf}" t="inlineStr"><is><t>{s}</t></is></c>"#)),
                }
            }
            ws.push_str("</row>");
        }
        ws.push_str("</sheetData></worksheet>");
        parts.push((format!("xl/worksheets/sheet{n}.xml"), ws));
    }
    ct.push_str("</Types>");
    wb.push_str("</sheets></workbook>");
    rels.push_str("</Relationships>");
    let root_rels = r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#;
    let mut entries: Vec<(&str, &[u8])> = vec![
        ("[Content_Types].xml", ct.as_bytes()),
        ("_rels/.rels", root_rels.as_bytes()),
        ("xl/workbook.xml", wb.as_bytes()),
        ("xl/_rels/workbook.xml.rels", rels.as_bytes()),
    ];
    for (n, b) in &parts {
        entries.push((n, b.as_bytes()));
    }
    write_zip(path, &entries);
}

pub fn col_letters(mut i: usize) -> String {
    let mut s = String::new();
    loop {
        s.insert(0, (b'A' + (i % 26) as u8) as char);
        if i < 26 {
            break;
        }
        i = i / 26 - 1;
    }
    s
}

/// One sheet for [`write_xlsx_raw`]: its name, its `state` attribute (`"hidden"`, or `""` for
/// visible) and what goes inside its `<worksheet>` element (`<cols>`, `<sheetData>`...).
pub struct RawSheet<'a> {
    pub name: &'a str,
    pub state: &'a str,
    pub body: String,
}

/// Writes an xlsx whose sheets are given as raw worksheet XML, with an optional styles part
/// (what goes inside `<styleSheet>`).
pub fn write_xlsx_raw(path: &Path, sheets: &[RawSheet], styles: Option<&str>) {
    write_xlsx_raw_sst(path, sheets, styles, None)
}

/// [`write_xlsx_raw`] with a shared strings part (what goes inside `<sst>`).
#[allow(dead_code)]
pub fn write_xlsx_raw_sst(path: &Path, sheets: &[RawSheet], styles: Option<&str>, sst: Option<&str>) {
    const NS: &str = r#"xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main""#;
    let mut ct = String::from(
        r#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/>"#,
    );
    let mut wb = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><workbook {NS} xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets>"#
    );
    let mut rels = String::from(
        r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
    );
    let mut parts: Vec<(String, String)> = Vec::new();
    for (i, s) in sheets.iter().enumerate() {
        let n = i + 1;
        ct.push_str(&format!(r#"<Override PartName="/xl/worksheets/sheet{n}.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>"#));
        let state = if s.state.is_empty() {
            String::new()
        } else {
            format!(r#" state="{}""#, s.state)
        };
        wb.push_str(&format!(
            r#"<sheet name="{}" sheetId="{n}"{state} r:id="rId{n}"/>"#,
            s.name
        ));
        rels.push_str(&format!(r#"<Relationship Id="rId{n}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet{n}.xml"/>"#));
        parts.push((
            format!("xl/worksheets/sheet{n}.xml"),
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?><worksheet {NS}>{}</worksheet>"#,
                s.body
            ),
        ));
    }
    let n = sheets.len() + 1;
    rels.push_str(&format!(r#"<Relationship Id="rId{n}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>"#));
    let sst = sst.map(|body| {
        rels.push_str(&format!(r#"<Relationship Id="rId{}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/sharedStrings" Target="sharedStrings.xml"/>"#, n + 1));
        ct.push_str(r#"<Override PartName="/xl/sharedStrings.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml"/>"#);
        format!(r#"<?xml version="1.0" encoding="UTF-8"?><sst {NS}>{body}</sst>"#)
    });
    ct.push_str("</Types>");
    wb.push_str("</sheets></workbook>");
    rels.push_str("</Relationships>");
    let styles = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><styleSheet {NS}>{}</styleSheet>"#,
        styles.unwrap_or(r#"<cellXfs count="1"><xf numFmtId="0"/></cellXfs>"#)
    );
    let root_rels = r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#;
    let mut entries: Vec<(&str, &[u8])> = vec![
        ("[Content_Types].xml", ct.as_bytes()),
        ("_rels/.rels", root_rels.as_bytes()),
        ("xl/workbook.xml", wb.as_bytes()),
        ("xl/_rels/workbook.xml.rels", rels.as_bytes()),
        ("xl/styles.xml", styles.as_bytes()),
    ];
    if let Some(sst) = &sst {
        entries.push(("xl/sharedStrings.xml", sst.as_bytes()));
    }
    for (n, b) in &parts {
        entries.push((n, b.as_bytes()));
    }
    write_zip(path, &entries);
}

/// A `<row>` of inline-string cells starting at column A, for [`RawSheet`] bodies.
/// `attrs` go on the row element (`ht="30" customHeight="1"`, `hidden="1"`).
pub fn raw_row(r: usize, attrs: &str, cells: &[&str]) -> String {
    let mut s = format!(r#"<row r="{r}" {attrs}>"#);
    for (c, t) in cells.iter().enumerate() {
        if !t.is_empty() {
            s.push_str(&format!(
                r#"<c r="{}{r}" t="inlineStr"><is><t>{t}</t></is></c>"#,
                col_letters(c)
            ));
        }
    }
    s.push_str("</row>");
    s
}

/// Writes a compound file (the container of .doc, .ppt and .msg files) with the given streams.
pub fn write_compound(path: &Path, streams: &[(&str, &[u8])]) {
    let mut cf = cfb::create(path).unwrap();
    for (name, body) in streams {
        let mut s = cf.create_stream(name).unwrap();
        s.write_all(body).unwrap();
    }
    cf.flush().unwrap();
}

/// A tiny PNG (1x1, red).
pub const PNG_1X1: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x01,
    0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53, 0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41,
    0x54, 0x08, 0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D, 0xB0, 0x00, 0x00, 0x00,
    0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
];

/// Views again (via `view`) until `done` holds for the frame, for up to a second: pictures
/// are decoded on a background thread, so their boxes fill in after the first view.
#[allow(dead_code)]
pub fn view_until<F>(mut view: impl FnMut() -> F, done: impl Fn(&F) -> bool) -> F {
    let mut f = view();
    for _ in 0..200 {
        if done(&f) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
        f = view();
    }
    f
}
