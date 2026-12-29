//! OpenDocument text (.odt, .ott templates), rendered natively like docx as one
//! flow wrapped to the window width: paragraph and character styles (bold, italic, underline,
//! size, colour, font), headings, bulleted and numbered lists, tables and pictures. Embedded
//! objects and drawing shapes are labelled placeholder boxes; notes show only their mark.
//!
//! The package is a zip like OOXML, so it is read with [`ooxml::Package`]: content.xml is
//! parsed once into flow blocks (capped like docx's main part), styles come from styles.xml
//! and content.xml's automatic styles, and pictures are inflated when they scroll into view.

use crate::cut::Cut;
use std::{collections::HashMap, path::Path};

use super::flow::{Block, Cell, Inline, Para, Table};
use super::docx::bullet;
use super::flow::{family_for, hex_color, labels, Budget, FlowDocument, RunStyle};
use super::ooxml::{Child, Node, Package};
use super::{Align, Color, Document, Format, OpenContext};

pub const EXTENSIONS: &[&str] = &["odt", "ott"];

pub const FORMAT: Format = Format { name: "odt", extensions: EXTENSIONS, folders: false, open };

/// Size of a frame that gives none, at 96 dpi.
const DEFAULT_BOX: (i32, i32) = (240, 140);
/// LibreOffice's default body size when no style says.
const DEFAULT_PT: f32 = 12.0;
/// Most rows or columns a repeat count may add (a table's trailing empty rows).
const MAX_REPEAT: usize = 64;
const LINK: Color = Color::hex(0x0563C1);

fn open(path: &Path, ctx: &OpenContext) -> Result<Box<dyn Document>, String> {
    let mut pkg = Package::open(path).map_err(|_| "This isn't an OpenDocument file, or it is damaged".to_string())?;
    let content = match pkg.main_xml(path, "content.xml", ctx.show_all) {
        Ok(content) => content,
        Err(card) => return card,
    };
    let mut styles = Styles::default();
    if let Some(s) = pkg.xml("styles.xml") {
        styles.add(&s);
    }
    styles.add(&content);
    let body = content.path(&["body", "text"]).ok_or("The document has no text")?;
    let mut parser = Parser { styles: &styles, counters: HashMap::new(), budget: Budget::for_all(ctx.show_all) };
    let blocks = parser.blocks(body);
    let read = parser.budget.chars();
    let flowed = parser.budget.finish_offering(blocks, read, body.text_chars());
    drop(content);
    Ok(FlowDocument::boxed("odt", flowed, pkg, ctx.host))
}

// ---------------------------------------------------------------------------------------------
// Units and properties.

/// An ODF length ("1.5cm", "0.25in", "12pt", "10mm") in twips.
fn twips(v: &str) -> Option<i32> {
    let v = v.trim();
    let split = v.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(v.len());
    let n: f32 = v.cut(..split).trim().parse().ok()?;
    let per = match v.cut(split..) {
        "cm" => 1440.0 / 2.54,
        "mm" => 144.0 / 2.54,
        "in" | "inch" => 1440.0,
        "pt" => 20.0,
        "pc" => 240.0,
        "px" => 15.0,
        _ => return None,
    };
    Some((n * per).round() as i32)
}

fn color(v: &str) -> Option<Color> {
    hex_color(v.strip_prefix('#')?)
}

#[derive(Clone, Copy, Default)]
struct ParaProps {
    align: Option<Align>,
    indent: Option<i32>,
    /// fo:text-indent: negative for a hanging first line.
    first: Option<i32>,
    before: Option<i32>,
    after: Option<i32>,
}

impl ParaProps {
    fn over(self, base: ParaProps) -> ParaProps {
        ParaProps {
            align: self.align.or(base.align),
            indent: self.indent.or(base.indent),
            first: self.first.or(base.first),
            before: self.before.or(base.before),
            after: self.after.or(base.after),
        }
    }

