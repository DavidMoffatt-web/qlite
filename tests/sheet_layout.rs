//! Sheet layout from xlsx: column widths, row heights, hidden rows, columns and sheets,
//! tested through the document layer (where each cell's text lands in the frame).

mod support;

use qlite::documents::{self, grid::Axis, FixedMeasure, Frame, Item, OpenContext, Rect, Viewport};
use support::{raw_row, write_xlsx_raw, write_xlsx_raw_sst, RawSheet, TempDir};

/// The rect of the text item showing exactly `text`.
fn rect_of(f: &Frame, text: &str) -> Option<Rect> {
    f.items.iter().find_map(|i| match i {
        Item::Text { rect, text: t, .. } if t == text => Some(*rect),
        _ => None,
    })
}

fn open_raw(dir: &TempDir, sheets: &[RawSheet]) -> Box<dyn documents::Document> {
    let p = dir.join("layout.xlsx");
    write_xlsx_raw(&p, sheets, None);
    documents::open(&p, &OpenContext::default())
}

fn sheet(body: String) -> RawSheet<'static> {
    RawSheet { name: "S", state: "", body }
}

#[test]
fn axis_maps_offsets_and_indexes_both_ways() {
    let a = Axis::new(20, vec![(2, 40), (3, 0), (5, 10)]);
    let starts: Vec<i64> = (0..8).map(|i| a.start(i)).collect();
    assert_eq!(starts, vec![0, 20, 40, 80, 80, 100, 110, 130]);
    assert_eq!(a.index_at(0), 0);
    assert_eq!(a.index_at(39), 1);
    assert_eq!(a.index_at(79), 2);
    assert_eq!(a.index_at(80), 4, "row 3 is hidden: the offset falls in row 4");
    assert_eq!(a.index_at(105), 5);
    assert_eq!(a.index_at(110), 6);
    assert_eq!(a.index_at(1_000_110), 50_006);
    assert!(a.is_hidden(3) && !a.is_hidden(4));
    assert_eq!(Axis::uniform(20).index_at(59), 2);
}

#[test]
fn columns_take_their_widths_from_the_sheet() {
    let dir = TempDir::new("layout");
    // Width 9.140625 is Excel's 64-pixel default; 18.7109375 is 18 characters (131 px).
    let body = format!(
        r#"<cols><col min="2" max="2" width="18.7109375" customWidth="1"/></cols><sheetData>{}</sheetData>"#,
        raw_row(1, "", &["a", "b", "c"])
    );
    let mut doc = open_raw(&dir, &[sheet(body)]);
    let f = doc.view(&Viewport::new(800, 300), &FixedMeasure);
    let (a, b, c) = (rect_of(&f, "a").unwrap(), rect_of(&f, "b").unwrap(), rect_of(&f, "c").unwrap());
    assert_eq!(b.x - a.x, 64, "A is the default 64 px");
    assert_eq!(c.x - b.x, 131, "B is 18 characters wide");
    let (hb, hc) = (rect_of(&f, "B").unwrap(), rect_of(&f, "C").unwrap());
    assert_eq!(hc.x - hb.x, 131, "the header follows the column");
}

