//! PowerPoint decks, rendered natively: slides stacked down the window like PDF
//! pages, each fitted to the window width, scrolled and zoomed the same way.
//!
//! Each slide shows its text boxes, shape fills and pictures, over whatever its layout and
//! master draw; placeholders take their position, insets and text styles from the layout and
//! master. Charts, SmartArt, tables and media are labelled placeholder boxes.
//!
//! Slides are parsed only when they first scroll into view, layouts and masters once each.
//! Stacking comes from [`page_stack`](super::page_stack); package reading, run styles,
//! pictures and placeholders from [`ooxml`](super::ooxml); line breaking from [`rich`](super::rich).
//! Legacy .ppt is not claimed, so it gets a File card.

use std::{collections::HashMap, path::Path, rc::Rc};

use super::{
    flow::{self, family_for, hex_color, Picture, Pictures, RunStyle},
    ooxml::{on_off, Node, Package, PartError, Rel},
    page_stack::{PageSource, PageStack, PagedDocument, PlacedPage},
    rich::{self, Atom},
    Align, Color, Document, Format, Frame, Item, Measure, OpenContext, Rect, Size,
};

pub const EXTENSIONS: &[&str] = &["pptx", "pptm", "ppsx", "ppsm", "potx", "potm"];

pub const FORMAT: Format = Format { name: "pptx", extensions: EXTENSIONS, folders: false, open };

/// EMU per 96-dpi pixel.
const EMU_PER_PX: f64 = 9525.0;

const BG: Color = Color::hex(0x303030);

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
    background: Color,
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
    background: Option<Color>,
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

/// The theme's colour scheme, by scheme name (`accent1`, `dk1`...).
#[derive(Default)]
struct Theme {
    colors: HashMap<String, Color>,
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
        Theme { colors }
    }

    /// A DrawingML colour element (`srgbClr`, `schemeClr`, `sysClr`, `prstClr`).
    fn color(&self, n: &Node) -> Option<Color> {
        if n.name == "schemeClr" {
            let name = match n.attr("val")? {
                "tx1" => "dk1",
                "bg1" => "lt1",
                "tx2" => "dk2",
                "bg2" => "lt2",
                v => v,
            };
            return self.colors.get(name).copied();
        }
        plain_color(n)
    }

    /// The colour inside `n` (a `solidFill`, `bgRef`...).
    fn color_in(&self, n: &Node) -> Option<Color> {
        n.elems().find_map(|c| self.color(c))
    }

    /// A shape's fill from its properties: `Some(None)` when it says no fill.
    fn fill(&self, sppr: &Node) -> Option<Option<Color>> {
        if sppr.child("noFill").is_some() {
            return Some(None);
        }
        sppr.child("solidFill").map(|f| self.color_in(f))
    }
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

#[derive(Clone)]
enum Shape {
    Fill { at: Emu, color: Color },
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
        color: rpr.child("solidFill").and_then(|f| theme.color_in(f)),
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
                        runs.push(Run::Text(r.child("t").map(Node::text).unwrap_or_default(), own.over(inherited)));
                    }
                    "br" => runs.push(Run::Break),
                    _ => {}
                }
            }
            Para {
                align: align(ppr.and_then(|p| p.attr("algn"))).or(level.align).unwrap_or(Align::Left),
                runs,
                mark: p.child("endParaRPr").map(|s| run_style(s, theme)).unwrap_or_default().over(inherited),
            }
        })
        .collect();
    TextBody { paras, insets, anchor }
}

/// The background colour a slide, layout or master sets itself.
fn background(root: &Node, theme: &Theme) -> Option<Color> {
    let bg = root.path(&["cSld", "bg"])?;
    if let Some(fill) = bg.path(&["bgPr", "solidFill"]) {
        return theme.color_in(fill);
    }
    bg.child("bgRef").and_then(|r| theme.color_in(r))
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
                    let part = n
                        .path(&["blipFill", "blip"])
                        .and_then(|b| b.attr("embed"))
                        .and_then(|id| self.rels.get(id))
                        .filter(|r| !r.external)
                        .map(|r| r.target.clone());
                    out.push(Shape::Picture { at, part });
                }
            }
            "graphicFrame" => {
                let uri = n.path(&["graphic", "graphicData"]).and_then(|g| g.attr("uri")).unwrap_or("");
                out.push(Shape::Placeholder { at, label: frame_label(uri) });
            }
            _ => {
                if let Some(Some(color)) = sppr.and_then(|p| self.theme.fill(p)) {
                    out.push(Shape::Fill { at, color });
                }
                if let Some(b) = n.child("txBody") {
                    let mut body_prs: Vec<&Node> = b.child("bodyPr").into_iter().collect();
                    body_prs.extend(chain.iter().filter_map(|p| p.body_pr.as_ref()));
                    let mut levels = parse_levels(b.child("lstStyle"), self.theme);
                    for p in &chain {
                        levels = levels_over(&levels, &p.levels);
                    }
                    if let Some(t) = self.template {
                        levels = levels_over(&levels, &t.tx[tx_index(ph.map(|p| p.attr("type").unwrap_or("")))]);
                    }
                    out.push(Shape::Text { at, body: text_body(b, &body_prs, &levels, self.theme) });
                }
            }
        }
    }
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
        let background = background(&root, &theme).or(parent.as_ref().and_then(|p| p.background));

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
            let background = background(&root, &template.theme).or(template.background).unwrap_or(Color::WHITE);
            let under = shows_parent_shapes(&root).then_some(template);
            self.slides[i].parsed = Some(SlideModel { background, under, shapes });
        }
        self.slides[i].parsed.as_ref().expect("parsed above")
    }
}

impl PageSource for PptxSlides {
    const KIND: &'static str = "pptx";
    const VIEW_KEY: &'static str = "pptx";
    const BG: Color = BG;

    /// Decoded pictures are kept only while their slides stay on screen, so scrolling
    /// through a deck of photos does not pile them all up in RAM.
    fn visible_changed(&mut self, _pages: std::ops::Range<usize>) {
        self.pictures.clear();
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
        f.fill(page, slide.background);
        let under = slide.under.as_deref().map(|t| t.shapes.as_slice()).unwrap_or_default();
        for shape in under.iter().chain(&slide.shapes) {
            match shape {
                Shape::Fill { at, color } => f.fill(to_px(*at), *color),
                Shape::Text { at, body } => draw_text(f, body, to_px(*at), factor, scale, m),
                Shape::Picture { at, part } => {
                    let r = to_px(*at);
                    let size = Size { width: r.w.max(1), height: r.h.max(1) };
                    let pic = match part {
                        Some(p) => pictures.get(p, size, slide.background, || pkg.read(p)),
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
