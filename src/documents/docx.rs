//! Word documents (docx/docm/dotx/dotm), rendered natively as one continuous flow
//! wrapped to the window width: paragraph styles and headings, runs with bold/italic/
//! underline/size/colour, bulleted and numbered lists, tables and inline pictures. Charts,
//! SmartArt, shapes and embedded objects are labelled placeholder boxes. Legacy .doc is not
//! claimed, so it gets a File card.
//!
//! The package is parsed once into blocks (paragraphs and tables); the flow is laid out again
//! only when the width or zoom changes, and pictures are decoded when they first scroll into
//! view. Package reading, run styles, line layout and placeholders are shared with pptx
//! ([`ooxml`](super::ooxml), [`rich`](super::rich)).

use std::{collections::HashMap, path::Path};

use super::flow::{Block, Cell, Inline, Para, Table};
use super::flow::{family_for, hex_color, labels, Budget, FlowDocument, RunStyle};
use super::ooxml::{emu_px, on_off, Node, Package, Rel};
use super::{Align, Color, Document, Format, OpenContext};

pub const EXTENSIONS: &[&str] = &["docx", "docm", "dotx", "dotm"];

pub const FORMAT: Format = Format { name: "docx", extensions: EXTENSIONS, folders: false, open };

/// Space after a paragraph when no style says (twips; 120 = 6 pt).
const DEFAULT_AFTER: i32 = 120;
/// Size of a placeholder whose part gives none, at 96 dpi.
const DEFAULT_BOX: (i32, i32) = (240, 140);

fn open(path: &Path, ctx: &OpenContext) -> Result<Box<dyn Document>, String> {
    let mut pkg = Package::open(path)?;
    let main = pkg.main_part().unwrap_or_else(|| "word/document.xml".to_string());
    let root = match pkg.main_xml(path, &main, ctx.show_all) {
        Ok(root) => root,
        Err(card) => return card,
    };
    let body = root.child("body").ok_or("The document has no body")?;
    let rels = pkg.rels(&main);
    let by_kind = |k: &str| rels.values().find(|r| r.kind == k && !r.external).map(|r| r.target.clone());
    let styles = by_kind("styles").and_then(|p| pkg.xml(&p)).map(|n| Styles::parse(&n)).unwrap_or_default();
    let numbering = by_kind("numbering").and_then(|p| pkg.xml(&p)).map(|n| Numbering::parse(&n)).unwrap_or_default();
    let mut parser = Parser { styles: &styles, numbering, rels: &rels, budget: Budget::for_all(ctx.show_all) };
    let blocks = parser.blocks(body);
    let read = parser.budget.chars();
    let flowed = parser.budget.finish_offering(blocks, read, body.text_chars());
    drop(root);
    Ok(FlowDocument::boxed("docx", flowed, pkg, ctx.host))
}

// ---------------------------------------------------------------------------------------------
// The parsed document.

// ---------------------------------------------------------------------------------------------
// Styles and numbering.

#[derive(Clone, Copy, Default)]
struct ParaProps {
    align: Option<Align>,
    indent: Option<i32>,
    hanging: Option<i32>,
    before: Option<i32>,
    after: Option<i32>,
    /// numId and level; numId "0" switches numbering off.
    num: Option<(u32, usize)>,
}

impl ParaProps {
    fn over(self, base: ParaProps) -> ParaProps {
        ParaProps {
            align: self.align.or(base.align),
            indent: self.indent.or(base.indent),
            hanging: self.hanging.or(base.hanging),
            before: self.before.or(base.before),
            after: self.after.or(base.after),
            num: self.num.or(base.num),
        }
    }

    fn parse(ppr: &Node) -> ParaProps {
        let mut p = ParaProps::default();
        if let Some(jc) = ppr.child("jc").and_then(|n| n.attr("val")) {
            p.align = Some(match jc {
                "center" => Align::Center,
                "right" | "end" => Align::Right,
                _ => Align::Left,
            });
        }
        if let Some(ind) = ppr.child("ind") {
            p.indent = ind.int("left").or_else(|| ind.int("start")).map(|v| v as i32);
            p.hanging = ind.int("hanging").map(|v| v as i32).or_else(|| ind.int("firstLine").map(|_| 0));
        }
        if let Some(sp) = ppr.child("spacing") {
            p.before = sp.int("before").map(|v| v as i32);
            p.after = sp.int("after").map(|v| v as i32);
        }
        if let Some(num) = ppr.child("numPr") {
            let id = num.child("numId").and_then(|n| n.int("val")).unwrap_or(0) as u32;
            let lvl = num.child("ilvl").and_then(|n| n.int("val")).unwrap_or(0).clamp(0, 8) as usize;
            p.num = Some((id, lvl));
        }
        p
    }
}

