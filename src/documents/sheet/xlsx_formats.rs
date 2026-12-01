//! What calamine does not expose about an xlsx/xlsm sheet, read straight from the package:
//! each cell's style (styles.xml: number format and alignment), the workbook's date system,
//! the sheet's column widths and row heights (hidden ones as 0) and its merged cells.
//! Only the capped top-left part of the sheet is scanned, streaming.

use std::{
    collections::HashMap,
    io::{BufReader, Read},
    path::Path,
    rc::Rc,
};

use quick_xml::{events::Event, Reader};

use super::super::grid::{Axis, CellFont, CellStyle, Edge, Merge, Run, VAlign};
use super::super::{Align, Color, Family};
use super::super::ooxml::Package;
use super::numfmt::{builtin_local, NumFmt};

/// What a cell style (a `cellXfs` entry) says about how its cells show.
#[derive(Clone, Debug, Default)]
pub struct Xf {
    /// `None` for General.
    pub fmt: Option<Rc<NumFmt>>,
    /// `None` for General: text left, numbers right.
    pub halign: Option<Align>,
    pub valign: VAlign,
    pub wrap: bool,
    pub shrink: bool,
    pub indent: u8,
    /// Degrees counter-clockwise.
    pub angle: i8,
    /// Fill, font and borders; `None` when they are all the workbook's defaults.
    pub look: Option<CellStyle>,
}

/// One sheet's cell styles, layout and merged cells.
pub struct SheetFormats {
    pub date1904: bool,
    /// Every cell style in the workbook, by index.
    pub xfs: Vec<Xf>,
    /// Each cell's style index, by 0-based row then column (missing = 0, the default style).
    pub cell_xf: Vec<Vec<u16>>,
    /// Column widths and row heights in 96-dpi pixels.
    pub cols: Axis,
    pub rows: Axis,
    /// Merged areas inside the cap, clipped to it. `None` if the end of the sheet, where
    /// Excel keeps them, was further than the reader was allowed to go.
    pub merges: Option<Vec<Merge>>,
    /// Rows and columns frozen at the top and left by the sheet's first view.
    pub frozen: (u32, u32),
    /// Cells inside the cap whose shared string mixes fonts, with its runs.
    pub rich: HashMap<(u32, u32), Box<[Run]>>,
    /// Colour scales and data bars, in the order the sheet lists them.
    pub cond: Vec<CondFormat>,
}

/// A colour scale or data bar over some ranges of cells.
#[derive(Clone, Debug, PartialEq)]
pub struct CondFormat {
    pub ranges: Vec<Merge>,
    pub kind: CondKind,
}

#[derive(Clone, Debug, PartialEq)]
pub enum CondKind {
    /// Two or three stops, low to high.
    Scale(Vec<(Cfvo, Color)>),
    Bar { min: Cfvo, max: Cfvo, color: Color },
}

/// Where a colour-scale stop or data-bar end sits among the range's values.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cfvo {
    Min,
    Max,
    Num(f64),
    Percent(f64),
    Percentile(f64),
}

impl SheetFormats {
    /// The style of cell (`row`, `col`), unless it is the default one.
    pub fn xf(&self, row: u32, col: u32) -> Option<&Xf> {
        let i = *self.cell_xf.get(row as usize)?.get(col as usize)?;
        (i != 0).then(|| self.xfs.get(i as usize)).flatten()
    }
}

/// Excel's default column (8.43 characters of Calibri 11) and row (15 pt), in pixels.
pub const DEFAULT_COL_PX: i32 = 64;
pub const DEFAULT_ROW_PX: i32 = 20;

/// Width of a digit in the default font (Calibri 11 at 96 dpi), which column widths count in.
const DIGIT_PX: f64 = 7.0;

/// A `<col width>` (characters, padding included) in pixels, as Excel converts it.
fn col_px(width: f64) -> i32 {
    (((256.0 * width + (128.0 / DIGIT_PX).trunc()) / 256.0) * DIGIT_PX).trunc() as i32
}

/// Points to 96-dpi pixels.
fn pt_px(pt: f64) -> i32 {
    (pt * 96.0 / 72.0).round() as i32
}

