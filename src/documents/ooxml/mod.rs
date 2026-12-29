//! Office Open XML pieces shared by docx, pptx, xlsx and odt: reading the zip package and its
//! relationships, a small XML tree, and theme colours ([`color`]).
//!
//! Formats parse their own dialect (WordprocessingML, PresentationML) with these; how the text
//! looks lives in [`flow::style`](super::flow::style).

use crate::cut::Cut;
use std::{collections::HashMap, io::Read, path::Path};

use quick_xml::events::{BytesRef, BytesStart, Event};

pub mod color;


/// Parts bigger than this are refused, so a hostile package cannot inflate into the RAM budget.
pub const MAX_PART: u64 = 16 << 20;

/// XML parts bigger than this are refused: [`Node::parse`] holds the whole tree, and with
/// the parsed document that comes to about ten times the part's size; the Viewer must stay
/// under 40 MB. A main part this big gets a File card (2 MB of document.xml is a long report).
pub const MAX_XML_PART: u64 = 2 << 20;

/// XML parts bigger than this are refused even after "Show all" (about 640 MB parsed).
pub const ALL_XML_PART: u64 = 64 << 20;

/// What opening a document costs in memory at its peak, per byte of its main XML part: the
/// whole tree and the parsed document together (measured at 14.6 on a 7 MB document.xml).
pub const XML_PART_COST: u64 = 15;

/// Why a part could not be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PartError {
    Missing,
    TooLarge,
    Unreadable,
}

impl PartError {
    /// What a File card says when the main part fails this way.
    pub fn reason(self) -> &'static str {
        match self {
            PartError::Missing => "The document part is missing",
            PartError::TooLarge => "This document is too large to preview",
            PartError::Unreadable => "The document part is unreadable",
        }
    }
}

/// An open OOXML package. Parts are read (inflated) only when asked for.
pub struct Package {
    zip: zip::ZipArchive<crate::documents::file_access::Opened>,
}

/// One relationship of a part, its target resolved to a part name inside the package.
#[derive(Clone, Debug)]
pub struct Rel {
    pub id: String,
    /// The relationship type's last path segment: "image", "styles", "chart", "slide"...
    pub kind: String,
    /// Part name (no leading slash), or the raw URL for external targets.
    pub target: String,
    pub external: bool,
}

impl Package {
    pub fn open(path: &Path) -> Result<Package, String> {
        let f = crate::documents::file_access::open(path).map_err(|e| e.to_string())?;
        let zip = zip::ZipArchive::new(f).map_err(|_| "Not an Office Open XML package".to_string())?;
        Ok(Package { zip })
    }

    /// The bytes of part `name` (no leading slash). `None` if missing, unreadable or too big.
    pub fn read(&mut self, name: &str) -> Option<Vec<u8>> {
        self.read_capped(name, MAX_PART).ok()
    }

    fn read_capped(&mut self, name: &str, cap: u64) -> Result<Vec<u8>, PartError> {
        let name = name.trim_start_matches('/');
        let entry = self.zip.by_name(name).map_err(|_| PartError::Missing)?;
        if entry.size() > cap {
            return Err(PartError::TooLarge);
        }
        let mut out = Vec::with_capacity(entry.size() as usize);
        // The size in the zip directory can lie: never inflate more than the cap.
        entry.take(cap + 1).read_to_end(&mut out).map_err(|_| PartError::Unreadable)?;
        if out.len() as u64 > cap {
            return Err(PartError::TooLarge);
        }
        Ok(out)
    }

    /// The size part `name` says it unpacks to, without unpacking it. `None` if missing.
    pub fn size(&mut self, name: &str) -> Option<u64> {
        self.zip.by_name(name.trim_start_matches('/')).ok().map(|e| e.size())
    }