/// WordprocessingML run properties (`w:rPr`).
fn run_style(rpr: &Node) -> RunStyle {
    let toggle = |name: &str| rpr.child(name).map(|n| on_off(n.attr("val")));
    RunStyle {
        bold: toggle("b"),
        italic: toggle("i"),
        underline: rpr.child("u").map(|n| on_off(n.attr("val"))),
        size_pt: rpr.child("sz").and_then(|n| n.int("val")).map(|half| half as f32 / 2.0),
        color: rpr.child("color").and_then(|n| n.attr("val")).and_then(hex_color),
        family: rpr.child("rFonts").and_then(|n| n.attr("ascii").or_else(|| n.attr("hAnsi"))).map(family_for),
    }
}

struct StyleDef {
    name: String,
    based_on: Option<String>,
    para: ParaProps,
    run: RunStyle,
}

#[derive(Default)]
struct Styles {
    para_defaults: ParaProps,
    run_defaults: RunStyle,
    defs: HashMap<String, StyleDef>,
    /// The paragraph style used when a paragraph names none.
    default_para: Option<String>,
}

impl Styles {
    fn parse(root: &Node) -> Styles {
        let mut s = Styles::default();
        if let Some(d) = root.child("docDefaults") {
            if let Some(r) = d.path(&["rPrDefault", "rPr"]) {
                s.run_defaults = run_style(r);
            }
            if let Some(p) = d.path(&["pPrDefault", "pPr"]) {
                s.para_defaults = ParaProps::parse(p);
            }
        }
        for st in root.elems().filter(|n| n.name == "style") {
            let Some(id) = st.attr("styleId") else { continue };
            if st.attr("type") == Some("paragraph") && on_off(st.attr("default")) && st.attr("default").is_some() {
                s.default_para = Some(id.to_string());
            }
            s.defs.insert(
                id.to_string(),
                StyleDef {
                    name: st.child("name").and_then(|n| n.attr("val")).unwrap_or("").to_string(),
                    based_on: st.child("basedOn").and_then(|n| n.attr("val")).map(String::from),
                    para: st.child("pPr").map(ParaProps::parse).unwrap_or_default(),
                    run: st.child("rPr").map(run_style).unwrap_or_default(),
                },
            );
        }
        s
    }

    /// A style's properties with everything it inherits, document defaults excluded.
    fn resolve(&self, id: &str) -> (ParaProps, RunStyle) {
        let mut para = ParaProps::default();
        let mut run = RunStyle::default();
        let mut cur = Some(id.to_string());
        for _ in 0..16 {
            let Some(c) = cur else { break };
            let Some(def) = self.defs.get(&c) else {
                // Unknown to styles.xml (or no styles part): built-in heading looks by id.
                let (bp, br) = builtin(&c);
                return (para.over(bp), run.over(br));
            };
            para = para.over(def.para);
            run = run.over(def.run);
            let (bp, br) = builtin(&def.name);
            para = para.over(bp);
            run = run.over(br);
            cur = def.based_on.clone();
        }
        (para, run)
    }

    /// A paragraph style (or the default one) resolved over the document defaults.
    fn paragraph(&self, id: Option<&str>) -> (ParaProps, RunStyle) {
        let id = id.or(self.default_para.as_deref());
        let (p, r) = id.map(|i| self.resolve(i)).unwrap_or_default();
        let after = ParaProps { after: Some(DEFAULT_AFTER), before: Some(0), ..ParaProps::default() };
        (p.over(self.para_defaults).over(after), r.over(self.run_defaults))
    }
}

/// Word's built-in Title and Heading looks, for documents whose styles part leaves them out.
/// `name` is a style id ("Heading1") or name ("heading 1").
fn builtin(name: &str) -> (ParaProps, RunStyle) {
    let n: String = name.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_ascii_lowercase();
    let blue = Some(Color::hex(0x2F5496));
    let head = |pt: f32, before: i32, italic: bool| {
        (
            ParaProps { before: Some(before), after: Some(80), ..ParaProps::default() },
            RunStyle { bold: Some(true), italic: Some(italic), size_pt: Some(pt), color: blue, ..RunStyle::default() },
        )
    };
    match n.as_str() {
        "title" => (ParaProps { after: Some(160), ..ParaProps::default() }, RunStyle { size_pt: Some(26.0), ..RunStyle::default() }),
        "subtitle" => (
            ParaProps { after: Some(160), ..ParaProps::default() },
            RunStyle { size_pt: Some(15.0), color: Some(Color::hex(0x5A5A5A)), ..RunStyle::default() },
        ),
        "heading1" => head(16.0, 240, false),
        "heading2" => head(13.0, 160, false),
        "heading3" => head(12.0, 160, false),
        "heading4" | "heading5" | "heading6" | "heading7" | "heading8" | "heading9" => head(11.0, 120, true),
        _ => Default::default(),
    }
}

