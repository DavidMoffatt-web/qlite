//! Dates follow the user's short date and date separator, as Excel takes them from Windows.
//! A test binary of its own: the setting is process-wide.

mod support;

use qlite::documents::{self, FixedMeasure, OpenContext, Viewport};
use support::{write_xlsx_raw, RawSheet, TempDir};

#[test]
fn built_in_dates_and_slashes_follow_the_users_short_date() {
    documents::sheet::set_date_locale("yyyy-MM-dd");
    let dir = TempDir::new("locale");
    let p = dir.join("dates.xlsx");
    let styles = r#"<numFmts count="1"><numFmt numFmtId="164" formatCode="yyyy/mm/dd\ hh:mm"/></numFmts><cellXfs count="3"><xf numFmtId="0"/><xf numFmtId="14" applyNumberFormat="1"/><xf numFmtId="164" applyNumberFormat="1"/></cellXfs>"#;
    let body = r#"<cols><col min="1" max="2" width="30" customWidth="1"/></cols><sheetData><row r="1"><c r="A1" s="1"><v>46356</v></c><c r="B1" s="2"><v>46356.5</v></c></row></sheetData>"#;
    write_xlsx_raw(&p, &[RawSheet { name: "S", state: "", body: body.to_string() }], Some(styles));
    let mut doc = documents::open(&p, &OpenContext::default());
    let f = doc.view(&Viewport::new(800, 300), &FixedMeasure);
    let t = f.texts();
    assert!(t.contains(&"2026-11-30") && t.contains(&"2026-11-30 12:00"), "{t:?}");
}