    /// Part `name` as a stream, for parts too big to hold (a worksheet): read it with a
    /// streaming XML reader. `None` if missing.
    pub fn stream(&mut self, name: &str) -> Option<impl Read + '_> {
        self.zip.by_name(name.trim_start_matches('/')).ok()
    }

    /// Part `name` parsed as XML; `None` if missing, unreadable or over [`MAX_XML_PART`].
    pub fn xml(&mut self, name: &str) -> Option<Node> {
        self.xml_part(name).ok()
    }

    /// Part `name` parsed as XML, or why it could not be.
    pub fn xml_part(&mut self, name: &str) -> Result<Node, PartError> {
        self.xml_part_up_to(name, MAX_XML_PART)
    }

    /// [`xml_part`](Self::xml_part) with a cap of `cap` bytes ([`ALL_XML_PART`] after
    /// "Show all").
    pub fn xml_part_up_to(&mut self, name: &str, cap: u64) -> Result<Node, PartError> {
        Node::parse(&self.read_capped(name, cap)?).ok_or(PartError::Unreadable)
    }

    /// The main part `name` of a document (Word, OpenDocument) parsed as XML, up to
    /// [`MAX_XML_PART`] or with `show_all` [`ALL_XML_PART`]. One too large to preview quickly
    /// is answered with a File card offering "Show all" (`Err(Ok(card))`); other failures
    /// with the File card's reason (`Err(Err(reason))`).
    pub fn main_xml(&mut self, path: &Path, name: &str, show_all: bool) -> Result<Node, Result<Box<dyn crate::documents::Document>, String>> {
        let cap = if show_all { ALL_XML_PART } else { MAX_XML_PART };
        match self.xml_part_up_to(name, cap) {
            Ok(node) => Ok(node),
            Err(PartError::TooLarge) if !show_all => {
                let size = self.size(name).unwrap_or(ALL_XML_PART).min(ALL_XML_PART);
                let card = crate::documents::file_card::open(path, Some("This document is too large to preview quickly"));
                let cost = crate::documents::show_all::AllCost::About(size.saturating_mul(XML_PART_COST));
                Err(Ok(crate::documents::show_all::offering(card, cost)))
            }
            Err(e) => Err(Err(e.reason().to_string())),
        }
    }

    /// The relationships of part `name` ("" for the package itself), by id.
    pub fn rels(&mut self, name: &str) -> HashMap<String, Rel> {
        let (dir, file) = match name.rfind('/') {
            Some(i) => (name.cut(..i), name.cut(i + 1..)),
            None => ("", name),
        };
        let rels_name = if dir.is_empty() { format!("_rels/{file}.rels") } else { format!("{dir}/_rels/{file}.rels") };
        let mut out = HashMap::new();
        let Some(root) = self.xml(&rels_name) else { return out };
        for r in root.all("Relationship") {
            let (Some(id), Some(target)) = (r.attr("Id"), r.attr("Target")) else { continue };
            let external = r.attr("TargetMode") == Some("External");
            let kind = r.attr("Type").unwrap_or("").rsplit('/').next().unwrap_or("").to_string();
            let target = if external { target.to_string() } else { resolve(dir, target) };
            out.insert(id.to_string(), Rel { id: id.to_string(), kind, target, external });
        }
        out
    }

    /// The package's main part (word/document.xml, ppt/presentation.xml).
    pub fn main_part(&mut self) -> Option<String> {
        self.rels("").into_values().find(|r| r.kind == "officeDocument" && !r.external).map(|r| r.target)
    }
}

/// `target` relative to the directory `dir`, as a part name: "../media/a.png" from "word" is
/// "media/a.png"; a leading slash means from the package root.
pub fn resolve(dir: &str, target: &str) -> String {
    let mut parts: Vec<&str> = if target.starts_with('/') { Vec::new() } else { dir.split('/').filter(|s| !s.is_empty()).collect() };
    for seg in target.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    parts.join("/")
}

/// An XML element. Names and attribute keys are kept without their namespace prefix
/// ("w:p" is "p", "r:embed" is "embed"): OOXML reuses few local names across the namespaces
/// a reader visits together, and documents may pick any prefix.
#[derive(Clone, Debug, Default)]
pub struct Node {
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<Child>,
}

#[derive(Clone, Debug)]
pub enum Child {
    Elem(Node),
    Text(String),
}

/// The text an entity reference stands for (`amp` is "&", `#233` is "é"); `None` for an
/// unknown or broken one. A DTD's own entities are never expanded.
pub fn entity(r: &BytesRef) -> Option<String> {
    match r.resolve_char_ref() {
        Ok(Some(c)) => Some(c.to_string()),
        Ok(None) => quick_xml::escape::resolve_xml_entity(r).map(str::to_string),
        Err(_) => None,
    }
}

/// Appends `s` to `node`'s text, joining it to the text just before (split by an entity).
fn push_text(node: &mut Node, s: &str) {
    match node.children.last_mut() {
        Some(Child::Text(t)) => t.push_str(s),
        _ => node.children.push(Child::Text(s.to_string())),
    }
}

/// Deepest element nesting read. Real documents stay far below this; the tree is walked and
/// freed one level down per element, so a crafted part nested without limit would overflow
/// the stack.
pub const MAX_DEPTH: usize = 1024;

impl Node {
    /// Characters of text in this node and every node below it, for what "Show all" would
    /// cost a flow cut off part way through (only roughly what it shows: no tabs or labels).
    pub fn text_chars(&self) -> usize {
        self.children
            .iter()
            .map(|c| match c {
                Child::Elem(n) => n.text_chars(),
                Child::Text(t) => t.chars().count(),
            })
            .sum()
    }

    /// Parses a whole document; `None` if it is not well-formed enough to read, or nested
    /// deeper than [`MAX_DEPTH`].
    pub fn parse(bytes: &[u8]) -> Option<Node> {
        let mut reader = quick_xml::Reader::from_reader(bytes);
        reader.config_mut().check_end_names = false;
        let mut stack: Vec<Node> = vec![Node::default()];
        loop {
            match reader.read_event().ok()? {
                Event::Start(_) if stack.len() > MAX_DEPTH => return None,
                Event::Start(e) => stack.push(Node::start(&e)),
                Event::Empty(e) => {
                    let n = Node::start(&e);
                    stack.last_mut()?.children.push(Child::Elem(n));
                }
                Event::End(_) => {
                    if stack.len() > 1 {
                        let n = stack.pop()?;
                        stack.last_mut()?.children.push(Child::Elem(n));
                    }
                }
                Event::Text(t) => push_text(stack.last_mut()?, &t.xml10_content()),
                // `&amp;`, `&#233;`: quick-xml hands entities over separately from the text around them.
                Event::GeneralRef(r) => push_text(stack.last_mut()?, &entity(&r).unwrap_or_default()),
                Event::CData(t) => stack.last_mut()?.children.push(Child::Text(t.xml10_content().into_owned())),
                Event::Eof => break,
                _ => {}
            }
        }
        // Unclosed elements (truncated part): close them.
        while stack.len() > 1 {
            let n = stack.pop()?;
            stack.last_mut()?.children.push(Child::Elem(n));
        }
        stack.pop()?.children.into_iter().find_map(|c| match c {
            Child::Elem(n) => Some(n),
            Child::Text(_) => None,
        })
    }