    fn parse(p: &Node) -> ParaProps {
        ParaProps {
            align: p.attr("text-align").map(|a| match a {
                "center" => Align::Center,
                "end" | "right" => Align::Right,
                _ => Align::Left,
            }),
            indent: p.attr("margin-left").and_then(twips),
            first: p.attr("text-indent").and_then(twips),
            before: p.attr("margin-top").and_then(twips),
            after: p.attr("margin-bottom").and_then(twips),
        }
    }
}

/// Character properties, with a size that may be a percentage of the parent style's.
#[derive(Clone, Copy, Default)]
struct RunProps {
    run: RunStyle,
    pct: Option<f32>,
}

fn run_props(t: &Node) -> RunProps {
    let mut r = RunStyle::default();
    r.bold = t.attr("font-weight").map(|w| w == "bold" || w.parse::<u32>().is_ok_and(|n| n >= 600));
    r.italic = t.attr("font-style").map(|s| s == "italic" || s == "oblique");
    r.underline = t.attr("text-underline-style").map(|s| s != "none");
    r.color = t.attr("color").and_then(color);
    r.family = t.attr("font-name").or_else(|| t.attr("font-family")).map(|f| family_for(f.trim_matches(['\'', '"'])));
    let mut pct = None;
    if let Some(size) = t.attr("font-size") {
        if let Some(p) = size.strip_suffix('%') {
            pct = p.trim().parse::<f32>().ok().map(|p| p / 100.0);
        } else {
            r.size_pt = twips(size).map(|tw| tw as f32 / 20.0);
        }
    }
    RunProps { run: r, pct }
}

// ---------------------------------------------------------------------------------------------
// Styles.

struct StyleDef {
    parent: Option<String>,
    para: ParaProps,
    run: RunProps,
    /// A table cell's background.
    shade: Option<Color>,
    /// A table column's width in twips.
    width: Option<i32>,
}

#[derive(Clone)]
struct Level {
    /// Bullet character, or `None` for a numbered level.
    bullet: Option<String>,
    format: String,
    prefix: String,
    suffix: String,
    start: i64,
    display: usize,
    indent: Option<i32>,
    first: Option<i32>,
}

#[derive(Default)]
struct Styles {
    /// By "family:name".
    defs: HashMap<String, StyleDef>,
    /// `style:default-style` per family.
    defaults: HashMap<String, (ParaProps, RunProps)>,
    lists: HashMap<String, Vec<Option<Level>>>,
}

impl Styles {
    /// Adds the styles of a styles.xml or content.xml root (named, automatic and list styles).
    fn add(&mut self, root: &Node) {
        for group in root.elems().filter(|n| matches!(n.name.as_str(), "styles" | "automatic-styles")) {
            for st in group.elems() {
                match st.name.as_str() {
                    "style" => {
                        let (Some(name), Some(family)) = (st.attr("name"), st.attr("family")) else { continue };
                        let def = StyleDef {
                            parent: st.attr("parent-style-name").map(String::from),
                            para: st.child("paragraph-properties").map(ParaProps::parse).unwrap_or_default(),
                            run: st.child("text-properties").map(run_props).unwrap_or_default(),
                            shade: st
                                .child("table-cell-properties")
                                .and_then(|c| c.attr("background-color"))
                                .and_then(color),
                            width: st.child("table-column-properties").and_then(|c| c.attr("column-width")).and_then(twips),
                        };
                        self.defs.insert(format!("{family}:{name}"), def);
                    }
                    "default-style" => {
                        let Some(family) = st.attr("family") else { continue };
                        let para = st.child("paragraph-properties").map(ParaProps::parse).unwrap_or_default();
                        let run = st.child("text-properties").map(run_props).unwrap_or_default();
                        self.defaults.insert(family.to_string(), (para, run));
                    }
                    "list-style" => {
                        let Some(name) = st.attr("name") else { continue };
                        self.lists.insert(name.to_string(), list_levels(st));
                    }
                    _ => {}
                }
            }
        }
    }

    /// A style with everything it inherits, down to its family's default style. Sizes given as
    /// percentages are taken of the parent's size.
    fn resolve(&self, family: &str, name: Option<&str>) -> (ParaProps, RunStyle) {
        self.resolve_depth(family, name, 0)
    }

