//! PowerPoint decks, rendered natively: slides stacked down the window like PDF
//! pages, each fitted to the window width, scrolled and zoomed the same way.
//!
//! Each slide shows its shapes, text boxes and pictures, over whatever its layout and master
//! draw, on a colour, gradient or picture background; placeholders take their position, insets
//! and text styles from the layout and master. Shapes have their preset or freeform outline
//! (see [`drawing`](super::drawing)), turned and flipped, with solid or straight-gradient fills,
//! lines (dashes, arrowheads) and the theme styles they refer to. Theme colours keep their
//! shading and the master's colour map; an embedded object shows the picture Office saved of it.
//! Effects (shadows, glow, 3-D) are left out, radial gradients show as their average colour,
//! and text in a turned shape stays level. Charts, SmartArt, tables and media are labelled
//! placeholder boxes.
//!
//! Slides are parsed only when they first scroll into view, layouts and masters once each.
//! Stacking comes from [`page_stack`](super::page_stack); package reading, run styles,
//! pictures and placeholders from [`ooxml`](super::ooxml); line breaking from [`rich`](super::rich).
//! Legacy .ppt is not claimed, so it gets a File card.

use std::{collections::HashMap, path::Path, rc::Rc, sync::Arc};

use super::{
    drawing::{self, FillMode, Outline, Step},
    flow::{self, family_for, hex_color, RunStyle},
    pictures::{Picture, Pictures},
    ooxml::{on_off, Node, Package, PartError, Rel},
    page_stack::{PageSource, PageStack, PagedDocument, PlacedPage},
    rich::{self, Atom},
    Align, Brush, Color, Dash, Document, Format, Frame, Item, Measure, OpenContext, Pen, Rect, Seg, Size, Vector,
};

pub const EXTENSIONS: &[&str] = &["pptx", "pptm", "ppsx", "ppsm", "potx", "potm"];

pub const FORMAT: Format = Format { name: "pptx", extensions: EXTENSIONS, folders: false, open };

/// EMU per 96-dpi pixel.
const EMU_PER_PX: f64 = 9525.0;

/// 10 x 7.5 inches, when the presentation does not say.
const DEFAULT_SIZE: (i64, i64) = (9_144_000, 6_858_000);
/// The side lengths PowerPoint allows (1 to 56 inches). A damaged file can say anything, and a
/// slide billions of pixels tall makes every scroll and copy walk it.
const SLIDE_SIDE: std::ops::RangeInclusive<i64> = 914_400..=51_206_400;

/// PowerPoint's size for text that sets none.
const DEFAULT_PT: f32 = 18.0;

/// Text body insets when nothing sets them: 0.1 inch left and right, 0.05 top and bottom.
const DEFAULT_INSETS: [i64; 4] = [91_440, 45_720, 91_440, 45_720];

/// Groups nested deeper than this are not drawn (a hostile file cannot recurse forever).
const MAX_DEPTH: usize = 16;

fn open(path: &Path, _ctx: &OpenContext) -> Result<Box<dyn Document>, String> {
    let mut pkg = Package::open(path)?;
    let main = pkg.main_part().ok_or("No presentation in this package")?;
    let pres = pkg.xml_part(&main).map_err(|e| if e == PartError::TooLarge { e.reason() } else { "Unreadable presentation" })?;
    let rels = pkg.rels(&main);
    let size = pres
        .child("sldSz")
        .and_then(|s| Some((s.int("cx")?, s.int("cy")?)))
        .filter(|&(w, h)| SLIDE_SIDE.contains(&w) && SLIDE_SIDE.contains(&h))
        .unwrap_or(DEFAULT_SIZE);
    let parts: Vec<String> = pres
        .child("sldIdLst")
        .map(|l| {
            // `sldId` has both `id` and `r:id`, which the tree keeps as two "id" attributes.
            l.elems()
                .filter_map(|s| s.attrs.iter().filter(|(k, _)| k == "id").find_map(|(_, v)| rels.get(v)))
                .filter(|r| !r.external && r.kind == "slide")
                .map(|r| r.target.clone())
                .collect()
        })
        .unwrap_or_default();
    let stack = PageStack::new(parts.iter().map(|_| (size.0 as f32, size.1 as f32)));
    let slides = parts.into_iter().map(|part| SlideSlot { part, parsed: None }).collect();
    Ok(Box::new(PagedDocument::new(stack, PptxSlides { pkg, slides, templates: HashMap::new(), pictures: Pictures::default() })))
}

pub struct PptxSlides {
    pkg: Package,
    slides: Vec<SlideSlot>,
    /// Layouts and masters by part name, each read once however many slides use it.
    templates: HashMap<String, Rc<Template>>,
    pictures: Pictures,
}

struct SlideSlot {
    part: String,
    parsed: Option<SlideModel>,
}

/// A slide's content in slide units (EMU), in paint order.
struct SlideModel {
    background: Background,
    /// Drawn first: the layout's and master's shapes, unless the slide hides them.
    under: Option<Rc<Template>>,
    shapes: Vec<Shape>,
}

/// Paragraph defaults for one outline level.
#[derive(Clone, Copy, Debug, Default)]
struct Level {
    run: RunStyle,
    align: Option<Align>,
}

/// Defaults for the nine outline levels.
type Levels = [Level; 9];

/// `top`'s levels, with anything they leave unset taken from `base`.
fn levels_over(top: &Levels, base: &Levels) -> Levels {
    std::array::from_fn(|i| Level { run: top[i].run.over(base[i].run), align: top[i].align.or(base[i].align) })
}

/// A list style (`a:lstStyle`, `p:titleStyle`...): its `lvlNpPr` children.
fn parse_levels(lst: Option<&Node>, theme: &Theme) -> Levels {
    let mut out = Levels::default();
    let Some(lst) = lst else { return out };
    for (i, level) in out.iter_mut().enumerate() {
        if let Some(p) = lst.child(&format!("lvl{}pPr", i + 1)) {
            *level = Level { run: p.child("defRPr").map(|r| run_style(r, theme)).unwrap_or_default(), align: align(p.attr("algn")) };
        }
    }
    out
}

/// A placeholder of a layout or master: where it is and how its text looks.
struct Ph {
    ty: String,
    idx: Option<String>,
    at: Option<Emu>,
    body_pr: Option<Node>,
    levels: Levels,
}

/// The kind a placeholder type matches on its master: a centred title is a title, a subtitle
/// or content placeholder is body text.
fn ph_kind(ty: &str) -> &str {
    match ty {
        "ctrTitle" | "title" => "title",
        "" | "obj" | "subTitle" | "body" => "body",
        t => t,
    }
}

