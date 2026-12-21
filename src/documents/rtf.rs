//! Rich Text Format (.rtf): paragraphs with bold, italic, underline, sizes, fonts and colours,
//! alignment and indents, tables, and embedded PNG, JPEG, WMF and EMF pictures, laid out by
//! [`flow`](super::flow) like a Word document.
//!
//! The file is memory-mapped and parsed once. Pictures stay in the file as the hex text they
//! are stored as, and are decoded only when they scroll into view. Other picture kinds
//! (Mac PICT, raw bitmaps) show as a labelled box. Headers, footers, comments and fields' codes are left
//! out; a field shows its result.

use std::{ops::Range, path::Path};

use crate::documents::FileBytes;

use super::{
    codec::charset,
    flow::{budget, family_for, Block, Budget, Cell, FlowDocument, Flowed, Inline, Para, PictureSource, RunStyle, Table},
    Align, Color, Document, Family, Format, OpenContext,
};

pub const EXTENSIONS: &[&str] = &["rtf"];

pub const FORMAT: Format = Format { name: "rtf", extensions: EXTENSIONS, folders: false, open };


fn open(path: &Path, ctx: &OpenContext) -> Result<Box<dyn Document>, String> {
    let file = crate::documents::file_access::open(path).map_err(|e| format!("This file can't be read: {e}"))?;
    // SAFETY: read-only map, only read through slices.
    let map = crate::documents::map_file(file.file(), ctx).map_err(|e| format!("This file can't be read: {e}"))?;
    if !map.starts_with(b"{\\rtf") {
        return Err("This isn't an RTF file, or it is damaged".to_string());
    }
    let mut parsed = parse_with(&map, ctx.show_all);
    if parsed.flowed.capped && !ctx.show_all {
        let more = budget::more_by_share(parsed.used, parsed.read, map.len());
        parsed.flowed.offer = Some(budget::cost(parsed.used, more, budget::CHAR_BYTES));
    }
    Ok(FlowDocument::boxed("rtf", parsed.flowed, HexPictures { map, pictures: parsed.pictures }, ctx.host))
}

/// A parsed RTF document: its blocks, and where each picture's hex data sits in the source.
pub struct Parsed {
    pub flowed: Flowed,
    pub pictures: Vec<Range<usize>>,
    /// Characters shown, and bytes of the source read for them.
    pub used: usize,
    pub read: usize,
}

/// Pictures named "pic:N", the Nth picture's hex text in the mapped file.
struct HexPictures {
    map: FileBytes,
    pictures: Vec<Range<usize>>,
}

impl PictureSource for HexPictures {
    fn load(&mut self, key: &str) -> Option<Vec<u8>> {
        picture(&self.map, &self.pictures, key)
    }
}

/// Picture `key` ("pic:N") of `src`, whose pictures' hex text sits at `pictures`.
pub fn picture(src: &[u8], pictures: &[Range<usize>], key: &str) -> Option<Vec<u8>> {
    let i: usize = key.strip_prefix("pic:")?.parse().ok()?;
    Some(unhex(src.get(pictures.get(i)?.clone())?))
}