#[test]
fn hidden_columns_and_rows_are_not_shown() {
    let dir = TempDir::new("layout");
    let body = format!(
        r#"<cols><col min="2" max="3" width="0" hidden="1" customWidth="1"/></cols><sheetData>{}{}{}</sheetData>"#,
        raw_row(1, "", &["a1", "b1", "c1", "d1"]),
        raw_row(2, r#"hidden="1""#, &["a2", "b2", "c2", "d2"]),
        raw_row(3, "", &["a3", "b3", "c3", "d3"]),
    );
    let mut doc = open_raw(&dir, &[sheet(body)]);
    let f = doc.view(&Viewport::new(800, 300), &FixedMeasure);
    let t = f.texts();
    for gone in ["b1", "c1", "a2", "d2", "B", "C", "2"] {
        assert!(!t.contains(&gone), "{gone:?} is hidden: {t:?}");
    }
    for shown in ["a1", "d1", "a3", "d3", "A", "D", "1", "3"] {
        assert!(t.contains(&shown), "{shown:?} missing: {t:?}");
    }
    let (a1, d1, a3) = (rect_of(&f, "a1").unwrap(), rect_of(&f, "d1").unwrap(), rect_of(&f, "a3").unwrap());
    assert_eq!(d1.x - a1.x, 64, "D sits right after A");
    assert_eq!(a3.y - a1.y, 20, "row 3 sits right under row 1");
}

#[test]
fn rows_take_their_heights_from_the_sheet_and_text_sits_at_the_bottom() {
    let dir = TempDir::new("layout");
    let body = format!(
        "<sheetData>{}{}{}</sheetData>",
        raw_row(1, "", &["one"]),
        raw_row(2, r#"ht="45" customHeight="1""#, &["tall"]),
        raw_row(3, "", &["three"]),
    );
    let mut doc = open_raw(&dir, &[sheet(body)]);
    let f = doc.view(&Viewport::new(800, 300), &FixedMeasure);
    let (one, tall, three) = (rect_of(&f, "one").unwrap(), rect_of(&f, "tall").unwrap(), rect_of(&f, "three").unwrap());
    assert_eq!(tall.y - one.y, 60, "45 pt row: its text is at the bottom, 40 px below row 1's");
    assert_eq!(three.y - one.y, 80, "row 3 starts after the 60 px row");
}

#[test]
fn hidden_sheets_get_no_tab() {
    let dir = TempDir::new("layout");
    let mk = |name, state, text| RawSheet {
        name,
        state,
        body: format!("<sheetData>{}</sheetData>", raw_row(1, "", &[text])),
    };
    let mut doc = open_raw(&dir, &[mk("Secret", "hidden", "x"), mk("Shown", "", "y"), mk("Gone", "veryHidden", "z")]);
    assert_eq!(doc.tabs(), vec!["Shown".to_string()]);
    let t: Vec<String> =
        doc.view(&Viewport::new(800, 300), &FixedMeasure).texts().into_iter().map(String::from).collect();
    assert!(t.contains(&"y".to_string()) && !t.contains(&"x".to_string()), "opens on the first visible sheet: {t:?}");
}

/// A source with set column widths, for hit-testing.
struct Sized(Axis);

impl documents::grid::GridSource for Sized {
    fn rows(&self) -> usize {
        10
    }
    fn cols(&self) -> usize {
        10
    }
    fn cell(&mut self, _: usize, _: usize) -> Option<documents::grid::GridCell<'_>> {
        None
    }
    fn col_axis(&self) -> &Axis {
        &self.0
    }
}

#[test]
fn clicks_find_their_cell_through_custom_widths_and_hidden_columns() {
    use documents::grid::{cell_rect, hit};
    // A 64, B hidden, C 131, D 64; the gutter is 44 wide and the header 20 high.
    let src = Sized(Axis::new(64, vec![(1, 0), (2, 131)]));
    let vp = Viewport::new(800, 300);
    assert_eq!(hit(&src, &vp, 50, 25), (Some(0), Some(0)));
    assert_eq!(hit(&src, &vp, 44 + 64, 25), (Some(0), Some(2)), "B takes no room");
    assert_eq!(hit(&src, &vp, 44 + 64 + 131, 45), (Some(1), Some(3)));
    assert_eq!(hit(&src, &vp, 10, 45), (Some(1), None), "row-number gutter");
    assert_eq!(hit(&src, &vp, 60, 5), (None, Some(0)), "column letters");
    let scrolled = vp.scrolled(64, 20);
    assert_eq!(hit(&src, &scrolled, 50, 25), (Some(1), Some(2)));
    assert_eq!(cell_rect(&src, &vp, 1, 2), Rect::new(44 + 64, 40, 131, 20));
    assert_eq!(cell_rect(&src, &vp.zoomed(2.0), 0, 3), Rect::new(88 + 390, 40, 128, 40));
}

#[test]
fn a_hidden_column_takes_no_room() {
    let dir = TempDir::new("layout");
    let body = format!(
        r#"<cols><col min="2" max="2" hidden="1"/><col min="3" max="3" width="18.7109375" customWidth="1"/></cols><sheetData>{}</sheetData>"#,
        raw_row(1, "", &["a", "b", "c", "d"])
    );
    let p = dir.join("hit.xlsx");
    write_xlsx_raw(&p, &[sheet(body)], None);
    let mut doc = documents::open(&p, &OpenContext::default());
    let f = doc.view(&Viewport::new(800, 300), &FixedMeasure);
    let c = rect_of(&f, "c").unwrap();
    let d = rect_of(&f, "d").unwrap();
    assert_eq!(d.x - c.x, 131, "C is wide and B takes no room");
}

/// FixedMeasure: 12 px text is 6.6 px a character, so a 20-character string is 132 px wide.
fn spill_sheet(rows: &[&[&str]]) -> RawSheet<'static> {
    let mut body = String::from("<sheetData>");
    for (i, r) in rows.iter().enumerate() {
        body.push_str(&raw_row(i + 1, "", r));
    }
    body.push_str("</sheetData>");
    sheet(body)
}