/// Which master text style a placeholder type uses: title, body or other.
fn tx_index(ty: Option<&str>) -> usize {
    match ty.map(ph_kind) {
        Some("title") => 0,
        Some("dt" | "ftr" | "sldNum" | "hdr") | None => 2,
        Some(_) => 1,
    }
}

/// A slide layout or master: what slides using it inherit.
#[derive(Default)]
struct Template {
    background: Option<Background>,
    theme: Rc<Theme>,
    placeholders: Vec<Ph>,
    /// Title, body and other text styles (the master's, inherited by its layouts).
    tx: [Levels; 3],
    /// Its own shapes that are not placeholders, after its parent's: drawn under every slide.
    shapes: Vec<Shape>,
    parent: Option<Rc<Template>>,
}

impl Template {
    /// The placeholders a slide placeholder of type `ty` and index `idx` inherits from,
    /// nearest first: one from this template and one from each ancestor that has a match.
    fn chain(&self, ty: &str, idx: Option<&str>) -> Vec<&Ph> {
        let mut out = Vec::new();
        let mut ty = ty.to_string();
        let mut cur = Some(self);
        while let Some(t) = cur {
            let by_idx = idx.and_then(|i| t.placeholders.iter().find(|p| p.idx.as_deref() == Some(i)));
            if let Some(p) = by_idx.or_else(|| t.placeholders.iter().find(|p| ph_kind(&p.ty) == ph_kind(&ty))) {
                ty = p.ty.clone();
                out.push(p);
            }
            cur = t.parent.as_deref();
        }
        out
    }
}

/// The theme's colour scheme, by scheme name (`accent1`, `dk1`...), and the fill and line
/// styles shapes and backgrounds refer to by number (`a:fillRef idx="2"`).
#[derive(Clone, Default)]
struct Theme {
    colors: HashMap<String, Color>,
    /// The master's colour map: which scheme colours `tx1`, `bg1`, `tx2` and `bg2` mean
    /// (a dark master maps text to the light colour).
    map: HashMap<String, String>,
    fills: Vec<Node>,
    lines: Vec<Node>,
    bg_fills: Vec<Node>,
}

impl Theme {
    fn parse(root: &Node) -> Theme {
        let mut colors = HashMap::new();
        if let Some(scheme) = root.find("clrScheme") {
            for c in scheme.elems() {
                if let Some(color) = c.elems().find_map(plain_color) {
                    colors.insert(c.name.clone(), color);
                }
            }
        }
        let styles = |k: &str| -> Vec<Node> { root.find(k).map(|l| l.elems().take(8).cloned().collect()).unwrap_or_default() };
        Theme { colors, map: HashMap::new(), fills: styles("fillStyleLst"), lines: styles("lnStyleLst"), bg_fills: styles("bgFillStyleLst") }
    }

    /// This theme as seen through a master's `p:clrMap`.
    fn mapped(&self, clr_map: &Node) -> Theme {
        let map = ["bg1", "tx1", "bg2", "tx2"].iter().filter_map(|k| Some((k.to_string(), clr_map.attr(k)?.to_string()))).collect();
        Theme { map, ..self.clone() }
    }

    /// A DrawingML colour element (`srgbClr`, `schemeClr`, `sysClr`, `prstClr`), with its
    /// shading (`lumMod`, `tint`...) applied.
    fn color(&self, n: &Node) -> Option<Color> {
        self.color_ph(n, None)
    }

    /// [`Theme::color`], where `phClr` (in a theme style) means `ph`.
    fn color_ph(&self, n: &Node, ph: Option<Color>) -> Option<Color> {
        let base = if n.name == "schemeClr" && n.attr("val") == Some("phClr") {
            ph?
        } else if n.name == "schemeClr" {
            let val = n.attr("val")?;
            let name = match (self.map.get(val), val) {
                (Some(m), _) => m.as_str(),
                (None, "tx1") => "dk1",
                (None, "bg1") => "lt1",
                (None, "tx2") => "dk2",
                (None, "bg2") => "lt2",
                (None, v) => v,
            };
            self.colors.get(name).copied()?
        } else {
            plain_color(n)?
        };
        Some(transformed(base, n))
    }

    /// The colour inside `n` (a `solidFill`, `bgRef`...).
    fn color_in(&self, n: &Node) -> Option<Color> {
        n.elems().find_map(|c| self.color(c))
    }

    /// The colour inside `n`, where `phClr` means `ph`.
    fn color_in_ph(&self, n: &Node, ph: Option<Color>) -> Option<Color> {
        n.elems().find_map(|c| self.color_ph(c, ph))
    }

    /// The fill `parent` (a `spPr`, `bgPr`, theme style list entry...) sets: `Some(None)` when
    /// it says no fill, `None` when it says nothing this can draw. `ph` stands in for `phClr`.
    fn paint(&self, parent: &Node, ph: Option<Color>) -> Option<Option<Paint>> {
        parent.elems().find_map(|f| self.paint_of(f, ph))
    }

    /// One fill element (`a:solidFill`, `a:gradFill`...).
    fn paint_of(&self, f: &Node, ph: Option<Color>) -> Option<Option<Paint>> {
        match f.name.as_str() {
            "noFill" => Some(None),
            "solidFill" => Some(self.color_in_ph(f, ph).map(Paint::Solid)),
            "gradFill" => {
                let mut stops: Vec<(f32, Color)> = f
                    .child("gsLst")?
                    .elems()
                    .filter_map(|g| Some(((g.int("pos")? as f32 / 100_000.0).clamp(0.0, 1.0), self.color_in_ph(g, ph)?)))
                    .collect();
                if stops.is_empty() {
                    return Some(None);
                }
                stops.sort_by(|a, b| a.0.total_cmp(&b.0));
                match f.child("lin") {
                    // Path (radial) gradients show as their average colour.
                    None if f.child("path").is_some() => Some(Some(Paint::Solid(average(&stops)))),
                    lin => Some(Some(Paint::Linear { angle: lin.and_then(|l| l.int("ang")).unwrap_or(0) as f32 / 60000.0, stops })),
                }
            }
            "pattFill" => Some(f.child("fgClr").and_then(|c| self.color_in_ph(c, ph)).map(Paint::Solid)),
            _ => None,
        }
    }

