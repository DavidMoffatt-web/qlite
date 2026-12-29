//! OpenDocument presentations (.odp, .otp), drawn with the PowerPoint slide renderer: each
//! slide's text boxes, pictures and shapes are read into the same slide model, so stacking,
//! zoom, text layout and shape drawing are PowerPoint's.
//!
//! The package is a zip like OOXML: content.xml holds every slide, styles.xml the master
//! pages and the named styles. A style's properties are looked up through its parents, the
//! slide's own automatic styles first. The master's decoration shapes are drawn under each
//! slide; its placeholders ("Click to add title") are not. Gradients show their first
//! colour, tables and charts are labelled boxes, and rotated shapes are drawn level.

use crate::cut::Cut;
use std::{collections::HashMap, path::Path, rc::Rc};

use super::{
    drawing, family_for, Align, Anchor, Background, Color, Dash, Document, Emu, Format, Geom, Line, OpenContext,
    PageStack, PagedDocument, Paint, Para, PptxSlides, Run, RunStyle, Shape, SlideModel, SlideSlot, Template, TextBody, DEFAULT_INSETS,
    DEFAULT_PT, SLIDE_SIDE,
};
use crate::documents::{
    flow::hex_color,
    ooxml::{Child, Node, Package, PartError},
    page_stack::{PageSource, PlacedPage},
    Frame, Measure, Size,
};

pub const EXTENSIONS: &[&str] = &["odp", "otp"];

pub const FORMAT: Format = Format { name: "odp", extensions: EXTENSIONS, folders: false, open };

/// A4 landscape-ish 28 x 15.75 cm (LibreOffice's 16:9 default), when the file does not say.
const DEFAULT_SIZE: (i64, i64) = (10_080_000, 5_670_000);
/// Parent chains longer than this are cut (a style that names itself).
const MAX_CHAIN: usize = 12;
/// Groups nested deeper than this are not drawn.
const MAX_DEPTH: usize = 16;
/// Most slides read.
const MAX_SLIDES: usize = 2000;
/// Most shapes kept across the deck, masters counted once: later ones are not drawn.
const MAX_SHAPES: usize = 100_000;

fn open(path: &Path, ctx: &OpenContext) -> Result<Box<dyn Document>, String> {
    let mut pkg = Package::open(path).map_err(|_| "This isn't an OpenDocument file, or it is damaged".to_string())?;
    let content = pkg.xml_part("content.xml").map_err(PartError::reason)?;
    let styles_xml = pkg.xml("styles.xml").unwrap_or_default();
    let deck = Deck::new(&content, &styles_xml);
    let pres = content.path(&["body", "presentation"]).ok_or("This presentation has no slides")?;
    let mut slides = Vec::new();
    let mut masters = HashMap::new();
    let mut shapes_left = MAX_SHAPES;
    for page in pres.elems().filter(|n| n.name == "page").take(MAX_SLIDES) {
        slides.push(SlideSlot { part: String::new(), parsed: Some(deck.slide(page, &mut masters, &mut shapes_left)) });
    }
    if slides.is_empty() {
        return Err("This presentation has no slides".to_string());
    }
    let size = deck.size;
    let stack = PageStack::new(slides.iter().map(|_| (size.0 as f32, size.1 as f32)));
    let inner = PptxSlides { pkg, slides, templates: HashMap::new(), pictures: crate::documents::pictures::Pictures::new(ctx.host) };
    Ok(Box::new(PagedDocument::new(stack, OdpSlides(inner))))
}

/// The slides of an .odp, every one parsed up front (they all come from content.xml).
pub struct OdpSlides(PptxSlides);

impl PageSource for OdpSlides {
    const KIND: &'static str = "odp";
    // Fill or fit is remembered with PowerPoint's.
    const VIEW_KEY: &'static str = "pptx";

    fn draw_page(&mut self, f: &mut Frame, placed: &PlacedPage, scale: f64, window: Size, m: &dyn Measure) {
        self.0.draw_page(f, placed, scale, window, m)
    }
    fn draw_text(&mut self, f: &mut Frame, placed: &PlacedPage, scale: f64, m: &dyn Measure) {
        self.0.draw_text(f, placed, scale, m)
    }
    fn visible_changed(&mut self, pages: std::ops::Range<usize>) {
        self.0.visible_changed(pages)
    }
    fn end_frame(&mut self) {
        self.0.end_frame()
    }
}

