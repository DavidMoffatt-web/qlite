//! Sheet documents, tested through the document layer: given a workbook and a viewport,
//! which row/column labels and cell strings are visible.

mod support;

use qlite::documents::{self, FixedMeasure, OpenContext, Viewport};
use qlite::preview::{Click, Press, Preview};
use support::{write_xlsx, Cell::*, TempDir};

fn grid(rows: usize, cols: usize) -> Vec<Vec<support::Cell<'static>>> {
    (0..rows)
        .map(|r| (0..cols).map(|c| N((r * 100 + c) as f64)).collect())
        .collect()
}

fn owned(t: Vec<&str>) -> Vec<String> {
    t.into_iter().map(String::from).collect()
}

#[test]
fn small_workbook_shows_headers_and_cells() {
    let dir = TempDir::new("sheet");
    let p = dir.join("small.xlsx");
    write_xlsx(&p, &[("Data", vec![vec![S("name"), S("qty")], vec![S("apple"), N(3.0)], vec![S("pear"), N(12.5)]])]);

    let mut doc = documents::open(&p, &OpenContext::default());
    assert_eq!(doc.kind(), "sheet");
    let frame = doc.view(&Viewport::new(800, 400), &FixedMeasure);
    let t = frame.texts();
    for want in ["A", "B", "1", "2", "3", "name", "qty", "apple", "pear", "12.5"] {
        assert!(t.contains(&want), "missing {want:?} in {t:?}");
    }
    assert!(!t.contains(&"4"), "row 4 does not exist: {t:?}");
}

#[test]
fn scrolling_down_moves_the_visible_rows() {
    let dir = TempDir::new("sheet");
    let p = dir.join("tall.xlsx");
    write_xlsx(&p, &[("S", grid(200, 3))]);
    let mut doc = documents::open(&p, &OpenContext::default());

    let top = doc.view(&Viewport::new(500, 300), &FixedMeasure);
    assert!(top.texts().contains(&"0"), "A1 visible at top");
    assert!(!top.texts().contains(&"15000"), "row 151 not visible at top");

    // Scroll 150 rows down: row 151 (A151 = 15000) is now the first visible row.
    let vp = Viewport::new(500, 300).scrolled(0, top.steps.line_y * 150);
    let t = owned(doc.view(&vp, &FixedMeasure).texts());
    assert!(t.contains(&"15000".into()) && t.contains(&"151".into()), "{t:?}");
    assert!(!t.contains(&"0".into()) && !t.contains(&"150".into()), "rows above scrolled out: {t:?}");
}

#[test]
fn scrolling_right_moves_the_visible_columns() {
    let dir = TempDir::new("sheet");
    let p = dir.join("wide.xlsx");
    write_xlsx(&p, &[("S", grid(2, 40))]);
    let mut doc = documents::open(&p, &OpenContext::default());

    let f = doc.view(&Viewport::new(500, 300), &FixedMeasure);
    assert!(f.texts().contains(&"A"));
    assert!(!f.texts().contains(&"AE"));
    let vp = Viewport::new(500, 300).scrolled(f.steps.line_x * 30, 0);
    let t = owned(doc.view(&vp, &FixedMeasure).texts());
    assert!(t.contains(&"AE".into()) && t.contains(&"30".into()), "{t:?}");
    assert!(!t.contains(&"A".into()), "{t:?}");
}

#[test]
fn sheet_is_capped_by_open_context() {
    let dir = TempDir::new("sheet");
    let p = dir.join("big.xlsx");
    write_xlsx(&p, &[("S", grid(50, 10))]);
    let ctx = OpenContext { max_rows: 20, max_cols: 4, ..OpenContext::default() };
    let mut doc = documents::open(&p, &ctx);

    // Scrolling past the end clamps to the capped extent: row 20 is the last one shown.
    let f = doc.view(&Viewport::new(600, 300), &FixedMeasure);
    let vp = Viewport::new(600, 300).scrolled(10_000, 10_000).clamped(f.extent);
    let t = owned(doc.view(&vp, &FixedMeasure).texts());
    assert!(t.contains(&"20".into()) && t.contains(&"1903".into()), "{t:?}");
    assert!(!t.contains(&"21".into()) && !t.contains(&"E".into()), "{t:?}");
}