    /// The theme fill style `idx` refers to (1 to 999 shape fills, 1001 up backgrounds),
    /// in colour `ph`. Index 0 means no fill.
    fn style_fill(&self, idx: i64, ph: Option<Color>) -> Option<Option<Paint>> {
        let list = if idx >= 1001 { &self.bg_fills } else { &self.fills };
        let i = if idx >= 1001 { idx - 1001 } else { idx - 1 };
        if idx == 0 {
            return Some(None);
        }
        let style = list.get(usize::try_from(i).ok()?)?;
        self.paint_of(style, ph).or_else(|| ph.map(|c| Some(Paint::Solid(c))))
    }

}

/// A fill: one colour, or colours along a line at `angle` degrees clockwise from left-to-right.
#[derive(Clone, Debug, PartialEq)]
enum Paint {
    Solid(Color),
    Linear { angle: f32, stops: Vec<(f32, Color)> },
}

impl Paint {
    /// What the fill looks like from a distance.
    fn average(&self) -> Color {
        match self {
            Paint::Solid(c) => *c,
            Paint::Linear { stops, .. } => average(stops),
        }
    }

    /// Lightened or darkened for a shaded face of a shape (a cube's top, a can's lid).
    fn shaded(&self, mode: FillMode) -> Paint {
        let f = |c: Color| match mode {
            FillMode::Lighten => mix(c, Color::WHITE, 0.4),
            FillMode::LightenLess => mix(c, Color::WHITE, 0.2),
            FillMode::Darken => mix(c, Color::BLACK, 0.4),
            FillMode::DarkenLess => mix(c, Color::BLACK, 0.2),
            FillMode::Norm | FillMode::None => c,
        };
        match self {
            Paint::Solid(c) => Paint::Solid(f(*c)),
            Paint::Linear { angle, stops } => Paint::Linear { angle: *angle, stops: stops.iter().map(|&(p, c)| (p, f(c))).collect() },
        }
    }

    /// As a brush over `r` (pixels, relative to `r`'s own top-left corner).
    fn brush(&self, w: f32, h: f32) -> Brush {
        match self {
            Paint::Solid(c) => Brush::Solid(*c),
            Paint::Linear { angle, stops } => {
                let (sin, cos) = angle.to_radians().sin_cos();
                let half = (w * cos.abs() + h * sin.abs()) / 2.0;
                let (cx, cy) = (w / 2.0, h / 2.0);
                Brush::Linear { from: (cx - cos * half, cy - sin * half), to: (cx + cos * half, cy + sin * half), stops: stops.clone() }
            }
        }
    }
}

fn average(stops: &[(f32, Color)]) -> Color {
    let n = stops.len().max(1) as u32;
    let avg = |f: fn(&Color) -> u8| (stops.iter().map(|(_, c)| f(c) as u32).sum::<u32>() / n) as u8;
    Color { r: avg(|c| c.r), g: avg(|c| c.g), b: avg(|c| c.b) }
}

/// `base` with the shading children of colour element `n` applied in order: `lumMod`/`lumOff`
/// (how theme tints like "Accent 1, lighter 40%" are stored), `satMod`, `tint` and `shade`.
fn transformed(base: Color, n: &Node) -> Color {
    let mut c = base;
    for t in n.elems() {
        let Some(v) = t.int("val").map(|v| v as f64 / 100_000.0) else { continue };
        match t.name.as_str() {
            "lumMod" | "lumOff" | "satMod" => {
                let (h, mut s, mut l) = to_hsl(c);
                match t.name.as_str() {
                    "lumMod" => l *= v,
                    "lumOff" => l += v,
                    _ => s *= v,
                }
                c = from_hsl(h, s.clamp(0.0, 1.0), l.clamp(0.0, 1.0));
            }
            // Towards white by (1 - v), and towards black by (1 - v).
            "tint" => c = mix(c, Color::WHITE, 1.0 - v.clamp(0.0, 1.0)),
            "shade" => c = mix(c, Color::BLACK, 1.0 - v.clamp(0.0, 1.0)),
            _ => {}
        }
    }
    c
}

fn mix(a: Color, b: Color, t: f64) -> Color {
    let m = |x: u8, y: u8| (x as f64 + (y as f64 - x as f64) * t).round().clamp(0.0, 255.0) as u8;
    Color { r: m(a.r, b.r), g: m(a.g, b.g), b: m(a.b, b.b) }
}