/// Reads the styles of sheet `name`, limited to the first `max_rows` by `max_cols` cells.
/// Merged cells are listed after all the rows, so finding them means reading on past the
/// cap: at most `merge_budget` more bytes of sheet XML (`u64::MAX` for no limit).
/// `None` if the package cannot be read this way; the caller then shows General formatting.
pub fn read(path: &Path, name: &str, max_rows: usize, max_cols: usize, merge_budget: u64) -> Option<SheetFormats> {
    let mut pkg = Package::open(path).ok()?;
    let (sheet_path, date1904) = sheet_part(&mut pkg, name)?;
    let theme = theme(&mut pkg);
    let (xfs, default_pt) = styles(&mut pkg, &theme);
    let strings = rich_strings(&mut pkg, &theme, default_pt, merge_budget);
    let caps = (max_rows as u32, max_cols as u32);
    let scan = scan_sheet(&mut pkg, &sheet_path, xfs.len() > 1, caps, merge_budget, &strings, &theme)?;
    let rich = scan.rich.iter().filter_map(|&(at, i)| Some((at, strings.get(&i)?.clone().into_boxed_slice()))).collect();
    Some(SheetFormats {
        date1904,
        xfs,
        cell_xf: scan.cell_xf,
        cols: scan.cols,
        rows: scan.rows,
        merges: scan.merges,
        frozen: scan.frozen,
        rich,
        cond: scan.cond,
    })
}

fn reader<R: Read>(part: R) -> Reader<BufReader<R>> {
    let mut r = Reader::from_reader(BufReader::new(part));
    r.config_mut().trim_text(false);
    r
}

fn attr(e: &quick_xml::events::BytesStart, key: &[u8]) -> Option<String> {
    e.attributes()
        .flatten()
        .find(|a| a.key.local_name().as_ref().as_bytes() == key)
        .and_then(|a| Some(a.normalized_value(quick_xml::XmlVersion::Implicit1_0).ok()?.into_owned()))
}

/// The worksheet part for sheet `name` and whether the workbook uses the 1904 date system.
fn sheet_part(pkg: &mut Package, name: &str) -> Option<(String, bool)> {
    const WORKBOOK: &str = "xl/workbook.xml";
    let wb = pkg.xml(WORKBOOK)?;
    let date1904 = wb.child("workbookPr").and_then(|p| p.attr("date1904")).is_some_and(|v| v == "1" || v == "true");
    let sheet = wb.all("sheet").into_iter().find(|s| s.attr("name") == Some(name))?;
    // `sheet` has both `sheetId` and `r:id`; the tree keeps the latter as "id".
    let rid = sheet.attr("id")?;
    let rel = pkg.rels(WORKBOOK).remove(rid)?;
    Some((rel.target, date1904))
}

/// The theme's colours in the order cell styles number them (`theme="4"` is accent 1).
fn theme(pkg: &mut Package) -> Vec<Color> {
    let Some(root) = pkg.xml("xl/theme/theme1.xml") else { return Vec::new() };
    let Some(scheme) = root.find("clrScheme") else { return Vec::new() };
    let get = |name: &str| {
        let c = scheme.child(name)?;
        c.elems().find_map(|v| match v.name.as_str() {
            "srgbClr" => hex(v.attr("val")?),
            "sysClr" => hex(v.attr("lastClr")?),
            _ => None,
        })
    };
    ["lt1", "dk1", "lt2", "dk2", "accent1", "accent2", "accent3", "accent4", "accent5", "accent6", "hlink", "folHlink"]
        .iter()
        .map(|n| get(n).unwrap_or(Color::BLACK))
        .collect()
}

fn hex(v: &str) -> Option<Color> {
    let v = v.get(v.len().checked_sub(6)?..)?; // ARGB or RGB
    u32::from_str_radix(v, 16).ok().map(Color::hex)
}

/// Excel's legacy palette, for `indexed` colours.
const INDEXED: [u32; 64] = [
    0x000000, 0xFFFFFF, 0xFF0000, 0x00FF00, 0x0000FF, 0xFFFF00, 0xFF00FF, 0x00FFFF, 0x000000, 0xFFFFFF, 0xFF0000,
    0x00FF00, 0x0000FF, 0xFFFF00, 0xFF00FF, 0x00FFFF, 0x800000, 0x008000, 0x000080, 0x808000, 0x800080, 0x008080,
    0xC0C0C0, 0x808080, 0x9999FF, 0x993366, 0xFFFFCC, 0xCCFFFF, 0x660066, 0xFF8080, 0x0066CC, 0xCCCCFF, 0x000080,
    0xFF00FF, 0xFFFF00, 0x00FFFF, 0x800080, 0x800000, 0x008080, 0x0000FF, 0x00CCFF, 0xCCFFFF, 0xCCFFCC, 0xFFFF99,
    0x99CCFF, 0xFF99CC, 0xCC99FF, 0xFFCC99, 0x3366FF, 0x33CCCC, 0x99CC00, 0xFFCC00, 0xFF9900, 0xFF6600, 0x666699,
    0x969696, 0x003366, 0x339966, 0x003300, 0x333300, 0x993300, 0x993366, 0x333399, 0x333333,
];