/// A length ("2.5cm", "1in", "12pt", "3mm") in EMU.
fn emu(v: &str) -> Option<i64> {
    let v = v.trim();
    let split = v.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(v.len());
    let n: f64 = v.cut(..split).trim().parse().ok()?;
    let per = match v.cut(split..) {
        "cm" => 360_000.0,
        "mm" => 36_000.0,
        "in" | "inch" => 914_400.0,
        "pt" => 12_700.0,
        "pc" => 152_400.0,
        "px" => 9_525.0,
        _ => return None,
    };
    let e = n * per;
    e.is_finite().then_some(e as i64)
}

/// A colour as ODF writes it: "#1f3864".
fn odf_color(v: &str) -> Option<Color> {
    hex_color(v.trim().trim_start_matches('#'))
}

/// Every value of attribute `key` (local name): a frame has `draw:style-name` and
/// `presentation:style-name`, which the tree keeps as two "style-name" entries.
fn attrs<'a>(n: &'a Node, key: &'a str) -> impl Iterator<Item = &'a str> + 'a {
    n.attrs.iter().filter(move |(k, _)| k == key).map(|(_, v)| v.as_str())
}

/// Named styles: one map for what content.xml refers to (its automatic styles over the
/// shared ones), one for the master pages in styles.xml.
struct Deck {
    content: HashMap<String, Node>,
    master: HashMap<String, Node>,
    /// The default graphic style: LibreOffice's shape fill and line come from it.
    default_graphic: Option<Node>,
    masters: HashMap<String, Node>,
    size: (i64, i64),
}

impl Deck {
    fn new(content: &Node, styles: &Node) -> Deck {
        let mut shared = HashMap::new();
        let mut default_graphic = None;
        if let Some(s) = styles.child("styles") {
            for st in s.elems() {
                if st.name == "style" {
                    if let Some(name) = st.attr("name") {
                        shared.insert(name.to_string(), st.clone());
                    }
                } else if st.name == "default-style" && st.attr("family") == Some("graphic") {
                    default_graphic = Some(st.clone());
                }
            }
        }
        let collect = |root: &Node, into: &mut HashMap<String, Node>| {
            if let Some(a) = root.child("automatic-styles") {
                for st in a.elems().filter(|n| n.name == "style") {
                    if let Some(name) = st.attr("name") {
                        into.insert(name.to_string(), st.clone());
                    }
                }
            }
        };
        let mut content_styles = shared.clone();
        collect(content, &mut content_styles);
        let mut master_styles = shared;
        collect(styles, &mut master_styles);
        let masters: HashMap<String, Node> = styles
            .child("master-styles")
            .map(|m| m.elems().filter(|n| n.name == "master-page").filter_map(|n| Some((n.attr("name")?.to_string(), n.clone()))).collect())
            .unwrap_or_default();
        // The slide size: the first master's page layout.
        let layout = masters.values().next().and_then(|m| m.attr("page-layout-name"));
        let size = styles
            .child("automatic-styles")
            .and_then(|a| a.elems().find(|n| n.name == "page-layout" && layout.is_none_or(|l| n.attr("name") == Some(l))))
            .and_then(|l| l.child("page-layout-properties"))
            .and_then(|p| Some((emu(p.attr("page-width")?)?, emu(p.attr("page-height")?)?)))
            .filter(|(w, h)| SLIDE_SIDE.contains(w) && SLIDE_SIDE.contains(h))
            .unwrap_or(DEFAULT_SIZE);
        Deck { content: content_styles, master: master_styles, default_graphic, masters, size }
    }

    /// Property `key` of the `props` element ("graphic-properties", "text-properties"...)
    /// of the first of `names` that sets it, through each one's parents.
    fn prop<'a>(&'a self, map: &'a HashMap<String, Node>, names: &[&str], props: &str, key: &str) -> Option<&'a str> {
        for name in names {
            let mut cur = map.get(*name);
            for _ in 0..MAX_CHAIN {
                let Some(st) = cur else { break };
                if let Some(v) = st.child(props).and_then(|p| p.attr(key)) {
                    return Some(v);
                }
                cur = st.attr("parent-style-name").and_then(|p| map.get(p));
            }
        }
        if props == "graphic-properties" {
            return self.default_graphic.as_ref().and_then(|d| d.child(props)).and_then(|p| p.attr(key));
        }
        None
    }