fn to_hsl(c: Color) -> (f64, f64, f64) {
    let [r, g, b] = [c.r, c.g, c.b].map(|v| v as f64 / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let l = (max + min) / 2.0;
    if max == min {
        return (0.0, 0.0, l);
    }
    let d = max - min;
    let s = if l > 0.5 { d / (2.0 - max - min) } else { d / (max + min) };
    let h = if max == r {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h / 6.0, s, l)
}

fn from_hsl(h: f64, s: f64, l: f64) -> Color {
    let ch = |v: f64| (v * 255.0).round().clamp(0.0, 255.0) as u8;
    if s == 0.0 {
        return Color { r: ch(l), g: ch(l), b: ch(l) };
    }
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    let hue = |mut t: f64| {
        t = t.rem_euclid(1.0);
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    Color { r: ch(hue(h + 1.0 / 3.0)), g: ch(hue(h)), b: ch(hue(h - 1.0 / 3.0)) }
}

/// A colour that needs no theme.
fn plain_color(n: &Node) -> Option<Color> {
    match n.name.as_str() {
        "srgbClr" => hex_color(n.attr("val")?),
        "sysClr" => hex_color(n.attr("lastClr")?),
        "prstClr" => match n.attr("val")? {
            "black" => Some(Color::BLACK),
            "white" => Some(Color::WHITE),
            _ => None,
        },
        _ => None,
    }
}

/// A rectangle in EMU.
#[derive(Clone, Copy, Debug)]
struct Emu {
    x: i64,
    y: i64,
    w: i64,
    h: i64,
}

/// A drawn shape: its outline at its size, how it is turned, and its fill and line.
struct Geom {
    at: Emu,
    /// Degrees clockwise.
    rot: f64,
    flip_h: bool,
    flip_v: bool,
    outline: Outline,
    /// A plain rectangle, drawn as a fill when it is solid, unturned and has no line.
    rect: bool,
    fill: Option<Paint>,
    line: Option<Line>,
}

/// A shape's outline stroke.
#[derive(Clone, Copy, Debug)]
struct Line {
    color: Color,
    /// In EMU.
    width: i64,
    dash: Dash,
    /// Arrowheads at the start and end of an open path.
    head: bool,
    tail: bool,
}

#[derive(Clone)]
enum Shape {
    Geom(Rc<Geom>),
    Text { at: Emu, body: TextBody },
    /// `part` is `None` when the picture's relationship is missing or external.
    Picture { at: Emu, part: Option<String> },
    Placeholder { at: Emu, label: &'static str },
}

#[derive(Clone, Copy, PartialEq)]
enum Anchor {
    Top,
    Middle,
    Bottom,
}

/// A shape's text: its paragraphs and how they sit in the shape.
#[derive(Clone)]
struct TextBody {
    paras: Vec<Para>,
    /// Left, top, right, bottom, in EMU.
    insets: [i64; 4],
    anchor: Anchor,
}

#[derive(Clone)]
struct Para {
    align: Align,
    runs: Vec<Run>,
    /// Style of the paragraph's end mark: the height of an empty paragraph.
    mark: RunStyle,
}

#[derive(Clone)]
enum Run {
    Text(String, RunStyle),
    Break,
}

fn xfrm(n: &Node) -> Option<Emu> {
    let off = n.child("off")?;
    let ext = n.child("ext")?;
    Some(Emu { x: off.int("x")?, y: off.int("y")?, w: ext.int("cx")?, h: ext.int("cy")? })
}

/// Run properties (`a:rPr`, `a:defRPr`, `a:endParaRPr`).
fn run_style(rpr: &Node, theme: &Theme) -> RunStyle {
    let flag = |k: &str| rpr.attr(k).map(|v| on_off(Some(v)));
    RunStyle {
        bold: flag("b"),
        italic: flag("i"),
        underline: rpr.attr("u").map(|u| u != "none"),
        size_pt: rpr.int("sz").filter(|s| *s > 0).map(|s| s as f32 / 100.0),
        color: rpr
            .child("solidFill")
            .and_then(|f| theme.color_in(f))
            .or_else(|| rpr.child("gradFill").and_then(|g| g.child("gsLst")?.elems().find_map(|s| theme.color_in(s)))),
        family: rpr.child("latin").and_then(|l| l.attr("typeface")).filter(|t| !t.starts_with('+')).map(family_for),
    }
}

fn align(v: Option<&str>) -> Option<Align> {
    match v? {
        "ctr" => Some(Align::Center),
        "r" => Some(Align::Right),
        "l" | "just" | "dist" | "thaiDist" | "justLow" => Some(Align::Left),
        _ => None,
    }
}

/// A text body. `body_prs` are body properties nearest first (the shape's own, then those of
/// the placeholders it inherits from); `levels` its paragraph defaults, already layered.
fn text_body(b: &Node, body_prs: &[&Node], levels: &Levels, theme: &Theme) -> TextBody {
    let base = RunStyle { size_pt: Some(DEFAULT_PT), ..RunStyle::default() };
    let first = |k: &str| body_prs.iter().find_map(|p| p.attr(k));
    let mut insets = DEFAULT_INSETS;
    for (i, k) in ["lIns", "tIns", "rIns", "bIns"].iter().enumerate() {
        if let Some(v) = first(k).and_then(|v| v.trim().parse::<i64>().ok()) {
            insets[i] = v.max(0);
        }
    }
    let anchor = match first("anchor") {
        Some("ctr") => Anchor::Middle,
        Some("b") => Anchor::Bottom,
        _ => Anchor::Top,
    };
    // Office shrinks overflowing text by `normAutofit fontScale` (in 1000ths of a percent) and
    // saves the result, so the slide is laid out for the shrunk size.
    let autofit = body_prs.iter().find_map(|p| p.elems().find(|c| c.name.ends_with("Autofit") || c.name == "spAutoFit"));
    let scale = autofit
        .filter(|a| a.name == "normAutofit")
        .and_then(|a| a.int("fontScale"))
        .map_or(1.0, |s| (s as f32 / 100_000.0).clamp(0.01, 1.0));
    let shrink = |mut r: RunStyle| {
        r.size_pt = r.size_pt.map(|s| s * scale);
        r
    };
    let paras = b
        .elems()
        .filter(|p| p.name == "p")
        .map(|p| {
            let ppr = p.child("pPr");
            let level = levels[ppr.and_then(|p| p.int("lvl")).unwrap_or(0).clamp(0, 8) as usize];
            let para_run = ppr.and_then(|p| p.child("defRPr")).map(|r| run_style(r, theme)).unwrap_or_default();
            let inherited = para_run.over(level.run).over(base);
            let mut runs = Vec::new();
            for r in p.elems() {
                match r.name.as_str() {
                    "r" | "fld" => {
                        let own = r.child("rPr").map(|s| run_style(s, theme)).unwrap_or_default();
                        runs.push(Run::Text(r.child("t").map(Node::text).unwrap_or_default(), shrink(own.over(inherited))));
                    }
                    "br" => runs.push(Run::Break),
                    _ => {}
                }
            }
            Para {
                align: align(ppr.and_then(|p| p.attr("algn"))).or(level.align).unwrap_or(Align::Left),
                runs,
                mark: shrink(p.child("endParaRPr").map(|s| run_style(s, theme)).unwrap_or_default().over(inherited)),
            }
        })
        .collect();
    TextBody { paras, insets, anchor }
}

/// What a slide's background shows.
#[derive(Clone, Debug, PartialEq)]
enum Background {
    Paint(Paint),
    /// A picture part, stretched over the slide.
    Picture(String),
}

/// The background a slide, layout or master sets itself. `rels` are that part's own, which
/// a picture background's id refers to.
fn background(root: &Node, theme: &Theme, rels: &HashMap<String, Rel>) -> Option<Background> {
    let bg = root.path(&["cSld", "bg"])?;
    if let Some(pr) = bg.child("bgPr") {
        if let Some(part) = pr.path(&["blipFill", "blip"]).and_then(|b| picture_part(b, rels)) {
            return Some(Background::Picture(part));
        }
        if let Some(Some(p)) = theme.paint(pr, None) {
            return Some(Background::Paint(p));
        }
    }
    let r = bg.child("bgRef")?;
    let color = theme.color_in(r);
    match r.int("idx").and_then(|i| theme.style_fill(i, color)) {
        Some(Some(p)) => Some(Background::Paint(p)),
        _ => color.map(|c| Background::Paint(Paint::Solid(c))),
    }
}

/// The package part an `a:blip` embeds, unless its relationship is missing or external.
fn picture_part(blip: &Node, rels: &HashMap<String, Rel>) -> Option<String> {
    blip.attr("embed").and_then(|id| rels.get(id)).filter(|r| !r.external).map(|r| r.target.clone())
}

/// What a graphic frame holds, by its `graphicData` uri.
fn frame_label(uri: &str) -> &'static str {
    if uri.ends_with("/chart") || uri.contains("chartex") {
        "Chart"
    } else if uri.ends_with("/diagram") {
        "SmartArt"
    } else if uri.ends_with("/table") {
        "Table"
    } else {
        "Embedded object"
    }
}

/// The `p:ph` of a shape, if it is a placeholder.
fn ph_of(n: &Node) -> Option<&Node> {
    n.elems().find(|c| c.name.starts_with("nv")).and_then(|nv| nv.path(&["nvPr", "ph"]))
}

/// Reads one shape tree (a slide's, layout's or master's).
struct Reader<'a> {
    theme: &'a Theme,
    rels: &'a HashMap<String, Rel>,
    /// What placeholders inherit from; `None` while reading a template, whose placeholders
    /// are only prompts and are skipped.
    template: Option<&'a Template>,
}

/// Maps a group's child coordinates to slide coordinates.
#[derive(Clone, Copy)]
struct Transform {
    sx: f64,
    sy: f64,
    dx: f64,
    dy: f64,
}

impl Transform {
    const IDENTITY: Transform = Transform { sx: 1.0, sy: 1.0, dx: 0.0, dy: 0.0 };

    fn apply(&self, e: Emu) -> Emu {
        Emu {
            x: (e.x as f64 * self.sx + self.dx).round() as i64,
            y: (e.y as f64 * self.sy + self.dy).round() as i64,
            w: (e.w as f64 * self.sx).round() as i64,
            h: (e.h as f64 * self.sy).round() as i64,
        }
    }

    /// The transform inside a group whose `a:xfrm` is `x`, nested in `self`.
    fn group(&self, x: &Node) -> Option<Transform> {
        let at = xfrm(x)?;
        let (cx, cy) = x.child("chOff").map_or((at.x, at.y), |o| (o.int("x").unwrap_or(0), o.int("y").unwrap_or(0)));
        let (cw, ch) = x.child("chExt").map_or((at.w, at.h), |e| (e.int("cx").unwrap_or(0), e.int("cy").unwrap_or(0)));
        let sx = if cw > 0 { at.w as f64 / cw as f64 } else { 1.0 };
        let sy = if ch > 0 { at.h as f64 / ch as f64 } else { 1.0 };
        let inner = Transform { sx, sy, dx: at.x as f64 - cx as f64 * sx, dy: at.y as f64 - cy as f64 * sy };
        Some(Transform {
            sx: self.sx * inner.sx,
            sy: self.sy * inner.sy,
            dx: self.sx * inner.dx + self.dx,
            dy: self.sy * inner.dy + self.dy,
        })
    }
}

impl Reader<'_> {
    fn tree(&self, tree: &Node, out: &mut Vec<Shape>, map: Transform, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        for n in tree.elems() {
            match n.name.as_str() {
                "sp" | "cxnSp" | "pic" | "graphicFrame" => self.shape(n, out, map),
                "grpSp" => {
                    let inner = n.path(&["grpSpPr", "xfrm"]).and_then(|x| map.group(x)).unwrap_or(map);
                    self.tree(n, out, inner, depth + 1);
                }
                "AlternateContent" => {
                    // Newer content with an older fallback: the fallback is what we can draw.
                    if let Some(fb) = n.child("Fallback") {
                        self.tree(fb, out, map, depth + 1);
                    }
                }
                _ => {}
            }
        }
    }

    fn shape(&self, n: &Node, out: &mut Vec<Shape>, map: Transform) {
        let ph = ph_of(n);
        let chain = match (ph, self.template) {
            (Some(_), None) => return,
            (Some(ph), Some(t)) => t.chain(ph.attr("type").unwrap_or(""), ph.attr("idx")),
            (None, _) => Vec::new(),
        };
        let sppr = n.child("spPr");
        let own = match n.name.as_str() {
            "graphicFrame" => n.child("xfrm"),
            _ => sppr.and_then(|p| p.child("xfrm")),
        };
        let Some(at) = own.and_then(xfrm).map(|e| map.apply(e)).or_else(|| chain.iter().find_map(|p| p.at)) else { return };
        match n.name.as_str() {
            "pic" => {
                let nv = n.path(&["nvPicPr", "nvPr"]);
                let media = |k: &str| nv.and_then(|p| p.child(k)).is_some();
                if media("videoFile") || media("quickTimeFile") {
                    out.push(Shape::Placeholder { at, label: "Video" });
                } else if media("audioFile") || media("wavAudioFile") || media("audioCd") {
                    out.push(Shape::Placeholder { at, label: "Audio" });
                } else {
                    let part = n.path(&["blipFill", "blip"]).and_then(|b| picture_part(b, self.rels));
                    out.push(Shape::Picture { at, part });
                }
            }
            "graphicFrame" => {
                let data = n.path(&["graphic", "graphicData"]);
                let uri = data.and_then(|g| g.attr("uri")).unwrap_or("");
                // An embedded object carries the picture Office last drew of it.
                let preview = uri
                    .ends_with("/ole")
                    .then(|| data?.find("blip").and_then(|b| picture_part(b, self.rels)))
                    .flatten();
                match preview {
                    Some(part) => out.push(Shape::Picture { at, part: Some(part) }),
                    None => out.push(Shape::Placeholder { at, label: frame_label(uri) }),
                }
            }
            _ => {
                let style = n.child("style");
                let geom = self.geom(at, own, sppr, style);
                let text_at = match geom.outline.text_rect {
                    Some([l, t, r, b]) if geom.rot == 0.0 && !geom.rect => {
                        Emu { x: at.x + l as i64, y: at.y + t as i64, w: (r - l).max(0.0) as i64, h: (b - t).max(0.0) as i64 }
                    }
                    _ => at,
                };
                if geom.fill.is_some() || geom.line.is_some() {
                    out.push(Shape::Geom(Rc::new(geom)));
                }
                if let Some(blip) = sppr.and_then(|p| p.path(&["blipFill", "blip"])) {
                    out.push(Shape::Picture { at, part: picture_part(blip, self.rels) });
                }
                if let Some(b) = n.child("txBody") {
                    let mut body_prs: Vec<&Node> = b.child("bodyPr").into_iter().collect();
                    body_prs.extend(chain.iter().filter_map(|p| p.body_pr.as_ref()));
                    let mut levels = parse_levels(b.child("lstStyle"), self.theme);
                    // The shape style's text colour (white on a filled accent shape) comes
                    // before the master's text styles.
                    if let Some(c) = style.and_then(|s| s.child("fontRef")).and_then(|r| self.theme.color_in(r)) {
                        let run = RunStyle { color: Some(c), ..RunStyle::default() };
                        levels = levels_over(&levels, &[Level { run, align: None }; 9]);
                    }
                    for p in &chain {
                        levels = levels_over(&levels, &p.levels);
                    }
                    if let Some(t) = self.template {
                        levels = levels_over(&levels, &t.tx[tx_index(ph.map(|p| p.attr("type").unwrap_or("")))]);
                    }
                    out.push(Shape::Text { at: text_at, body: text_body(b, &body_prs, &levels, self.theme) });
                }
            }
        }
    }

    /// A shape's outline, fill and line, from its own properties (`spPr`) and else its style
    /// (`p:style`, which points into the theme's fill and line styles).
    fn geom(&self, at: Emu, xfrm: Option<&Node>, sppr: Option<&Node>, style: Option<&Node>) -> Geom {
        let prst = sppr.and_then(|p| p.child("prstGeom"));
        let name = prst.and_then(|g| g.attr("prst")).unwrap_or("rect");
        let (geometry, adjust) = match (sppr.and_then(|p| p.child("custGeom")), prst) {
            (Some(c), _) => (Some(drawing::from_xml(c)), Vec::new()),
            (None, g) => (drawing::preset(name), drawing::adjust_values(g.and_then(|g| g.child("avLst")))),
        };
        let rect = name == "rect" && sppr.and_then(|p| p.child("custGeom")).is_none();
        let outline = geometry.map(|g| g.build(at.w as f64, at.h as f64, &adjust)).unwrap_or_default();
        let style_ref = |k: &str| style.and_then(|s| s.child(k)).map(|r| (r.int("idx").unwrap_or(0), self.theme.color_in(r)));
        let fill = match sppr.and_then(|p| self.theme.paint(p, None)) {
            Some(own) => own,
            None => style_ref("fillRef").and_then(|(i, c)| self.theme.style_fill(i, c)).flatten(),
        };
        let line = self.line(sppr.and_then(|p| p.child("ln")), style_ref("lnRef"));
        let rot = xfrm.and_then(|x| x.int("rot")).unwrap_or(0) as f64 / 60000.0;
        let flip = |k: &str| xfrm.is_some_and(|x| on_off_attr(x.attr(k)));
        Geom { at, rot: rot.rem_euclid(360.0), flip_h: flip("flipH"), flip_v: flip("flipV"), outline, rect, fill, line }
    }

    /// The line `ln` sets, over the theme line style `style` (index and colour) refers to.
    fn line(&self, ln: Option<&Node>, style: Option<(i64, Option<Color>)>) -> Option<Line> {
        let theme_ln = style.filter(|(i, _)| *i > 0).and_then(|(i, c)| Some((self.theme.lines.get(i as usize - 1)?, c)));
        let paint_of = |l: &Node, ph| self.theme.paint(l, ph);
        let color = match ln.and_then(|l| paint_of(l, None)) {
            Some(own) => own?.average(),
            None => match theme_ln {
                Some((l, ph)) => paint_of(l, ph).flatten().map(|p| p.average()).or(ph)?,
                None => return None,
            },
        };
        let width = ln.and_then(|l| l.int("w")).or_else(|| theme_ln.and_then(|(l, _)| l.int("w"))).unwrap_or(9525).max(0);
        let dash = ln
            .and_then(|l| l.path(&["prstDash"]))
            .or_else(|| theme_ln.and_then(|(l, _)| l.child("prstDash")))
            .and_then(|d| d.attr("val"))
            .map_or(Dash::Solid, |v| match v {
                "solid" => Dash::Solid,
                "dot" | "sysDot" => Dash::Dot,
                v if v.contains("Dot") => Dash::DashDot,
                _ => Dash::Dash,
            });
        let end = |k: &str| ln.and_then(|l| l.child(k)).and_then(|e| e.attr("type")).is_some_and(|t| t != "none");
        Some(Line { color, width, dash, head: end("headEnd"), tail: end("tailEnd") })
    }
}