#[test]
fn long_text_spills_into_empty_cells_to_its_right() {
    let dir = TempDir::new("layout");
    let long = "twenty characters!!!";
    let mut doc = open_raw(&dir, &[spill_sheet(&[&[long, "", "", "d"], &[long, "b"]])]);
    let f = doc.view(&Viewport::new(800, 300), &FixedMeasure);
    let rects: Vec<Rect> = f
        .items
        .iter()
        .filter_map(|i| match i {
            Item::Text { rect, text, .. } if text == long => Some(*rect),
            _ => None,
        })
        .collect();
    assert_eq!(rects.len(), 2);
    assert!(rects[0].w >= 132, "row 1 spills over B and C: {:?}", rects[0]);
    assert_eq!(rects[1].w, 64 - 8, "row 2 is stopped by B: {:?}", rects[1]);
    // The grid line between A1 and B1 is covered; the one between A2 and B2 is not.
    let covers: Vec<Rect> = f
        .items
        .iter()
        .filter_map(|i| match i {
            Item::Fill { rect, color } if *color == documents::Color::WHITE => Some(*rect),
            _ => None,
        })
        .collect();
    assert_eq!(covers, vec![Rect::new(45, 21, 191, 19)], "A1 to C1 inside its outer lines");
}

#[test]
fn numbers_too_wide_for_their_cell_show_hashes() {
    let dir = TempDir::new("layout");
    let p = dir.join("n.xlsx");
    let body = r#"<sheetData><row r="1"><c r="A1"><v>12345678901234567890</v></c><c r="B1"><v>12</v></c></row></sheetData>"#.to_string();
    write_xlsx_raw(&p, &[sheet(body)], None);
    let mut doc = documents::open(&p, &OpenContext::default());
    let f = doc.view(&Viewport::new(800, 300), &FixedMeasure);
    let t = f.texts();
    assert!(t.iter().any(|s| !s.is_empty() && s.chars().all(|c| c == '#')), "{t:?}");
    assert!(t.contains(&"12"), "{t:?}");
}

#[test]
fn text_from_a_cell_left_of_the_window_still_spills_into_it() {
    let dir = TempDir::new("layout");
    let long = "a long label that runs on for a while";
    let mut doc = open_raw(&dir, &[spill_sheet(&[&[long]])]);
    // Scrolled one column right: A is out of view, its text still shows over B and C.
    let f = doc.view(&Viewport::new(800, 300).scrolled(64, 0), &FixedMeasure);
    let r = rect_of(&f, long).expect("A1's text still drawn");
    assert!(r.x < 44 && r.right() > 44 + 64, "{r:?}");
}