    fn resolve_depth(&self, family: &str, name: Option<&str>, depth: usize) -> (ParaProps, RunStyle) {
        let def = name.filter(|_| depth < 16).and_then(|n| self.defs.get(&format!("{family}:{n}")));
        let Some(def) = def else {
            let (p, r) = self.defaults.get(family).copied().unwrap_or_default();
            let base = RunStyle { size_pt: Some(DEFAULT_PT), ..RunStyle::default() };
            return (p, apply(r, base));
        };
        let (pp, pr) = self.resolve_depth(family, def.parent.as_deref(), depth + 1);
        (def.para.over(pp), apply(def.run, pr))
    }

    fn def(&self, family: &str, name: &str) -> Option<&StyleDef> {
        self.defs.get(&format!("{family}:{name}"))
    }
}

/// `props` over `base`, a percentage size taken of `base`'s.
fn apply(props: RunProps, base: RunStyle) -> RunStyle {
    let mut r = props.run.over(base);
    if props.run.size_pt.is_none() {
        if let Some(p) = props.pct {
            r.size_pt = Some(base.size_pt.unwrap_or(DEFAULT_PT) * p);
        }
    }
    r
}

fn list_levels(st: &Node) -> Vec<Option<Level>> {
    let mut levels = vec![None; 10];
    for l in st.elems() {
        let Some(i) = l.int("level").map(|v| (v - 1).clamp(0, 9) as usize) else { continue };
        let bullet = match l.name.as_str() {
            "list-level-style-bullet" => Some(bullet(l.attr("bullet-char").unwrap_or("\u{2022}"))),
            "list-level-style-number" => None,
            // A picture bullet: a plain one.
            "list-level-style-image" => Some("\u{2022}".to_string()),
            _ => continue,
        };
        let props = l.child("list-level-properties");
        let align = props.and_then(|p| p.child("list-level-label-alignment"));
        let (indent, first) = match align {
            Some(a) => (a.attr("margin-left").and_then(twips), a.attr("text-indent").and_then(twips)),
            None => {
                let before = props.and_then(|p| p.attr("space-before")).and_then(twips).unwrap_or(0);
                let label = props.and_then(|p| p.attr("min-label-width")).and_then(twips);
                (label.map(|w| before + w), label.map(|w| -w))
            }
        };
        levels[i] = Some(Level {
            bullet,
            format: l.attr("num-format").unwrap_or("").to_string(),
            prefix: l.attr("num-prefix").unwrap_or("").to_string(),
            suffix: l.attr("num-suffix").unwrap_or("").to_string(),
            start: l.int("start-value").unwrap_or(1),
            display: l.int("display-levels").unwrap_or(1).clamp(1, 10) as usize,
            indent,
            first,
        });
    }
    levels
}

fn format_number(n: i64, fmt: &str) -> String {
    match fmt {
        "" => String::new(),
        "a" => labels::letters(n).to_ascii_lowercase(),
        "A" => labels::letters(n),
        "i" => labels::roman(n).to_ascii_lowercase(),
        "I" => labels::roman(n),
        _ => n.to_string(),
    }
}

/// Word's heading looks, for a heading whose styles give it no size of its own.
fn heading_look(level: i64) -> RunStyle {
    let pt = match level {
        1 => 18.0,
        2 => 15.0,
        3 => 13.0,
        _ => 12.0,
    };
    RunStyle { bold: Some(true), size_pt: Some(pt), ..RunStyle::default() }
}

// ---------------------------------------------------------------------------------------------
// The body.

/// Where a paragraph sits in a list.
struct ListPos {
    style: Option<String>,
    level: usize,
    /// The label for this paragraph (the first of its item), or `None` for later paragraphs
    /// and list headers.
    label: Option<String>,
}

struct Parser<'a> {
    styles: &'a Styles,
    /// Counters per list style and level.
    counters: HashMap<String, [i64; 10]>,
    budget: Budget,
}