    /// Slide `page`. A master's shapes are read once, into `masters` by name, and shared by
    /// every slide that uses it (as a pptx layout is), so a busy master costs its size once
    /// rather than once a slide. Shapes past `shapes_left` are dropped.
    fn slide(&self, page: &Node, masters: &mut HashMap<String, Rc<Template>>, shapes_left: &mut usize) -> SlideModel {
        let name = page.attr("master-page-name");
        let master = name.and_then(|m| self.masters.get(m));
        let under = name.zip(master).map(|(name, m)| {
            masters
                .entry(name.to_string())
                .or_insert_with(|| {
                    let mut shapes = Vec::new();
                    Reader { deck: self, map: &self.master, in_master: true }.tree(m, &mut shapes, 0);
                    shapes.truncate(*shapes_left);
                    *shapes_left -= shapes.len();
                    Rc::new(Template { shapes, ..Template::default() })
                })
                .clone()
        });
        let mut shapes = Vec::new();
        Reader { deck: self, map: &self.content, in_master: false }.tree(page, &mut shapes, 0);
        shapes.truncate(*shapes_left);
        *shapes_left -= shapes.len();
        let background = self
            .background(&self.content, page)
            .or_else(|| master.and_then(|m| self.background(&self.master, m)))
            .unwrap_or(Background::Paint(Paint::Solid(Color::WHITE)));
        SlideModel { background, under, shapes }
    }

    fn background(&self, map: &HashMap<String, Node>, page: &Node) -> Option<Background> {
        let names: Vec<&str> = attrs(page, "style-name").collect();
        let get = |k: &str| self.prop(map, &names, "drawing-page-properties", k);
        match get("fill")? {
            "solid" | "gradient" => get("fill-color").and_then(odf_color).map(|c| Background::Paint(Paint::Solid(c))),
            _ => None,
        }
    }
}

struct Reader<'a> {
    deck: &'a Deck,
    map: &'a HashMap<String, Node>,
    in_master: bool,
}