    fn start(e: &BytesStart) -> Node {
        let name = e.local_name().as_ref().to_string();
        let attrs = e
            .attributes()
            .flatten()
            .map(|a| {
                let k = a.key.local_name().as_ref().to_string();
                let v = a.normalized_value(quick_xml::XmlVersion::Implicit1_0).map(|v| v.into_owned()).unwrap_or_else(|_| a.value.to_string());
                (k, v)
            })
            .collect();
        Node { name, attrs, children: Vec::new() }
    }

    pub fn attr(&self, key: &str) -> Option<&str> {
        self.attrs.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    /// `attr` parsed as an integer.
    pub fn int(&self, key: &str) -> Option<i64> {
        self.attr(key)?.trim().parse::<f64>().ok().map(|v| v as i64)
    }

    /// Child elements.
    pub fn elems(&self) -> impl Iterator<Item = &Node> {
        self.children.iter().filter_map(|c| match c {
            Child::Elem(n) => Some(n),
            Child::Text(_) => None,
        })
    }

    /// The first child element named `name`.
    pub fn child(&self, name: &str) -> Option<&Node> {
        self.elems().find(|n| n.name == name)
    }

    /// Follows a path of child names: `node.path(&["pPr", "numPr", "ilvl"])`.
    pub fn path(&self, names: &[&str]) -> Option<&Node> {
        names.iter().try_fold(self, |n, name| n.child(name))
    }

    /// Every descendant element named `name`, depth first.
    pub fn all<'a>(&'a self, name: &'a str) -> Vec<&'a Node> {
        let mut out = Vec::new();
        self.collect(name, &mut out);
        out
    }

    fn collect<'a>(&'a self, name: &str, out: &mut Vec<&'a Node>) {
        for c in self.elems() {
            if c.name == name {
                out.push(c);
            }
            c.collect(name, out);
        }
    }

    /// The first descendant element named `name`.
    pub fn find(&self, name: &str) -> Option<&Node> {
        self.elems().find_map(|c| if c.name == name { Some(c) } else { c.find(name) })
    }

    /// The text directly inside this element.
    pub fn text(&self) -> String {
        self.children
            .iter()
            .filter_map(|c| match c {
                Child::Text(t) => Some(t.as_str()),
                Child::Elem(_) => None,
            })
            .collect()
    }
}

/// A toggle property as both dialects write it: present = on unless its value says off
/// ("0", "false", "off", "none").
pub fn on_off(v: Option<&str>) -> bool {
    !matches!(v, Some("0" | "false" | "off" | "none"))
}

/// English Metric Units (914400 per inch) to 96-dpi pixels.
pub fn emu_px(emu: i64) -> i32 {
    (emu / 9525).clamp(0, i32::MAX as i64) as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_resolve_against_the_part_directory() {
        assert_eq!(resolve("word", "media/a.png"), "word/media/a.png");
        assert_eq!(resolve("ppt/slides", "../media/b.png"), "ppt/media/b.png");
        assert_eq!(resolve("ppt/slides", "/ppt/media/c.png"), "ppt/media/c.png");
        assert_eq!(resolve("", "word/document.xml"), "word/document.xml");
    }

    #[test]
    fn xml_tree_drops_prefixes_and_unescapes() {
        let n = Node::parse(br#"<?xml version="1.0"?><w:p xmlns:w="x"><w:r w:val="a&amp;b"><w:t> x &lt; y </w:t></w:r></w:p>"#).unwrap();
        assert_eq!(n.name, "p");
        assert_eq!(n.path(&["r"]).unwrap().attr("val"), Some("a&b"));
        assert_eq!(n.find("t").unwrap().text(), " x < y ");
    }

    #[test]
    fn xml_nested_deeper_than_any_real_document_is_not_read() {
        // Walking and freeing the tree go one level down per element, so a part nested
        // hundreds of thousands deep would run the Viewer out of stack.
        let deep = |n: usize| format!("<r>{}x{}</r>", "<a>".repeat(n), "</a>".repeat(n));
        assert!(Node::parse(deep(MAX_DEPTH - 2).as_bytes()).is_some());
        assert!(Node::parse(deep(MAX_DEPTH + 1).as_bytes()).is_none());
        assert!(Node::parse("<a>".repeat(400_000).as_bytes()).is_none());
    }
}