#[test]
fn sheets_are_listed_as_tabs() {
    let dir = TempDir::new("sheet");
    let p = dir.join("tabs.xlsx");
    write_xlsx(&p, &[("First", grid(1, 1)), ("Second", grid(1, 1))]);
    let doc = documents::open(&p, &OpenContext::default());
    assert_eq!(doc.tabs(), vec!["First".to_string(), "Second".to_string()]);
    assert_eq!(doc.active_tab(), 0);
}

#[test]
fn selecting_a_tab_shows_that_sheet() {
    let dir = TempDir::new("sheet");
    let p = dir.join("tabs.xlsx");
    write_xlsx(&p, &[("First", vec![vec![S("on first")]]), ("Second", vec![vec![S("on second")]])]);
    let mut doc = documents::open(&p, &OpenContext::default());

    assert!(doc.select_tab(1));
    assert_eq!(doc.active_tab(), 1);
    let t = owned(doc.view(&Viewport::new(800, 400), &FixedMeasure).texts());
    assert!(t.contains(&"on second".into()) && !t.contains(&"on first".into()), "{t:?}");
    assert!(!doc.select_tab(2), "no third sheet");
    assert_eq!(doc.active_tab(), 1);
}

#[test]
fn clicking_a_tab_in_the_strip_shows_that_sheet() {
    let dir = TempDir::new("sheet");
    let p = dir.join("tabs.xlsx");
    write_xlsx(&p, &[("First", vec![vec![S("on first")]]), ("Second", vec![vec![S("on second")]])]);
    let mut doc = documents::open(&p, &OpenContext::default());
    let vp = Viewport::new(800, 400);

    let (frame, strip) = documents::view_with_tabs(doc.as_mut(), &vp, &FixedMeasure);
    let t = frame.texts();
    assert!(t.contains(&"First") && t.contains(&"Second") && t.contains(&"on first"), "{t:?}");

    // The strip runs along the bottom; click the middle of the second tab.
    let r = strip.tab_rect(1).expect("second tab laid out");
    assert!(r.bottom() <= 400 && r.y >= 300, "strip at the bottom: {r:?}");
    assert_eq!(strip.hit(r.x + r.w / 2, r.y + r.h / 2), Some(1));
    assert_eq!(strip.hit(400, 100), None, "a click on the cells is not a tab");

    assert!(doc.select_tab(1));
    let (frame, _) = documents::view_with_tabs(doc.as_mut(), &vp, &FixedMeasure);
    assert!(frame.texts().contains(&"on second"));
}

#[test]
fn the_last_row_scrolls_into_view_above_the_strip() {
    let dir = TempDir::new("sheet");
    let p = dir.join("tall.xlsx");
    write_xlsx(&p, &[("A", grid(100, 2)), ("B", grid(1, 1))]);
    let mut doc = documents::open(&p, &OpenContext::default());
    let vp = Viewport::new(500, 300);
    let (f, strip) = documents::view_with_tabs(doc.as_mut(), &vp, &FixedMeasure);
    let end = vp.scrolled(0, i32::MAX).clamped(f.extent);
    let (f, _) = documents::view_with_tabs(doc.as_mut(), &end, &FixedMeasure);
    let strip_top = strip.tab_rect(0).unwrap().y;
    let last = f.items.iter().find_map(|i| match i {
        qlite::documents::Item::Text { rect, text, .. } if text == "9900" => Some(*rect),
        _ => None,
    });
    let last = last.expect("A100 visible at the end");
    assert!(last.bottom() <= strip_top, "A100 {last:?} above the strip at {strip_top}");
}