/// Hex digits to bytes, skipping anything else (line breaks).
fn unhex(s: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len() / 2);
    let mut hi: Option<u8> = None;
    for &c in s {
        let v = match c {
            b'0'..=b'9' => c - b'0',
            b'a'..=b'f' => c - b'a' + 10,
            b'A'..=b'F' => c - b'A' + 10,
            _ => continue,
        };
        match hi.take() {
            Some(h) => out.push(h << 4 | v),
            None => hi = Some(v),
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Parsing.

/// One RTF token.
pub(crate) enum Tok<'a> {
    Open,
    Close,
    /// A control word and its parameter.
    Word(&'a str, Option<i32>),
    /// `\'hh`.
    Hex(u8),
    /// A control symbol (`\~`, `\-`, `\*`...).
    Symbol(u8),
    Text(&'a [u8]),
}

pub(crate) struct Lexer<'a> {
    s: &'a [u8],
    /// Where the next token starts.
    i: usize,
}

impl<'a> Lexer<'a> {
    pub(crate) fn new(s: &'a [u8]) -> Self {
        Lexer { s, i: 0 }
    }
}

impl<'a> Iterator for Lexer<'a> {
    type Item = Tok<'a>;
    fn next(&mut self) -> Option<Tok<'a>> {
        let s = self.s;
        loop {
            let c = *s.get(self.i)?;
            match c {
                b'{' => {
                    self.i += 1;
                    return Some(Tok::Open);
                }
                b'}' => {
                    self.i += 1;
                    return Some(Tok::Close);
                }
                b'\r' | b'\n' => self.i += 1,
                b'\\' => {
                    let n = *s.get(self.i + 1)?;
                    if n.is_ascii_alphabetic() {
                        let start = self.i + 1;
                        let mut j = start;
                        while j < s.len() && s[j].is_ascii_alphabetic() {
                            j += 1;
                        }
                        let word = std::str::from_utf8(&s[start..j]).unwrap_or("");
                        let ps = j;
                        if j < s.len() && (s[j] == b'-' || s[j].is_ascii_digit()) {
                            j += 1;
                            while j < s.len() && s[j].is_ascii_digit() {
                                j += 1;
                            }
                        }
                        let param = std::str::from_utf8(&s[ps..j]).ok().and_then(|p| p.parse().ok());
                        if j < s.len() && s[j] == b' ' {
                            j += 1;
                        }
                        self.i = j;
                        return Some(Tok::Word(word, param));
                    }
                    if n == b'\'' {
                        let h = s.get(self.i + 2..self.i + 4).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
                        self.i += 4;
                        if let Some(h) = h {
                            return Some(Tok::Hex(h));
                        }
                        continue;
                    }
                    self.i += 2;
                    return Some(Tok::Symbol(n));
                }
                _ => {
                    let start = self.i;
                    while self.i < s.len() && !matches!(s[self.i], b'{' | b'}' | b'\\' | b'\r' | b'\n') {
                        self.i += 1;
                    }
                    return Some(Tok::Text(&s[start..self.i]));
                }
            }
        }
    }
}


/// The character for one UTF-16 unit of text (RTF `\u` takes them one at a time, emoji as two).
/// A high surrogate is kept in `high` until its low half arrives.
pub(crate) fn utf16_unit(high: &mut Option<u32>, v: u32) -> Option<char> {
    match v {
        0xD800..=0xDBFF => {
            *high = Some(v);
            None
        }
        0xDC00..=0xDFFF => match high.take() {
            Some(h) => char::from_u32(0x10000 + ((h - 0xD800) << 10) + (v - 0xDC00)),
            None => Some('\u{FFFD}'),
        },
        _ => {
            *high = None;
            Some(char::from_u32(v).unwrap_or('\u{FFFD}'))
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Dest {
    Text,
    Skip,
    FontTable,
    ColorTable,
    Picture,
    /// `{\listtext ...}`: a list item's label ("•", "2.") as plain text.
    ListText,
}

/// Character formatting and destination, saved and restored with each group.
#[derive(Clone, Copy)]
struct Group {
    dest: Dest,
    bold: bool,
    italic: bool,
    underline: bool,
    /// Font size in half-points.
    half_pt: i32,
    color: usize,
    font: usize,
    uc: i32,
}

impl Default for Group {
    fn default() -> Self {
        Group { dest: Dest::Text, bold: false, italic: false, underline: false, half_pt: 24, color: 0, font: 0, uc: 1 }
    }
}

#[derive(Clone, Default)]
struct Font {
    family: Family,
    /// Code page for its `\'hh` bytes; 0 = the document's.
    codepage: u32,
    symbol: bool,
}

/// Paragraph formatting: reset by `\pard`.
#[derive(Clone, Copy, Default)]
struct ParaFmt {
    align: Align,
    left: i32,
    first: i32,
    before: i32,
    after: i32,
    in_table: bool,
}

#[derive(Default)]
struct Picture {
    supported: bool,
    w: i32,
    h: i32,
    goal_w: i32,
    goal_h: i32,
    scale_x: i32,
    scale_y: i32,
    data: Option<Range<usize>>,
}

const SKIPPED: &[&str] = &[
    "stylesheet", "info", "header", "footer", "headerl", "headerr", "headerf", "footerl", "footerr", "footerf",
    "listtable", "listoverridetable", "rsidtbl", "generator", "xmlnstbl", "themedata", "colorschememapping",
    "datastore", "latentstyles", "fldinst", "filetbl", "revtbl", "pgdsctbl", "mmathPr", "nonshppict", "footnote",
    "annotation", "atnid", "atnauthor", "bkmkstart", "bkmkend", "object", "objdata", "shpinst", "pn",
    "userprops", "docvar", "template", "xform", "falt", "panose",
];

/// The code page a font's `\fcharset` stands for (0 = the document's own).
fn charset_codepage(cs: i32) -> u32 {
    match cs {
        77 => 10000,
        128 => 932,
        129 => 949,
        134 => 936,
        136 => 950,
        161 => 1253,
        162 => 1254,
        163 => 1258,
        177 => 1255,
        178 => 1256,
        186 => 1257,
        204 => 1251,
        222 => 874,
        238 => 1250,
        _ => 0,
    }
}

struct Builder {
    blocks: Vec<Block>,
    pictures: Vec<Range<usize>>,
    fonts: Vec<(usize, Font)>,
    colors: Vec<Option<Color>>,
    codepage: u32,
    /// The paragraph being built.
    inlines: Vec<Inline>,
    /// Text of the current run, and bytes waiting to be decoded in its code page.
    run: String,
    bytes: Vec<u8>,
    run_style: Option<(RunStyle, u32, bool)>,
    para: ParaFmt,
    /// The table being built: finished rows, the current row's cells and the current cell.
    rows: Vec<Vec<Cell>>,
    row: Vec<Cell>,
    cell: Vec<Block>,
    /// Right edges of the current row's cells, in twips.
    cellx: Vec<i32>,
    grid: Vec<i32>,
    /// The current paragraph's list label, and where its text started in `inlines`.
    label: Option<(String, RunStyle)>,
    label_from: usize,
    budget: Budget,
}

impl Builder {
    fn font(&self, i: usize) -> Font {
        self.fonts.iter().find(|(n, _)| *n == i).map(|(_, f)| f.clone()).unwrap_or_default()
    }

    fn style(&self, g: &Group) -> (RunStyle, u32, bool) {
        let font = self.font(g.font);
        let style = RunStyle {
            bold: Some(g.bold),
            italic: Some(g.italic),
            underline: Some(g.underline),
            size_pt: Some(g.half_pt.max(2) as f32 / 2.0),
            color: self.colors.get(g.color).copied().flatten(),
            family: Some(font.family),
        };
        let cp = if font.codepage != 0 { font.codepage } else { self.codepage };
        (style, cp, font.symbol)
    }

    /// Makes `g`'s formatting current, ending the run before if it differs.
    fn set_style(&mut self, g: &Group) {
        let s = self.style(g);
        let same = matches!(&self.run_style, Some(cur) if cur.0 == s.0 && cur.1 == s.1 && cur.2 == s.2);
        if !same {
            self.end_run();
            self.run_style = Some(s);
        }
    }

    fn flush_bytes(&mut self) {
        if self.bytes.is_empty() {
            return;
        }
        let (cp, symbol) = self.run_style.as_ref().map_or((self.codepage, false), |s| (s.1, s.2));
        if symbol {
            // Symbol font: Word's bullets and a few common signs.
            for &b in &self.bytes {
                self.run.push(match b {
                    0xB7 => '\u{2022}',
                    0xA7 => '\u{25AA}',
                    0xD8 => '\u{2794}',
                    0xFC => '\u{2713}',
                    b => b as char,
                });
            }
        } else {
            self.run.push_str(&charset::decode_codepage(&self.bytes, cp));
        }
        self.bytes.clear();
    }

    fn push_byte(&mut self, g: &Group, b: u8) {
        if !self.budget.char() {
            return;
        }
        self.set_style(g);
        self.bytes.push(b);
    }

    fn push_char(&mut self, g: &Group, c: char) {
        if !self.budget.char() {
            return;
        }
        self.set_style(g);
        self.flush_bytes();
        self.run.push(c);
    }

    fn end_run(&mut self) {
        self.flush_bytes();
        if !self.run.is_empty() {
            let style = self.run_style.map(|s| s.0).unwrap_or_default();
            self.inlines.push(Inline::Text(std::mem::take(&mut self.run), style));
        }
    }

    fn push_inline(&mut self, i: Inline) {
        self.end_run();
        self.inlines.push(i);
    }

    /// Ends the paragraph (`\par`, or a cell's last paragraph).
    fn end_para(&mut self, g: &Group) {
        self.end_run();
        let p = self.para;
        let mark = self.style(g).0;
        let para = Para {
            inlines: std::mem::take(&mut self.inlines),
            align: p.align,
            indent: (p.left + p.first.max(0)).max(0),
            hanging: (-p.first).max(0).min(p.left.max(0)),
            before: p.before,
            after: p.after,
            label: self.label.take(),
            mark,
        };
        // A blank paragraph costs like a short line, so a file of nothing but \par can't fill memory.
        if para.inlines.is_empty() && para.label.is_none() && self.budget.text("                ").len() < 16 {
            return;
        }
        if p.in_table {
            self.cell.push(Block::Para(para));
        } else {
            self.end_table();
            self.blocks.push(Block::Para(para));
        }
    }

    fn end_cell(&mut self, g: &Group) {
        if !self.inlines.is_empty() || !self.run.is_empty() || !self.bytes.is_empty() || self.cell.is_empty() {
            let in_table = self.para.in_table;
            self.para.in_table = true;
            self.end_para(g);
            self.para.in_table = in_table;
        }
        self.row.push(Cell { span: 1, shade: None, blocks: std::mem::take(&mut self.cell) });
    }

    fn end_row(&mut self) {
        if self.row.is_empty() {
            return;
        }
        if self.rows.is_empty() {
            let mut prev = 0;
            self.grid = self.cellx.iter().map(|&x| {
                let w = (x - prev).max(1);
                prev = x;
                w
            }).collect();
        }
        self.rows.push(std::mem::take(&mut self.row));
    }

    fn end_table(&mut self) {
        if !self.row.is_empty() {
            self.end_row();
        }
        if !self.rows.is_empty() {
            let rows = std::mem::take(&mut self.rows);
            let grid = std::mem::take(&mut self.grid);
            let grid = if grid.len() == rows.iter().map(Vec::len).max().unwrap_or(0) { grid } else { Vec::new() };
            self.blocks.push(Block::Table(Table { grid, rows, borders: true }));
        }
    }
}

/// Parses RTF into flow blocks.
pub fn parse(src: &[u8]) -> Parsed {
    parse_with(src, false)
}

/// [`parse`], or with `show_all` up to [`budget::ALL_CHARS`] characters.
pub fn parse_with(src: &[u8], show_all: bool) -> Parsed {
    let mut b = Builder {
        blocks: Vec::new(),
        pictures: Vec::new(),
        fonts: Vec::new(),
        colors: Vec::new(),
        codepage: 1252,
        inlines: Vec::new(),
        run: String::new(),
        bytes: Vec::new(),
        run_style: None,
        para: ParaFmt::default(),
        rows: Vec::new(),
        row: Vec::new(),
        cell: Vec::new(),
        cellx: Vec::new(),
        grid: Vec::new(),
        label: None,
        label_from: 0,
        budget: Budget::for_all(show_all),
    };
    let mut stack: Vec<Group> = Vec::new();
    let mut g = Group::default();
    let mut skip_chars = 0;
    let mut high: Option<u32> = None;
    let mut group_start = false;
    // Font table entry being read: number, name, charset.
    let mut font_entry: Option<(usize, String, i32, bool)> = None;
    let mut color = (0u8, 0u8, 0u8, false);
    let mut pict: Option<Picture> = None;
    let mut pict_depth = 0usize;
    let mut lex = Lexer { s: src, i: 0 };
    while let Some(tok) = lex.next() {
        if b.budget.spent() {
            break;
        }
        let first = std::mem::replace(&mut group_start, false);
        match tok {
            Tok::Open => {
                stack.push(g);
                group_start = true;
            }
            Tok::Close => {
                if g.dest == Dest::FontTable {
                    if let Some((n, name, cs, _)) = font_entry.take() {
                        let name = name.trim().trim_end_matches(';').to_string();
                        let symbol = cs == 2 || name.eq_ignore_ascii_case("symbol");
                        let font = Font { family: family_for(&name), codepage: charset_codepage(cs), symbol };
                        b.fonts.push((n, font));
                    }
                }
                if g.dest == Dest::Picture && stack.len() == pict_depth {
                    if let Some(p) = pict.take() {
                        let scale = |v: i32, s: i32| if s > 0 { v * s / 100 } else { v };
                        let (gw, gh) = (scale(p.goal_w, p.scale_x), scale(p.goal_h, p.scale_y));
                        // Goal sizes are in twips; without them, picture pixels.
                        let (w, h) = if gw > 0 && gh > 0 { (gw / 15, gh / 15) } else { (p.w, p.h) };
                        let (w, h) = (w.clamp(1, 4000), h.clamp(1, 4000));
                        let parent = stack.last().copied().unwrap_or_default();
                        match p.data.filter(|_| p.supported) {
                            Some(range) => {
                                b.set_style(&parent);
                                let key = format!("pic:{}", b.pictures.len());
                                b.pictures.push(range);
                                b.push_inline(Inline::Picture { key: Some(key), w, h });
                            }
                            None => b.push_inline(Inline::Placeholder { label: "Picture", w, h }),
                        }
                    }
                }
                if g.dest == Dest::ListText && stack.last().is_some_and(|p| p.dest != Dest::ListText) {
                    b.end_run();
                    let mut text = String::new();
                    let mut style = None;
                    for i in b.inlines.drain(b.label_from..) {
                        if let Inline::Text(t, s) = i {
                            style.get_or_insert(s);
                            text.push_str(&t);
                        }
                    }
                    let text = text.trim().to_string();
                    if !text.is_empty() {
                        b.label = Some((text, style.unwrap_or_default()));
                    }
                }
                g = stack.pop().unwrap_or(g);
                skip_chars = 0;
            }
            Tok::Symbol(b'*') => {
                if first {
                    g.dest = Dest::Skip;
                    group_start = true; // the destination's name comes next and may undo this
                }
            }
            Tok::Word(w, p) => {
                // Destinations first: they decide what the rest of the group is.
                if first {
                    match w {
                        "fonttbl" => {
                            g.dest = Dest::FontTable;
                            continue;
                        }
                        "colortbl" => {
                            g.dest = Dest::ColorTable;
                            b.colors.clear();
                            continue;
                        }
                        "shppict" => {
                            g.dest = Dest::Text; // the modern picture inside {\*\shppict ...}
                            continue;
                        }
                        "pict" if g.dest != Dest::Skip => {
                            g.dest = Dest::Picture;
                            pict = Some(Picture::default());
                            pict_depth = stack.len();
                            continue;
                        }
                        "fldrslt" => {
                            g.dest = Dest::Text;
                            continue;
                        }
                        "listtext" | "pntext" if g.dest == Dest::Text => {
                            b.end_run();
                            b.label_from = b.inlines.len();
                            g.dest = Dest::ListText;
                            continue;
                        }
                        _ if SKIPPED.contains(&w) => {
                            g.dest = Dest::Skip;
                            continue;
                        }
                        _ => {}
                    }
                }
                match g.dest {
                    Dest::Skip => continue,
                    Dest::FontTable => {
                        match w {
                            "f" => {
                                font_entry = Some((p.unwrap_or(0).max(0) as usize, String::new(), 0, false));
                            }
                            "fcharset" => {
                                if let Some(e) = font_entry.as_mut() {
                                    e.2 = p.unwrap_or(0);
                                }
                            }
                            _ => {}
                        }
                        continue;
                    }
                    Dest::ColorTable => {
                        match w {
                            "red" => color.0 = p.unwrap_or(0).clamp(0, 255) as u8,
                            "green" => color.1 = p.unwrap_or(0).clamp(0, 255) as u8,
                            "blue" => color.2 = p.unwrap_or(0).clamp(0, 255) as u8,
                            _ => {}
                        }
                        color.3 = true;
                        continue;
                    }
                    Dest::Picture => {
                        if let Some(pc) = pict.as_mut() {
                            let v = p.unwrap_or(0);
                            match w {
                                "pngblip" | "jpegblip" | "emfblip" | "wmetafile" => pc.supported = true,
                                "picw" => pc.w = v,
                                "pich" => pc.h = v,
                                "picwgoal" => pc.goal_w = v,
                                "pichgoal" => pc.goal_h = v,
                                "picscalex" => pc.scale_x = v,
                                "picscaley" => pc.scale_y = v,
                                "bin" => {
                                    // Raw binary data: step over it, it can't be shown lazily.
                                    lex.i = (lex.i + v.max(0) as usize).min(src.len());
                                    pc.supported = false;
                                }
                                _ => {}
                            }
                        }
                        continue;
                    }
                    Dest::Text | Dest::ListText => {}
                }
                if g.dest == Dest::ListText && matches!(w, "pard" | "par" | "tab" | "cell" | "row") {
                    continue; // the label's own \pard and \tab don't touch the paragraph
                }
                match w {
                    "ansicpg" => b.codepage = p.unwrap_or(1252).max(0) as u32,
                    "uc" => g.uc = p.unwrap_or(1).max(0),
                    "u" => {
                        let v = p.unwrap_or(0);
                        let v = if v < 0 { v + 65536 } else { v } as u32;
                        if let Some(c) = utf16_unit(&mut high, v) {
                            b.push_char(&g, c);
                        }
                        skip_chars = g.uc;
                        continue;
                    }
                    "plain" => {
                        let keep = (g.dest, g.uc);
                        g = Group { dest: keep.0, uc: keep.1, ..Group::default() };
                    }
                    "b" => g.bold = p != Some(0),
                    "i" => g.italic = p != Some(0),
                    "ul" => g.underline = p != Some(0),
                    "ulnone" => g.underline = false,
                    "fs" => g.half_pt = p.unwrap_or(24),
                    "cf" => g.color = p.unwrap_or(0).max(0) as usize,
                    "f" => g.font = p.unwrap_or(0).max(0) as usize,
                    "pard" => b.para = ParaFmt::default(),
                    "ql" => b.para.align = Align::Left,
                    "qc" => b.para.align = Align::Center,
                    "qr" => b.para.align = Align::Right,
                    "li" | "lin" => b.para.left = p.unwrap_or(0),
                    "fi" => b.para.first = p.unwrap_or(0),
                    "sb" => b.para.before = p.unwrap_or(0).max(0),
                    "sa" => b.para.after = p.unwrap_or(0).max(0),
                    "intbl" => b.para.in_table = true,
                    "trowd" => b.cellx.clear(),
                    "cellx" => b.cellx.push(p.unwrap_or(0)),
                    "cell" | "nestcell" => b.end_cell(&g),
                    "row" | "nestrow" => b.end_row(),
                    "par" | "sect" | "page" => b.end_para(&g),
                    "line" => b.push_inline(Inline::Break),
                    "tab" => b.push_char(&g, '\t'),
                    "lquote" => b.push_char(&g, '\u{2018}'),
                    "rquote" => b.push_char(&g, '\u{2019}'),
                    "ldblquote" => b.push_char(&g, '\u{201C}'),
                    "rdblquote" => b.push_char(&g, '\u{201D}'),
                    "bullet" => b.push_char(&g, '\u{2022}'),
                    "endash" => b.push_char(&g, '\u{2013}'),
                    "emdash" => b.push_char(&g, '\u{2014}'),
                    _ => {}
                }
                skip_chars = 0;
            }
            Tok::Hex(h) => {
                if skip_chars > 0 {
                    skip_chars -= 1;
                } else if matches!(g.dest, Dest::Text | Dest::ListText) {
                    b.push_byte(&g, h);
                }
            }
            Tok::Symbol(c) => {
                if matches!(g.dest, Dest::Text | Dest::ListText) {
                    match c {
                        b'~' => b.push_char(&g, '\u{A0}'),
                        b'_' => b.push_char(&g, '\u{2011}'),
                        // A backslash before a line break is a paragraph break, as TextEdit writes them.
                        b'\n' | b'\r' => b.end_para(&g),
                        b'{' | b'}' | b'\\' => b.push_char(&g, c as char),
                        _ => {}
                    }
                }
            }
            Tok::Text(t) => {
                let start = lex.i - t.len();
                match g.dest {
                    Dest::Text | Dest::ListText => {
                        let mut t = t;
                        while skip_chars > 0 && !t.is_empty() {
                            t = &t[1..];
                            skip_chars -= 1;
                        }
                        for &c in t {
                            b.push_byte(&g, c);
                        }
                    }
                    Dest::FontTable => {
                        if let Some(e) = font_entry.as_mut() {
                            e.1.push_str(&String::from_utf8_lossy(t));
                        }
                    }
                    Dest::ColorTable => {
                        // Each ';' ends an entry; one with no colour words is "auto".
                        for &c in t {
                            if c == b';' {
                                let (r, gr, bl, set) = color;
                                b.colors.push(set.then_some(Color { r, g: gr, b: bl }));
                                color = (0, 0, 0, false);
                            }
                        }
                    }
                    Dest::Picture if stack.len() == pict_depth => {
                        if let Some(pc) = pict.as_mut() {
                            let end = lex.i;
                            pc.data = Some(match pc.data.take() {
                                Some(r) => r.start..end,
                                None => start..end,
                            });
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    // A document that ends without a final \par keeps its last paragraph.
    if !b.inlines.is_empty() || !b.run.is_empty() || !b.bytes.is_empty() {
        b.end_para(&g);
    }
    b.end_table();
    let Builder { blocks, pictures, budget, .. } = b;
    let used = budget.used();
    Parsed { flowed: budget.finish(blocks), pictures, used, read: lex.i }
}