/// An `on`/`off` attribute that is off when missing.
fn on_off_attr(v: Option<&str>) -> bool {
    matches!(v, Some("1" | "true" | "on"))
}

/// Shows the parent's shapes unless `root` says `showMasterSp="0"`.
fn shows_parent_shapes(root: &Node) -> bool {
    on_off(root.attr("showMasterSp"))
}

/// Lays `body` out inside `r` (window pixels). `factor` is device pixels per 96-dpi pixel,
/// `scale` device pixels per EMU.
fn draw_text(f: &mut Frame, body: &TextBody, r: Rect, factor: f32, scale: f64, m: &dyn Measure) {
    let [l, t, rt, b] = body.insets.map(|v| (v as f64 * scale).round() as i32);
    let (x, w) = (r.x + l, (r.w - l - rt).max(1));
    let inner_h = r.h - t - b;
    let laid: Vec<_> = body
        .paras
        .iter()
        .map(|p| {
            let atoms: Vec<Atom> = p
                .runs
                .iter()
                .map(|run| match run {
                    Run::Text(t, s) => Atom::Text(t.clone(), s.text_style(factor)),
                    Run::Break => Atom::Break,
                })
                .collect();
            (rich::layout(&atoms, w, &p.mark.text_style(factor), m), p.align)
        })
        .collect();
    let total: i32 = laid.iter().map(|(lines, _)| rich::height(lines)).sum();
    let mut y = r.y
        + t
        + match body.anchor {
            Anchor::Top => 0,
            Anchor::Middle => (inner_h - total) / 2,
            Anchor::Bottom => inner_h - total,
        };
    for (lines, align) in &laid {
        y = rich::emit(lines, x, y, w, *align, &mut f.items, |_, _| {});
    }
}