impl Parser<'_> {
    fn blocks(&mut self, parent: &Node) -> Vec<Block> {
        let mut out = Vec::new();
        self.blocks_into(parent, &mut out);
        out
    }

    fn blocks_into(&mut self, parent: &Node, out: &mut Vec<Block>) {
        for n in parent.elems() {
            if self.budget.spent() {
                break;
            }
            match n.name.as_str() {
                "p" | "h" => out.push(Block::Para(self.para(n, None))),
                "list" => self.list(n, None, 0, out),
                "table" => out.push(Block::Table(self.table(n))),
                "section" | "index-body" | "index-title" | "table-of-content" | "illustration-index" | "alphabetical-index"
                | "user-index" | "object-index" | "table-index" | "bibliography" | "change-start" | "deletion"
                | "inserted" => self.blocks_into(n, out),
                _ => {}
            }
        }
    }

    fn list(&mut self, list: &Node, inherited: Option<&str>, level: usize, out: &mut Vec<Block>) {
        let style = list.attr("style-name").or(inherited).map(String::from);
        let key = style.clone().unwrap_or_default();
        let levels = style.as_deref().and_then(|s| self.styles.lists.get(s));
        let starts: Vec<i64> = (0..10).map(|i| levels.and_then(|l| l[i].as_ref()).map_or(1, |l| l.start)).collect();
        if level == 0 && list.attr("continue-numbering") != Some("true") && list.attr("continue-list").is_none() {
            let mut c = [0; 10];
            for (i, v) in c.iter_mut().enumerate() {
                *v = starts[i] - 1;
            }
            self.counters.insert(key.clone(), c);
        }
        for item in list.elems() {
            if self.budget.spent() {
                break;
            }
            let header = item.name == "list-header";
            if !header && item.name != "list-item" {
                continue;
            }
            let mut label = None;
            if !header {
                let c = self.counters.entry(key.clone()).or_insert([0; 10]);
                match item.int("start-value") {
                    Some(s) => c[level] = s,
                    None => c[level] += 1,
                }
                for (i, v) in c.iter_mut().enumerate().skip(level + 1) {
                    *v = starts[i] - 1;
                }
                let c = *c;
                let def = levels.and_then(|l| l[level].as_ref());
                label = Some(match def {
                    None => "\u{2022}".to_string(),
                    Some(Level { bullet: Some(b), .. }) => b.clone(),
                    Some(d) => {
                        let from = (level + 1).saturating_sub(d.display);
                        let nums: Vec<String> = (from..=level)
                            .map(|i| {
                                let fmt = levels.and_then(|l| l[i].as_ref()).map_or("1", |l| l.format.as_str());
                                format_number(c[i].max(starts[i]), fmt)
                            })
                            .collect();
                        format!("{}{}{}", d.prefix, nums.join("."), d.suffix)
                    }
                });
            }
            for n in item.elems() {
                if self.budget.spent() {
                    break;
                }
                match n.name.as_str() {
                    "p" | "h" => {
                        let pos = ListPos { style: style.clone(), level, label: label.take() };
                        out.push(Block::Para(self.para(n, Some(&pos))));
                    }
                    "list" => self.list(n, style.as_deref(), (level + 1).min(9), out),
                    "table" => out.push(Block::Table(self.table(n))),
                    _ => {}
                }
            }
        }
    }

    fn para(&mut self, p: &Node, list: Option<&ListPos>) -> Para {
        let (props, mut run) = self.styles.resolve("paragraph", p.attr("style-name"));
        if p.name == "h" && !self.has_size(p.attr("style-name")) {
            run = heading_look(p.int("outline-level").unwrap_or(1)).over(run);
        }
        let mut indent = props.indent.unwrap_or(0);
        let mut hanging = -props.first.unwrap_or(0).min(0);
        let mut label = None;
        if let Some(pos) = list {
            let lvl = pos.style.as_deref().and_then(|s| self.styles.lists.get(s)).and_then(|l| l[pos.level].as_ref());
            indent = lvl.and_then(|l| l.indent).unwrap_or(720 * (pos.level as i32 + 1)).max(indent);
            hanging = lvl.and_then(|l| l.first).map_or(360, |f| -f.min(0));
            label = pos.label.clone().filter(|l| !l.is_empty()).map(|l| (l, run));
        }
        let mut inlines = Vec::new();
        let mut space = true;
        self.inlines(p, run, &mut inlines, &mut space);
        self.budget.line();
        Para {
            inlines,
            align: props.align.unwrap_or_default(),
            indent: indent.max(0),
            hanging,
            before: props.before.unwrap_or(0),
            after: props.after.unwrap_or(0),
            label,
            mark: run,
        }
    }

    /// True if a paragraph style or one it inherits from sets a font size.
    fn has_size<'s>(&'s self, mut name: Option<&'s str>) -> bool {
        for _ in 0..16 {
            let Some(def) = name.and_then(|n| self.styles.def("paragraph", n)) else { return false };
            if def.run.run.size_pt.is_some() || def.run.pct.is_some() {
                return true;
            }
            name = def.parent.as_deref();
        }
        false
    }

    /// Text and what sits in it. `space` is true after whitespace: ODF collapses runs of
    /// spaces, tabs and newlines into one space, except those written as elements.
    fn inlines(&self, parent: &Node, style: RunStyle, out: &mut Vec<Inline>, space: &mut bool) {
        for c in &parent.children {
            if self.budget.spent() {
                break;
            }
            let n = match c {
                Child::Text(t) => {
                    let mut s = String::with_capacity(t.len());
                    for ch in t.chars() {
                        if matches!(ch, ' ' | '\t' | '\n' | '\r') {
                            if !*space {
                                s.push(' ');
                            }
                            *space = true;
                        } else {
                            s.push(ch);
                            *space = false;
                        }
                    }
                    push_text(&self.budget, out, &s, style);
                    continue;
                }
                Child::Elem(n) => n,
            };
            match n.name.as_str() {
                "span" => {
                    let own = n.attr("style-name").and_then(|s| self.styles.def("text", s));
                    let st = own.map_or(style, |d| self.char_style(d, style));
                    self.inlines(n, st, out, space);
                }
                "a" => {
                    let st = RunStyle { color: Some(LINK), underline: Some(true), ..RunStyle::default() }.over(style);
                    self.inlines(n, st, out, space);
                }
                "s" => {
                    let count = n.int("c").unwrap_or(1).clamp(1, 200) as usize;
                    push_text(&self.budget, out, &" ".repeat(count), style);
                    *space = true;
                }
                "tab" => {
                    push_text(&self.budget, out, "    ", style);
                    *space = true;
                }
                "line-break" => {
                    out.push(Inline::Break);
                    self.budget.line();
                    *space = true;
                }
                "note" => {
                    if let Some(cite) = n.child("note-citation") {
                        let st = RunStyle { size_pt: Some(style.size_pt.unwrap_or(DEFAULT_PT) * 0.7), ..RunStyle::default() }.over(style);
                        push_text(&self.budget, out, &cite.text(), st);
                    }
                }
                "frame" => self.frame(n, style, out, space),
                "custom-shape" | "rect" | "ellipse" | "line" | "g" | "polygon" | "path" | "connector" => {
                    out.push(Inline::Placeholder { label: "Shape", w: size_of(n).0, h: size_of(n).1 });
                }
                "ruby" => {
                    if let Some(b) = n.child("ruby-base") {
                        self.inlines(b, style, out, space);
                    }
                }
                "annotation" | "note-body" | "bookmark" | "bookmark-start" | "bookmark-end" | "reference-mark"
                | "reference-mark-start" | "reference-mark-end" | "soft-page-break" | "annotation-end" | "change"
                | "change-start" | "change-end" | "toc-mark" | "alphabetical-index-mark" | "user-index-mark" => {}
                // Fields and other wrappers show the text they hold.
                _ => self.inlines(n, style, out, space),
            }
        }
    }

    /// A text style (and its parents) over the run style around it.
    fn char_style(&self, def: &StyleDef, around: RunStyle) -> RunStyle {
        let mut chain = vec![def];
        let mut parent = def.parent.as_deref();
        while let Some(p) = parent.and_then(|p| self.styles.def("text", p)).filter(|_| chain.len() < 16) {
            chain.push(p);
            parent = p.parent.as_deref();
        }
        chain.iter().rev().fold(around, |base, d| apply(d.run, base))
    }

    /// A draw:frame: a picture, a text box's text, or a placeholder.
    fn frame(&self, f: &Node, style: RunStyle, out: &mut Vec<Inline>, space: &mut bool) {
        let (w, h) = size_of(f);
        if let Some(img) = f.child("image") {
            let href = img.attr("href").unwrap_or("");
            let local = !href.is_empty() && !href.contains(':');
            let key = local.then(|| href.trim_start_matches("./").to_string());
            out.push(Inline::Picture { key, w, h });
        } else if let Some(tb) = f.child("text-box") {
            // Its paragraphs, inline, a line each.
            for p in tb.elems().filter(|e| e.name == "p" || e.name == "h") {
                if self.budget.spent() {
                    break;
                }
                out.push(Inline::Break);
                self.budget.line();
                *space = true;
                self.inlines(p, style, out, space);
            }
        } else {
            out.push(Inline::Placeholder { label: "Embedded object", w, h });
        }
    }

    fn table(&mut self, t: &Node) -> Table {
        let mut grid = Vec::new();
        let mut rows = Vec::new();
        self.table_parts(t, &mut grid, &mut rows);
        Table { grid, rows, borders: true }
    }

    fn table_parts(&mut self, n: &Node, grid: &mut Vec<i32>, rows: &mut Vec<Vec<Cell>>) {
        for e in n.elems() {
            match e.name.as_str() {
                "table-column" => {
                    let rep = (e.int("number-columns-repeated").unwrap_or(1).max(1) as usize).min(MAX_REPEAT);
                    let w = e.attr("style-name").and_then(|s| self.styles.def("table-column", s)).and_then(|d| d.width).unwrap_or(0);
                    for _ in 0..rep.min(MAX_REPEAT.saturating_sub(grid.len())) {
                        grid.push(w);
                    }
                }
                "table-columns" | "table-header-columns" | "table-column-group" | "table-header-rows" | "table-rows"
                | "table-row-group" => self.table_parts(e, grid, rows),
                "table-row" => {
                    let rep = (e.int("number-rows-repeated").unwrap_or(1).max(1) as usize).min(MAX_REPEAT);
                    for _ in 0..rep {
                        if self.budget.spent() {
                            break;
                        }
                        let row = self.row(e);
                        if row.is_empty() {
                            self.budget.line();
                        }
                        rows.push(row);
                    }
                }
                _ => {}
            }
        }
        // Widths the columns leave out: equal shares.
        if grid.iter().any(|w| *w == 0) {
            grid.clear();
        }
    }

    fn row(&mut self, r: &Node) -> Vec<Cell> {
        let mut cells = Vec::new();
        for c in r.elems().filter(|e| e.name == "table-cell") {
            let span = c.int("number-columns-spanned").unwrap_or(1).clamp(1, 64) as usize;
            let shade = c.attr("style-name").and_then(|s| self.styles.def("table-cell", s)).and_then(|d| d.shade);
            let rep = (c.int("number-columns-repeated").unwrap_or(1).max(1) as usize).min(MAX_REPEAT);
            for _ in 0..rep {
                if self.budget.spent() {
                    return cells;
                }
                let blocks = self.blocks(c);
                if blocks.is_empty() {
                    self.budget.line();
                }
                cells.push(Cell { span, shade, blocks });
            }
        }
        cells
    }
}

fn push_text(budget: &Budget, out: &mut Vec<Inline>, s: &str, style: RunStyle) {
    let s = budget.text(s);
    if s.is_empty() {
        return;
    }
    match out.last_mut() {
        Some(Inline::Text(t, st)) if *st == style => t.push_str(s),
        _ => out.push(Inline::Text(s.to_string(), style)),
    }
}

/// A frame's or shape's svg:width and svg:height in 96-dpi pixels.
fn size_of(n: &Node) -> (i32, i32) {
    let px = |k: &str| n.attr(k).and_then(twips).map(|t| t / 15);
    match (px("width"), px("height")) {
        (Some(w), Some(h)) if w > 0 && h > 0 => (w, h),
        _ => DEFAULT_BOX,
    }
}
