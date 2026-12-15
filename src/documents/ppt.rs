//! PowerPoint 97-2003 presentations (.ppt, [MS-PPT]): each slide in order as a card with its
//! number, title, bullet text and other text boxes. Layout, pictures and speaker notes are
//! not shown.
//!
//! Slides are found the way PowerPoint finds them: the current user's last edit points at the
//! persist directory, which locates the document and each slide in the "PowerPoint Document"
//! stream, so text left over from earlier quick saves is never shown.

use std::{collections::HashMap, io::Read, path::Path};

use cfb::CompoundFile;

use super::{
    cards::{Cards, Source},
    Document, Format, OpenContext,
};

pub const EXTENSIONS: &[&str] = &["ppt", "pps", "pot"];

pub const FORMAT: Format = Format { name: "ppt", extensions: EXTENSIONS, folders: false, open };

/// Largest "PowerPoint Document" stream read (pictures live in a stream of their own).
const MAX_STREAM: u64 = 64 * 1024 * 1024;
/// Most slides shown.
pub const CAP: usize = 1000;
/// Most slides shown after "Show all".
pub const ALL_CAP: usize = 100_000;
/// Most text taken from one presentation, in stored bytes. A damaged or crafted file can
/// name the same text many times over; past this the rest is left out.
pub const MAX_TEXT: usize = 8 * 1024 * 1024;

const DOCUMENT: u16 = 0x03E8;
const SLIDE: u16 = 0x03EE;
const SLIDE_PERSIST: u16 = 0x03F3;
const SLIDE_LIST: u16 = 0x0FF0;
const TEXT_HEADER: u16 = 0x0F9F;
const TEXT_CHARS: u16 = 0x0FA0;
const TEXT_BYTES: u16 = 0x0FA8;
const OUTLINE_REF: u16 = 0x0F9E;
const PLACEHOLDER: u16 = 0x0BC3;
const SHAPE: u16 = 0xF004;
const USER_EDIT: u16 = 0x0FF5;
const PERSIST_DIR: u16 = 0x1772;

fn open(path: &Path, ctx: &OpenContext) -> Result<Box<dyn Document>, String> {
    let bad = || "This isn't a PowerPoint 97-2003 presentation, or it is damaged".to_string();
    let file = crate::documents::file_access::open(path).map_err(|e| format!("This file can't be read: {e}"))?;
    let mut cf = CompoundFile::open(file).map_err(|_| bad())?;
    let read = |cf: &mut CompoundFile<crate::documents::file_access::Opened>, name: &str| -> Option<Vec<u8>> {
        let mut s = cf.open_stream(name).ok()?;
        if s.len() > MAX_STREAM {
            return None;
        }
        let mut v = Vec::with_capacity(s.len() as usize);
        s.read_to_end(&mut v).ok()?;
        Some(v)
    };
    let user = read(&mut cf, "/Current User").ok_or_else(bad)?;
    let doc = read(&mut cf, "/PowerPoint Document").ok_or_else(bad)?;
    let slides = slides(&user, &doc)?;
    let cap = if ctx.show_all { ALL_CAP } else { CAP };
    let mut cards = Cards::for_all(&super::theme::Palette::LIGHT, ctx.show_all);
    for (i, s) in slides.iter().enumerate().take(cap) {
        card(&mut cards, i + 1, s);
    }
    if slides.is_empty() {
        cards.start(None, "No slides");
    } else if slides.len() > cap {
        if !ctx.show_all {
            cards.stopped_after(cap, slides.len());
        }
        cards.footer(&format!("Only the first {} slides are shown", super::locale::thousands(cap as u64)));
    }
    Ok(cards.document("ppt", Source::Owned(Vec::new()), ctx.host))
}

fn u16_at(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?))
}
fn u32_at(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?))
}

/// A record header at `i`: (instance, type, body range).
fn record(b: &[u8], i: usize) -> Option<(u16, u16, std::ops::Range<usize>, bool)> {
    let vi = u16_at(b, i)?;
    let kind = u16_at(b, i + 2)?;
    let len = u32_at(b, i + 4)? as usize;
    let start = i + 8;
    let end = start.checked_add(len)?.min(b.len());
    Some((vi >> 4, kind, start..end, vi & 0xF == 0xF))
}

