//! The email document: sections stacked top to bottom in one scroll. A section is the header,
//! the body, an attachment's name bar, the attachment itself (any other document, an image or
//! a File card) or a short note. Attachments are opened lazily, at most one per paint and never
//! during the first, so the header and body always reach the screen first; [`Document::busy`]
//! asks the window to keep painting while some are still to open near the viewport.
//!
//! Every section draws inside its own rectangle: the stack gives each document a viewport
//! clipped to the part of its section that is on screen, and moves what it draws into place.

use crate::cut::Cut;
use std::{
    collections::HashMap,
    fs::File,
    io::{BufWriter, Write},
    ops::Range,
    path::{Path, PathBuf},
    rc::Rc,
    sync::atomic::{AtomicUsize, Ordering},
};

use super::{html, Attachment, Body, Content, Copier, Message, ATTACHMENT_ROWS, MAX_ATTACHMENT};
use crate::documents::{
    self,
    codec::picture,
    Embedded,
    file_card::{date_text_civil, size_text},
    flow::{Block, FlowView, Inline, Para},
    theme::Palette,
    image::fit_within,
    flow::RunStyle,
    platform::Host, page_stack, rtf, sheet, theme, Align, Color, Document, Frame, Item, Measure, OpenContext, Rect, Size, TextStyle, Viewport,
};

const BAR_BG: Color = Color::hex(0x3C3C3C);
const SUB_BAR_BG: Color = Color::hex(0x5A5A5A);
const BAR_TEXT: Color = Color::WHITE;
const BAR_DETAIL: Color = Color::hex(0xC8C8C8);
const LABEL_BG: Color = Color::hex(0x2B2B2B);

/// Flow margins at 96 dpi.
const MARGIN_X: i32 = 20;
const MARGIN_Y: i32 = 14;
const BAR_H: i32 = 30;
const SUB_BAR_H: i32 = 24;
const NOTE_H: i32 = 26;
const CARD_H: i32 = 96;
/// Images are fitted to the width and to this share of the window height.
const IMAGE_MAX_H: f32 = 0.85;
/// Twips for a header field's label column.
const FIELD_INDENT: i32 = 1000;

pub struct MailDocument {
    sections: Vec<Section>,
    /// Per attachment label: its name ("2 / 5  report.pdf"); 0 is the message itself.
    labels: Vec<String>,
    ctx: OpenContext,
    /// The folder this preview made for its attachment copies, and the files it wrote there.
    /// Only these are ever deleted: see `Drop`.
    temp: Option<PathBuf>,
    written: Vec<PathBuf>,
    /// Attached workbooks of more than one sheet, opening their later sheets as they come near.
    books: Vec<sheet::Book>,
    /// How many views have been answered (nothing is opened during the first).
    views: usize,
    busy: bool,
    /// Attachment chips drawn in the last view, in window pixels, with the attachment each opens.
    chips: Vec<(Rect, usize)>,
    next_att: usize,
}

struct Section {
    kind: Kind,
    /// Index into `labels`.
    label: usize,
    /// The attachment this section belongs to, if any (chips jump to an attachment's first section).
    att: Option<usize>,
    /// Height measured at (width, factor bits).
    height: Option<((i32, u32), i32)>,
}

enum Kind {
    Header { flow: FlowView, chips: Vec<(String, usize)>, fields: Box<Fields> },
    Body { flow: FlowView, pictures: Rc<Pictures> },
    Bar { title: String, detail: String, sub: bool },
    Note(String),
    Pending(Pending),
    Doc(Box<dyn Document>),
    Image { doc: Box<dyn Document>, size: Size },
    Card { name: String, details: String, reason: String },
}

/// What a header shows, kept to lay it out again in the other theme's colours.
struct Fields {
    subject: String,
    from: String,
    to: String,
    cc: String,
    date: Option<crate::documents::locale::CivilTime>,
    extra: Vec<(String, String)>,
}

impl Fields {
    /// The header's flow in `pal`'s colours, on its panel.
    fn flow(&self, pal: &Palette) -> FlowView {
        // A header has no pictures, so nothing to wake the window for.
        FlowView::new(header_blocks(self, pal), pal.on(pal.panel), MARGIN_X, MARGIN_Y, Host::INLINE)
    }
}

struct Pending {
    name: String,
    size: u64,
    copier: Option<Copier>,
    /// For the later sheets of a workbook: the book (in `books`) and the sheet.
    sheet: Option<(usize, usize)>,
}