impl PptxSlides {
    /// The template of part `name` (a layout or a master), read once.
    fn template(&mut self, name: &str) -> Rc<Template> {
        if let Some(t) = self.templates.get(name) {
            return t.clone();
        }
        // Guard against a package whose layout and master point at each other.
        self.templates.insert(name.to_string(), Rc::new(Template::default()));
        let rels = self.pkg.rels(name);
        let parent_part = rels.values().find(|r| r.kind == "slideMaster" && !r.external).map(|r| r.target.clone());
        let theme_part = rels.values().find(|r| r.kind == "theme" && !r.external).map(|r| r.target.clone());
        let parent = parent_part.filter(|p| p != name).map(|p| self.template(&p));
        let theme = match (theme_part, &parent) {
            (Some(t), _) => Rc::new(self.pkg.xml(&t).map(|r| Theme::parse(&r)).unwrap_or_default()),
            (None, Some(p)) => p.theme.clone(),
            (None, None) => Rc::default(),
        };
        let root = self.pkg.xml(name).unwrap_or_default();
        let theme = match root.child("clrMap") {
            Some(m) => Rc::new(theme.mapped(m)),
            None => theme,
        };
        let background = background(&root, &theme, &rels).or_else(|| parent.as_ref().and_then(|p| p.background.clone()));

        let tx = match root.child("txStyles") {
            Some(s) => ["titleStyle", "bodyStyle", "otherStyle"].map(|k| parse_levels(s.child(k), &theme)),
            None => parent.as_ref().map(|p| p.tx).unwrap_or_default(),
        };
        let mut placeholders = Vec::new();
        let mut shapes = match &parent {
            Some(p) if shows_parent_shapes(&root) => p.shapes.clone(),
            _ => Vec::new(),
        };
        if let Some(tree) = root.path(&["cSld", "spTree"]) {
            for n in tree.elems() {
                let Some(ph) = ph_of(n) else { continue };
                let body = n.child("txBody");
                placeholders.push(Ph {
                    ty: ph.attr("type").unwrap_or("").to_string(),
                    idx: ph.attr("idx").map(str::to_string),
                    at: n.path(&["spPr", "xfrm"]).and_then(xfrm),
                    body_pr: body.and_then(|b| b.child("bodyPr")).cloned(),
                    levels: parse_levels(body.and_then(|b| b.child("lstStyle")), &theme),
                });
            }
            Reader { theme: &theme, rels: &rels, template: None }.tree(tree, &mut shapes, Transform::IDENTITY, 0);
        }
        let t = Rc::new(Template { background, theme, placeholders, tx, shapes, parent });
        self.templates.insert(name.to_string(), t.clone());
        t
    }