/// Styles: 1 = centred horizontally and vertically, 2 = wrapped, 3 = right-aligned.
const ALIGN_STYLES: &str = r#"<cellXfs count="4"><xf numFmtId="0"/><xf numFmtId="0" applyAlignment="1"><alignment horizontal="center" vertical="center"/></xf><xf numFmtId="0" applyAlignment="1"><alignment wrapText="1" vertical="top"/></xf><xf numFmtId="0" applyAlignment="1"><alignment horizontal="right"/></xf></cellXfs>"#;

fn open_styled(dir: &TempDir, body: &str) -> Box<dyn documents::Document> {
    let p = dir.join("styled.xlsx");
    write_xlsx_raw(&p, &[sheet(body.to_string())], Some(ALIGN_STYLES));
    documents::open(&p, &OpenContext::default())
}

fn style_of(f: &Frame, text: &str) -> Option<documents::TextStyle> {
    f.items.iter().find_map(|i| match i {
        Item::Text { text: t, style, .. } if t == text => Some(*style),
        _ => None,
    })
}

#[test]
fn merged_cells_show_the_top_left_text_across_the_whole_area() {
    let dir = TempDir::new("layout");
    let body = r#"<sheetData><row r="1"><c r="A1" s="1" t="inlineStr"><is><t>Title</t></is></c><c r="B1" t="inlineStr"><is><t>hidden by merge</t></is></c></row><row r="2"><c r="A2" t="inlineStr"><is><t>a long label that would spill</t></is></c><c r="C2" t="inlineStr"><is><t>c2</t></is></c></row></sheetData><mergeCells count="2"><mergeCell ref="A1:C1"/><mergeCell ref="B2:B3"/></mergeCells>"#;
    let mut doc = open_styled(&dir, body);
    let f = doc.view(&Viewport::new(800, 300), &FixedMeasure);
    let title = rect_of(&f, "Title").expect("merged text");
    assert_eq!((title.x, title.w), (44 + 4, 3 * 64 - 8), "spans A:C");
    assert_eq!(style_of(&f, "Title").unwrap().align, documents::Align::Center);
    assert!(rect_of(&f, "hidden by merge").is_none(), "B1 is under the merge");
    let a2 = rect_of(&f, "a long label that would spill").unwrap();
    assert_eq!(a2.w, 64 - 8, "B2 is merged, so A2 cannot spill into it");
    // The grid line between A1 and B1 is hidden by the merge's cover.
    let cover = Rect::new(45, 21, 3 * 64 - 1, 19);
    assert!(f.items.iter().any(|i| matches!(i, Item::Fill { rect, .. } if *rect == cover)), "{:?}", f.items);
}