/// A one-sheet xlsx with column A holding `(value, number format)` pairs, one per row.
/// A format of `"#14"` means built-in format id 14; `""` means no style (General).
fn write_formatted_xlsx(path: &std::path::Path, cells: &[(f64, &str)]) {
    let mut num_fmts = String::new();
    let mut xfs = String::from(r#"<xf numFmtId="0"/>"#);
    let mut rows = String::new();
    for (i, (v, code)) in cells.iter().enumerate() {
        let id = match code.strip_prefix('#') {
            Some(b) if !b.is_empty() && b.bytes().all(|c| c.is_ascii_digit()) => b.to_string(),
            _ if code.is_empty() => "0".to_string(),
            _ => {
                let id = 164 + i;
                let esc = code.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;");
                num_fmts.push_str(&format!(r#"<numFmt numFmtId="{id}" formatCode="{esc}"/>"#));
                id.to_string()
            }
        };
        xfs.push_str(&format!(r#"<xf numFmtId="{id}" applyNumberFormat="1"/>"#));
        rows.push_str(&format!(r#"<row r="{r}"><c r="A{r}" s="{r}"><v>{v}</v></c></row>"#, r = i + 1));
    }
    let styles = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><numFmts>{num_fmts}</numFmts><cellXfs>{xfs}</cellXfs></styleSheet>"#
    );
    let sheet = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><cols><col min="1" max="1" width="40" customWidth="1"/></cols><sheetData>{rows}</sheetData></worksheet>"#
    );
    let ct = r#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/></Types>"#;
    let root = r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#;
    let wb = r#"<?xml version="1.0" encoding="UTF-8"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Formats" sheetId="1" r:id="rId1"/></sheets></workbook>"#;
    let rels = r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/></Relationships>"#;
    support::write_zip(
        path,
        &[
            ("[Content_Types].xml", ct.as_bytes()),
            ("_rels/.rels", root.as_bytes()),
            ("xl/workbook.xml", wb.as_bytes()),
            ("xl/_rels/workbook.xml.rels", rels.as_bytes()),
            ("xl/styles.xml", styles.as_bytes()),
            ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
        ],
    );
}

/// What column A shows for each `(value, format)`, top to bottom.
fn shown(cases: &[(f64, &str)]) -> Vec<String> {
    let dir = TempDir::new("sheet-fmt");
    let p = dir.join("formats.xlsx");
    write_formatted_xlsx(&p, cases);
    let mut doc = documents::open(&p, &OpenContext::default());
    let frame = doc.view(&Viewport::new(400, 40 + 22 * cases.len() as i32), &FixedMeasure);
    // Cells sit right of the row-number gutter and below the column letters.
    let mut cells: Vec<(i32, String)> = frame
        .items
        .iter()
        .filter_map(|i| match i {
            qlite::documents::Item::Text { rect, text, .. } if rect.x > 44 && rect.y > 20 => Some((rect.y, text.clone())),
            _ => None,
        })
        .collect();
    cells.sort();
    cells.into_iter().map(|(_, t)| t).collect()
}

/// Checks each `(value, format, what Excel shows)`.
fn assert_shown(cases: &[(f64, &str, &str)]) {
    let input: Vec<(f64, &str)> = cases.iter().map(|(v, f, _)| (*v, *f)).collect();
    let want: Vec<String> = cases.iter().map(|(_, _, w)| w.to_string()).collect();
    assert_eq!(shown(&input), want);
}

#[test]
fn dates_show_as_excel_shows_them() {
    assert_shown(&[
        (45292.0, "#14", "1/1/2024"),
        (45292.0, "yyyy-mm-dd", "2024-01-01"),
        (45337.0, "d-mmm-yy", "15-Feb-24"),
        (45337.0, "dddd, mmmm d, yyyy", "Thursday, February 15, 2024"),
        (45292.0, "dd/mm/yyyy", "01/01/2024"),
        (60.0, "yyyy-mm-dd", "1900-02-29"),
        (61.0, "yyyy-mm-dd", "1900-03-01"),
        (1.0, "yyyy-mm-dd", "1900-01-01"),
    ]);
}

#[test]
fn times_show_as_excel_shows_them() {
    assert_shown(&[
        (0.75, "#20", "18:00"),
        (0.75, "#18", "6:00 PM"),
        (0.000011574, "#21", "0:00:01"),
        (45292.5, "#22", "1/1/2024 12:00"),
        (0.0416666667, "#19", "1:00:00 AM"),
        (1.5, "#46", "36:00:00"),
        (0.000694444, "#45", "01:00"),
        (0.5 + 1.0 / 86400.0 * 0.25, "hh:mm:ss.00", "12:00:00.25"),
        (45292.999999, "yyyy-mm-dd hh:mm:ss", "2024-01-02 00:00:00"),
    ]);
}

#[test]
fn percentages_decimals_and_thousands_show_as_excel_shows_them() {
    assert_shown(&[
        (0.5, "#9", "50%"),
        (0.256, "#10", "25.60%"),
        (-0.0425, "0.0%", "-4.3%"),
        (1234567.891, "#4", "1,234,567.89"),
        (1234567.891, "#3", "1,234,568"),
        (2.5, "#1", "3"),
        (1.005, "#2", "1.01"),
        (4.56789, "0.000", "4.568"),
        (0.5, "#.##", ".5"),
        (-0.001, "0.00", "-0.00"),
        (12345678.0, "#,##0,", "12,346"),
        (1234.5, "#,##0.0#", "1,234.5"),
        (123456.0, "#11", "1.23E+05"),
        (0.000123, "0.0E+00", "1.2E-04"),
    ]);
}

#[test]
fn currency_shows_as_excel_shows_it() {
    assert_shown(&[
        (1234.5, "#7", "$1,234.50 "),
        (-1234.5, "#7", "($1,234.50)"),
        (-1234.5, "\"$\"#,##0.00", "-$1,234.50"),
        (-5.0, "£#,##0.00;[Red]-£#,##0.00", "-£5.00"),
        (1234.5, "#,##0.00 [$€-407]", "1,234.50 €"),
        (0.0, "#,##0.00;(#,##0.00);\"-\"", "-"),
        (1500.0, "[$$-409]#,##0", "$1,500"),
    ]);
}

#[test]
fn unformatted_numbers_show_in_general_format() {
    assert_shown(&[
        (12.5, "", "12.5"),
        (0.1 + 0.2, "", "0.3"),
        (1.0 / 3.0, "", "0.333333333"),
        (-2.0 / 3.0, "", "-0.66666667"),
        (123456789.0, "", "123456789"),
        (123456789012.0, "", "1.23457E+11"),
        (0.00000000012, "", "1.2E-10"),
        (42.0, "General", "42"),
    ]);
}

#[test]
fn numbers_sit_on_the_right_of_their_cell_and_text_on_the_left() {
    let dir = TempDir::new("sheet");
    let p = dir.join("align.xlsx");
    write_xlsx(&p, &[("S", vec![vec![S("apple"), N(12.5)]])]);
    let mut doc = documents::open(&p, &OpenContext::default());
    let f = doc.view(&Viewport::new(800, 400), &FixedMeasure);
    let align = |want: &str| {
        f.items.iter().find_map(|i| match i {
            qlite::documents::Item::Text { text, style, .. } if text == want => Some(style.align),
            _ => None,
        })
    };
    assert_eq!(align("apple"), Some(qlite::documents::Align::Left));
    assert_eq!(align("12.5"), Some(qlite::documents::Align::Right));
}

#[test]
fn documents_without_tabs_get_no_strip() {
    let dir = TempDir::new("sheet");
    let p = dir.join("note.unknown");
    std::fs::write(&p, "x").unwrap();
    let mut doc = documents::open(&p, &OpenContext::default());
    let vp = Viewport::new(800, 400);
    let (with, strip) = documents::view_with_tabs(doc.as_mut(), &vp, &FixedMeasure);
    assert_eq!(with, doc.view(&vp, &FixedMeasure));
    assert_eq!(strip.hit(10, 395), None);
}

/// A minimal OpenDocument spreadsheet: each sheet a grid of numbers from A1, plus optional
/// extra entries.
fn write_ods(path: &std::path::Path, sheets: &[(&str, usize, usize)], extra: &[(&str, &[u8])]) {
    let mut body = String::new();
    for (name, rows, cols) in sheets {
        body.push_str(&format!(r#"<table:table table:name="{name}">"#));
        for r in 0..*rows {
            body.push_str("<table:table-row>");
            for c in 0..*cols {
                let v = r * 100 + c;
                body.push_str(&format!(
                    r#"<table:table-cell office:value-type="float" office:value="{v}"><text:p>{v}</text:p></table:table-cell>"#
                ));
            }
            body.push_str("</table:table-row>");
        }
        body.push_str("</table:table>");
    }
    let content = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" office:version="1.2"><office:body><office:spreadsheet>{body}</office:spreadsheet></office:body></office:document-content>"#
    );
    let manifest = br#"<?xml version="1.0" encoding="UTF-8"?><manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0"><manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/></manifest:manifest>"#;
    let mut entries: Vec<(&str, &[u8])> = vec![
        ("mimetype", b"application/vnd.oasis.opendocument.spreadsheet"),
        ("META-INF/manifest.xml", manifest),
        ("content.xml", content.as_bytes()),
    ];
    entries.extend_from_slice(extra);
    support::write_zip(path, &entries);
}

#[test]
fn an_ods_workbook_shows_its_sheets_as_tabs_capped() {
    let dir = TempDir::new("sheet-ods");
    let p = dir.join("book.ods");
    write_ods(&p, &[("First", 50, 10), ("Second", 2, 2)], &[]);
    let ctx = OpenContext { max_rows: 20, max_cols: 4, ..OpenContext::default() };
    let mut doc = documents::open(&p, &ctx);
    assert_eq!(doc.kind(), "sheet", "{:?}", doc.view(&Viewport::new(600, 300), &FixedMeasure).texts());
    assert_eq!(doc.tabs(), vec!["First", "Second"]);
    let f = doc.view(&Viewport::new(600, 300), &FixedMeasure);
    let vp = Viewport::new(600, 300).scrolled(10_000, 10_000).clamped(f.extent);
    let t = owned(doc.view(&vp, &FixedMeasure).texts());
    assert!(t.contains(&"1903".into()), "{t:?}");
    assert!(!t.contains(&"2000".into()) && !t.contains(&"E".into()), "{t:?}");
}

#[test]
fn an_xls_or_ods_too_big_to_read_within_the_budget_gets_a_file_card() {
    // These readers load the whole workbook, so a big one is refused before it is read.
    let dir = TempDir::new("sheet-ods-big");
    let p = dir.join("big.ods");
    let mut seed = 1u32;
    let noise: Vec<u8> = (0..documents::sheet::MAX_WHOLE_READ as usize + 1024)
        .map(|_| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 24) as u8
        })
        .collect();
    write_ods(&p, &[("S", 2, 2)], &[("Pictures/noise.bin", &noise)]);
    let mut doc = documents::open(&p, &OpenContext::default());
    assert_eq!(doc.kind(), "file-card");
    let t = owned(doc.view(&Viewport::new(600, 400), &FixedMeasure).texts());
    assert!(t.iter().any(|s| s.contains("too large")), "{t:?}");
}

#[test]
fn a_big_sheet_shows_its_top_first_and_its_far_rows_when_scrolled_to() {
    // More rows than are read before the first paint: the rest arrive in the background.
    let rows = documents::sheet::FIRST_ROWS * 4;
    let dir = TempDir::new("sheet");
    let p = dir.join("long.xlsx");
    write_xlsx(&p, &[("S", grid(rows, 2))]);
    let mut doc = documents::open(&p, &OpenContext::default());

    let top = doc.view(&Viewport::new(500, 300), &FixedMeasure);
    assert!(top.texts().contains(&"0"), "A1 at the top");

    let far = rows - 10;
    let vp = Viewport::new(500, 300).scrolled(0, top.steps.line_y * far as i32);
    let t = owned(doc.view(&vp, &FixedMeasure).texts());
    assert!(t.contains(&format!("{}", far * 100)), "row {} visible: {t:?}", far + 1);

    let end = Viewport::new(500, 300).scrolled(0, i32::MAX);
    let f = doc.view(&end, &FixedMeasure);
    let t = owned(doc.view(&end.clamped(f.extent), &FixedMeasure).texts());
    assert!(t.contains(&format!("{}", (rows - 1) * 100)), "last row at the end: {t:?}");
}

#[test]
fn data_after_a_long_blank_stretch_past_the_first_rows_is_still_read() {
    let mut rows: Vec<Vec<support::Cell<'static>>> = vec![vec![S("top")]];
    rows.extend((1..documents::sheet::FIRST_ROWS + 50).map(|_| vec![]));
    rows.push(vec![S("far-below")]);
    let n = rows.len();
    let dir = TempDir::new("sheet");
    let p = dir.join("gap.xlsx");
    write_xlsx(&p, &[("S", rows)]);
    let mut doc = documents::open(&p, &OpenContext::default());
    let top = doc.view(&Viewport::new(500, 300), &FixedMeasure);
    let end = Viewport::new(500, 300).scrolled(0, top.steps.line_y * (n as i32 - 3));
    let t = owned(doc.view(&end, &FixedMeasure).texts());
    assert!(t.contains(&"far-below".to_string()), "{t:?}");
}

#[test]
fn a_big_sheet_wakes_the_window_when_its_rest_arrives() {
    use qlite::documents::{later::Job, Host};
    use std::sync::{atomic::{AtomicUsize, Ordering}, Mutex};
    static HELD: Mutex<Vec<Job>> = Mutex::new(Vec::new());
    static WAKES: AtomicUsize = AtomicUsize::new(0);
    fn hold(_name: &'static str, job: Job) -> std::io::Result<()> {
        HELD.lock().unwrap().push(job);
        Ok(())
    }
    let rows = documents::sheet::FIRST_ROWS * 3;
    let dir = TempDir::new("sheet-wake");
    let p = dir.join("long.xlsx");
    write_xlsx(&p, &[("S", grid(rows, 2))]);
    let host = Host { spawn: hold, wake: || _ = WAKES.fetch_add(1, Ordering::SeqCst), ..Host::INLINE };
    let mut doc = documents::open(&p, &OpenContext { host, ..OpenContext::default() });
    let vp = Viewport::new(500, 300);
    let short = doc.view(&vp, &FixedMeasure).extent.height;
    assert_eq!(WAKES.load(Ordering::SeqCst), 0);
    let jobs: Vec<Job> = HELD.lock().unwrap().drain(..).collect();
    assert_eq!(jobs.len(), 1, "one read of the rest");
    jobs.into_iter().for_each(|j| j());
    assert_eq!(WAKES.load(Ordering::SeqCst), 1, "woken when the rows are in");
    let full = doc.view(&vp, &FixedMeasure).extent.height;
    assert!(full > short * 2, "the next paint has every row: {short} -> {full}");
}

#[test]
fn fractions_show_as_excel_shows_them() {
    assert_shown(&[
        (1.5, "# ?/?", "1 1/2"),
        (0.75, "# ?/?", " 3/4"),
        (3.0, "# ?/?", "3    "),
        (-1.25, "# ?/?", "-1 1/4"),
        (std::f64::consts::PI, "# ??/??", "3 14/99"),
        (2.125, "# ?/8", "2 1/8"),
        (0.5, "?/?", "1/2"),
        (1.25, "?/?", "5/4"),
        (0.999, "# ?/?", "1    "),
        (1.5, "#12", "1 1/2"),
        (0.3, "#13", "  3/10"),
    ]);
}


/// A Preview of the workbook at `p`, painted 800x400 as the window would.
fn preview(p: &std::path::Path) -> Preview {
    let mut pv = Preview::new(documents::open(p, &OpenContext::default()));
    pv.paint(800, 400, &FixedMeasure);
    pv
}

#[test]
fn selecting_cells_and_copying_gives_tab_separated_text() {
    let dir = TempDir::new("sheet");
    let p = dir.join("copy.xlsx");
    write_xlsx(&p, &[("S", vec![vec![S("name"), S("qty")], vec![S("apple"), N(3.0)], vec![S("a\tb"), N(12.5)]])]);
    let mut pv = preview(&p);
    assert_eq!(pv.copy(&FixedMeasure), None, "nothing selected yet");
    // Grid metrics at zoom 1: 44 px gutter, 110 px columns, 20 px rows under a 20 px header.
    assert_eq!(pv.press(50, 25, Click::Plain, &FixedMeasure), Press::Repaint); // A1
    assert_eq!(pv.copy(&FixedMeasure).as_deref(), Some("name\r\n"));
    assert_eq!(pv.press(170, 65, Click::Shift, &FixedMeasure), Press::Repaint); // Shift+click B3
    assert_eq!(pv.copy(&FixedMeasure).as_deref(), Some("name\tqty\r\napple\t3\r\n\"a\tb\"\t12.5\r\n"));
    assert_eq!(pv.press(170, 65, Click::Shift, &FixedMeasure), Press::Nothing, "same cell: no repaint");
}

#[test]
fn header_clicks_select_whole_rows_and_columns() {
    let dir = TempDir::new("sheet");
    let p = dir.join("hdr.xlsx");
    write_xlsx(&p, &[("S", grid(4, 3))]);
    let mut pv = preview(&p);
    let _ = pv.press(10, 45, Click::Plain, &FixedMeasure); // row 2's number
    assert_eq!(pv.copy(&FixedMeasure).as_deref(), Some("100\t101\t102\r\n"));
    let _ = pv.press(170, 5, Click::Plain, &FixedMeasure); // column B's letter
    assert_eq!(pv.copy(&FixedMeasure).as_deref(), Some("1\r\n101\r\n201\r\n301\r\n"));
    let _ = pv.press(5, 5, Click::Plain, &FixedMeasure); // the corner
    assert_eq!(pv.copy(&FixedMeasure).unwrap().lines().count(), 4);
    assert!(!pv.select_all(), "already everything");
}

#[test]
fn switching_sheets_clears_the_selection() {
    let dir = TempDir::new("sheet");
    let p = dir.join("two.xlsx");
    write_xlsx(&p, &[("A", grid(2, 2)), ("B", grid(2, 2))]);
    let mut pv = preview(&p);
    pv.select_all();
    assert!(pv.copy(&FixedMeasure).is_some());
    let (_, strip) = documents::view_with_tabs(pv.document_mut(), &Viewport::new(800, 400), &FixedMeasure);
    let r = strip.tab_rect(1).expect("tab B drawn");
    assert_eq!(pv.press(r.x + r.w / 2, r.y + r.h / 2, Click::Plain, &FixedMeasure), Press::Repaint, "switched to B");
    assert_eq!(pv.document().active_tab(), 1);
    assert_eq!(pv.copy(&FixedMeasure), None);
}

#[test]
fn odd_number_formats_and_values_show_rather_than_crash() {
    // A bracket holding only non-ASCII letters.
    assert_shown(&[(1.0, "[\u{c3}]0", "1"), (2.0, "[\u{c3}\u{c3}]0.0", "2.0")]);
    // Values too big for a double, and not a number at all.
    let dir = TempDir::new("sheet-inf");
    let p = dir.join("inf.xlsx");
    let body = r#"<sheetData><row r="1"><c r="A1"><v>1E+309</v></c><c r="B1"><v>-1E+309</v></c><c r="C1"><v>NaN</v></c><c r="D1"><v>7</v></c></row></sheetData>"#;
    support::write_xlsx_raw(&p, &[support::RawSheet { name: "S", state: "", body: body.into() }], None);
    let mut doc = documents::open(&p, &OpenContext::default());
    let t = doc.view(&Viewport::new(800, 200), &FixedMeasure).texts().join(" ");
    assert!(t.contains("#NUM!") && t.contains('7'), "{t}");
    // The smallest number a cell can hold: too small to scale by a power of ten in one step.
    assert_shown(&[(5e-324, "0.00E+00", "4.94E-324"), (5e-324, "0.00", "0.00")]);
}

fn first_cell(doc: &mut Box<dyn qlite::documents::Document>) -> Vec<String> {
    doc.view(&Viewport::new(600, 300), &FixedMeasure).texts().into_iter().map(str::to_string).collect()
}

#[test]
fn a_book_reads_an_ods_workbook_once_for_all_its_sheets() {
    let dir = TempDir::new("book-ods");
    let p = dir.join("two.ods");
    // Each sheet one row: 1, 2 and 3 cells wide (0, 1, 2).
    write_ods(&p, &[("First", 1, 1), ("Second", 1, 2), ("Third", 1, 3)], &[]);
    let (mut book, mut first) = qlite::documents::sheet::open_book(&p, &OpenContext::default()).unwrap();
    assert_eq!(book.names(), ["First", "Second", "Third"]);
    // Gone from disk: the later sheets must come from the one read.
    std::fs::remove_file(&p).unwrap();
    let cells = |t: Vec<String>| t.iter().filter(|s| ["0", "1", "2"].contains(&s.as_str())).count();
    // Row numbers count too: one "1" in the gutter.
    assert_eq!(cells(first_cell(&mut first)), 2);
    let mut third = book.sheet(2).unwrap();
    assert_eq!(cells(first_cell(&mut third)), 4);
    assert_eq!(third.active_tab(), 2);
    let mut second = book.sheet(1).unwrap();
    assert_eq!(cells(first_cell(&mut second)), 3);
}

#[test]
fn a_book_opens_an_xlsx_sheet_straight_away() {
    let dir = TempDir::new("book-xlsx");
    let p = dir.join("two.xlsx");
    write_xlsx(&p, &[("First", vec![vec![S("alpha")]]), ("Second", vec![vec![S("beta")]])]);
    let (mut book, _) = qlite::documents::sheet::open_book(&p, &OpenContext::default()).unwrap();
    let mut second = book.sheet(1).unwrap();
    let t = first_cell(&mut second);
    assert!(t.contains(&"beta".to_string()) && !t.contains(&"alpha".to_string()), "{t:?}");
    assert!(book.sheet(5).is_err());
}

#[test]
fn a_workbook_whose_strings_unpack_past_the_limit_gets_a_file_card() {
    // A few MB on disk that would unpack to more than the Viewer should ever hold: the
    // shared strings of an xlsx, and the content of an ods, are read whole.
    let dir = TempDir::new("sheet-bomb");
    let long = "A".repeat(documents::sheet::MAX_UNPACKED as usize + 1024);
    let x = dir.join("strings.xlsx");
    let sheet = support::RawSheet { name: "S", state: "", body: r#"<sheetData><row r="1"><c r="A1" t="s"><v>0</v></c></row></sheetData>"#.to_string() };
    support::write_xlsx_raw_sst(&x, &[sheet], None, Some(&format!("<si><t>{long}</t></si>")));
    let o = dir.join("content.ods");
    let content = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" office:version="1.2"><office:body><office:spreadsheet><table:table table:name="S"><table:table-row><table:table-cell office:value-type="string"><text:p>{long}</text:p></table:table-cell></table:table-row></table:table></office:spreadsheet></office:body></office:document-content>"#
    );
    support::write_zip(&o, &[("mimetype", b"application/vnd.oasis.opendocument.spreadsheet"), ("content.xml", content.as_bytes())]);
    for p in [x, o] {
        assert!(std::fs::metadata(&p).unwrap().len() < documents::sheet::MAX_WHOLE_READ, "small on disk");
        let mut doc = documents::open(&p, &OpenContext::default());
        assert_eq!(doc.kind(), "file-card", "{}", p.display());
        let t = owned(doc.view(&Viewport::new(600, 400), &FixedMeasure).texts());
        assert!(t.iter().any(|s| s.contains("too large")), "{t:?}");
    }
}

#[test]
fn an_ods_is_refused_for_what_its_repeats_come_to_not_for_empty_ones() {
    let dir = TempDir::new("ods-repeats");
    let manifest = br#"<?xml version="1.0" encoding="UTF-8"?><manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0"><manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/></manifest:manifest>"#;
    let opens = |rows: &str| {
        let p = dir.join("book.ods");
        let content = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" office:version="1.2"><office:body><office:spreadsheet><table:table table:name="S">{rows}</table:table></office:spreadsheet></office:body></office:document-content>"#
        );
        support::write_zip(&p, &[("mimetype", b"application/vnd.oasis.opendocument.spreadsheet"), ("META-INF/manifest.xml", manifest), ("content.xml", content.as_bytes())]);
        let mut doc = documents::open(&p, &OpenContext::default());
        let t = owned(doc.view(&Viewport::new(600, 400), &FixedMeasure).texts());
        assert!(doc.kind() == "sheet" || t.iter().any(|s| s.contains("too large")), "{t:?}");
        doc.kind() == "sheet"
    };
    let cell = r#"<table:table-cell office:value-type="string" table:number-columns-repeated="16000"><text:p>x</text:p></table:table-cell>"#;
    let one = r#"<table:table-row><table:table-cell office:value-type="string"><text:p>tide</text:p></table:table-cell></table:table-row>"#;
    // How LibreOffice ends every sheet.
    let end = r#"<table:table-row table:number-rows-repeated="1048575"><table:table-cell table:number-columns-repeated="16384"/></table:table-row>"#;
    assert!(opens(&format!("{one}{end}")));
    // A plain row after a much repeated one isn't repeated.
    let often = one.replace("<table:table-row>", r#"<table:table-row table:number-rows-repeated="100000">"#);
    assert!(opens(&format!("{often}{}", one.repeat(50))));
    let many = format!(r#"<table:table-row table:number-rows-repeated="1000">{cell}</table:table-row>"#);
    assert!(!opens(&format!("{one}{many}{end}")));
    assert!(!opens(&many.replace("</table:table-row>", "</table:table-row >")));
    // How Excel ends every row, and rows that only look like it.
    let row = |cells: &str| format!("<table:table-row>{cells}</table:table-row>");
    let pad = r#"<table:table-cell table:number-columns-repeated="16383"/>"#;
    let text = r#"<table:table-cell office:value-type="string"><text:p>tide</text:p></table:table-cell>"#;
    assert!(opens(&row(&format!("{text}{pad}")).repeat(200)));
    for filled in [
        r#"<table:table-cell office:value-type="string" table:number-columns-repeated="16383"/>"#,
        r#"<table:table-cell table:number-columns-repeated="16383" office:value-type="string"/>"#,
        r#"<table:table-cell table:number-columns-repeated="16383"><text:p>x</text:p></table:table-cell>"#,
        r#"<table:table-cell office:value-type="><table:table-cell " table:number-columns-repeated="16383"/>"#,
        r#"<table:table-cell office:value-type='><table:table-cell ' table:number-columns-repeated="16383"/>"#,
        &format!("{pad}{text}"),
    ] {
        assert!(!opens(&row(filled).repeat(200)), "{filled}");
    }
    // A row that only seems to end, inside a comment.
    assert!(!opens(&many.replace("1000\">", "1000\"><!-- </table:table-row> -->")));
}