#[derive(Clone)]
struct Level {
    fmt: String,
    text: String,
    start: i64,
    indent: Option<i32>,
    hanging: Option<i32>,
}

#[derive(Default)]
struct Numbering {
    abstracts: HashMap<String, Vec<Option<Level>>>,
    nums: HashMap<u32, String>,
    /// Counters per list (numId) and level.
    counters: HashMap<u32, [i64; 9]>,
}

impl Numbering {
    fn parse(root: &Node) -> Numbering {
        let mut n = Numbering::default();
        for a in root.elems().filter(|e| e.name == "abstractNum") {
            let Some(id) = a.attr("abstractNumId") else { continue };
            let mut levels = vec![None; 9];
            for l in a.elems().filter(|e| e.name == "lvl") {
                let i = l.int("ilvl").unwrap_or(0).clamp(0, 8) as usize;
                let ind = l.path(&["pPr", "ind"]);
                levels[i] = Some(Level {
                    fmt: l.child("numFmt").and_then(|e| e.attr("val")).unwrap_or("decimal").to_string(),
                    text: l.child("lvlText").and_then(|e| e.attr("val")).unwrap_or("").to_string(),
                    start: l.child("start").and_then(|e| e.int("val")).unwrap_or(1),
                    indent: ind.and_then(|e| e.int("left").or_else(|| e.int("start"))).map(|v| v as i32),
                    hanging: ind.and_then(|e| e.int("hanging")).map(|v| v as i32),
                });
            }
            n.abstracts.insert(id.to_string(), levels);
        }
        for num in root.elems().filter(|e| e.name == "num") {
            let (Some(id), Some(a)) = (num.int("numId"), num.child("abstractNumId").and_then(|e| e.attr("val"))) else { continue };
            n.nums.insert(id as u32, a.to_string());
        }
        n
    }

    /// Advances list `num` at `lvl` and returns the label and the level's indents.
    fn next(&mut self, num: u32, lvl: usize) -> Option<(String, Option<i32>, Option<i32>)> {
        let levels: Vec<Option<Level>> = self.abstracts.get(self.nums.get(&num)?)?.clone();
        let this = levels.get(lvl)?.clone()?;
        let starts: Vec<i64> = levels.iter().map(|l| l.as_ref().map_or(1, |l| l.start)).collect();
        let c = self.counters.entry(num).or_insert_with(|| {
            let mut c = [0; 9];
            for (i, v) in c.iter_mut().enumerate() {
                *v = starts[i].saturating_sub(1);
            }
            c
        });
        c[lvl] = c[lvl].saturating_add(1);
        for (i, v) in c.iter_mut().enumerate().skip(lvl + 1) {
            *v = starts[i].saturating_sub(1);
        }
        let label = if this.fmt == "bullet" {
            bullet(&this.text)
        } else {
            let mut out = this.text.clone();
            for i in (0..=lvl).rev() {
                let fmt = levels[i].as_ref().map_or("decimal", |l| l.fmt.as_str());
                out = out.replace(&format!("%{}", i + 1), &format_number(c[i].max(starts[i]), fmt));
            }
            out
        };
        Some((label, this.indent, this.hanging))
    }
}

/// A bullet's character, Symbol/Wingdings ones shown as the bullet they usually are.
pub(super) fn bullet(text: &str) -> String {
    let mut c = text.chars();
    match c.next() {
        None => String::new(),
        Some(first) => std::iter::once(labels::symbol_bullet(first)).chain(c).collect(),
    }
}

fn format_number(n: i64, fmt: &str) -> String {
    match fmt {
        "none" => String::new(),
        "lowerLetter" => labels::letters(n).to_ascii_lowercase(),
        "upperLetter" => labels::letters(n),
        "lowerRoman" => labels::roman(n).to_ascii_lowercase(),
        "upperRoman" => labels::roman(n),
        "decimalZero" if (0..10).contains(&n) => format!("0{n}"),
        _ => n.to_string(),
    }
}

// ---------------------------------------------------------------------------------------------
// Parsing the body.

