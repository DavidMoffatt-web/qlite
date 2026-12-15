//! E-books (.epub): the chapters in reading order as one scrolling flow, with headings,
//! lists, tables and pictures. The book's CSS and fonts are not used.
//!
//! An epub is a zip: `META-INF/container.xml` names the package file, whose spine lists the
//! chapters (XHTML), each turned into flow blocks by the same HTML reader email bodies use.
//! All chapters share one character [`Budget`], so a long book stops where a long Word
//! document would. Pictures are inflated only when they scroll into view. A book whose
//! chapters are encrypted (DRM) says so.

use std::{io::Read, path::Path};

use super::codec::picture;
use super::flow::{budget, Block, Budget, FlowDocument, Flowed, Para};
use super::mail::html;
use super::ooxml::{resolve, Package};
use super::{Document, Format, OpenContext};

pub const EXTENSIONS: &[&str] = &["epub"];

pub const FORMAT: Format = Format { name: "epub", extensions: EXTENSIONS, folders: false, open };

/// Bytes of a picture read to find its size.
const HEAD: u64 = 64 * 1024;

fn open(path: &Path, ctx: &OpenContext) -> Result<Box<dyn Document>, String> {
    let mut pkg = Package::open(path).map_err(|_| "This isn't an e-book, or it is damaged".to_string())?;
    let flowed = read_with(&mut pkg, ctx.show_all)?;
    Ok(FlowDocument::boxed("epub", flowed, pkg, ctx.host))
}

/// The book's chapters as blocks.
pub fn read(pkg: &mut Package) -> Result<Flowed, String> {
    read_with(pkg, false)
}

/// [`read`], or with `show_all` up to [`budget::ALL_CHARS`] characters. A book cut short
/// offers "Show all" unless `show_all`.
pub fn read_with(pkg: &mut Package, show_all: bool) -> Result<Flowed, String> {
    let container = pkg.xml("META-INF/container.xml").ok_or("This isn't an e-book, or it is damaged")?;
    let opf_name = container.all("rootfile").into_iter().find_map(|r| r.attr("full-path")).ok_or("This e-book has no contents list")?.to_string();
    if protected(pkg) {
        return Err("This e-book is copy-protected (DRM), so it can't be shown".to_string());
    }
    let opf = pkg.xml(&opf_name).ok_or("This e-book's contents list is damaged")?;
    let dir = opf_name.rsplit_once('/').map_or("", |(d, _)| d);
    // By id; the first item with an id wins.
    let mut manifest: std::collections::HashMap<&str, (String, &str)> = std::collections::HashMap::new();
    for i in opf.all("item") {
        if let (Some(id), Some(href)) = (i.attr("id"), i.attr("href")) {
            manifest.entry(id).or_insert_with(|| (resolve(dir, &unescape(href)), i.attr("media-type").unwrap_or("")));
        }
    }
    // Each chapter once, where the spine first lists it.
    let mut seen = std::collections::HashSet::new();
    let chapters: Vec<String> = opf
        .all("itemref")
        .into_iter()
        .filter_map(|r| r.attr("idref"))
        .filter_map(|id| manifest.get(id))
        .filter(|(name, ty)| ty.contains("html") || name.ends_with("html") || name.ends_with(".htm"))
        .filter(|(name, _)| seen.insert(name.as_str()))
        .map(|(name, _)| name.clone())
        .collect();
    if chapters.is_empty() {
        return Err("This e-book has no chapters".to_string());
    }
    let mut budget = Budget::for_all(show_all);
    let mut blocks = Vec::new();
    // Chapter bytes read, and in the whole book: what "Show all" may cost goes by their share.
    let total: usize = chapters.iter().map(|c| pkg.size(c).unwrap_or(0) as usize).sum();
    let mut read = 0usize;
    for name in chapters {
        if budget.spent() {
            break;
        }
        let Some(bytes) = pkg.read(&name) else { continue };
        read += bytes.len();
        let text = String::from_utf8_lossy(&bytes);
        let chapter_dir = name.rsplit_once('/').map_or("", |(d, _)| d).to_string();
        let mut size_of = |key: &str| head_size(pkg, key);
        let mut local = |src: &str| {
            let path = src.split(['#', '?']).next().unwrap_or("");
            (!path.is_empty()).then(|| resolve(&chapter_dir, &unescape(path)))
        };
        let (mut more, left) = html::page_blocks(&text, budget, &mut size_of, &mut local);
        budget = left;
        if !blocks.is_empty() && !more.is_empty() {
            // A gap where one chapter ends and the next begins.
            blocks.push(Block::Para(Para::default()));
            blocks.push(Block::Para(Para::default()));
        }
        blocks.append(&mut more);
    }
    let used = budget.used();
    let mut flowed = budget.finish(blocks);
    if flowed.capped && !show_all {
        flowed.offer = Some(budget::cost(used, budget::more_by_share(used, read, total), budget::CHAR_BYTES));
    }
    Ok(flowed)
}

/// True if the book's chapters are encrypted. Fonts obfuscated by the publisher (the IDPF
/// and Adobe schemes) are not protection: the text is readable.
fn protected(pkg: &mut Package) -> bool {
    let Some(enc) = pkg.xml("META-INF/encryption.xml") else { return false };
    enc.all("EncryptionMethod").into_iter().filter_map(|m| m.attr("Algorithm")).any(|a| !a.contains("idpf.org/2008/embedding") && !a.contains("ns.adobe.com/pdf/enc#RC"))
        || pkg.read("META-INF/rights.xml").is_some()
}

/// The size of the picture part `key`, from its first bytes.
fn head_size(pkg: &mut Package, key: &str) -> Option<(i32, i32)> {
    let mut head = Vec::new();
    pkg.stream(key)?.take(HEAD).read_to_end(&mut head).ok()?;
    picture::size(&head)
}

/// `%20` and the like in a link.
fn unescape(s: &str) -> String {
    if !s.contains('%') {
        return s.to_string();
    }
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