/// The children of a container's body. A child never reaches past its parent, whatever
/// length it claims: otherwise the records after the parent would be read again as the
/// child's, once more for every such child.
fn children(b: &[u8], body: std::ops::Range<usize>) -> impl Iterator<Item = (u16, u16, std::ops::Range<usize>, bool)> + '_ {
    let mut i = body.start;
    std::iter::from_fn(move || {
        if i + 8 > body.end {
            return None;
        }
        let (inst, kind, r, container) = record(b, i)?;
        let r = r.start..r.end.min(body.end);
        i = r.end.max(i + 8);
        Some((inst, kind, r, container))
    })
}

/// Text placeholder kinds (TextHeaderAtom).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Title,
    Body,
    Subtitle,
    Notes,
    Other,
}

fn kind(t: u32) -> Kind {
    match t {
        0 | 6 => Kind::Title,
        1 | 7 | 8 => Kind::Body,
        5 => Kind::Subtitle,
        2 => Kind::Notes,
        _ => Kind::Other,
    }
}

/// One slide's text, in drawing order.
pub type Slide = Vec<(Kind, String)>;

/// How much of [`MAX_TEXT`] is left.
struct Budget(usize);

impl Budget {
    /// Whether `bytes` more text fits; if so it is counted.
    fn take(&mut self, bytes: usize) -> bool {
        let fits = bytes <= self.0;
        self.0 = if fits { self.0 - bytes } else { 0 };
        fits
    }
}

fn size(slide: &Slide) -> usize {
    slide.iter().map(|(_, t)| t.len()).sum()
}

fn text_of(b: &[u8], kind: u16, body: std::ops::Range<usize>) -> String {
    let raw = &b[body];
    if kind == TEXT_CHARS {
        let units: Vec<u16> = raw.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        String::from_utf16_lossy(&units)
    } else {
        raw.iter().map(|&c| c as char).collect()
    }
}

/// The slides of a presentation, from its Current User and PowerPoint Document streams.
pub fn slides(user: &[u8], doc: &[u8]) -> Result<Vec<Slide>, String> {
    let bad = || "This isn't a PowerPoint 97-2003 presentation, or it is damaged".to_string();
    let token = u32_at(user, 12).ok_or_else(bad)?;
    if token == 0xF3D1_C4DF {
        return Err("This presentation is password protected".to_string());
    }
    let mut edit = u32_at(user, 16).ok_or_else(bad)? as usize;
    // The persist directory: newest edit first, so the first offset seen for an id wins.
    let mut persist: HashMap<u32, usize> = HashMap::new();
    let mut doc_ref = None;
    for _ in 0..1000 {
        let Some((_, USER_EDIT, body, _)) = record(doc, edit) else { break };
        let ue = &doc[body];
        doc_ref.get_or_insert(u32_at(ue, 16).ok_or_else(bad)?);
        let dir = u32_at(ue, 12).ok_or_else(bad)? as usize;
        if let Some((_, PERSIST_DIR, d, _)) = record(doc, dir) {
            let mut i = d.start;
            while i + 4 <= d.end {
                let w = u32_at(doc, i).ok_or_else(bad)?;
                let (first, count) = (w & 0xF_FFFF, (w >> 20) as usize);
                for k in 0..count {
                    let Some(off) = u32_at(doc, i + 4 + k * 4) else { break };
                    persist.entry(first + k as u32).or_insert(off as usize);
                }
                i += 4 + count * 4;
            }
        }
        // Each edit names the one before it, which lies earlier in the stream.
        let last = u32_at(ue, 8).ok_or_else(bad)? as usize;
        if last == 0 || last >= edit {
            break;
        }
        edit = last;
    }
    let doc_at = *doc_ref.and_then(|r| persist.get(&r)).ok_or_else(bad)?;
    let (_, DOCUMENT, doc_body, _) = record(doc, doc_at).ok_or_else(bad)? else { return Err(bad()) };

    // The slide list: each slide's persist id, and the placeholder text stored with it.
    let mut order: Vec<(u32, Slide)> = Vec::new();
    let mut budget = Budget(MAX_TEXT);
    for (inst, kind_, body, _) in children(doc, doc_body) {
        if kind_ != SLIDE_LIST || inst != 0 {
            continue;
        }
        let mut header = None;
        for (_, k, b, _) in children(doc, body) {
            match k {
                // One past the cap is kept, so the caller can tell there were more.
                SLIDE_PERSIST if order.len() > CAP => break,
                SLIDE_PERSIST => order.push((u32_at(doc, b.start).unwrap_or(0), Vec::new())),
                TEXT_HEADER => header = u32_at(doc, b.start).map(kind),
                TEXT_CHARS | TEXT_BYTES => {
                    if let Some(s) = order.last_mut().filter(|_| budget.take(b.len())) {
                        s.1.push((header.unwrap_or(Kind::Other), text_of(doc, k, b)));
                    }
                }
                _ => {}
            }
        }
    }

    let mut out = Vec::with_capacity(order.len());
    for (id, listed) in order.iter().take(CAP + 1) {
        let mut slide = Vec::new();
        if let Some((_, SLIDE, body, _)) = persist.get(id).and_then(|&at| record(doc, at)) {
            collect(doc, body, listed, &mut slide, &mut Shape::default(), &mut budget, 0);
        }
        if slide.is_empty() && budget.take(size(listed)) {
            slide = listed.clone();
        }
        // Without a title placeholder, a short first line stands in for one.
        if !slide.iter().any(|(k, _)| *k == Kind::Title) {
            if let Some(first) = slide.first_mut().filter(|(_, t)| !clean(t).contains('\n') && t.chars().count() <= 120) {
                first.0 = Kind::Title;
            }
        }
        // The title first, then the rest in drawing order.
        slide.sort_by_key(|(k, _)| *k != Kind::Title);
        out.push(slide);
    }
    Ok(out)
}