struct Parser<'a> {
    styles: &'a Styles,
    numbering: Numbering,
    rels: &'a HashMap<String, Rel>,
    budget: Budget,
}

impl Parser<'_> {
    fn blocks(&mut self, parent: &Node) -> Vec<Block> {
        let mut out = Vec::new();
        for n in parent.elems() {
            if self.budget.spent() {
                break;
            }
            match n.name.as_str() {
                "p" => out.push(Block::Para(self.para(n))),
                "tbl" => out.push(Block::Table(self.table(n))),
                "sdt" => {
                    if let Some(c) = n.child("sdtContent") {
                        out.extend(self.blocks(c));
                    }
                }
                "AlternateContent" => {
                    if let Some(c) = n.child("Choice") {
                        out.extend(self.blocks(c));
                    }
                }
                _ => {}
            }
        }
        out
    }

    fn para(&mut self, p: &Node) -> Para {
        let ppr = p.child("pPr");
        let style_id = ppr.and_then(|n| n.child("pStyle")).and_then(|n| n.attr("val"));
        let (style_para, style_run) = self.styles.paragraph(style_id);
        let props = ppr.map(ParaProps::parse).unwrap_or_default().over(style_para);
        let mark = ppr.and_then(|n| n.child("rPr")).map(run_style).unwrap_or_default().over(style_run);

        let mut indent = props.indent;
        let mut hanging = props.hanging;
        let mut label = None;
        if let Some((num, lvl)) = props.num.filter(|(n, _)| *n != 0) {
            if let Some((text, li, lh)) = self.numbering.next(num, lvl) {
                indent = indent.or(li).or(Some(720 * (lvl as i32 + 1)));
                hanging = hanging.or(lh).or(Some(360));
                label = (!text.is_empty()).then_some((text, style_run));
            }
        }

        let mut inlines = Vec::new();
        self.inlines(p, style_run, &mut inlines);
        self.budget.line();
        Para {
            inlines,
            align: props.align.unwrap_or_default(),
            indent: indent.unwrap_or(0).max(0),
            hanging: hanging.unwrap_or(0),
            before: props.before.unwrap_or(0),
            after: props.after.unwrap_or(0),
            label,
            mark,
        }
    }

    /// Runs and what sits between them (hyperlinks, fields, content controls, insertions).
    fn inlines(&self, parent: &Node, para_run: RunStyle, out: &mut Vec<Inline>) {
        for n in parent.elems() {
            if self.budget.spent() {
                break;
            }
            match n.name.as_str() {
                "r" => self.run(n, para_run, out),
                "hyperlink" | "smartTag" | "ins" | "fldSimple" | "customXml" | "moveTo" => self.inlines(n, para_run, out),
                "sdt" => {
                    if let Some(c) = n.child("sdtContent") {
                        self.inlines(c, para_run, out);
                    }
                }
                "AlternateContent" => {
                    if let Some(c) = n.child("Choice") {
                        self.inlines(c, para_run, out);
                    }
                }
                _ => {}
            }
        }
    }

    fn run(&self, r: &Node, para_run: RunStyle, out: &mut Vec<Inline>) {
        let rpr = r.child("rPr");
        let char_style = rpr
            .and_then(|n| n.child("rStyle"))
            .and_then(|n| n.attr("val"))
            .map(|id| self.styles.resolve(id).1)
            .unwrap_or_default();
        let style = rpr.map(run_style).unwrap_or_default().over(char_style).over(para_run);
        self.run_content(r, style, out);
    }

    fn run_content(&self, r: &Node, style: RunStyle, out: &mut Vec<Inline>) {
        let push_text = |out: &mut Vec<Inline>, s: &str| match out.last_mut() {
            _ if s.is_empty() => {}
            Some(Inline::Text(t, st)) if *st == style => t.push_str(s),
            _ => out.push(Inline::Text(s.to_string(), style)),
        };
        for n in r.elems() {
            if self.budget.spent() {
                break;
            }
            match n.name.as_str() {
                "t" => push_text(out, self.budget.text(&n.text())),
                "tab" => push_text(out, self.budget.text("    ")),
                "noBreakHyphen" | "softHyphen" => push_text(out, self.budget.text("-")),
                "br" if n.attr("type") == Some("page") || n.attr("type") == Some("column") => {}
                "br" | "cr" => {
                    out.push(Inline::Break);
                    self.budget.line();
                }
                "drawing" => out.push(self.drawing(n)),
                "pict" => out.push(self.vml(n, "Shape")),
                "object" => out.push(self.vml(n, "Embedded object")),
                "AlternateContent" => {
                    if let Some(c) = n.child("Choice") {
                        self.run_content(c, style, out);
                    }
                }
                _ => {}
            }
        }
    }

    /// A DrawingML object: a picture, or a placeholder naming what it is.
    fn drawing(&self, d: &Node) -> Inline {
        let Some(frame) = d.child("inline").or_else(|| d.child("anchor")) else {
            return Inline::Placeholder { label: "Drawing", w: DEFAULT_BOX.0, h: DEFAULT_BOX.1 };
        };
        let (w, h) = frame
            .child("extent")
            .map(|e| (emu_px(e.int("cx").unwrap_or(0)), emu_px(e.int("cy").unwrap_or(0))))
            .filter(|(w, h)| *w > 0 && *h > 0)
            .unwrap_or(DEFAULT_BOX);
        let data = frame.path(&["graphic", "graphicData"]);
        let uri = data.and_then(|g| g.attr("uri")).unwrap_or("");
        if uri.ends_with("/picture") || data.and_then(|g| g.child("pic")).is_some() {
            let part = data
                .and_then(|g| g.find("blip"))
                .and_then(|b| b.attr("embed"))
                .and_then(|id| self.rels.get(id))
                .filter(|r| !r.external)
                .map(|r| r.target.clone());
            return Inline::Picture { key: part, w, h };
        }
        let label = if uri.ends_with("/chart") {
            "Chart"
        } else if uri.ends_with("/diagram") {
            "SmartArt"
        } else if uri.contains("wordprocessingShape") {
            "Shape"
        } else if uri.contains("wordprocessingGroup") || uri.contains("wordprocessingCanvas") {
            "Drawing"
        } else {
            "Embedded object"
        };
        Inline::Placeholder { label, w, h }
    }

    /// A legacy VML object (`w:pict`, `w:object`): its picture if it has one, sized from the
    /// shape's style, else a placeholder.
    fn vml(&self, n: &Node, label: &'static str) -> Inline {
        let shape = n.find("shape").or_else(|| n.find("rect"));
        let (w, h) = shape.and_then(|s| s.attr("style")).and_then(vml_size).unwrap_or(DEFAULT_BOX);
        if label != "Embedded object" {
            if let Some(id) = n.find("imagedata").and_then(|i| i.attr("id")) {
                let part = self.rels.get(id).filter(|r| !r.external).map(|r| r.target.clone());
                return Inline::Picture { key: part, w, h };
            }
        }
        Inline::Placeholder { label, w, h }
    }

    fn table(&mut self, t: &Node) -> Table {
        let grid = t
            .child("tblGrid")
            .map(|g| g.elems().filter(|c| c.name == "gridCol").map(|c| c.int("w").unwrap_or(0) as i32).collect())
            .unwrap_or_default();
        let mut rows = Vec::new();
        for tr in t.elems().filter(|e| e.name == "tr") {
            if self.budget.spent() {
                break;
            }
            let mut cells = Vec::new();
            for tc in tr.elems().filter(|e| e.name == "tc") {
                if self.budget.spent() {
                    break;
                }
                let pr = tc.child("tcPr");
                let span = pr.and_then(|p| p.child("gridSpan")).and_then(|g| g.int("val")).unwrap_or(1).clamp(1, 64) as usize;
                let shade = pr.and_then(|p| p.child("shd")).and_then(|s| s.attr("fill")).and_then(hex_color);
                let blocks = self.blocks(tc);
                if blocks.is_empty() {
                    self.budget.line();
                }
                cells.push(Cell { span, shade, blocks });
            }
            if cells.is_empty() {
                self.budget.line();
            }
            rows.push(cells);
        }
        Table { grid, rows, borders: true }
    }
}

/// "width:120pt;height:1in" in a VML style, as 96-dpi pixels.
fn vml_size(style: &str) -> Option<(i32, i32)> {
    let mut w = None;
    let mut h = None;
    for decl in style.split(';') {
        let Some((k, v)) = decl.split_once(':') else { continue };
        let v = v.trim();
        let num = |unit: &str| v.strip_suffix(unit).and_then(|n| n.trim().parse::<f32>().ok());
        let px = num("pt").map(|n| n * 96.0 / 72.0).or_else(|| num("in").map(|n| n * 96.0)).or_else(|| num("px"));
        match k.trim() {
            "width" => w = px,
            "height" => h = px,
            _ => {}
        }
    }
    Some((w? as i32, h? as i32)).filter(|(w, h)| *w > 0 && *h > 0)
}