impl Reader<'_> {
    fn tree(&self, parent: &Node, out: &mut Vec<Shape>, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        for n in parent.elems() {
            match n.name.as_str() {
                "g" => self.tree(n, out, depth + 1),
                "frame" => self.frame(n, out),
                "custom-shape" | "rect" | "ellipse" | "circle" | "line" | "connector" | "polygon" | "polyline" | "path" => self.shape(n, out),
                _ => {}
            }
        }
    }

    fn at(n: &Node) -> Option<Emu> {
        Some(Emu::new(emu(n.attr("x")?)?, emu(n.attr("y")?)?, emu(n.attr("width")?)?.max(0), emu(n.attr("height")?)?.max(0)))
    }

    fn names(n: &Node) -> Vec<&str> {
        let mut v: Vec<&str> = attrs(n, "style-name").collect();
        v.extend(attrs(n, "text-style-name"));
        v
    }

    fn frame(&self, n: &Node, out: &mut Vec<Shape>) {
        let placeholder = n.attr("class").is_some();
        if self.in_master && placeholder {
            return; // the master's "Click to add..." boxes
        }
        let Some(at) = Self::at(n) else { return };
        let names = Self::names(n);
        for c in n.elems() {
            match c.name.as_str() {
                "text-box" => {
                    if n.attr("placeholder") == Some("true") && c.elems().next().is_none() {
                        return;
                    }
                    out.push(Shape::Text { at, body: self.body(c, &names, Anchor::Top) });
                    return;
                }
                "image" => {
                    out.push(Shape::Picture { at, part: c.attr("href").filter(|h| !h.contains("://")).map(|h| h.trim_start_matches("./").to_string()) });
                    return;
                }
                "object" | "object-ole" => {
                    // LibreOffice keeps a picture of the object beside it in the same frame.
                    if let Some(img) = n.child("image") {
                        out.push(Shape::Picture { at, part: img.attr("href").map(|h| h.trim_start_matches("./").to_string()) });
                    } else {
                        out.push(Shape::Placeholder { at, label: "Embedded object" });
                    }
                    return;
                }
                "table" => {
                    out.push(Shape::Placeholder { at, label: "Table" });
                    return;
                }
                "plugin" => {
                    out.push(Shape::Placeholder { at, label: "Media" });
                    return;
                }
                _ => {}
            }
        }
    }

    fn shape(&self, n: &Node, out: &mut Vec<Shape>) {
        let names = Self::names(n);
        let graphic = |k: &str| self.deck.prop(self.map, &names, "graphic-properties", k);
        let line_like = matches!(n.name.as_str(), "line" | "connector");
        let at = if line_like {
            let (Some(x1), Some(y1), Some(x2), Some(y2)) = (n.attr("x1").and_then(emu), n.attr("y1").and_then(emu), n.attr("x2").and_then(emu), n.attr("y2").and_then(emu)) else { return };
            Emu::new(x1.min(x2), y1.min(y2), x2.saturating_sub(x1).saturating_abs(), y2.saturating_sub(y1).saturating_abs())
        } else {
            let Some(at) = Self::at(n) else { return };
            at
        };
        let (flip_h, flip_v) = if line_like {
            let num = |k: &str| n.attr(k).and_then(emu).unwrap_or(0);
            (num("x2") < num("x1"), num("y2") < num("y1"))
        } else {
            (false, false)
        };
        let kind = match n.name.as_str() {
            "custom-shape" => n.child("enhanced-geometry").and_then(|g| g.attr("type")).map_or("rect", preset_for),
            "ellipse" | "circle" => "ellipse",
            "line" | "connector" => "line",
            _ => "rect",
        };
        let outline = drawing::preset(kind).map(|g| g.build(at.w as f64, at.h as f64, &[])).unwrap_or_default();
        let fill = if line_like {
            None
        } else {
            match graphic("fill") {
                Some("none") => None,
                Some("bitmap" | "hatch") | None if graphic("fill-color").is_none() => None,
                _ => graphic("fill-color").and_then(odf_color).map(Paint::Solid),
            }
        };
        let line = match graphic("stroke") {
            Some("none") => None,
            stroke => Some(Line {
                color: graphic("stroke-color").and_then(odf_color).unwrap_or(Color::BLACK),
                width: graphic("stroke-width").and_then(emu).filter(|w| *w > 0).unwrap_or(9_525),
                dash: if stroke == Some("dash") { Dash::Dash } else { Dash::Solid },
                head: graphic("marker-start").is_some_and(|m| !m.is_empty()),
                tail: graphic("marker-end").is_some_and(|m| !m.is_empty()),
            }),
        };
        let rect = kind == "rect";
        let geom = Geom { at, rot: 0.0, flip_h, flip_v, outline, rect, fill, line };
        let text_at = match geom.outline.text_rect {
            Some([l, t, r, b]) if !rect => Emu::new(at.x.saturating_add(l as i64), at.y.saturating_add(t as i64), (r - l).max(0.0) as i64, (b - t).max(0.0) as i64),
            _ => at,
        };
        if geom.fill.is_some() || geom.line.is_some() {
            out.push(Shape::Geom(Rc::new(geom)));
        }
        if n.elems().any(|c| c.name == "p" || c.name == "list") {
            out.push(Shape::Text { at: text_at, body: self.body(n, &names, Anchor::Middle) });
        }
    }

    /// The paragraphs in `n` (a text box, or a shape with text), styled from `names` (the
    /// frame's styles) under each paragraph's and span's own.
    fn body(&self, n: &Node, names: &[&str], default_anchor: Anchor) -> TextBody {
        let graphic = |k: &str| self.deck.prop(self.map, names, "graphic-properties", k);
        let anchor = match graphic("textarea-vertical-align") {
            Some("middle") => Anchor::Middle,
            Some("bottom") => Anchor::Bottom,
            Some("top") => Anchor::Top,
            _ => default_anchor,
        };
        let pad = |k: &str, d: i64| graphic(k).and_then(emu).unwrap_or(d);
        let insets = [pad("padding-left", DEFAULT_INSETS[0]), pad("padding-top", DEFAULT_INSETS[1]), pad("padding-right", DEFAULT_INSETS[2]), pad("padding-bottom", DEFAULT_INSETS[3])];
        let base = self.run(names, RunStyle { size_pt: Some(DEFAULT_PT), color: Some(Color::BLACK), ..RunStyle::default() });
        let mut paras = Vec::new();
        self.paras(n, names, base, 0, &mut paras);
        TextBody { paras, insets, anchor }
    }

    fn paras(&self, n: &Node, names: &[&str], base: RunStyle, level: usize, out: &mut Vec<Para>) {
        for c in n.elems() {
            match c.name.as_str() {
                "p" | "h" => out.push(self.para(c, names, base, level)),
                "list" if level < 9 => {
                    for item in c.elems().filter(|i| i.name == "list-item" || i.name == "list-header") {
                        self.paras(item, names, base, level + 1, out);
                    }
                }
                _ => {}
            }
        }
    }

    fn para(&self, p: &Node, names: &[&str], base: RunStyle, level: usize) -> Para {
        let own: Vec<&str> = attrs(p, "style-name").collect();
        let style = self.run(&own, base);
        let align = self
            .deck
            .prop(self.map, &own, "paragraph-properties", "text-align")
            .or_else(|| self.deck.prop(self.map, names, "paragraph-properties", "text-align"))
            .or_else(|| self.deck.prop(self.map, names, "graphic-properties", "textarea-horizontal-align"))
            .map_or(Align::Left, |a| match a {
                "center" => Align::Center,
                "end" | "right" => Align::Right,
                _ => Align::Left,
            });
        let mut runs = Vec::new();
        if level > 0 {
            runs.push(Run::Text(format!("{}\u{2022} ", "    ".repeat(level - 1)), style));
        }
        self.runs(p, style, &mut runs, 0);
        Para { align, runs, mark: style }
    }

    fn runs(&self, n: &Node, style: RunStyle, out: &mut Vec<Run>, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        for c in &n.children {
            match c {
                Child::Text(t) => out.push(Run::Text(t.clone(), style)),
                Child::Elem(e) => match e.name.as_str() {
                    "span" => {
                        let own: Vec<&str> = attrs(e, "style-name").collect();
                        self.runs(e, self.run(&own, style), out, depth + 1);
                    }
                    "a" | "meta" => self.runs(e, style, out, depth + 1),
                    "s" => out.push(Run::Text(" ".repeat(e.int("c").unwrap_or(1).clamp(1, 64) as usize), style)),
                    "tab" => out.push(Run::Text("    ".to_string(), style)),
                    "line-break" => out.push(Run::Break),
                    _ => {}
                },
            }
        }
    }

    /// `base` with the text properties `names` set.
    fn run(&self, names: &[&str], base: RunStyle) -> RunStyle {
        let get = |k: &str| self.deck.prop(self.map, names, "text-properties", k);
        RunStyle {
            bold: get("font-weight").map(|w| w == "bold" || w.parse::<u32>().is_ok_and(|n| n >= 600)),
            italic: get("font-style").map(|s| s == "italic" || s == "oblique"),
            underline: get("text-underline-style").map(|u| u != "none"),
            size_pt: get("font-size").and_then(|s| {
                if let Some(pc) = s.strip_suffix('%') {
                    pc.parse::<f32>().ok().map(|p| base.size_pt.unwrap_or(DEFAULT_PT) * p / 100.0)
                } else {
                    emu(s).map(|e| e as f32 / 12_700.0)
                }
            }),
            color: get("color").and_then(odf_color),
            family: get("font-family").or_else(|| get("font-name")).map(family_for),
        }
        .over(base)
    }
}