/// Pictures the body shows: attachments by `cid:` key, `data:` pictures by index, and an RTF
/// body's own pictures (`pic:` index) as hex in the decompressed RTF, kept only when it has some.
#[derive(Default)]
struct Pictures {
    by_cid: HashMap<String, Copier>,
    data: Vec<Vec<u8>>,
    rtf: Vec<u8>,
    rtf_pictures: Vec<Range<usize>>,
}

impl Pictures {
    fn load(&self, key: &str) -> Option<Vec<u8>> {
        if let Some(i) = key.strip_prefix("data:").and_then(|n| n.parse::<usize>().ok()) {
            return self.data.get(i).cloned();
        }
        if key.starts_with("pic:") {
            return rtf::picture(&self.rtf, &self.rtf_pictures, key);
        }
        let copy = self.by_cid.get(key)?;
        let mut v = Vec::new();
        copy(&mut v).ok().map(|_| v)
    }

    /// The first [`picture::HEAD`] bytes of a picture, enough for its size: an attached
    /// picture is decoded from base64 only that far, not whole, before the first paint.
    fn head(&self, key: &str) -> Option<Vec<u8>> {
        let Some(copy) = self.by_cid.get(key) else { return self.load(key) };
        let mut w = Head(Vec::new());
        // The copier stops at the first write refused once the head is full.
        let _ = copy(&mut w);
        (!w.0.is_empty()).then_some(w.0)
    }
}

/// A writer that keeps the first [`picture::HEAD`] bytes and then refuses the rest.
struct Head(Vec<u8>);