    fn slide(&mut self, i: usize) -> &SlideModel {
        if self.slides[i].parsed.is_none() {
            let part = self.slides[i].part.clone();
            let rels = self.pkg.rels(&part);
            let layout = rels.values().find(|r| r.kind == "slideLayout" && !r.external).map(|r| r.target.clone());
            let template = layout.map(|l| self.template(&l)).unwrap_or_default();
            let root = self.pkg.xml(&part).unwrap_or_default();
            let mut shapes = Vec::new();
            if let Some(tree) = root.path(&["cSld", "spTree"]) {
                Reader { theme: &template.theme, rels: &rels, template: Some(&template) }.tree(tree, &mut shapes, Transform::IDENTITY, 0);
            }
            let background = background(&root, &template.theme, &rels)
                .or_else(|| template.background.clone())
                .unwrap_or(Background::Paint(Paint::Solid(Color::WHITE)));
            let under = shows_parent_shapes(&root).then_some(template);
            self.slides[i].parsed = Some(SlideModel { background, under, shapes });
        }
        self.slides[i].parsed.as_ref().expect("parsed above")
    }
}

impl PageSource for PptxSlides {
    const KIND: &'static str = "pptx";
    const VIEW_KEY: &'static str = "pptx";

    /// Decoded pictures are kept only while their slides stay on screen, so scrolling
    /// through a deck of photos does not pile them all up in RAM.
    fn visible_changed(&mut self, _pages: std::ops::Range<usize>) {
        self.pictures.clear();
    }

    fn end_frame(&mut self) {
        self.pictures.end_view();
    }

    fn draw_text(&mut self, f: &mut Frame, placed: &PlacedPage, scale: f64, m: &dyn Measure) {
        let factor = (scale * EMU_PER_PX) as f32;
        let page = placed.rect;
        self.slide(placed.index);
        let slide = self.slides[placed.index].parsed.as_ref().expect("parsed above");
        let under = slide.under.as_deref().map(|t| t.shapes.as_slice()).unwrap_or_default();
        for shape in under.iter().chain(&slide.shapes) {
            if let Shape::Text { at, body } = shape {
                let x0 = page.x + (at.x as f64 * scale).round() as i32;
                let y0 = page.y + (at.y as f64 * scale).round() as i32;
                let x1 = page.x + ((at.x + at.w) as f64 * scale).round() as i32;
                let y1 = page.y + ((at.y + at.h) as f64 * scale).round() as i32;
                draw_text(f, body, Rect::new(x0, y0, x1 - x0, y1 - y0), factor, scale, m);
            }
        }
    }

    fn draw_page(&mut self, f: &mut Frame, placed: &PlacedPage, scale: f64, _window: Size, m: &dyn Measure) {
        // Device pixels per 96-dpi pixel of the slide, which is what run styles scale by.
        let factor = (scale * EMU_PER_PX) as f32;
        let label = RunStyle { size_pt: Some(9.0), ..RunStyle::default() }.text_style(factor);
        let page = placed.rect;
        let to_px = |e: Emu| {
            let x0 = page.x + (e.x as f64 * scale).round() as i32;
            let y0 = page.y + (e.y as f64 * scale).round() as i32;
            let x1 = page.x + ((e.x + e.w) as f64 * scale).round() as i32;
            let y1 = page.y + ((e.y + e.h) as f64 * scale).round() as i32;
            Rect::new(x0, y0, x1 - x0, y1 - y0)
        };
        self.slide(placed.index);
        let PptxSlides { pkg, slides, pictures, .. } = self;
        let slide = slides[placed.index].parsed.as_ref().expect("parsed above");
        // Pictures' transparency is laid over the slide's colour, or white under a picture.
        let base = match &slide.background {
            Background::Paint(p) => p.average(),
            Background::Picture(_) => Color::WHITE,
        };
        f.fill(page, base);
        if let Background::Paint(p @ Paint::Linear { .. }) = &slide.background {
            let (w, h) = (page.w as f32, page.h as f32);
            let segs = vec![Seg::Move(0.0, 0.0), Seg::Line(w, 0.0), Seg::Line(w, h), Seg::Line(0.0, h), Seg::Close];
            f.items.push(Item::Shape { rect: page, shape: Arc::new(Vector { segs, fill: Some(p.brush(w, h)), pen: None }) });
        }
        if let Background::Picture(part) = &slide.background {
            let size = Size { width: page.w.max(1), height: page.h.max(1) };
            // Until it is decoded (or if it can't be), the slide shows plain white.
            if let Picture::Ready(bitmap) = pictures.get(part, size, base, || pkg.read(part)) {
                f.items.push(Item::Bitmap { rect: page, bitmap });
            }
        }
        let under = slide.under.as_deref().map(|t| t.shapes.as_slice()).unwrap_or_default();
        for shape in under.iter().chain(&slide.shapes) {
            match shape {
                Shape::Geom(g) => draw_geom(f, g, page, scale),
                Shape::Text { at, body } => draw_text(f, body, to_px(*at), factor, scale, m),
                Shape::Picture { at, part } => {
                    let r = to_px(*at);
                    let size = Size { width: r.w.max(1), height: r.h.max(1) };
                    let pic = match part {
                        Some(p) => pictures.get(p, size, base, || pkg.read(p)),
                        None => Picture::Failed,
                    };
                    match pic {
                        Picture::Ready(bitmap) => f.items.push(Item::Bitmap { rect: r, bitmap }),
                        // Its box is the slide's background until the picture is ready.
                        Picture::Loading => {}
                        Picture::Failed => flow::placeholder(f, r, "Picture", label),
                    }
                }
                Shape::Placeholder { at, label: text } => flow::placeholder(f, to_px(*at), text, label),
            }
        }
    }
}

