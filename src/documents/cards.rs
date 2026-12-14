//! Cards: how calendar events (.ics) and contacts (.vcf) are shown. Each item is a heading,
//! a line under it, then a two-column table of labelled values and optional notes, with a
//! rule between items. Built as [`flow`](super::flow) blocks so wrapping, scrolling and zoom
//! work as in a Word document.

use std::{ops::Deref, ops::Range, path::Path};

use crate::documents::{platform::Platform, FileBytes, Host};

use super::{
    codec::transfer::Base64,
    flow::{Block, Budget, Cell, FlowDocument, Flowed, Inline, Para, PictureSource, RunStyle, Table},
    theme::Palette,
    Document,
};

/// Parses a file's bytes into cards in a palette's colours (calendar and contact files).
pub type Parse = fn(&[u8], &Palette, &Platform) -> Result<Cards, String>;

/// Label column and value column widths, in twips (scaled down to fit narrow windows).
const GRID: [i32; 2] = [1700, 7300];
/// Largest file read: calendars and address books above this are cut off (RAM budget).
pub const MAX_FILE: u64 = 64 * 1024 * 1024;

/// The file's bytes: mapped, or converted to UTF-8 when it was UTF-16.
pub enum Source {
    Map(FileBytes),
    Owned(Vec<u8>),
}

impl Deref for Source {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        match self {
            Source::Map(m) => m,
            Source::Owned(v) => v,
        }
    }
}

impl Source {
    pub fn open(path: &Path, what: &str, ctx: &super::OpenContext) -> Result<Source, String> {
        let file = crate::documents::file_access::open(path).map_err(|e| format!("This {what} can't be read: {e}"))?;
        // SAFETY: read-only map; only ever read through slices.
        let map = crate::documents::map_file(file.file(), ctx).map_err(|e| format!("This {what} can't be read: {e}"))?;
        let head = &map[..map.len().min(MAX_FILE as usize)];
        Ok(match super::vtext::utf8_source(head) {
            Some(v) => Source::Owned(v),
            None => Source::Map(map),
        })
    }

    /// The part of the file that is read.
    pub fn bytes(&self) -> &[u8] {
        &self[..self.len().min(MAX_FILE as usize)]
    }
}

/// Builds the blocks of a list of cards.
#[derive(Default)]
pub struct Cards {
    pub blocks: Vec<Block>,
    /// Encoded pictures by index: a byte range of base64 in the source.
    pub photos: Vec<Range<usize>>,
    rows: Vec<Vec<Cell>>,
    budget: Budget,
    pal: Palette,
}

fn para(inlines: Vec<Inline>, after: i32) -> Para {
    Para { inlines, after, ..Para::default() }
}

fn text(s: &str, style: RunStyle) -> Vec<Inline> {
    let mut out = Vec::new();
    for (i, line) in s.lines().enumerate() {
        if i > 0 {
            out.push(Inline::Break);
        }
        out.push(Inline::Text(line.to_string(), style));
    }
    out
}

impl Cards {
    /// Starts an item: a rule after the previous one, then an optional small kicker
    /// ("Meeting invitation") and the title.
    pub fn start(&mut self, kicker: Option<&str>, title: &str) {
        self.flush();
        if !self.blocks.is_empty() {
            self.blocks.push(Block::Rule);
        }
        if let Some(k) = kicker {
            let style = RunStyle { size_pt: Some(9.0), color: Some(self.pal.soft), bold: Some(true), ..RunStyle::default() };
            self.blocks.push(Block::Para(para(text(self.budget.text(k), style), 40)));
        }
        let style = RunStyle { size_pt: Some(15.0), bold: Some(true), ..RunStyle::default() };
        self.blocks.push(Block::Para(para(text(self.budget.text(title), style), 60)));
    }

    /// A line under the title (a contact's job and company).
    pub fn subtitle(&mut self, s: &str) {
        if s.trim().is_empty() {
            return;
        }
        let style = RunStyle { size_pt: Some(11.0), color: Some(self.pal.soft), ..RunStyle::default() };
        self.blocks.push(Block::Para(para(text(self.budget.text(s), style), 120)));
    }

    /// A picture `w` x `h` (96-dpi px) from base64 at `range` in the source.
    pub fn photo(&mut self, range: Range<usize>, w: i32, h: i32) {
        let key = format!("photo:{}", self.photos.len());
        self.photos.push(range);
        self.blocks.push(Block::Para(para(vec![Inline::Picture { key: Some(key), w, h }], 120)));
    }

    /// A labelled value. Empty values are left out; a value may run over several lines.
    pub fn row(&mut self, label: &str, value: &str) {
        let value = value.trim();
        if value.is_empty() {
            return;
        }
        let dim = RunStyle { size_pt: Some(10.0), color: Some(self.pal.soft), ..RunStyle::default() };
        let cell = |inlines| Cell { span: 1, shade: None, blocks: vec![Block::Para(para(inlines, 40))] };
        self.rows.push(vec![cell(text(self.budget.text(label), dim)), cell(text(self.budget.text(value), RunStyle::default()))]);
    }