#[test]
fn merges_past_the_first_rows_are_found() {
    // Rows past what is read before the first paint push the merge list far down the file.
    let dir = TempDir::new("layout");
    let mut rows = String::new();
    for r in 1..=documents::sheet::FIRST_ROWS * 2 {
        rows.push_str(&raw_row(r, "", &["x"]));
    }
    let body = format!(r#"<sheetData>{rows}</sheetData><mergeCells count="1"><mergeCell ref="A1:B1"/></mergeCells>"#);
    let mut doc = open_styled(&dir, &body);
    let f = doc.view(&Viewport::new(800, 300), &FixedMeasure);
    let cover = Rect::new(45, 21, 2 * 64 - 1, 19);
    assert!(f.items.iter().any(|i| matches!(i, Item::Fill { rect, .. } if *rect == cover)));
}

#[test]
fn cell_alignment_and_wrapping_come_from_the_style() {
    let dir = TempDir::new("layout");
    let body = r#"<sheetData><row r="1" ht="60" customHeight="1"><c r="A1" s="2" t="inlineStr"><is><t>one two three four five six</t></is></c><c r="C1" s="3" t="inlineStr"><is><t>right</t></is></c></row></sheetData>"#;
    let mut doc = open_styled(&dir, body);
    let f = doc.view(&Viewport::new(800, 300), &FixedMeasure);
    let t = f.texts();
    assert!(t.contains(&"one two") && t.contains(&"five six"), "wrapped onto lines: {t:?}");
    assert_eq!(rect_of(&f, "one two").unwrap().y, 22, "top-aligned");
    assert_eq!(style_of(&f, "right").unwrap().align, documents::Align::Right);
}

#[test]
fn negative_numbers_turn_red_when_the_format_says_so() {
    let dir = TempDir::new("layout");
    let p = dir.join("red.xlsx");
    let styles = r##"<numFmts count="1"><numFmt numFmtId="164" formatCode="#,##0;[Red]-#,##0"/></numFmts><cellXfs count="2"><xf numFmtId="0"/><xf numFmtId="164" applyNumberFormat="1"/></cellXfs>"##;
    let body = r#"<sheetData><row r="1"><c r="A1" s="1"><v>-1234</v></c><c r="B1" s="1"><v>1234</v></c><c r="C1" s="1"><v>0</v></c></row></sheetData>"#;
    write_xlsx_raw(&p, &[sheet(body.to_string())], Some(styles));
    let mut doc = documents::open(&p, &OpenContext::default());
    let f = doc.view(&Viewport::new(800, 300), &FixedMeasure);
    assert_eq!(style_of(&f, "-1,234").unwrap().color, documents::Color::hex(0xFF0000));
    assert_eq!(style_of(&f, "1,234").unwrap().color, documents::TextStyle::default().color);
}

#[test]
fn booleans_show_true_and_false() {
    let dir = TempDir::new("layout");
    let p = dir.join("bool.xlsx");
    let body = r#"<sheetData><row r="1"><c r="A1" t="b"><v>1</v></c><c r="B1" t="b"><v>0</v></c></row></sheetData>"#;
    write_xlsx_raw(&p, &[sheet(body.to_string())], None);
    let mut doc = documents::open(&p, &OpenContext::default());
    let f = doc.view(&Viewport::new(800, 300), &FixedMeasure);
    let t = f.texts();
    assert!(t.contains(&"TRUE") && t.contains(&"FALSE"), "{t:?}");
}

#[test]
fn borders_inside_a_merged_area_are_not_drawn() {
    let dir = TempDir::new("layout");
    let p = dir.join("mb.xlsx");
    let styles = r#"<borders count="2"><border/><border><left style="thin"/><right style="thin"/><top style="thin"/><bottom style="thin"/></border></borders><cellXfs count="2"><xf numFmtId="0"/><xf numFmtId="0" borderId="1"/></cellXfs>"#;
    let body = r#"<sheetData><row r="1"><c r="A1" s="1" t="inlineStr"><is><t>m</t></is></c><c r="B1" s="1"/><c r="C1" t="inlineStr"><is><t>c</t></is></c></row></sheetData><mergeCells count="1"><mergeCell ref="A1:B1"/></mergeCells>"#;
    write_xlsx_raw(&p, &[sheet(body.to_string())], Some(styles));
    let mut doc = documents::open(&p, &OpenContext::default());
    let f = doc.view(&Viewport::new(800, 300), &FixedMeasure);
    let black: Vec<Rect> = f
        .items
        .iter()
        .filter_map(|i| match i {
            Item::Fill { rect, color } if *color == documents::Color::BLACK => Some(*rect),
            _ => None,
        })
        .collect();
    // Between A1 and B1 (x = 44 + 64) there is no vertical line.
    assert!(!black.iter().any(|r| r.x == 44 + 64 && r.w == 1), "{black:?}");
    assert!(black.iter().any(|r| r.x == 44 && r.w == 1) && black.iter().any(|r| r.x == 44 + 128 && r.w == 1), "{black:?}");
}

#[test]
fn strikethrough_indent_rotation_and_shrink_come_from_the_style() {
    let dir = TempDir::new("layout");
    let p = dir.join("misc.xlsx");
    let styles = r#"<fonts count="2"><font><sz val="11"/><name val="Calibri"/></font><font><strike/><sz val="11"/><name val="Calibri"/></font></fonts><cellXfs count="5"><xf numFmtId="0"/><xf numFmtId="0" fontId="1"/><xf numFmtId="0"><alignment indent="2"/></xf><xf numFmtId="0"><alignment textRotation="45"/></xf><xf numFmtId="0"><alignment shrinkToFit="1"/></xf></cellXfs>"#;
    let cell = |r: usize, s: usize, t: &str| format!(r#"<row r="{r}"><c r="A{r}" s="{s}" t="inlineStr"><is><t>{t}</t></is></c></row>"#);
    let body = format!(
        "<sheetData>{}{}{}{}</sheetData>",
        cell(1, 1, "struck"),
        cell(2, 2, "indented"),
        cell(3, 3, "turned"),
        cell(4, 4, "a long text shrunk to fit its cell")
    );
    write_xlsx_raw(&p, &[sheet(body)], Some(styles));
    let mut doc = documents::open(&p, &OpenContext::default());
    let f = doc.view(&Viewport::new(800, 300), &FixedMeasure);
    assert!(style_of(&f, "struck").unwrap().strike);
    assert_eq!(rect_of(&f, "indented").unwrap().x, 44 + 4 + 18, "two levels of 9 px");
    assert_eq!(style_of(&f, "turned").unwrap().angle, 45);
    let shrunk = style_of(&f, "a long text shrunk to fit its cell").unwrap();
    assert!(shrunk.size < 12, "{shrunk:?}");
    assert_eq!(rect_of(&f, "a long text shrunk to fit its cell").unwrap().w, 64 - 8, "and does not spill");
}

#[test]
fn frozen_rows_and_columns_stay_put_when_scrolling() {
    let dir = TempDir::new("layout");
    let mut rows = String::new();
    for r in 1..=60 {
        let cells: Vec<String> = (0..20).map(|c| format!("r{r}c{c}")).collect();
        let cells: Vec<&str> = cells.iter().map(|s| s.as_str()).collect();
        rows.push_str(&raw_row(r, "", &cells));
    }
    let body = format!(r#"<sheetViews><sheetView workbookViewId="0"><pane xSplit="1" ySplit="2" topLeftCell="B3" activePane="bottomRight" state="frozen"/></sheetView></sheetViews><sheetData>{rows}</sheetData>"#);
    let mut doc = open_styled(&dir, &body);
    let still = doc.view(&Viewport::new(800, 300), &FixedMeasure);
    let mut vp = Viewport::new(800, 300);
    (vp.scroll_x, vp.scroll_y) = (5 * 64, 20 * 20);
    let f = doc.view(&vp, &FixedMeasure);
    // The corner and the frozen row and column do not move.
    assert_eq!(rect_of(&f, "r1c0"), rect_of(&still, "r1c0"));
    assert_eq!(rect_of(&f, "r2c0"), rect_of(&still, "r2c0"));
    assert_eq!(rect_of(&f, "r1c6").map(|r| r.y), rect_of(&still, "r1c0").map(|r| r.y), "top row scrolls only sideways");
    assert_eq!(rect_of(&f, "r23c0").map(|r| r.x), rect_of(&still, "r1c0").map(|r| r.x), "left column scrolls only up and down");
    // Scrolled-under cells are gone, and the first scrolling cell sits just past the frozen ones.
    assert!(rect_of(&f, "r3c1").is_none() && rect_of(&f, "r1c1").is_none(), "{:?}", f.texts());
    let first = rect_of(&f, "r23c6").expect("first scrolling cell");
    let corner = rect_of(&still, "r2c0").unwrap();
    assert_eq!(rect_of(&still, "r3c1").map(|r| (r.x, r.y)), Some((first.x, first.y)), "corner {corner:?}");
}

struct Frozen(Axis);

impl documents::grid::GridSource for Frozen {
    fn rows(&self) -> usize {
        100
    }
    fn cols(&self) -> usize {
        100
    }
    fn cell(&mut self, _: usize, _: usize) -> Option<documents::grid::GridCell<'_>> {
        None
    }
    fn col_axis(&self) -> &Axis {
        &self.0
    }
    fn frozen(&self) -> (usize, usize) {
        (2, 1)
    }
}

#[test]
fn clicks_find_frozen_cells_and_the_scrolled_ones_past_them() {
    use documents::grid::{cell_rect, hit};
    // Default 64 x 20 cells, gutter 44 wide, header 20 high; rows 1-2 and column A frozen.
    let src = Frozen(Axis::new(64, vec![]));
    let vp = Viewport::new(800, 300).scrolled(5 * 64, 20 * 20);
    assert_eq!(hit(&src, &vp, 50, 25), (Some(0), Some(0)), "corner");
    assert_eq!(hit(&src, &vp, 50, 65), (Some(22), Some(0)), "frozen column, scrolled row");
    assert_eq!(hit(&src, &vp, 44 + 70, 45), (Some(1), Some(6)), "frozen row, scrolled column");
    assert_eq!(hit(&src, &vp, 44 + 70, 65), (Some(22), Some(6)));
    assert_eq!(cell_rect(&src, &vp, 0, 0), Rect::new(44, 20, 64, 20));
    assert_eq!(cell_rect(&src, &vp, 22, 6), Rect::new(44 + 64, 60, 64, 20));
}

#[test]
fn a_selection_in_a_frozen_column_shows_where_the_cell_is_drawn() {
    use documents::grid::{cell_rect, view, Selection};
    let mut src = Frozen(Axis::new(64, vec![]));
    let vp = Viewport::new(800, 300).scrolled(5 * 64, 20 * 20);
    let mut sel = Selection::default();
    sel.press(Some(22), Some(0), false);
    let f = view(&mut src, &Viewport { cells: Some(sel), ..vp }, &FixedMeasure, &documents::theme::Palette::LIGHT);
    let r = cell_rect(&src, &vp, 22, 0);
    let shade = Rect::new(r.x + 1, r.y + 1, r.w - 1, r.h - 1);
    assert!(f.items.iter().any(|i| matches!(i, Item::Fill { rect, .. } if *rect == shade)), "{:?}", f.items);
}

#[test]
fn text_that_mixes_fonts_draws_each_run_in_its_own() {
    let dir = TempDir::new("layout");
    let p = dir.join("rich.xlsx");
    // String 0 is plain; string 1 is "plain " then bold red "bold" then italic " end" with a phonetic run to skip.
    let sst = r#"<si><t>just text</t></si><si><r><t xml:space="preserve">plain </t></r><r><rPr><b/><sz val="11"/><color rgb="FFFF0000"/><rFont val="Calibri"/></rPr><t>bold</t></r><r><rPr><i/><sz val="22"/></rPr><t xml:space="preserve"> end</t></r><rPh sb="0" eb="1"><t>ignored</t></rPh></si>"#;
    let body = r#"<sheetData><row r="1"><c r="A1" t="s"><v>0</v></c></row><row r="2" ht="40" customHeight="1"><c r="A2" t="s"><v>1</v></c></row></sheetData>"#;
    write_xlsx_raw_sst(&p, &[sheet(body.to_string())], None, Some(sst));
    let mut doc = documents::open(&p, &OpenContext::default());
    let f = doc.view(&Viewport::new(800, 300), &FixedMeasure);
    assert!(f.texts().contains(&"just text"));
    let (a, b, c) = (rect_of(&f, "plain ").expect("first run"), rect_of(&f, "bold").expect("bold run"), rect_of(&f, " end").expect("last run"));
    assert!(a.x < b.x && b.x < c.x, "side by side: {a:?} {b:?} {c:?}");
    let bold = style_of(&f, "bold").unwrap();
    assert!(bold.bold && bold.color == documents::Color::hex(0xFF0000));
    let end = style_of(&f, " end").unwrap();
    assert!(end.italic && !end.bold && end.size > bold.size, "{end:?}");
    assert!(!style_of(&f, "plain ").unwrap().bold);
    assert!(c.y < b.y, "the bigger run stands taller on the same bottom line");
}

#[test]
fn colour_scales_and_data_bars_follow_the_values() {
    let dir = TempDir::new("layout");
    let mut rows = String::new();
    for r in 1..=3 {
        let v = (r - 1) * 50; // 0, 50, 100
        rows.push_str(&format!(r#"<row r="{r}"><c r="A{r}"><v>{v}</v></c><c r="B{r}"><v>{v}</v></c><c r="E{r}" t="inlineStr"><is><t>e</t></is></c></row>"#));
    }
    let body = format!(
        r#"<sheetData>{rows}</sheetData><mergeCells count="1"><mergeCell ref="D1:E1"/></mergeCells><conditionalFormatting sqref="A1:A3"><cfRule type="colorScale" priority="1"><colorScale><cfvo type="min"/><cfvo type="max"/><color rgb="FFFFFFFF"/><color rgb="FFFF0000"/></colorScale></cfRule></conditionalFormatting><conditionalFormatting sqref="B1:B3"><cfRule type="dataBar" priority="2"><dataBar><cfvo type="min"/><cfvo type="max"/><color rgb="FF638EC6"/></dataBar></cfRule></conditionalFormatting><pageMargins left="0.7" right="0.7" top="0.75" bottom="0.75" header="0.3" footer="0.3"/>"#
    );
    let mut doc = open_styled(&dir, &body);
    let f = doc.view(&Viewport::new(800, 300), &FixedMeasure);
    let fill_at = |x: i32, y: i32, color: documents::Color| {
        f.items.iter().filter_map(|i| match i {
            Item::Fill { rect, color: c } if *c == color && rect.x <= x && x < rect.right() && rect.y <= y && y < rect.bottom() => Some(*rect),
            _ => None,
        }).next_back()
    };
    // Column A is 44..108 and rows are 20 high from y = 20.
    assert!(fill_at(50, 25, documents::Color::WHITE).is_some(), "lowest value gets the first colour");
    assert!(fill_at(50, 65, documents::Color::hex(0xFF0000)).is_some(), "highest gets the last");
    assert!(fill_at(50, 45, documents::Color::hex(0xFF8080)).is_some(), "middle is half way: {:?}", f.items);
    let bar = documents::Color::hex(0x638EC6);
    let (low, high) = (fill_at(110, 25, bar).expect("short bar"), fill_at(110, 65, bar).expect("long bar"));
    assert!(low.w < high.w && low.w > 0, "{low:?} {high:?}");
    // The merge before the conditional formats is still found.
    assert!(f.items.iter().any(|i| matches!(i, Item::Fill { rect, .. } if *rect == Rect::new(44 + 3 * 64 + 1, 21, 2 * 64 - 1, 19))));
}

/// Widths that do not shrink in step with the font, as hinted fonts do.
struct Hinted;

impl documents::Measure for Hinted {
    fn text_width(&self, text: &str, style: &documents::TextStyle) -> i32 {
        text.chars().count() as i32 * (style.size / 2 + 2)
    }
    fn line_height(&self, style: &documents::TextStyle) -> i32 {
        style.size + 2
    }
}

#[test]
fn shrink_to_fit_keeps_shrinking_until_the_text_fits() {
    use documents::Measure;
    let dir = TempDir::new("layout");
    let p = dir.join("shrink.xlsx");
    let styles = r#"<cellXfs count="2"><xf numFmtId="0"/><xf numFmtId="0"><alignment shrinkToFit="1"/></xf></cellXfs>"#;
    let body = r#"<cols><col min="1" max="1" width="24.7109375" customWidth="1"/></cols><sheetData><row r="1"><c r="A1" s="1" t="inlineStr"><is><t>Shrink to fit text that is quite long</t></is></c></row></sheetData>"#;
    write_xlsx_raw(&p, &[sheet(body.to_string())], Some(styles));
    let mut doc = documents::open(&p, &OpenContext::default());
    let f = doc.view(&Viewport::new(800, 300), &Hinted);
    let (r, st) = f.items.iter().find_map(|i| match i {
        Item::Text { rect, text, style } if text.starts_with("Shrink") => Some((*rect, *style)),
        _ => None,
    }).expect("shrunk text");
    assert!(Hinted.text_width("Shrink to fit text that is quite long", &st) <= r.w, "{st:?} in {r:?}");
}