impl Write for Head {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let room = picture::HEAD - self.0.len();
        if room == 0 {
            return Err(std::io::Error::other("enough"));
        }
        let n = buf.len().min(room);
        self.0.extend_from_slice(&buf[..n]);
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl MailDocument {
    pub fn new(message: Message, ctx: &OpenContext) -> Self {
        let mut ctx = ctx.clone();
        ctx.max_rows = ctx.max_rows.min(ATTACHMENT_ROWS);
        ctx.embedded_rows = Some(ATTACHMENT_ROWS);
        let mut d = MailDocument {
            sections: Vec::new(),
            labels: vec!["Message".to_string()],
            ctx,
            temp: None,
            written: Vec::new(),
            books: Vec::new(),
            views: 0,
            busy: false,
            chips: Vec::new(),
            next_att: 0,
        };
        let top = d.count_top(&message);
        d.add_message(message, 1, 0, top);
        d
    }

    /// Attachments with pages of their own at the top level.
    fn count_top(&self, m: &Message) -> usize {
        let cids = body_cids(m);
        m.attachments.iter().filter(|a| !inline(a, &cids)).count()
    }

    fn push(&mut self, kind: Kind, label: usize, att: Option<usize>) {
        self.sections.push(Section { kind, label, att, height: None });
    }

    fn add_message(&mut self, m: Message, depth: usize, label: usize, top_total: usize) {
        let cids = body_cids(&m);
        let Message { subject, from, to, cc, date, extra, body, attachments } = m;
        let mut pictures = Pictures::default();
        let mut pages = Vec::new();
        for a in attachments {
            if inline(&a, &cids) {
                if let (Content::Data(c), Some(cid)) = (&a.content, &a.content_id) {
                    pictures.by_cid.insert(format!("cid:{cid}"), c.clone());
                }
            } else {
                pages.push(a);
            }
        }

        // Ids and labels for the pages, so the header's chips can point at them.
        let ids: Vec<usize> = pages
            .iter()
            .map(|_| {
                self.next_att += 1;
                self.next_att
            })
            .collect();
        let page_labels: Vec<usize> = pages
            .iter()
            .enumerate()
            .map(|(i, a)| {
                if depth == 1 {
                    self.labels.push(format!("{} / {}  {}", i + 1, top_total, a.name));
                    self.labels.len() - 1
                } else {
                    label
                }
            })
            .collect();

        let chips: Vec<(String, usize)> =
            pages.iter().zip(&ids).map(|(a, id)| (chip_text(a), *id)).collect();
        let fields = Box::new(Fields { subject, from, to, cc, date, extra });
        self.push(Kind::Header { flow: fields.flow(&theme::palette()), chips, fields }, label, None);

        let blocks = match body {
            Body::Html(h) => {
                let parsed = html::blocks(&h, &mut |key| pictures.head(key).and_then(|b| picture::size(&b)));
                pictures.data = parsed.data_pictures;
                parsed.blocks
            }
            Body::Rtf(r) => {
                let parsed = rtf::parse(&r);
                if !parsed.pictures.is_empty() {
                    pictures.rtf = r;
                    pictures.rtf_pictures = parsed.pictures;
                }
                parsed.flowed.blocks
            }
            Body::Text(t) => html::text_blocks(&t),
            Body::None => Vec::new(),
        };
        if !blocks.is_empty() {
            let pictures = Rc::new(pictures);
            // The body is the sender's page: white paper in both modes.
            self.push(Kind::Body { flow: FlowView::new(blocks, Palette::LIGHT, MARGIN_X, MARGIN_Y, self.ctx.host), pictures }, label, None);
        }

        for ((a, id), lab) in pages.into_iter().zip(ids).zip(page_labels) {
            let Attachment { name, size, content, .. } = a;
            match content {
                Content::Message(nested) => {
                    self.push(Kind::Bar { title: name, detail: "Attached email".to_string(), sub: false }, lab, Some(id));
                    self.add_message(*nested, depth + 1, lab, top_total);
                }
                Content::Data(copier) => {
                    self.push(Kind::Bar { title: name.clone(), detail: size_text(size), sub: false }, lab, Some(id));
                    self.push(Kind::Pending(Pending { name, size, copier: Some(copier), sheet: None }), lab, Some(id));
                }
            }
        }
    }

    fn temp_dir(&mut self) -> Result<PathBuf, String> {
        if let Some(t) = &self.temp {
            return Ok(t.clone());
        }
        static N: AtomicUsize = AtomicUsize::new(0);
        // A new folder, never an existing one (a crashed Viewer with the same process id may
        // have left its folder behind): whatever is in it was written by this preview.
        let mut err = None;
        for _ in 0..16 {
            let dir = std::env::temp_dir()
                .join(format!("qlite-mail-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
            match std::fs::create_dir(&dir) {
                Ok(()) => {
                    self.temp = Some(dir.clone());
                    return Ok(dir);
                }
                Err(e) => err = Some(e),
            }
        }
        Err(format!("Couldn't copy the attachment out: {}", err.map(|e| e.to_string()).unwrap_or_default()))
    }

    /// Opens pending section `i` in place (a workbook's later sheets become sections of their own).
    fn open_section(&mut self, i: usize) {
        let Kind::Pending(p) = std::mem::replace(&mut self.sections[i].kind, Kind::Note(String::new())) else { return };
        let (label, att) = (self.sections[i].label, self.sections[i].att);
        let card = |reason: String| Kind::Card {
            name: p.name.clone(),
            details: {
                let ext = Path::new(&p.name).extension().map(|e| e.to_string_lossy().to_uppercase());
                let kind = ext.map_or("File".to_string(), |e| format!("{e} file"));
                format!("{kind}  \u{b7}  {}", size_text(p.size))
            },
            reason,
        };

        // A later sheet of a workbook already opened.
        if let Some((book, sheet)) = p.sheet {
            let kind = match self.books[book].sheet(sheet) {
                Ok(doc) => Kind::Doc(doc),
                Err(e) => card(e),
            };
            self.finish_open(i, kind);
            return;
        }

        let path = Path::new(&p.name);
        let kind = if p.size > MAX_ATTACHMENT {
            card("Too large to preview inside the email (over 50 MB): open the attachment to see it".to_string())
        } else if let Err(reason) = documents::embeddable(path) {
            // Nothing to write out for a file with no preview.
            card(reason)
        } else {
            match self.write_out(i, &p).and_then(|file| documents::open_embedded(&file, &self.ctx)) {
                Err(e) => card(e),
                Ok(Embedded::Picture { doc, size }) => Kind::Image { doc, size },
                Ok(Embedded::Document(doc)) => Kind::Doc(doc),
                Ok(Embedded::Workbook { book, first }) => {
                    // Each sheet under its own bar: this one now, the rest when they come near.
                    let names = book.names().to_vec();
                    let book_index = self.books.len();
                    self.books.push(book);
                    let section = |kind| Section { kind, label, att, height: None };
                    let mut later = Vec::new();
                    for (n, name) in names.iter().enumerate().skip(1) {
                        later.push(section(Kind::Bar { title: name.clone(), detail: String::new(), sub: true }));
                        later.push(section(Kind::Pending(Pending {
                            name: p.name.clone(),
                            size: p.size,
                            copier: None,
                            sheet: Some((book_index, n)),
                        })));
                    }
                    let at = i + 1;
                    self.sections.splice(at..at, later);
                    self.sections.insert(i, section(Kind::Bar { title: names[0].clone(), detail: String::new(), sub: true }));
                    self.finish_open(i + 1, Kind::Doc(first));
                    return;
                }
            }
        };
        self.finish_open(i, kind);
    }

    /// Puts the opened `kind` at `i`.
    fn finish_open(&mut self, i: usize, kind: Kind) {
        self.sections[i].kind = kind;
        self.sections[i].height = None;
    }

    fn write_out(&mut self, i: usize, p: &Pending) -> Result<PathBuf, String> {
        let dir = self.temp_dir()?;
        let ext = Path::new(&p.name).extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
        // Letters and digits only: the name is the attacker's, and "x.txt:ads" or the like must not
        // reach the file system.
        let ext: String = ext.chars().filter(char::is_ascii_alphanumeric).take(8).collect();
        let file = dir.join(format!("{i}.{ext}"));
        let copier = p.copier.as_ref().ok_or("This attachment has no data")?;
        // create_new: never write over (or later delete) a file this preview did not make.
        let f = File::options().write(true).create_new(true).open(&file);
        let mut w = BufWriter::new(f.map_err(|e| format!("Couldn't copy the attachment out: {e}"))?);
        self.written.push(file.clone());
        copier(&mut w).and_then(|_| w.flush()).map_err(|e| format!("Couldn't read the attachment: {e}"))?;
        Ok(file)
    }

    /// Height of section `i` at `vp`.
    fn height(&mut self, i: usize, vp: &Viewport, m: &dyn Measure) -> i32 {
        let key = (vp.width, vp.factor().to_bits());
        if let Some((k, h)) = self.sections[i].height {
            if k == key {
                return h;
            }
        }
        let h = match &mut self.sections[i].kind {
            Kind::Header { flow, chips, .. } => flow.height(vp, m) + chips_layout(chips, vp, m).1,
            // Laid out a screen at a time, like a document of its own: a long body must not
            // hold up the first paint. Not cached until it is all laid out.
            Kind::Body { flow, .. } => {
                let h = flow.height_so_far(vp, m, vp.scroll_y.saturating_add(2 * vp.height.max(1)));
                if flow.busy() {
                    return h;
                }
                h
            }
            Kind::Bar { sub, .. } => vp.px(if *sub { SUB_BAR_H } else { BAR_H }),
            Kind::Note(_) => vp.px(NOTE_H),
            // Until it opens: a window's worth, so what follows is not pulled up into view.
            Kind::Pending(_) => vp.height.max(vp.px(200)),
            Kind::Card { .. } => vp.px(CARD_H),
            Kind::Image { size, .. } => image_box(*size, vp).height + 2 * vp.px(MARGIN_Y),
            Kind::Doc(doc) => {
                doc.view(&Viewport { height: 0, scroll_x: 0, scroll_y: 0, ..*vp }, m).extent.height + note_h(doc.as_ref(), vp)
            }
        };
        self.sections[i].height = Some((key, h));
        h
    }

    /// Top of every section and the total height, at `vp`.
    fn tops(&mut self, vp: &Viewport, m: &dyn Measure) -> (Vec<i32>, i32) {
        let mut tops = Vec::with_capacity(self.sections.len());
        let mut y = 0;
        for i in 0..self.sections.len() {
            tops.push(y);
            y += self.height(i, vp, m);
        }
        (tops, y)
    }

    /// The first pending section starting above `limit`.
    fn pending_before(&mut self, vp: &Viewport, m: &dyn Measure, limit: i32) -> Option<usize> {
        let (tops, _) = self.tops(vp, m);
        (0..self.sections.len()).find(|&i| matches!(self.sections[i].kind, Kind::Pending(_)) && tops[i] < limit)
    }
}

impl Drop for MailDocument {
    fn drop(&mut self) {
        // Close the attachments' documents (and their file mappings) before deleting their files.
        self.sections.clear();
        // Only the files this preview wrote, then its own folder if that left it empty. Never a
        // recursive delete: nothing else on disk can be removed, whatever the email holds.
        for f in &self.written {
            let _ = std::fs::remove_file(f);
        }
        if let Some(t) = &self.temp {
            let _ = std::fs::remove_dir(t);
        }
    }
}

fn body_cids(m: &Message) -> std::collections::HashSet<String> {
    match &m.body {
        Body::Html(h) => html::cids(h),
        _ => Default::default(),
    }
}

fn inline(a: &Attachment, cids: &std::collections::HashSet<String>) -> bool {
    match (&a.content, &a.content_id) {
        (Content::Data(_), Some(cid)) => cids.contains(cid) || a.hidden,
        _ => false,
    }
}

fn chip_text(a: &Attachment) -> String {
    match a.content {
        Content::Message(_) => a.name.clone(),
        Content::Data(_) => format!("{}  ({})", a.name, size_text(a.size)),
    }
}

/// The most of one header field shown, in characters: hundreds of addresses. A message can hold
/// megabytes of them, and every one is laid out, however far down.
const FIELD_CHARS: usize = 16_000;

/// `text` trimmed, and cut to [`FIELD_CHARS`].
fn field_text(text: &str) -> String {
    let text = text.trim();
    match text.char_indices().nth(FIELD_CHARS) {
        Some((end, _)) => format!("{}\u{2026}", text.cut(..end)),
        None => text.to_string(),
    }
}

/// The header: subject, then one line per field with its label in a column on the left.
fn header_blocks(fields: &Fields, pal: &Palette) -> Vec<Block> {
    let Fields { subject, from, to, cc, date, extra } = fields;
    let mut blocks = Vec::new();
    let subject = if subject.trim().is_empty() { "(no subject)".to_string() } else { field_text(subject) };
    let title = RunStyle { bold: Some(true), size_pt: Some(14.0), ..RunStyle::default() };
    blocks.push(Block::Para(Para {
        inlines: vec![Inline::Text(subject, title)],
        after: 100,
        mark: title,
        ..Para::default()
    }));
    let label = RunStyle { size_pt: Some(9.0), color: Some(pal.label), ..RunStyle::default() };
    let value = RunStyle { size_pt: Some(10.0), ..RunStyle::default() };
    let mut field = |name: &str, v: &str| {
        if v.trim().is_empty() {
            return;
        }
        blocks.push(Block::Para(Para {
            inlines: vec![Inline::Text(field_text(v), value)],
            indent: FIELD_INDENT,
            hanging: FIELD_INDENT,
            after: 20,
            label: Some((name.to_string(), label)),
            mark: value,
            ..Para::default()
        }));
    };
    field("From", from);
    field("To", to);
    field("Cc", cc);
    if let Some(d) = *date {
        field("Sent", &date_text_civil(d));
    }
    for (k, v) in extra {
        field(k, v);
    }
    blocks
}

/// Chip rectangles for the header's attachment list (relative to the chips' area) and the
/// area's height.
fn chips_layout(chips: &[(String, usize)], vp: &Viewport, m: &dyn Measure) -> (Vec<Rect>, i32) {
    if chips.is_empty() {
        return (Vec::new(), 0);
    }
    let style = chip_style(vp, &Palette::LIGHT);
    let (mx, gap, pad) = (vp.px(MARGIN_X), vp.px(6), vp.px(8));
    let h = m.line_height(&style) + vp.px(8);
    let right = (vp.width - mx).max(mx + 1);
    let (mut x, mut y) = (mx, 0);
    let mut rects = Vec::with_capacity(chips.len());
    for (text, _) in chips {
        let w = (m.text_width(text, &style) + 2 * pad).min(right - mx);
        if x > mx && x + w > right {
            x = mx;
            y += h + gap;
        }
        rects.push(Rect::new(x, y, w, h));
        x += w + gap;
    }
    (rects, y + h + vp.px(MARGIN_Y))
}

fn chip_style(vp: &Viewport, pal: &Palette) -> TextStyle {
    RunStyle { size_pt: Some(9.0), ..RunStyle::default() }.text_style_in(vp.factor(), pal.text)
}

/// Where an image attachment is drawn inside its section (before the vertical margin).
fn image_box(size: Size, vp: &Viewport) -> Size {
    let max_w = (vp.width - 2 * vp.px(MARGIN_X)).max(1);
    let max_h = ((vp.height as f32 * IMAGE_MAX_H) as i32).max(vp.px(200));
    // Zoom enlarges the box; the image is still decoded no bigger than itself.
    let fitted = fit_within(size, Size { width: max_w, height: max_h });
    let z = vp.zoom.max(0.01);
    Size { width: ((fitted.width as f32 * z) as i32).max(1), height: ((fitted.height as f32 * z) as i32).max(1) }
}

fn note_h(doc: &dyn Document, vp: &Viewport) -> i32 {
    if doc.capped() {
        vp.px(NOTE_H)
    } else {
        0
    }
}

/// A one-line note on a yellow band.
fn note(f: &mut Frame, r: Rect, text: &str, vp: &Viewport, m: &dyn Measure, pal: &Palette) {
    f.fill(r, pal.note_bg);
    let s = TextStyle::sized(vp.px(11)).colored(pal.note_text);
    let lh = m.line_height(&s);
    f.text(Rect::new(vp.px(MARGIN_X), r.y + (r.h - lh) / 2, (r.w - vp.px(MARGIN_X)).max(0), lh), text, s);
}

/// Moves a sub-document's `frame` into `clip` (window pixels), `dy` down, onto `out`.
fn place(out: &mut Frame, frame: Frame, clip: Rect, dy: i32, bg: Option<Color>) {
    out.fill(clip, bg.unwrap_or(frame.background));
    for item in frame.items {
        out.items.push(match item {
            Item::Fill { rect, color } => Item::Fill { rect: down(rect, dy), color },
            Item::Text { rect, text, style } => Item::Text { rect: down(rect, dy), text, style },
            Item::Bitmap { rect, bitmap } => Item::Bitmap { rect: down(rect, dy), bitmap },
            Item::Shape { rect, shape } => Item::Shape { rect: down(rect, dy), shape },
        });
    }
}

fn down(r: Rect, dy: i32) -> Rect {
    Rect::new(r.x, r.y + dy, r.w, r.h)
}

impl Document for MailDocument {
    fn kind(&self) -> &'static str {
        "mail"
    }

    fn view(&mut self, vp: &Viewport, m: &dyn Measure) -> Frame {
        // A text-only view (selecting or copying) opens nothing and leaves the chips alone.
        let text_only = vp.text_only;
        if !text_only {
            self.views += 1;
        }
        // Open one attachment per paint, nearest first, after the first paint.
        let lookahead = vp.scroll_y.saturating_add(2 * vp.height.max(1));
        if self.views > 1 && !text_only {
            if let Some(i) = self.pending_before(vp, m, lookahead) {
                self.open_section(i);
            }
        }

        let (top, bottom) = (vp.scroll_y, vp.scroll_y.saturating_add(vp.height));
        let pal = theme::palette();
        let mut f = Frame::new(pal.band, Size { width: vp.width, height: 0 }, page_stack::steps(vp));
        if !text_only {
            self.chips.clear();
        }
        let mut width = vp.width;
        let mut y = 0;
        let mut label = 0;
        let probe = top;
        let mut laying_out = false;
        for i in 0..self.sections.len() {
            let h = self.height(i, vp, m);
            if y <= probe && probe < y + h {
                label = self.sections[i].label;
            }
            let visible = y < bottom && y + h > top;
            if !visible {
                y += h;
                continue;
            }
            // The part of the section on screen, and the viewport its content sees.
            let clip_top = y.max(top);
            let clip_bottom = (y + h).min(bottom);
            let clip = Rect::new(0, clip_top - top, vp.width, clip_bottom - clip_top);
            let sub = Viewport { height: clip.h, scroll_y: (top - y).max(0), ..*vp };
            let dy = clip.y;
            let mut measured = h;
            let mut unfinished = false;
            // The header, notes and pictures follow the theme, as do attachments that are plain
            // content (they pick their own colours); the message body and authored attachments
            // keep their own colours, and the bars are dark already.
            match &mut self.sections[i].kind {
                Kind::Header { flow, chips, fields } => {
                    if flow.palette() != pal.on(pal.panel) {
                        *flow = fields.flow(&pal);
                    }
                    let flow_h = flow.height(vp, m);
                    let frame = flow.view(&Viewport { scroll_x: 0, ..sub }, m, &mut |_| None);
                    place(&mut f, frame, clip, dy, Some(pal.panel));
                    let (rects, _) = chips_layout(chips, vp, m);
                    let style = chip_style(vp, &pal);
                    let base = y + flow_h - top;
                    for (r, (text, id)) in rects.iter().zip(chips.iter()) {
                        let r = Rect::new(r.x, r.y + base, r.w, r.h);
                        if r.bottom() <= clip.y || r.y >= clip.bottom() || text_only {
                            continue;
                        }
                        f.fill(r, pal.edge);
                        f.fill(Rect::new(r.x + 1, r.y + 1, (r.w - 2).max(0), (r.h - 2).max(0)), pal.chip);
                        let lh = m.line_height(&style);
                        let pad = vp.px(8);
                        f.text(Rect::new(r.x + pad, r.y + (r.h - lh) / 2, (r.w - 2 * pad).max(0), lh), text.clone(), style);
                        self.chips.push((r, *id));
                    }
                    // A rule under the header.
                    if y + h <= bottom {
                        f.fill(Rect::new(0, y + h - top - 1, vp.width, 1), pal.grid);
                    }
                }
                Kind::Body { flow, pictures } => {
                    let pictures = pictures.clone();
                    let frame = flow.view(&Viewport { scroll_x: 0, ..sub }, m, &mut |k| pictures.load(k));
                    place(&mut f, frame, clip, dy, Some(Palette::LIGHT.paper));
                    unfinished = flow.busy();
                }
                Kind::Bar { title, detail, sub: small } => {
                    let bar = Rect::new(0, y - top, vp.width, h);
                    f.fill(bar, if *small { SUB_BAR_BG } else { BAR_BG });
                    let ui = vp.zoomed(vp.zoom.min(2.0));
                    let ts = TextStyle { bold: !*small, ..TextStyle::sized(ui.px(if *small { 11 } else { 12 })).colored(BAR_TEXT) };
                    let ds = TextStyle { align: Align::Right, ..TextStyle::sized(ui.px(11)).colored(BAR_DETAIL) };
                    let (lh, dh) = (m.line_height(&ts), m.line_height(&ds));
                    let pad = vp.px(MARGIN_X);
                    let dw = if detail.is_empty() { 0 } else { m.text_width(detail, &ds) };
                    f.text(Rect::new(pad, bar.y + (h - lh) / 2, (vp.width - 3 * pad - dw).max(0), lh), title.clone(), ts);
                    if dw > 0 {
                        f.text(Rect::new((vp.width - pad - dw).max(0), bar.y + (h - dh) / 2, dw, dh), detail.clone(), ds);
                    }
                }
                Kind::Note(text) => note(&mut f, Rect::new(0, y - top, vp.width, h), text, vp, m, &pal),
                Kind::Pending(_) if text_only => {}
                Kind::Pending(p) => {
                    f.fill(clip, pal.paper);
                    let s = TextStyle::sized(vp.px(12)).colored(Color::hex(0x808080));
                    let lh = m.line_height(&s);
                    f.text(Rect::new(vp.px(MARGIN_X), y - top + vp.px(MARGIN_Y), vp.width, lh), format!("Loading {}\u{2026}", p.name), s);
                }
                Kind::Card { name, details, reason } => {
                    // Like a File card.
                    let colors = theme::surround();
                    f.fill(clip, colors.bg);
                    let title = TextStyle { bold: true, ..TextStyle::sized(vp.px(14)) }.colored(colors.title);
                    let body = TextStyle::sized(vp.px(12)).colored(colors.soft);
                    let x = vp.px(MARGIN_X);
                    let mut ty = y - top + vp.px(MARGIN_Y);
                    let w = (vp.width - 2 * x).max(0);
                    for (text, style) in [(name, title), (details, body), (reason, body)] {
                        let lh = m.line_height(&style);
                        f.text(Rect::new(x, ty, w, lh), text.clone(), style);
                        ty += lh + vp.px(4);
                    }
                }
                Kind::Image { .. } if text_only => {}
                Kind::Image { doc, size } => {
                    let b = image_box(*size, vp);
                    let my = vp.px(MARGIN_Y);
                    let frame = doc.view(&Viewport::new(b.width, b.height).scaled(vp.scale), m);
                    let x = ((vp.width - b.width) / 2).max(0) - vp.scroll_x.min(0);
                    f.fill(clip, pal.paper);
                    for item in frame.items {
                        if let Item::Bitmap { rect, bitmap } = item {
                            let r = Rect::new(rect.x + x, rect.y + y - top + my, rect.w, rect.h);
                            f.items.push(Item::Bitmap { rect: r, bitmap });
                        } else if let Item::Text { rect, text, style } = item {
                            f.items.push(Item::Text { rect: Rect::new(rect.x + x, rect.y + y - top + my, rect.w, rect.h), text, style });
                        }
                    }
                }
                Kind::Doc(doc) => {
                    // A capped document ends with a note saying so, inside its section.
                    let nh = note_h(doc.as_ref(), vp);
                    let doc_bottom = (y + h - nh).min(bottom);
                    let doc_h = if doc_bottom > clip_top {
                        let clip = Rect::new(0, clip.y, vp.width, doc_bottom - clip_top);
                        let frame = doc.view(&Viewport { height: clip.h, ..sub }, m);
                        let extent = frame.extent;
                        width = width.max(extent.width);
                        place(&mut f, frame, clip, dy, None);
                        extent.height.max(1)
                    } else {
                        h - nh
                    };
                    let nh = note_h(doc.as_ref(), vp);
                    if nh > 0 {
                        // Rows for anything whose cells can be selected (a sheet, a CSV).
                        let text = match doc.selectable().kind() {
                            documents::select::Kind::Cells => format!("Only the first {ATTACHMENT_ROWS} rows are shown here: open the attachment to see the rest"),
                            _ => "Only the first part is shown here: open the attachment to see the rest".to_string(),
                        };
                        note(&mut f, Rect::new(0, y + doc_h - top, vp.width, nh), &text, vp, m, &pal);
                    }
                    measured = doc_h + nh;
                }
            }
            if measured != h {
                self.sections[i].height = Some(((vp.width, vp.factor().to_bits()), measured));
            }
            y += measured;
            laying_out |= unfinished;
        }
        f.extent = Size { width, height: y.max(1) };

        if text_only {
            return f;
        }

        // Where you are, top right; it does not zoom.
        let ui = vp.zoomed(1.0);
        let text = self.labels.get(label).cloned().unwrap_or_default();
        let style = TextStyle { align: Align::Right, ..TextStyle::sized(ui.px(12)).colored(Color::WHITE) };
        let w = m.text_width(&text, &style) + 2 * ui.px(8);
        let r = Rect::new((vp.width - w).max(0), 0, w.min(vp.width), ui.px(22));
        f.fill(r, LABEL_BG);
        f.text(Rect::new(r.x + ui.px(8), ui.px(4), (r.w - 2 * ui.px(8)).max(0), ui.px(18)), text, style);

        // A body out of view gets no further by painting, so asking for paints for its sake
        // would never end.
        self.busy = self.pending_before(vp, m, lookahead).is_some() || laying_out;
        f
    }

    fn click_with(&mut self, vp: &Viewport, m: &dyn Measure, x: i32, y: i32, _ctrl: bool, _shift: bool) -> Option<Viewport> {
        let id = self.chips.iter().find(|(r, _)| x >= r.x && x < r.right() && y >= r.y && y < r.bottom()).map(|c| c.1)?;
        // Open everything above the target, and the target, so it lands where it will stay.
        loop {
            let target = self.sections.iter().position(|s| s.att == Some(id))?;
            let end = (target + 2).min(self.sections.len());
            match (0..end).find(|&i| matches!(self.sections[i].kind, Kind::Pending(_))) {
                Some(i) => self.open_section(i),
                None => break,
            }
        }
        let target = self.sections.iter().position(|s| s.att == Some(id))?;
        // Bodies above it laid out in full, so it lands on its real top, not a guess.
        for s in &mut self.sections[..target] {
            if let Kind::Body { flow, .. } = &mut s.kind {
                if flow.busy() {
                    flow.height(vp, m);
                    s.height = None;
                }
            }
        }
        let (tops, _) = self.tops(vp, m);
        Some(vp.scrolled(vp.scroll_x, tops[target]))
    }

    fn busy(&self) -> bool {
        self.busy
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rtf_body_pictures_load_from_their_hex_when_asked() {
        let src = br"{\rtf1\ansi\pard {\pict\pngblip\picw2\pich2 89504E47}\par}".to_vec();
        let parsed = rtf::parse(&src);
        let pictures = Pictures { rtf: src, rtf_pictures: parsed.pictures, ..Default::default() };
        assert_eq!(pictures.load("pic:0"), Some(b"\x89PNG".to_vec()));
        assert_eq!(pictures.load("pic:1"), None);
    }
}