    /// A labelled value followed by links: underlined words in the link colour, on a line of
    /// their own under the value. The document that owns the card finds them in its frame
    /// (underlined text) and handles their clicks. Left out if `value` and `links` are empty.
    pub fn row_with_links(&mut self, label: &str, value: &str, links: &[&str]) {
        let value = value.trim();
        if value.is_empty() && links.is_empty() {
            return;
        }
        let dim = RunStyle { size_pt: Some(10.0), color: Some(self.pal.soft), ..RunStyle::default() };
        let link = RunStyle { underline: Some(true), color: Some(self.pal.link), ..RunStyle::default() };
        let mut inlines = text(self.budget.text(value), RunStyle::default());
        for (i, l) in links.iter().enumerate() {
            if i > 0 {
                inlines.push(Inline::Text("\u{2003}\u{2003}".to_string(), RunStyle::default()));
            } else if !inlines.is_empty() {
                inlines.push(Inline::Break);
            }
            inlines.push(Inline::Text((*l).to_string(), link));
        }
        let cell = |inlines| Cell { span: 1, shade: None, blocks: vec![Block::Para(para(inlines, 40))] };
        self.rows.push(vec![cell(text(self.budget.text(label), dim)), cell(inlines)]);
    }

    /// A bulleted line, `level` steps in (a slide's body text).
    pub fn bullet(&mut self, s: &str, level: u8) {
        self.flush();
        let style = RunStyle { size_pt: Some(12.0), ..RunStyle::default() };
        let mut p = para(text(self.budget.text(s), style), 80);
        p.indent = 360 * (i32::from(level) + 1);
        p.hanging = 300;
        p.label = Some(("\u{2022}".to_string(), style));
        self.blocks.push(Block::Para(p));
    }

    /// A paragraph of plain text (a slide's subtitle or text box).
    pub fn paragraph(&mut self, s: &str) {
        let s = s.trim();
        if s.is_empty() {
            return;
        }
        self.flush();
        let style = RunStyle { size_pt: Some(12.0), ..RunStyle::default() };
        self.blocks.push(Block::Para(para(text(self.budget.text(s), style), 80)));
    }

    /// Free text after the rows (an event's description, a contact's note).
    pub fn note(&mut self, s: &str) {
        let s = s.trim();
        if s.is_empty() {
            return;
        }
        self.flush();
        for p in s.split("\n\n") {
            self.blocks.push(Block::Para(para(text(self.budget.text(p), RunStyle::default()), 120)));
        }
    }

    /// A paragraph in its own style (a font's samples), `after` twips above the next one.
    pub fn styled(&mut self, s: &str, style: RunStyle, after: i32) {
        self.flush();
        self.blocks.push(Block::Para(para(text(self.budget.text(s), style), after)));
    }

    /// The palette the cards are drawn in.
    pub fn palette(&self) -> &Palette {
        &self.pal
    }

    /// The laid-out blocks, for a document that keeps its own source and parses again itself
    /// (see [`FlowDocument::plain`]).
    pub fn into_flowed(self) -> Flowed {
        self.finish().0
    }

    /// True once the character budget is spent: the parser can stop reading.
    pub fn spent(&self) -> bool {
        self.budget.spent()
    }

    /// A closing line in grey ("and 12 more events"). It is always shown, outside the budget.
    pub fn footer(&mut self, s: &str) {
        self.flush();
        self.blocks.push(Block::Rule);
        let style = RunStyle { color: Some(self.pal.soft), ..RunStyle::default() };
        self.blocks.push(Block::Para(para(text(s, style), 0)));
    }

    fn flush(&mut self) {
        if !self.rows.is_empty() {
            let rows = std::mem::take(&mut self.rows);
            self.blocks.push(Block::Table(Table { grid: GRID.to_vec(), rows, borders: false }));
        }
    }

    /// Cards drawn in `pal`'s colours, for plain content.
    pub fn new(pal: &Palette) -> Cards {
        Cards { pal: *pal, ..Cards::default() }
    }

    fn finish(mut self) -> (Flowed, Vec<Range<usize>>) {
        self.flush();
        let Cards { blocks, photos, budget, pal, .. } = self;
        (budget.finish_in(blocks, &pal), photos)
    }

    /// The document showing these cards, as an authored page (a PowerPoint outline).
    pub fn document(self, kind: &'static str, src: Source, bg: Host) -> Box<dyn Document> {
        let (flowed, photos) = self.finish();
        FlowDocument::boxed(kind, flowed, Photos { photos, src, parse: None, platform: bg.platform }, bg)
    }

    /// The document showing cards that `parse` made from `src` in this thread's palette, as
    /// plain content: when the theme changes, `src` is parsed again in the other colours.
    pub fn plain_document(self, kind: &'static str, src: Source, parse: Parse, bg: Host) -> Box<dyn Document> {
        let pal = self.pal;
        let (flowed, photos) = self.finish();
        let reparse = |p: &Photos, pal: &Palette| Some((p.parse?)(p.src.bytes(), pal, p.platform).ok()?.finish().0);
        FlowDocument::plain_boxed(kind, flowed, pal, Photos { photos, src, parse: Some(parse), platform: bg.platform }, reparse, bg)
    }
}

/// Pictures named "photo:N", the Nth base64 range in the source, and how to parse the source
/// again.
struct Photos {
    photos: Vec<Range<usize>>,
    src: Source,
    parse: Option<Parse>,
    platform: &'static Platform,
}

impl PictureSource for Photos {
    fn load(&mut self, key: &str) -> Option<Vec<u8>> {
        let i: usize = key.strip_prefix("photo:")?.parse().ok()?;
        Some(decode_base64(self.src.bytes(), self.photos.get(i)?.clone()))
    }
}

/// Base64 at `range` of `src`, decoded; a `data:` URI's header is skipped.
pub fn decode_base64(src: &[u8], range: Range<usize>) -> Vec<u8> {
    let raw = src.get(range).unwrap_or_default();
    let raw = match memchr::memmem::find(&raw[..raw.len().min(256)], b"base64,") {
        Some(i) if raw.starts_with(b"data:") => &raw[i + 7..],
        _ => raw,
    };
    let mut out = Vec::with_capacity(raw.len() / 4 * 3);
    Base64::default().feed(raw, &mut out);
    out
}