/// What is known about the shape being read: its text kind and placeholder kind.
#[derive(Default)]
struct Shape {
    header: Option<Kind>,
    placeholder: Option<Kind>,
}

impl Shape {
    /// The kind of the shape's text: the text header's, unless that only says "other" and the
    /// shape is a placeholder.
    fn kind(&self) -> Kind {
        match (self.header, self.placeholder) {
            (Some(Kind::Other) | None, Some(p)) => p,
            (Some(h), _) => h,
            (None, None) => Kind::Other,
        }
    }
}

/// A PlaceholderAtom's kind ([MS-PPT] PlaceholderEnum).
fn placeholder_kind(t: u8) -> Kind {
    match t {
        0x01 | 0x03 | 0x0D | 0x0F | 0x11 => Kind::Title,
        0x02 | 0x0E | 0x12 => Kind::Body,
        0x04 | 0x10 => Kind::Subtitle,
        0x05 | 0x06 | 0x0C => Kind::Notes,
        _ => Kind::Other,
    }
}

/// Text in a slide's drawing: each text box's atoms, or a reference to the slide list's text.
fn collect(b: &[u8], body: std::ops::Range<usize>, listed: &Slide, out: &mut Slide, shape: &mut Shape, budget: &mut Budget, depth: usize) {
    if depth > 16 {
        return;
    }
    for (_, k, r, container) in children(b, body) {
        match k {
            SHAPE => collect(b, r, listed, out, &mut Shape::default(), budget, depth + 1),
            PLACEHOLDER => shape.placeholder = b.get(r.start + 4).map(|&t| placeholder_kind(t)),
            TEXT_HEADER => shape.header = u32_at(b, r.start).map(kind),
            TEXT_CHARS | TEXT_BYTES => {
                if budget.take(r.len()) {
                    out.push((shape.kind(), text_of(b, k, r)));
                }
            }
            OUTLINE_REF => {
                if let Some(t) = u32_at(b, r.start).and_then(|i| listed.get(i as usize)).filter(|t| budget.take(t.1.len())) {
                    out.push(t.clone());
                }
            }
            _ if container => collect(b, r, listed, out, shape, budget, depth + 1),
            _ => {}
        }
    }
}

fn card(cards: &mut Cards, n: usize, slide: &Slide) {
    let title = slide.iter().find(|(k, _)| *k == Kind::Title).map(|(_, t)| clean(t)).unwrap_or_default();
    let kicker = format!("SLIDE {n}");
    cards.start(Some(&kicker), if title.is_empty() { "(No title)" } else { &title });
    let mut skipped_title = false;
    for (k, t) in slide {
        if *k == Kind::Title && !skipped_title {
            skipped_title = true;
            continue;
        }
        let t = clean(t);
        match k {
            Kind::Body => {
                for line in t.split('\n').map(str::trim).filter(|l| !l.is_empty()) {
                    cards.bullet(line, 0);
                }
            }
            Kind::Notes => {}
            _ => cards.paragraph(&t),
        }
    }
}

/// Slide text: paragraphs end in CR, line breaks are vertical tabs.
fn clean(t: &str) -> String {
    t.replace(['\r', '\u{0B}'], "\n").trim().to_string()
}