/// Draws a shape: a plain fill when it is an unturned solid rectangle with no line, otherwise
/// a smooth-edged outline per path, with arrowheads on open paths whose line asks for them.
fn draw_geom(f: &mut Frame, g: &Geom, page: Rect, scale: f64) {
    let px = |e: i64| (e as f64 * scale).round() as i32;
    let r = Rect::new(page.x + px(g.at.x), page.y + px(g.at.y), px(g.at.x + g.at.w) - px(g.at.x), px(g.at.y + g.at.h) - px(g.at.y));
    if let (true, Some(Paint::Solid(c)), None) = (g.rect && g.rot % 180.0 == 0.0, &g.fill, g.line) {
        f.fill(r, *c);
        return;
    }
    // Shape units to pixels relative to `r`: flipped, then turned about the shape's centre.
    let (w, h) = (g.at.w as f64, g.at.h as f64);
    let (sin, cos) = g.rot.to_radians().sin_cos();
    let (ox, oy) = (page.x as f64 + g.at.x as f64 * scale - r.x as f64, page.y as f64 + g.at.y as f64 * scale - r.y as f64);
    let map = |x: f64, y: f64| -> (f32, f32) {
        let x = if g.flip_h { w - x } else { x } - w / 2.0;
        let y = if g.flip_v { h - y } else { y } - h / 2.0;
        let (x, y) = (x * cos - y * sin + w / 2.0, x * sin + y * cos + h / 2.0);
        ((ox + x * scale) as f32, (oy + y * scale) as f32)
    };
    let pen = g.line.map(|l| Pen { color: l.color, width: ((l.width as f64 * scale) as f32).max(1.0), dash: l.dash });
    for path in &g.outline.paths {
        let segs: Vec<Seg> = path
            .steps
            .iter()
            .map(|s| match *s {
                Step::Move(x, y) => {
                    let (x, y) = map(x, y);
                    Seg::Move(x, y)
                }
                Step::Line(x, y) => {
                    let (x, y) = map(x, y);
                    Seg::Line(x, y)
                }
                Step::Cubic(c) => {
                    let (a, b, e) = (map(c[0], c[1]), map(c[2], c[3]), map(c[4], c[5]));
                    Seg::Cubic([a.0, a.1, b.0, b.1, e.0, e.1])
                }
                Step::Close => Seg::Close,
            })
            .collect();
        let fill = match (path.fill, &g.fill) {
            (FillMode::None, _) | (_, None) => None,
            (mode, Some(p)) => Some(p.shaded(mode).brush(r.w as f32, r.h as f32)),
        };
        let stroke = pen.filter(|_| path.stroke);
        if fill.is_none() && stroke.is_none() {
            continue;
        }
        if let (Some(l), Some(pen)) = (g.line, stroke) {
            if !segs.iter().any(|s| *s == Seg::Close) {
                arrowheads(f, r, &segs, l, pen);
            }
        }
        f.items.push(Item::Shape { rect: r, shape: Arc::new(Vector { segs, fill, pen: stroke }) });
    }
}

/// Filled triangles at an open path's start (`head`) and end (`tail`), pointing outwards.
fn arrowheads(f: &mut Frame, r: Rect, segs: &[Seg], l: Line, pen: Pen) {
    let point = |s: &Seg| match *s {
        Seg::Move(x, y) | Seg::Line(x, y) => Some((x, y)),
        Seg::Cubic(c) => Some((c[4], c[5])),
        Seg::Close => None,
    };
    // Each end with the point it is approached from: its neighbour, or a curve's control point.
    let mut ends = Vec::new();
    if l.head {
        if let (Some(a), Some(b)) = (segs.first().and_then(point), segs.get(1)) {
            let toward = match *b {
                Seg::Cubic(c) => (c[0], c[1]),
                _ => point(b).unwrap_or(a),
            };
            ends.push((a, toward));
        }
    }
    if l.tail && segs.len() >= 2 {
        let last = &segs[segs.len() - 1];
        if let Some(e) = point(last) {
            let toward = match *last {
                Seg::Cubic(c) => (c[2], c[3]),
                _ => point(&segs[segs.len() - 2]).unwrap_or(e),
            };
            ends.push((e, toward));
        }
    }
    let len = (pen.width * 3.0).max(6.0);
    for (tip, toward) in ends {
        let (dx, dy) = (tip.0 - toward.0, tip.1 - toward.1);
        let d = (dx * dx + dy * dy).sqrt();
        if d < 0.01 {
            continue;
        }
        let (ux, uy) = (dx / d, dy / d);
        let (bx, by) = (tip.0 - ux * len, tip.1 - uy * len);
        let half = len / 2.0;
        let segs = vec![
            Seg::Move(tip.0, tip.1),
            Seg::Line(bx - uy * half, by + ux * half),
            Seg::Line(bx + uy * half, by - ux * half),
            Seg::Close,
        ];
        f.items.push(Item::Shape { rect: r, shape: Arc::new(Vector { segs, fill: Some(Brush::Solid(l.color)), pen: None }) });
    }
}