/// The DrawingML preset closest to a LibreOffice shape type.
fn preset_for(t: &str) -> &'static str {
    match t {
        "ellipse" | "circle" | "ring" => "ellipse",
        "round-rectangle" | "round-square" => "roundRect",
        "isosceles-triangle" => "triangle",
        "right-triangle" => "rtTriangle",
        "diamond" | "flowchart-decision" => "diamond",
        "parallelogram" | "flowchart-data" => "parallelogram",
        "trapezoid" => "trapezoid",
        "pentagon" => "pentagon",
        "hexagon" | "flowchart-preparation" => "hexagon",
        "octagon" => "octagon",
        "right-arrow" => "rightArrow",
        "left-arrow" => "leftArrow",
        "up-arrow" => "upArrow",
        "down-arrow" => "downArrow",
        "left-right-arrow" => "leftRightArrow",
        "star4" => "star4",
        "star5" => "star5",
        "star6" => "star6",
        "star8" => "star8",
        "heart" => "heart",
        "cloud" => "cloudCallout",
        "can" | "flowchart-magnetic-disk" => "can",
        "cube" => "cube",
        "smiley" => "smileyFace",
        "moon" => "moon",
        "sun" => "sun",
        "flowchart-terminator" => "flowChartTerminator",
        "flowchart-process" => "rect",
        "mso-spt100" | "rectangle" | "square" => "rect",
        _ => "rect",
    }
}