/// A `<color>`/`<fgColor>` element's colour: `rgb`, `theme` (with `tint`) or `indexed`.
/// `None` for automatic.
fn color(e: &quick_xml::events::BytesStart, theme: &[Color]) -> Option<Color> {
    if attr(e, b"auto").is_some_and(|v| v == "1" || v == "true") {
        return None;
    }
    let base = if let Some(v) = attr(e, b"rgb") {
        hex(&v)?
    } else if let Some(t) = attr(e, b"theme").and_then(|v| v.parse::<usize>().ok()) {
        *theme.get(t)?
    } else {
        Color::hex(*INDEXED.get(attr(e, b"indexed")?.parse::<usize>().ok()?)?)
    };
    let tint = attr(e, b"tint").and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
    Some(if tint == 0.0 { base } else { tinted(base, tint) })
}

/// Excel's tint: lightness moved towards black (negative) or white (positive) in HSL.
fn tinted(c: Color, tint: f64) -> Color {
    let (r, g, b) = (c.r as f64 / 255.0, c.g as f64 / 255.0, c.b as f64 / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let l = (max + min) / 2.0;
    let d = max - min;
    let s = if d == 0.0 { 0.0 } else { d / (1.0 - (2.0 * l - 1.0).abs()) };
    let hue = if d == 0.0 {
        0.0
    } else if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    let l = if tint < 0.0 { l * (1.0 + tint) } else { l * (1.0 - tint) + tint };
    let c2 = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c2 * (1.0 - (hue.rem_euclid(2.0) - 1.0).abs());
    let (r1, g1, b1) = match hue as i32 {
        0 => (c2, x, 0.0),
        1 => (x, c2, 0.0),
        2 => (0.0, c2, x),
        3 => (0.0, x, c2),
        4 => (x, 0.0, c2),
        _ => (c2, 0.0, x),
    };
    let m = l - c2 / 2.0;
    let to = |v: f64| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    Color { r: to(r1), g: to(g1), b: to(b1) }
}

/// A font as styles.xml gives it, before sizing against the default font.
#[derive(Clone, Default)]
struct RawFont {
    pt: f64,
    family: Family,
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    color: Option<Color>,
}

/// Grid font size in pixels for the workbook's default font; others scale from it.
const GRID_FONT_PX: f64 = 12.0;

fn family(name: &str) -> Family {
    let n = name.to_ascii_lowercase();
    if ["courier", "consolas", "mono", "lucida console"].iter().any(|k| n.contains(k)) {
        Family::Mono
    } else if ["times", "cambria", "georgia", "garamond", "serif", "book antiqua"].iter().any(|k| n.contains(k)) {
        Family::Serif
    } else {
        Family::Sans
    }
}

fn edge_of(style: &str, color: Option<Color>) -> Option<Edge> {
    let (width, double) = match style {
        "none" | "" => return None,
        "medium" | "mediumDashed" | "mediumDashDot" | "mediumDashDotDot" | "slantDashDot" => (2, false),
        "thick" => (3, false),
        "double" => (1, true),
        _ => (1, false), // thin, hair, dotted, dashed...: drawn solid
    };
    Some(Edge { color: color.unwrap_or(Color::BLACK), width, double })
}

/// Every cell style (cellXfs entry): its number format, alignment, font, fill and borders.
/// Also the workbook's default font size in points, which other sizes scale from.
fn styles(pkg: &mut Package, theme: &[Color]) -> (Vec<Xf>, f64) {
    let Some(part) = pkg.stream("xl/styles.xml") else { return (Vec::new(), 11.0) };
    let mut r = reader(part);
    let mut custom: HashMap<u32, String> = HashMap::new();
    let mut fonts: Vec<RawFont> = Vec::new();
    let mut fills: Vec<Option<Color>> = Vec::new();
    let mut edges: Vec<[Option<Edge>; 4]> = Vec::new();
    // Each xf's number format, font, fill and border ids, and its alignment.
    let mut xfs: Vec<([u32; 4], Xf)> = Vec::new();
    #[derive(PartialEq)]
    enum In {
        None,
        Fonts,
        Fills,
        Borders,
        Xfs,
    }
    let mut at = In::None;
    // Inside a fill: whether it is solid. Inside a border: which side, and its line style.
    let mut solid = false;
    let mut side: Option<(usize, String)> = None;
    let mut buf = Vec::new();
    let flag = |e: &quick_xml::events::BytesStart| attr(e, b"val").is_none_or(|v| v != "0" && v != "false" && v != "none");
    loop {
        let ev = r.read_event_into(&mut buf);
        let (e, empty) = match &ev {
            Ok(Event::Start(e)) => (e, false),
            Ok(Event::Empty(e)) => (e, true),
            Ok(Event::End(e)) => {
                match e.local_name().as_ref().as_bytes() {
                    b"fonts" | b"fills" | b"borders" => at = In::None,
                    b"cellXfs" => break,
                    b"left" | b"right" | b"top" | b"bottom" => {
                        if let (Some((i, st)), Some(b)) = (side.take(), edges.last_mut()) {
                            b[i] = b[i].or(edge_of(&st, None));
                        }
                    }
                    _ => {}
                }
                buf.clear();
                continue;
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {
                buf.clear();
                continue;
            }
        };
        match (e.local_name().as_ref().as_bytes(), &at) {
            (b"numFmt", _) => {
                if let (Some(id), Some(code)) = (attr(e, b"numFmtId"), attr(e, b"formatCode")) {
                    if let Ok(id) = id.parse() {
                        custom.insert(id, code);
                    }
                }
            }
            (b"fonts", _) => at = In::Fonts,
            (b"fills", _) => at = In::Fills,
            (b"borders", _) => at = In::Borders,
            (b"cellXfs", _) => at = In::Xfs,
            (b"font", In::Fonts) => fonts.push(RawFont { pt: 11.0, ..RawFont::default() }),
            (b"b", In::Fonts) => fonts.last_mut().into_iter().for_each(|f| f.bold = flag(e)),
            (b"i", In::Fonts) => fonts.last_mut().into_iter().for_each(|f| f.italic = flag(e)),
            (b"u", In::Fonts) => fonts.last_mut().into_iter().for_each(|f| f.underline = flag(e)),
            (b"strike", In::Fonts) => fonts.last_mut().into_iter().for_each(|f| f.strike = flag(e)),
            (b"sz", In::Fonts) => {
                if let (Some(f), Some(v)) = (fonts.last_mut(), attr(e, b"val").and_then(|v| v.parse().ok())) {
                    f.pt = v;
                }
            }
            (b"name", In::Fonts) => {
                if let (Some(f), Some(v)) = (fonts.last_mut(), attr(e, b"val")) {
                    f.family = family(&v);
                }
            }
            (b"color", In::Fonts) => {
                if let Some(f) = fonts.last_mut() {
                    f.color = color(e, theme);
                }
            }
            (b"fill", In::Fills) => fills.push(None),
            (b"patternFill", In::Fills) => solid = attr(e, b"patternType").as_deref() == Some("solid"),
            (b"fgColor", In::Fills) if solid => {
                if let Some(f) = fills.last_mut() {
                    *f = color(e, theme);
                }
            }
            (b"border", In::Borders) => edges.push([None; 4]),
            (n @ (b"left" | b"right" | b"top" | b"bottom" | b"start" | b"end"), In::Borders) => {
                let i = match n {
                    b"left" | b"start" => 0,
                    b"right" | b"end" => 1,
                    b"top" => 2,
                    _ => 3,
                };
                let st = attr(e, b"style").unwrap_or_default();
                if empty {
                    if let Some(b) = edges.last_mut() {
                        b[i] = edge_of(&st, None);
                    }
                } else {
                    side = Some((i, st));
                }
            }
            (b"color", In::Borders) => {
                if let (Some((i, st)), Some(b)) = (&side, edges.last_mut()) {
                    b[*i] = edge_of(st, color(e, theme));
                }
            }
            (b"xf", In::Xfs) => {
                let id = |k: &[u8]| attr(e, k).and_then(|v| v.parse().ok()).unwrap_or(0);
                xfs.push(([id(b"numFmtId"), id(b"fontId"), id(b"fillId"), id(b"borderId")], Xf::default()));
            }
            (b"alignment", In::Xfs) => {
                if let Some((_, xf)) = xfs.last_mut() {
                    xf.halign = attr(e, b"horizontal").as_deref().and_then(|h| match h {
                        "left" | "justify" | "fill" => Some(Align::Left),
                        "center" | "centerContinuous" | "distributed" => Some(Align::Center),
                        "right" => Some(Align::Right),
                        _ => None,
                    });
                    xf.valign = match attr(e, b"vertical").as_deref() {
                        Some("top") => VAlign::Top,
                        Some("center") | Some("justify") | Some("distributed") => VAlign::Center,
                        _ => VAlign::Bottom,
                    };
                    xf.wrap = attr(e, b"wrapText").is_some_and(|v| v == "1" || v == "true");
                    xf.shrink = attr(e, b"shrinkToFit").is_some_and(|v| v == "1" || v == "true");
                    xf.indent = attr(e, b"indent").and_then(|v| v.parse::<u8>().ok()).unwrap_or(0).min(15);
                    // 0..=90 counter-clockwise, 91..=180 clockwise, 255 stacked (drawn upright).
                    xf.angle = match attr(e, b"textRotation").and_then(|v| v.parse::<i32>().ok()).unwrap_or(0) {
                        a @ 0..=90 => a as i8,
                        a @ 91..=180 => (90 - a) as i8,
                        _ => 0,
                    };
                }
            }
            _ => {}
        }
        buf.clear();
    }
    let default_font = fonts.first().cloned().unwrap_or(RawFont { pt: 11.0, ..RawFont::default() });
    let font_of = |i: u32| -> Option<CellFont> {
        let f = cell_font(fonts.get(i as usize)?, default_font.pt);
        let plain = f.size == GRID_FONT_PX as i32
            && f.family == Family::Sans
            && !f.bold
            && !f.italic
            && !f.underline
            && !f.strike
            && f.color.is_none();
        (!plain).then_some(f)
    };
    // Parse each distinct code once; many styles share one.
    let mut parsed: HashMap<u32, Option<Rc<NumFmt>>> = HashMap::new();
    let xfs = xfs
        .into_iter()
        .map(|([num, font, fill, border], xf)| {
            let fmt = parsed
                .entry(num)
                .or_insert_with(|| {
                    let code = custom.get(&num).cloned().or_else(|| builtin_local(num))?;
                    if code.eq_ignore_ascii_case("general") || code == "@" {
                        return None;
                    }
                    Some(Rc::new(NumFmt::parse(&code)))
                })
                .clone();
            let look = CellStyle {
                fill: fills.get(fill as usize).copied().flatten(),
                font: font_of(font),
                borders: edges.get(border as usize).copied().unwrap_or_default(),
            };
            let look = (look != CellStyle::default()).then_some(look);
            Xf { fmt, look, ..xf }
        })
        .collect();
    (xfs, default_font.pt)
}

/// `f` as the grid draws it, its size scaled from the default font's `default_pt`.
fn cell_font(f: &RawFont, default_pt: f64) -> CellFont {
    CellFont {
        size: ((GRID_FONT_PX * f.pt / default_pt.max(1.0)).round() as i32).max(1),
        family: f.family,
        bold: f.bold,
        italic: f.italic,
        underline: f.underline,
        strike: f.strike,
        color: f.color.filter(|&c| c != Color::BLACK),
    }
}

/// The shared strings that mix fonts, by index, as runs. Plain strings are left out, so a
/// workbook without rich text costs one pass over the part and nothing kept. Reads at most
/// `budget` bytes of the part (`u64::MAX` for all of it).
fn rich_strings(pkg: &mut Package, theme: &[Color], default_pt: f64, budget: u64) -> HashMap<u32, Vec<Run>> {
    let mut out = HashMap::new();
    let Some(part) = pkg.stream("xl/sharedStrings.xml") else { return out };
    let mut r = reader(part);
    let mut buf = Vec::new();
    let flag = |e: &quick_xml::events::BytesStart| attr(e, b"val").is_none_or(|v| v != "0" && v != "false" && v != "none");
    let (mut index, mut len) = (0u32, 0usize);
    let mut runs: Vec<Run> = Vec::new();
    let mut font: Option<RawFont> = None;
    // Inside a run's <t>, and inside phonetic text, which is not shown.
    let (mut in_run, mut in_t, mut in_rph) = (false, false, false);
    // The current <t>'s text, and whether it keeps its leading and trailing spaces.
    let (mut text, mut preserve) = (String::new(), false);
    let mut rich = false;
    loop {
        if r.buffer_position() > budget {
            break;
        }
        match r.read_event_into(&mut buf) {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => match e.local_name().as_ref().as_bytes() {
                b"si" => {
                    (len, rich) = (0, false);
                    runs.clear();
                }
                b"r" if !in_rph => {
                    in_run = true;
                    font = None;
                }
                b"rPh" => in_rph = true,
                b"t" => {
                    in_t = !in_rph;
                    preserve = attr(&e, b"space").as_deref() == Some("preserve");
                    text.clear();
                }
                b"rPr" if in_run => {
                    rich = true;
                    font = Some(RawFont { pt: default_pt, ..RawFont::default() });
                }
                n if in_run && font.is_some() => {
                    let f = font.as_mut().unwrap();
                    match n {
                        b"b" => f.bold = flag(&e),
                        b"i" => f.italic = flag(&e),
                        b"u" => f.underline = flag(&e),
                        b"strike" => f.strike = flag(&e),
                        b"sz" => f.pt = attr(&e, b"val").and_then(|v| v.parse().ok()).unwrap_or(f.pt),
                        b"rFont" => f.family = attr(&e, b"val").map_or(f.family, |v| family(&v)),
                        b"color" => f.color = color(&e, theme),
                        _ => {}
                    }
                }
                _ => {}
            },
            // Each <t> as calamine builds it: XML 1.0 line ends, entities resolved, and the ends
            // trimmed unless xml:space="preserve". Run ends are offsets into that string.
            Ok(Event::Text(t)) if in_t => text.push_str(&t.xml10_content()),
            Ok(Event::CData(t)) if in_t => text.push_str(&t.xml10_content()),
            Ok(Event::GeneralRef(r)) if in_t => text.push_str(&crate::documents::ooxml::entity(&r).unwrap_or_default()),
            Ok(Event::End(e)) => match e.local_name().as_ref().as_bytes() {
                b"t" => {
                    if in_t {
                        len += if preserve { text.len() } else { text.trim_matches([' ', '\t', '\r', '\n']).len() };
                    }
                    in_t = false;
                }
                b"rPh" => in_rph = false,
                b"r" if in_run => {
                    in_run = false;
                    let f = font.take().map(|f| cell_font(&f, default_pt));
                    runs.push(Run { end: len as u32, font: f });
                }
                b"si" => {
                    if rich && runs.last().is_some_and(|r| r.end as usize == len) {
                        out.insert(index, std::mem::take(&mut runs));
                    }
                    index += 1;
                }
                _ => {}
            },
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    out
}

/// "AB12" -> (11, 27), 0-based.
fn cell_ref(r: &str) -> Option<(u32, u32)> {
    let split = r.find(|c: char| c.is_ascii_digit())?;
    let (letters, digits) = r.split_at(split);
    let mut col = 0u32;
    for b in letters.bytes() {
        col = col * 26 + u32::from(b.to_ascii_uppercase().checked_sub(b'A')?) + 1;
    }
    Some((digits.parse::<u32>().ok()?.checked_sub(1)?, col.checked_sub(1)?))
}

struct Scan {
    cell_xf: Vec<Vec<u16>>,
    cols: Axis,
    rows: Axis,
    merges: Option<Vec<Merge>>,
    frozen: (u32, u32),
    /// Cells holding a rich shared string, and its index.
    rich: Vec<((u32, u32), u32)>,
    cond: Vec<CondFormat>,
}

/// Reads the sheet's column widths, row heights and merged cells and, if `styled`, each
/// cell's style index.
fn scan_sheet(pkg: &mut Package, part: &str, styled: bool, (max_rows, max_cols): (u32, u32), merge_budget: u64, strings: &HashMap<u32, Vec<Run>>, theme: &[Color]) -> Option<Scan> {
    let mut r = reader(pkg.stream(part)?);
    let mut buf = Vec::new();
    let (mut row, mut col) = (0u32, 0u32);
    let (mut default_col, mut default_row) = (DEFAULT_COL_PX, DEFAULT_ROW_PX);
    let (mut col_sizes, mut row_sizes) = (Vec::new(), Vec::new());
    let mut cell_xf: Vec<Vec<u16>> = Vec::new();
    let mut merges = Vec::new();
    let mut frozen: Option<(u32, u32)> = None;
    let mut rich = Vec::new();
    // Conditional formats: the finished ones, and the ranges, stops and colours of the one being read.
    let mut cond = Vec::new();
    let mut cf_ranges: Vec<Merge> = Vec::new();
    let mut cf_rule: Option<(bool, Vec<Cfvo>, Vec<Color>)> = None;
    let cfvo = |e: &quick_xml::events::BytesStart| {
        let v = || attr(e, b"val").and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
        match attr(e, b"type").as_deref() {
            Some("max") => Cfvo::Max,
            Some("num") => Cfvo::Num(v()),
            Some("percent") => Cfvo::Percent(v()),
            Some("percentile") => Cfvo::Percentile(v()),
            _ => Cfvo::Min,
        }
    };
    // A shared-string cell whose <v> is being read, when there is rich text to look for.
    let (mut shared, mut in_v): (Option<(u32, u32)>, bool) = (None, false);
    // Past the row cap: only looking for merged cells, until this byte position.
    let mut tail_until: Option<u64> = None;
    let num = |e: &quick_xml::events::BytesStart, k: &[u8]| attr(e, k).and_then(|v| v.parse::<f64>().ok());
    let flag = |e: &quick_xml::events::BytesStart, k: &[u8]| attr(e, k).is_some_and(|v| v == "1" || v == "true");
    let complete = loop {
        if tail_until.is_some_and(|end| r.buffer_position() > end) {
            break false;
        }
        match r.read_event_into(&mut buf) {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) if tail_until.is_some() && !matches!(e.local_name().as_ref().as_bytes(), b"conditionalFormatting" | b"cfRule" | b"colorScale" | b"dataBar" | b"cfvo" | b"color") => {
                match e.local_name().as_ref().as_bytes() {
                    b"mergeCell" => merges.extend(attr(&e, b"ref").and_then(|v| merge_ref(&v, max_rows, max_cols))),
                    n if AFTER_COND.contains(&n) => break true,
                    _ => {}
                }
            }
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => match e.local_name().as_ref().as_bytes() {
                b"sheetFormatPr" => {
                    if let Some(w) = num(&e, b"defaultColWidth") {
                        default_col = col_px(w);
                    } else if let Some(b) = num(&e, b"baseColWidth") {
                        // Characters without padding; Excel rounds the result up to 8 pixels.
                        default_col = ((b * DIGIT_PX + 5.0) as i32 + 7) / 8 * 8;
                    }
                    if let Some(h) = num(&e, b"defaultRowHeight") {
                        default_row = pt_px(h);
                    }
                }
                // Only the first view's pane counts; "split" panes scroll together, so they are not frozen.
                b"pane" if frozen.is_none() => {
                    let state = attr(&e, b"state");
                    frozen = Some(if matches!(state.as_deref(), Some("frozen") | Some("frozenSplit")) {
                        let n = |k: &[u8]| num(&e, k).unwrap_or(0.0).max(0.0) as u32;
                        (n(b"ySplit").min(max_rows), n(b"xSplit").min(max_cols))
                    } else {
                        (0, 0)
                    });
                }
                b"col" => {
                    let min = num(&e, b"min").unwrap_or(1.0) as u32;
                    let max = (num(&e, b"max").unwrap_or(min as f64) as u32).min(max_cols);
                    let px = if flag(&e, b"hidden") { 0 } else { num(&e, b"width").map_or(default_col, col_px) };
                    for c in min.max(1)..=max {
                        col_sizes.push((c - 1, px));
                    }
                }
                b"row" => {
                    if let Some(n) = attr(&e, b"r").and_then(|v| v.parse::<u32>().ok()) {
                        row = n.saturating_sub(1);
                    }
                    col = 0;
                    if row >= max_rows {
                        tail_until = Some(r.buffer_position().saturating_add(merge_budget));
                    } else if flag(&e, b"hidden") {
                        row_sizes.push((row, 0));
                    } else if let Some(h) = num(&e, b"ht") {
                        row_sizes.push((row, pt_px(h)));
                    }
                }
                b"c" => {
                    if let Some((r0, c0)) = attr(&e, b"r").as_deref().and_then(cell_ref) {
                        (row, col) = (r0, c0);
                    }
                    if row >= max_rows {
                        tail_until = Some(r.buffer_position().saturating_add(merge_budget));
                    } else if col < max_cols && !strings.is_empty() && attr(&e, b"t").as_deref() == Some("s") {
                        shared = Some((row, col));
                    }
                    if row < max_rows && styled && col < max_cols {
                        let s = attr(&e, b"s").and_then(|s| s.parse::<u16>().ok()).unwrap_or(0);
                        if s != 0 {
                            if cell_xf.len() <= row as usize {
                                cell_xf.resize_with(row as usize + 1, Vec::new);
                            }
                            let cells = &mut cell_xf[row as usize];
                            if cells.len() <= col as usize {
                                cells.resize(col as usize + 1, 0);
                            }
                            cells[col as usize] = s;
                        }
                    }
                    col += 1;
                }
                b"mergeCell" => merges.extend(attr(&e, b"ref").and_then(|v| merge_ref(&v, max_rows, max_cols))),
                b"v" => in_v = shared.is_some(),
                b"conditionalFormatting" => {
                    cf_ranges = attr(&e, b"sqref").unwrap_or_default().split_whitespace().filter_map(|v| merge_ref(v, max_rows, max_cols)).collect();
                }
                b"colorScale" => cf_rule = Some((false, Vec::new(), Vec::new())),
                b"dataBar" => cf_rule = Some((true, Vec::new(), Vec::new())),
                b"cfvo" => cf_rule.iter_mut().for_each(|(_, v, _)| v.push(cfvo(&e))),
                b"color" => {
                    if let (Some((_, _, cs)), Some(c)) = (cf_rule.as_mut(), color(&e, theme)) {
                        cs.push(c);
                    }
                }
                n if AFTER_COND.contains(&n) => break true,
                _ => {}
            },
            Ok(Event::End(e)) if matches!(e.local_name().as_ref().as_bytes(), b"colorScale" | b"dataBar") => {
                if let Some((bar, vos, colors)) = cf_rule.take() {
                    let kind = match (bar, vos.as_slice(), colors.as_slice()) {
                        (true, [min, max, ..], [color, ..]) => Some(CondKind::Bar { min: *min, max: *max, color: *color }),
                        (false, v, c) if (2..=3).contains(&v.len()) && c.len() >= v.len() => {
                            Some(CondKind::Scale(v.iter().copied().zip(c.iter().copied()).collect()))
                        }
                        _ => None,
                    };
                    if let Some(kind) = kind.filter(|_| !cf_ranges.is_empty()) {
                        cond.push(CondFormat { ranges: cf_ranges.clone(), kind });
                    }
                }
            }
            Ok(Event::Text(t)) if in_v => {
                if let (Some(at), Some(i)) = (shared.take(), t.trim().parse::<u32>().ok()) {
                    if strings.contains_key(&i) {
                        rich.push((at, i));
                    }
                }
                in_v = false;
            }
            Ok(Event::End(e)) if e.local_name().as_ref().as_bytes() == b"c" => (shared, in_v) = (None, false),
            Ok(Event::End(e)) if e.local_name().as_ref().as_bytes() == b"row" => row += 1,
            Ok(Event::Eof) => break true,
            Err(_) => break false,
            _ => {}
        }
        buf.clear();
    };
    Some(Scan {
        cell_xf,
        cols: Axis::new(default_col, col_sizes),
        rows: Axis::new(default_row, row_sizes),
        merges: complete.then_some(merges),
        frozen: frozen.unwrap_or((0, 0)),
        rich,
        cond: if complete { cond } else { Vec::new() },
    })
}

/// Parts of a sheet that come after its conditional formats (and merges), where reading
/// for those can stop.
const AFTER_COND: &[&[u8]] = &[b"dataValidations", b"hyperlinks", b"printOptions", b"pageMargins", b"pageSetup", b"headerFooter", b"rowBreaks", b"colBreaks", b"drawing", b"legacyDrawing", b"tableParts", b"extLst"];

/// "B2:D4" (or "B2") as an area inside the cap, clipped to it.
fn merge_ref(v: &str, max_rows: u32, max_cols: u32) -> Option<Merge> {
    let (a, b) = v.split_once(':').unwrap_or((v, v));
    let ((r0, c0), (r1, c1)) = (cell_ref(a)?, cell_ref(b)?);
    if r0 >= max_rows || c0 >= max_cols || r1 < r0 || c1 < c0 {
        return None;
    }
    Some(Merge { row: r0, col: c0, last_row: r1.min(max_rows - 1), last_col: c1.min(max_cols - 1) })
}
