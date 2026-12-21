//! Word 97-2003 documents (.doc, [MS-DOC]): the main text with its paragraphs, bold, italic,
//! underline, sizes and colours (direct and from styles), alignment and indents, tables, and
//! inline PNG, JPEG, BMP, TIFF, WMF and EMF pictures, laid out by [`flow`](super::flow) like a .docx.
//!
//! The text comes from the piece table, formatting from the paragraph and character property
//! pages (FKPs) and the style sheet. Headers, footers, footnotes, comments and field codes are
//! left out; a field shows its result. Floating shapes and text boxes are not drawn, and
//! Mac PICT pictures show as a labelled box. Pictures stay in the file and
//! are read only when they scroll into view.
//!
//! Word 6 and 95 files, and encrypted ones, get a File card.

use std::{
    io::{Read, Seek, SeekFrom},
    path::Path,
};

use cfb::CompoundFile;

use super::{
    flow::{budget, labels, Block, Budget, Cell, FlowDocument, Flowed, Inline, Para, PictureSource, RunStyle, Table},
    Align, Color, Document, Family, Format, OpenContext,
};

pub const EXTENSIONS: &[&str] = &["doc", "dot"];

pub const FORMAT: Format = Format { name: "doc", extensions: EXTENSIONS, folders: false, open };

/// Largest WordDocument or table stream read (RAM budget); the text of a 1,000-page
/// document is a few MB.
const MAX_STREAM: u64 = 64 * 1024 * 1024;

fn open(path: &Path, ctx: &OpenContext) -> Result<Box<dyn Document>, String> {
    let file = crate::documents::file_access::open(path).map_err(|e| format!("This file can't be read: {e}"))?;
    let mut cf = CompoundFile::open(file).map_err(|_| "This isn't a Word 97-2003 document, or it is damaged".to_string())?;
    let mut parsed = parse_compound(&mut cf, ctx.show_all)?;
    if parsed.flowed.capped && !ctx.show_all {
        let more = parsed.total_chars.saturating_sub(budget::MAX_CHARS as u32);
        parsed.flowed.offer = Some(budget::cost(budget::MAX_CHARS, Some(more as u64), budget::CHAR_BYTES));
    }
    Ok(FlowDocument::boxed("doc", parsed.flowed, DataPictures { pictures: parsed.pictures, cf }, ctx.host))
}

/// A picture in the Data stream: where its image bytes are, and what they are.
#[derive(Clone, Copy, Debug)]
pub struct PictureRef {
    pub offset: u64,
    pub len: u64,
    /// A device-independent bitmap without its file header (one is added when read).
    pub dib: bool,
    /// A WMF or EMF behind an OfficeArt metafile header, usually compressed (unpacked when read).
    pub meta: bool,
}

pub struct Parsed {
    pub flowed: Flowed,
    pub pictures: Vec<PictureRef>,
    /// Characters in the main text, shown or not.
    pub total_chars: u32,
}

/// Pictures named "pic:N", the Nth picture in the Data stream, read when first shown.
struct DataPictures {
    pictures: Vec<PictureRef>,
    cf: CompoundFile<crate::documents::file_access::Opened>,
}

impl PictureSource for DataPictures {
    fn load(&mut self, key: &str) -> Option<Vec<u8>> {
        let pic = *self.pictures.get(key.strip_prefix("pic:")?.parse::<usize>().ok()?)?;
        read_picture(&mut self.cf, pic)
    }
}

fn read_picture<F: Read + Seek>(cf: &mut CompoundFile<F>, pic: PictureRef) -> Option<Vec<u8>> {
    let mut s = cf.open_stream("/Data").ok()?;
    if pic.len > 64 * 1024 * 1024 {
        return None;
    }
    s.seek(SeekFrom::Start(pic.offset)).ok()?;
    let mut bytes = vec![0u8; pic.len as usize];
    s.read_exact(&mut bytes).ok()?;
    if pic.dib {
        Some(with_bmp_header(bytes))
    } else if pic.meta {
        unpack_metafile(&bytes)
    } else {
        Some(bytes)
    }
}

/// The WMF or EMF inside an OfficeArt metafile BLIP's data ([MS-ODRAW] OfficeArtMetafileHeader:
/// unpacked size, bounds, size in EMU, packed size, compression), inflated if packed. A WMF
/// gets the placeable header its size needs, which Office leaves out.
pub fn unpack_metafile(bytes: &[u8]) -> Option<Vec<u8>> {
    use std::io::Read as _;
    let u32_at = |i: usize| Some(u32::from_le_bytes(bytes.get(i..i + 4)?.try_into().ok()?));
    let size = u32_at(0)? as usize;
    if size > 64 * 1024 * 1024 {
        return None;
    }
    let (cx, cy) = (u32_at(20)? as i64, u32_at(24)? as i64);
    let saved = u32_at(28)? as usize;
    let body = bytes.get(34..34 + saved.min(bytes.len().saturating_sub(34)))?;
    let data = match bytes.get(32)? {
        0 => {
            let mut out = Vec::with_capacity(size);
            flate2::read::ZlibDecoder::new(body).take(size as u64).read_to_end(&mut out).ok()?;
            out
        }
        _ => body.to_vec(),
    };
    if super::image::metafile_kind(&data).is_some_and(|k| k != super::image::Metafile::Wmf { placeable: false }) {
        return Some(data);
    }
    // A bare WMF: say how big it is, in twips (1440 per inch) from EMU (914400 per inch).
    let tw = |emu: i64| (emu / 635).clamp(1, i16::MAX as i64) as i16;
    let mut out = Vec::with_capacity(data.len() + 22);
    out.extend_from_slice(&[0xD7, 0xCD, 0xC6, 0x9A, 0, 0]);
    for v in [0, 0, tw(cx), tw(cy)] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&1440u16.to_le_bytes());
    out.extend_from_slice(&[0, 0, 0, 0]);
    let sum = out.chunks(2).fold(0u16, |a, w| a ^ u16::from_le_bytes([w[0], w[1]]));
    out.extend_from_slice(&sum.to_le_bytes());
    out.extend_from_slice(&data);
    Some(out)
}

/// A BMP file from a DIB (BITMAPINFOHEADER and pixels).
fn with_bmp_header(dib: Vec<u8>) -> Vec<u8> {
    let le32 = |i: usize| dib.get(i..i + 4).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let header = le32(0);
    let bit_count = dib.get(14..16).map_or(0, |b| u16::from_le_bytes([b[0], b[1]])) as u32;
    let used = le32(32);
    let colors = if used != 0 { used } else if bit_count <= 8 { 1 << bit_count } else { 0 };
    let masks = if le32(16) == 3 && header == 40 { 12 } else { 0 };
    let pixels_at = 14 + header + masks + colors * 4;
    let mut out = Vec::with_capacity(dib.len() + 14);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&((dib.len() + 14) as u32).to_le_bytes());
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(&pixels_at.to_le_bytes());
    out.extend_from_slice(&dib);
    out
}

fn stream<F: Read + Seek>(cf: &mut CompoundFile<F>, name: &str) -> Option<Vec<u8>> {
    let mut s = cf.open_stream(name).ok()?;
    if s.len() > MAX_STREAM {
        return None;
    }
    let mut v = Vec::with_capacity(s.len() as usize);
    s.read_to_end(&mut v).ok()?;
    Some(v)
}

/// Parses an opened compound file.
/// Parses a .doc up to [`budget::MAX_CHARS`] characters, or with `show_all` up to
/// [`budget::ALL_CHARS`].
pub fn parse_compound<F: Read + Seek>(cf: &mut CompoundFile<F>, show_all: bool) -> Result<Parsed, String> {
    let word = stream(cf, "/WordDocument").ok_or("This isn't a Word 97-2003 document, or it is damaged")?;
    let fib = Fib::read(&word)?;
    let table = stream(cf, if fib.table1 { "/1Table" } else { "/0Table" }).ok_or("The document's table stream is missing")?;
    let mut data = cf.open_stream("/Data").ok();
    let mut find_picture = |offset: u32| -> Option<(PictureRef, i32, i32)> {
        let s = data.as_mut()?;
        picture_at(s, offset as u64)
    };
    parse(&word, &table, &fib, &mut find_picture, budget::limit(show_all) as u32)
}

// ---------------------------------------------------------------------------------------------
// The File Information Block.

fn u16_at(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?))
}
fn u32_at(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?))
}
fn i16_at(b: &[u8], i: usize) -> Option<i16> {
    u16_at(b, i).map(|v| v as i16)
}

pub struct Fib {
    table1: bool,
    ccp_text: u32,
    /// (fc, lcb) pairs of FibRgFcLcb, in the table stream.
    pairs: Vec<(u32, u32)>,
}

impl Fib {
    pub fn read(w: &[u8]) -> Result<Fib, String> {
        let bad = || "This isn't a Word 97-2003 document, or it is damaged".to_string();
        if u16_at(w, 0) != Some(0xA5EC) {
            return Err(bad());
        }
        let nfib = u16_at(w, 2).ok_or_else(bad)?;
        if nfib < 101 {
            return Err("Word 6 and Word 95 documents can't be previewed".to_string());
        }
        let flags = u16_at(w, 0x0A).ok_or_else(bad)?;
        if flags & 0x0100 != 0 {
            return Err("This document is password protected".to_string());
        }
        let csw = u16_at(w, 32).ok_or_else(bad)? as usize;
        let lw = 34 + csw * 2;
        let cslw = u16_at(w, lw).ok_or_else(bad)? as usize;
        let rglw = lw + 2;
        let ccp_text = u32_at(w, rglw + 12).ok_or_else(bad)?;
        let fc = rglw + cslw * 4;
        let cb = u16_at(w, fc).ok_or_else(bad)? as usize;
        let pairs = (0..cb)
            .map_while(|i| Some((u32_at(w, fc + 2 + i * 8)?, u32_at(w, fc + 2 + i * 8 + 4)?)))
            .collect();
        Ok(Fib { table1: flags & 0x0200 != 0, ccp_text, pairs })
    }

    fn pair(&self, i: usize) -> Option<(usize, usize)> {
        self.pairs.get(i).map(|&(fc, lcb)| (fc as usize, lcb as usize))
    }
}

const STSHF: usize = 1;
const PLCF_BTE_CHPX: usize = 12;
const PLCF_BTE_PAPX: usize = 13;
const CLX: usize = 33;
const PLF_LST: usize = 73;
const PLF_LFO: usize = 74;

// ---------------------------------------------------------------------------------------------
// The piece table.

struct Piece {
    cp: u32,
    cp_end: u32,
    /// Byte offset of the piece's text in the WordDocument stream.
    fc: u32,
    compressed: bool,
}

fn pieces(table: &[u8], fib: &Fib) -> Result<Vec<Piece>, String> {
    let bad = || "The document's text can't be found".to_string();
    let (fc, lcb) = fib.pair(CLX).ok_or_else(bad)?;
    let clx = table.get(fc..fc + lcb).ok_or_else(bad)?;
    let mut i = 0;
    while clx.get(i) == Some(&1) {
        i += 3 + u16_at(clx, i + 1).ok_or_else(bad)? as usize; // Prc: skip
    }
    if clx.get(i) != Some(&2) {
        return Err(bad());
    }
    let lcb = u32_at(clx, i + 1).ok_or_else(bad)? as usize;
    let plc = clx.get(i + 5..i + 5 + lcb).ok_or_else(bad)?;
    let n = lcb.checked_sub(4).ok_or_else(bad)? / 12;
    let mut out = Vec::with_capacity(n);
    for k in 0..n {
        let cp = u32_at(plc, k * 4).ok_or_else(bad)?;
        let cp_end = u32_at(plc, (k + 1) * 4).ok_or_else(bad)?;
        // Positions only go up. Where they don't, the table is damaged from there on: read
        // as written, pieces going back over the same text would repeat it without end.
        if cp_end < cp {
            break;
        }
        let pcd = (n + 1) * 4 + k * 8;
        let raw = u32_at(plc, pcd + 2).ok_or_else(bad)?;
        let compressed = raw & 0x4000_0000 != 0;
        let fc = raw & 0x3FFF_FFFF;
        out.push(Piece { cp, cp_end, fc: if compressed { fc / 2 } else { fc }, compressed });
    }
    Ok(out)
}

// ---------------------------------------------------------------------------------------------
// Property modifiers (sprms).

/// One sprm: its code and operand.
struct Sprm<'a> {
    code: u16,
    arg: &'a [u8],
}

impl Sprm<'_> {
    fn byte(&self) -> u8 {
        self.arg.first().copied().unwrap_or(0)
    }
    fn word(&self) -> u16 {
        u16_at(self.arg, 0).unwrap_or(0)
    }
    fn signed(&self) -> i32 {
        i16_at(self.arg, 0).unwrap_or(0) as i32
    }
}

fn sprms(grpprl: &[u8]) -> impl Iterator<Item = Sprm<'_>> {
    let mut i = 0;
    std::iter::from_fn(move || {
        let code = u16_at(grpprl, i)?;
        let len = match code >> 13 {
            0 | 1 => 1,
            2 | 4 | 5 => 2,
            3 => 4,
            7 => 3,
            _ => {
                // Variable: a size byte, except the two table sprms with a 2-byte size.
                if code == 0xD608 || code == 0xD606 {
                    let n = u16_at(grpprl, i + 2)? as usize;
                    i += 1; // the size's second byte
                    n.saturating_sub(1) + 1
                } else {
                    *grpprl.get(i + 2)? as usize + 1
                }
            }
        };
        let start = i + 2;
        let arg = grpprl.get(start..(start + len).min(grpprl.len()))?;
        i = start + len;
        Some(Sprm { code, arg })
    })
}

/// Character properties.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Chp {
    bold: bool,
    italic: bool,
    underline: bool,
    /// Half-points.
    size: u16,
    color: Option<Color>,
    font_mono: bool,
    hidden: bool,
    /// sprmCPicLocation / sprmCFData: where this character's picture is.
    pic: Option<u32>,
    special: bool,
}

impl Default for Chp {
    fn default() -> Self {
        Chp { bold: false, italic: false, underline: false, size: 20, color: None, font_mono: false, hidden: false, pic: None, special: false }
    }
}

const ICO: [Option<(u8, u8, u8)>; 17] = [
    None,
    Some((0, 0, 0)),
    Some((0, 0, 255)),
    Some((0, 255, 255)),
    Some((0, 255, 0)),
    Some((255, 0, 255)),
    Some((255, 0, 0)),
    Some((255, 255, 0)),
    Some((255, 255, 255)),
    Some((0, 0, 128)),
    Some((0, 128, 128)),
    Some((0, 128, 0)),
    Some((128, 0, 128)),
    Some((128, 0, 0)),
    Some((128, 128, 0)),
    Some((128, 128, 128)),
    Some((192, 192, 192)),
];

impl Chp {
    /// Applies `grpprl` on top of `self`; `style` is what toggles (0x80/0x81) refer to.
    fn apply(&mut self, grpprl: &[u8], style: &Chp, styles: &Styles) {
        let toggle = |v: u8, base: bool| match v {
            0 => false,
            1 => true,
            0x80 => base,
            0x81 => !base,
            _ => base,
        };
        for s in sprms(grpprl) {
            match s.code {
                0x4A30 => {
                    // sprmCIstd: a character style.
                    if let Some(c) = styles.chp(s.word() as usize, 0) {
                        *self = Chp { pic: self.pic, special: self.special, ..c };
                    }
                }
                0x0835 => self.bold = toggle(s.byte(), style.bold),
                0x0836 => self.italic = toggle(s.byte(), style.italic),
                0x083C => self.hidden = toggle(s.byte(), style.hidden),
                0x2A3E => self.underline = s.byte() != 0,
                0x4A43 => self.size = s.word().max(2),
                0x2A42 => self.color = ICO.get(s.byte() as usize).copied().flatten().map(|(r, g, b)| Color { r, g, b }),
                0x6870 => {
                    let a = s.arg;
                    self.color = (a.len() >= 4 && a[3] != 0xFF).then(|| Color { r: a[0], g: a[1], b: a[2] });
                }
                0x6A03 => self.pic = u32_at(s.arg, 0),
                0x0855 => self.special = s.byte() != 0,
                _ => {}
            }
        }
    }

    fn run_style(&self) -> RunStyle {
        RunStyle {
            bold: Some(self.bold),
            italic: Some(self.italic),
            underline: Some(self.underline),
            size_pt: Some(self.size as f32 / 2.0),
            color: self.color,
            family: self.font_mono.then_some(Family::Mono),
        }
    }
}

/// Paragraph properties.
#[derive(Clone, Copy, Debug, Default)]
struct Pap {
    istd: u16,
    align: Align,
    left: i32,
    first: i32,
    before: i32,
    after: i32,
    in_table: bool,
    row_end: bool,
    /// List: 1-based index into the list overrides (0 = not in a list), and the level.
    ilfo: u16,
    ilvl: u8,
}

impl Pap {
    fn apply(&mut self, grpprl: &[u8]) {
        for s in sprms(grpprl) {
            match s.code {
                0x2403 | 0x2461 => {
                    self.align = match s.byte() {
                        1 => Align::Center,
                        2 => Align::Right,
                        _ => Align::Left,
                    }
                }
                0x840F | 0x845E => self.left = s.signed(),
                0x8411 | 0x8460 => self.first = s.signed(),
                0xA413 => self.before = s.word() as i32,
                0xA414 => self.after = s.word() as i32,
                0x2416 => self.in_table = s.byte() != 0,
                0x2417 => self.row_end = s.byte() != 0,
                0x460B => self.ilfo = s.word(),
                0x260A => self.ilvl = s.byte().min(8),
                0x6649 => self.in_table = u32_at(s.arg, 0).unwrap_or(0) > 0, // sprmPItap
                0x664A => {}
                0x244B => self.in_table = self.in_table || s.byte() != 0, // sprmPFInnerTableCell
                0x244C => self.row_end = self.row_end || s.byte() != 0,  // sprmPFInnerTtp
                _ => {}
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The style sheet.

struct Style {
    base: u16,
    /// Paragraph style: its PAPX grpprl; both kinds: their CHPX grpprl.
    papx: Vec<u8>,
    chpx: Vec<u8>,
    is_para: bool,
}

#[derive(Default)]
struct Styles {
    styles: Vec<Option<Style>>,
}

impl Styles {
    fn read(table: &[u8], fib: &Fib) -> Styles {
        Self::try_read(table, fib).unwrap_or_default()
    }

    fn try_read(table: &[u8], fib: &Fib) -> Option<Styles> {
        let (fc, lcb) = fib.pair(STSHF)?;
        let st = table.get(fc..fc + lcb)?;
        let cb_stshi = u16_at(st, 0)? as usize;
        let stshi = st.get(2..2 + cb_stshi)?;
        let cstd = u16_at(stshi, 0)? as usize;
        let cb_base = u16_at(stshi, 2)? as usize;
        let mut i = 2 + cb_stshi;
        let mut styles = Vec::with_capacity(cstd);
        for _ in 0..cstd {
            let cb = u16_at(st, i)? as usize;
            let std = st.get(i + 2..i + 2 + cb)?;
            i += 2 + cb;
            if cb == 0 {
                styles.push(None);
                continue;
            }
            styles.push(Self::style(std, cb_base));
        }
        Some(Styles { styles })
    }

    fn style(std: &[u8], cb_base: usize) -> Option<Style> {
        let w1 = u16_at(std, 2)?;
        let stk = w1 & 0x000F;
        let base = w1 >> 4;
        let cupx = u16_at(std, 4)? & 0x000F;
        // The name: a length, UTF-16 characters and a terminating zero.
        let name_at = cb_base;
        let len = u16_at(std, name_at)? as usize;
        let mut i = name_at + 2 + len * 2 + 2;
        let mut upx = Vec::new();
        for _ in 0..cupx {
            if i % 2 == 1 {
                i += 1;
            }
            let n = u16_at(std, i)? as usize;
            upx.push(std.get(i + 2..i + 2 + n)?.to_vec());
            i += 2 + n;
        }
        let (papx, chpx) = match (stk, upx.len()) {
            (1, 2) => (upx[0].get(2..).unwrap_or_default().to_vec(), upx[1].clone()),
            (2, 1) => (Vec::new(), upx[0].clone()),
            _ => (Vec::new(), Vec::new()),
        };
        Some(Style { base, papx, chpx, is_para: stk == 1 })
    }

    fn get(&self, istd: usize) -> Option<&Style> {
        self.styles.get(istd).and_then(Option::as_ref)
    }

    /// The character properties of style `istd`, with its bases applied first.
    fn chp(&self, istd: usize, depth: usize) -> Option<Chp> {
        let s = self.get(istd)?;
        let mut c = if s.base != 0x0FFF && depth < 10 { self.chp(s.base as usize, depth + 1).unwrap_or_default() } else { Chp::default() };
        let base = c;
        c.apply(&s.chpx, &base, &Styles::default());
        Some(c)
    }

    /// The paragraph properties of paragraph style `istd`, with its bases applied first.
    fn pap(&self, istd: usize, depth: usize) -> Pap {
        let Some(s) = self.get(istd).filter(|s| s.is_para) else { return Pap::default() };
        let mut p = if s.base != 0x0FFF && depth < 10 { self.pap(s.base as usize, depth + 1) } else { Pap::default() };
        p.apply(&s.papx);
        p.istd = istd as u16;
        p
    }
}

// ---------------------------------------------------------------------------------------------
// Formatted runs (FKPs).

/// A run of bytes in the WordDocument stream with the same properties.
struct Run<T> {
    fc: u32,
    fc_end: u32,
    props: T,
}

/// The FKP pages a bin table points to, read into runs sorted by position.
fn fkp_runs<T>(word: &[u8], table: &[u8], pair: Option<(usize, usize)>, mut read: impl FnMut(&[u8], usize) -> T) -> Vec<Run<T>> {
    let mut out = Vec::new();
    let Some((fc, lcb)) = pair else { return out };
    let Some(plc) = table.get(fc..fc + lcb) else { return out };
    let n = lcb.saturating_sub(4) / 8;
    // A page is read once: a table that points at one page over and over would otherwise
    // multiply its runs into gigabytes.
    let mut seen = std::collections::HashSet::new();
    for k in 0..n {
        let Some(pn) = u32_at(plc, (n + 1) * 4 + k * 4) else { break };
        let at = (pn & 0x003F_FFFF) as usize * 512;
        if !seen.insert(at) {
            continue;
        }
        let Some(page) = word.get(at..at + 512) else { continue };
        let crun = page[511] as usize;
        for r in 0..crun {
            let (Some(a), Some(b)) = (u32_at(page, r * 4), u32_at(page, r * 4 + 4)) else { break };
            out.push(Run { fc: a, fc_end: b, props: read(page, r) });
        }
    }
    out.sort_by_key(|r| r.fc);
    out
}

/// The CHPX grpprl of run `r` of a CHPX FKP page.
fn chpx_grpprl(page: &[u8], r: usize, crun: usize) -> &[u8] {
    // A damaged page can claim more runs than fit in it.
    let off = page.get((crun + 1) * 4 + r).copied().unwrap_or(0) as usize * 2;
    if off == 0 {
        return &[];
    }
    let cb = page.get(off).copied().unwrap_or(0) as usize;
    page.get(off + 1..(off + 1 + cb).min(511)).unwrap_or_default()
}

/// The PAPX (style index and grpprl) of run `r` of a PAPX FKP page.
fn papx(page: &[u8], r: usize, crun: usize) -> (u16, &[u8]) {
    let off = page.get((crun + 1) * 4 + r * 13).copied().unwrap_or(0) as usize * 2;
    if off == 0 {
        return (0, &[]);
    }
    let mut cb = page.get(off).copied().unwrap_or(0) as usize;
    let mut start = off + 1;
    if cb == 0 {
        cb = page.get(off + 1).copied().unwrap_or(0) as usize * 2;
        start = off + 2;
    } else {
        cb = cb * 2 - 1;
    }
    let body = page.get(start..(start + cb).min(511)).unwrap_or_default();
    (u16_at(body, 0).unwrap_or(0), body.get(2..).unwrap_or_default())
}

/// The index of the run containing `fc`, trying `hint` (the last hit) first: text is read in
/// order, so it is nearly always the same run or the next.
fn find<T>(runs: &[Run<T>], hint: usize, fc: u32) -> Option<usize> {
    for i in [hint, hint + 1] {
        if runs.get(i).is_some_and(|r| r.fc <= fc && fc < r.fc_end) {
            return Some(i);
        }
    }
    let i = runs.partition_point(|r| r.fc_end <= fc);
    runs.get(i).filter(|r| r.fc <= fc).map(|_| i)
}

// ---------------------------------------------------------------------------------------------
// Pictures.

/// The picture whose PICF is at `offset` in the Data stream: where its image bytes are, and
/// its size at 96 dpi.
fn picture_at<R: Read + Seek>(data: &mut R, offset: u64) -> Option<(PictureRef, i32, i32)> {
    data.seek(SeekFrom::Start(offset)).ok()?;
    let mut head = [0u8; 68];
    data.read_exact(&mut head).ok()?;
    let lcb = u32_at(&head, 0)? as u64;
    let cb_header = u16_at(&head, 4)? as u64;
    let mm = u16_at(&head, 6)?;
    let (dxa, dya) = (i16_at(&head, 28)? as i64, i16_at(&head, 30)? as i64);
    let (mx, my) = (u16_at(&head, 32)? as i64, u16_at(&head, 34)? as i64);
    let scale = |v: i64, m: i64| if m > 0 { v * m / 1000 } else { v };
    let (w, h) = ((scale(dxa, mx) / 15) as i32, (scale(dya, my) / 15) as i32);
    let mut at = offset + cb_header;
    if mm == 0x66 {
        // MM_SHAPEFILE: a picture name comes first.
        let mut n = [0u8; 1];
        data.seek(SeekFrom::Start(at)).ok()?;
        data.read_exact(&mut n).ok()?;
        at += 1 + n[0] as u64;
    }
    let end = offset + lcb.min(64 * 1024 * 1024);
    // OfficeArt records: a shape container, then the picture's store entry (BSE) holding
    // the BLIP, or the BLIP itself.
    let mut pos = at;
    while pos + 8 <= end {
        let mut rh = [0u8; 8];
        data.seek(SeekFrom::Start(pos)).ok()?;
        data.read_exact(&mut rh).ok()?;
        let kind = u16_at(&rh, 2)?;
        let len = u32_at(&rh, 4)? as u64;
        match kind {
            0xF007 => {
                // BSE: 36 fixed bytes, an optional name, then the BLIP record.
                let mut fixed = [0u8; 36];
                data.read_exact(&mut fixed).ok()?;
                let name = fixed[33] as u64;
                let blip = pos + 8 + 36 + name;
                return blip_at(data, blip, w, h);
            }
            0xF018..=0xF117 => return blip_at(data, pos, w, h),
            _ => pos += 8 + len,
        }
    }
    None
}

/// A BLIP record at `pos`: PNG, JPEG, DIB, TIFF, WMF and EMF can be shown; PICT can't.
fn blip_at<R: Read + Seek>(data: &mut R, pos: u64, w: i32, h: i32) -> Option<(PictureRef, i32, i32)> {
    data.seek(SeekFrom::Start(pos)).ok()?;
    let mut rh = [0u8; 8];
    data.read_exact(&mut rh).ok()?;
    let inst = u16_at(&rh, 0)? >> 4;
    let kind = u16_at(&rh, 2)?;
    let len = u32_at(&rh, 4)? as u64;
    let uids = 16 * (1 + (inst & 1) as u64);
    let (skip, dib, meta) = match kind {
        0xF01D | 0xF02A | 0xF01E | 0xF029 => (uids + 1, false, false),
        0xF01F => (uids + 1, true, false),
        // EMF and WMF: the uids, then the metafile header and data read by `unpack_metafile`.
        0xF01A | 0xF01B => (uids, false, true),
        _ => return Some((PictureRef { offset: 0, len: 0, dib: false, meta: false }, w, h)),
    };
    let r = PictureRef { offset: pos + 8 + skip, len: len.saturating_sub(skip), dib, meta };
    Some((r, w, h))
}

// ---------------------------------------------------------------------------------------------
// The text, turned into blocks.

struct Builder {
    /// The next paragraph's list label.
    label: Option<(String, RunStyle)>,
    blocks: Vec<Block>,
    inlines: Vec<Inline>,
    run: String,
    run_style: Option<RunStyle>,
    rows: Vec<Vec<Cell>>,
    row: Vec<Cell>,
    cell: Vec<Block>,
}

impl Builder {
    fn text(&mut self, c: char, style: RunStyle) {
        if self.run_style != Some(style) {
            self.end_run();
            self.run_style = Some(style);
        }
        self.run.push(c);
    }

    fn end_run(&mut self) {
        if !self.run.is_empty() {
            let style = self.run_style.unwrap_or_default();
            self.inlines.push(Inline::Text(std::mem::take(&mut self.run), style));
        }
    }

    fn inline(&mut self, i: Inline) {
        self.end_run();
        self.inlines.push(i);
    }

    fn para(&mut self, pap: &Pap, mark: RunStyle) -> Para {
        self.end_run();
        Para {
            inlines: std::mem::take(&mut self.inlines),
            align: pap.align,
            indent: (pap.left + pap.first.max(0)).max(0),
            hanging: (-pap.first).max(0).min(pap.left.max(0)),
            before: pap.before,
            after: pap.after,
            label: self.label.take(),
            mark,
        }
    }

    /// A paragraph mark (or a cell mark, which also ends a paragraph).
    fn end_para(&mut self, pap: &Pap, mark: RunStyle, cell_mark: bool) {
        if pap.in_table && pap.row_end {
            // The row's own end mark: its paragraph holds nothing.
            self.inlines.clear();
            self.run.clear();
            if !self.row.is_empty() {
                self.rows.push(std::mem::take(&mut self.row));
            }
            return;
        }
        let p = self.para(pap, mark);
        if pap.in_table {
            self.cell.push(Block::Para(p));
            if cell_mark {
                self.row.push(Cell { span: 1, shade: None, blocks: std::mem::take(&mut self.cell) });
            }
        } else {
            self.end_table();
            self.blocks.push(Block::Para(p));
        }
    }

    fn end_table(&mut self) {
        if !self.cell.is_empty() {
            self.row.push(Cell { span: 1, shade: None, blocks: std::mem::take(&mut self.cell) });
        }
        if !self.row.is_empty() {
            self.rows.push(std::mem::take(&mut self.row));
        }
        if !self.rows.is_empty() {
            self.blocks.push(Block::Table(Table { grid: Vec::new(), rows: std::mem::take(&mut self.rows), borders: true }));
        }
    }
}

/// Turns the document's main text into blocks. `picture` finds an inline picture by its
/// position in the Data stream.
pub fn parse(
    word: &[u8],
    table: &[u8],
    fib: &Fib,
    picture: &mut dyn FnMut(u32) -> Option<(PictureRef, i32, i32)>,
    max_chars: u32,
) -> Result<Parsed, String> {
    let pieces = pieces(table, fib)?;
    let styles = Styles::read(table, fib);
    let chp_runs = fkp_runs(word, table, fib.pair(PLCF_BTE_CHPX), |page, r| chpx_grpprl(page, r, page[511] as usize).to_vec());
    let pap_runs = fkp_runs(word, table, fib.pair(PLCF_BTE_PAPX), |page, r| {
        let (istd, g) = papx(page, r, page[511] as usize);
        (istd, g.to_vec())
    });
    let mut b = Builder { label: None, blocks: Vec::new(), inlines: Vec::new(), run: String::new(), run_style: None, rows: Vec::new(), row: Vec::new(), cell: Vec::new() };
    let mut pictures = Vec::new();
    let lists = Lists::read(table, fib);
    let mut counters: Vec<(i32, [i32; 9])> = Vec::new();
    // The paragraph whose label has been worked out (its mark's run), so it is done once.
    let mut labelled_at: Option<Option<usize>> = None;
    // Properties change only at run boundaries, so they are worked out once per run.
    let mut pap_at: Option<usize> = None;
    let mut para = Pap::default();
    let mut base = Chp::default();
    let mut chp_at: Option<(Option<usize>, u16)> = None;
    let mut chp = Chp::default();
    let mut style = RunStyle::default();
    let (mut pap_hint, mut chp_hint) = (0usize, 0usize);
    // Field nesting: true while in a field's instructions (hidden), false in its result.
    let mut fields: Vec<bool> = Vec::new();
    let mut high: Option<u32> = None;
    let end = fib.ccp_text.min(max_chars);
    for piece in &pieces {
        if piece.cp >= end {
            break;
        }
        let stop = piece.cp_end.min(end);
        for cp in piece.cp..stop {
            let k = cp - piece.cp;
            let fc = piece.fc + if piece.compressed { k } else { k * 2 };
            let unit = if piece.compressed {
                word.get(fc as usize).map(|&c| c as u16)
            } else {
                u16_at(word, fc as usize)
            };
            let Some(unit) = unit else { break };
            // The paragraph's style and formatting, then the run's.
            let pi = find(&pap_runs, pap_hint, fc);
            if pi != pap_at || pap_at.is_none() {
                pap_hint = pi.unwrap_or(pap_hint);
                let (istd, g) = pi.map(|i| (pap_runs[i].props.0, pap_runs[i].props.1.as_slice())).unwrap_or((0, &[]));
                para = styles.pap(istd as usize, 0);
                para.apply(g);
                if let Some(level) = lists.level(para.ilfo, para.ilvl) {
                    // The list level's indents sit between the style's and the paragraph's own.
                    let (ilfo, ilvl) = (para.ilfo, para.ilvl);
                    para = styles.pap(istd as usize, 0);
                    para.apply(&level.papx);
                    para.apply(g);
                    (para.ilfo, para.ilvl) = (ilfo, ilvl);
                }
                base = styles.chp(para.istd as usize, 0).unwrap_or_default();
                pap_at = pi;
                chp_at = None;
            }
            let ci = find(&chp_runs, chp_hint, fc);
            if chp_at != Some((ci, para.istd)) {
                chp_hint = ci.unwrap_or(chp_hint);
                chp = base;
                if let Some(i) = ci {
                    chp.apply(&chp_runs[i].props, &base, &styles);
                }
                style = chp.run_style();
                chp_at = Some((ci, para.istd));
            }
            if labelled_at != Some(pap_at) && b.inlines.is_empty() && b.run.is_empty() {
                labelled_at = Some(pap_at);
                b.label = lists.label(para.ilfo, para.ilvl, &mut counters).map(|l| (l, base.run_style()));
            }
            let hidden_field = fields.last().copied().unwrap_or(false);
            match unit {
                0x13 => fields.push(true),
                0x14 => {
                    if let Some(f) = fields.last_mut() {
                        *f = false;
                    }
                }
                0x15 => {
                    fields.pop();
                }
                _ if hidden_field => {}
                0x0D | 0x0C => {
                    b.end_para(&para, style, false);
                    labelled_at = None;
                }
                0x07 => {
                    b.end_para(&para, style, true);
                    labelled_at = None;
                }
                _ if chp.hidden => {}
                0x0B => b.inline(Inline::Break),
                0x09 => b.text('\t', style),
                0x01 if chp.special => match chp.pic.and_then(&mut *picture) {
                    Some((r, w, h)) if r.len > 0 => {
                        let key = format!("pic:{}", pictures.len());
                        pictures.push(r);
                        b.inline(Inline::Picture { key: Some(key), w: w.clamp(1, 4000), h: h.clamp(1, 4000) });
                    }
                    Some((_, w, h)) if w > 0 && h > 0 => {
                        b.inline(Inline::Placeholder { label: "Picture", w: w.min(4000), h: h.min(4000) })
                    }
                    _ => {}
                },
                0x1E => b.text('\u{2011}', style),
                0x00..=0x08 | 0x0E..=0x12 | 0x16..=0x1F => {}
                // Compressed text is Windows-1252.
                _ if piece.compressed => b.text(super::locale::cp1252(unit as u8), style),
                _ => {
                    if let Some(c) = super::rtf::utf16_unit(&mut high, unit as u32) {
                        b.text(c, style);
                    }
                }
            }
        }
    }
    if !b.inlines.is_empty() || !b.run.is_empty() {
        let mark = b.run_style.unwrap_or_default();
        b.end_para(&Pap::default(), mark, false);
    }
    b.end_table();
    let budget = Budget::new(max_chars as usize);
    if fib.ccp_text > max_chars {
        budget.cut();
    }
    Ok(Parsed { flowed: budget.finish(b.blocks), pictures, total_chars: fib.ccp_text })
}


// ---------------------------------------------------------------------------------------------
// Lists.

struct Level {
    start: i32,
    /// Number format: 0 decimal, 1/2 upper/lower roman, 3/4 upper/lower letter, 23 bullet,
    /// 255 none.
    nfc: u8,
    papx: Vec<u8>,
    /// The label template: characters below 9 stand for that level's number.
    text: Vec<u16>,
}

#[derive(Default)]
struct Lists {
    /// By list id: its levels.
    lists: Vec<(i32, Vec<Level>)>,
    /// List overrides (what paragraphs point at, 1-based): their list id.
    overrides: Vec<i32>,
}

impl Lists {
    fn read(table: &[u8], fib: &Fib) -> Lists {
        Self::try_read(table, fib).unwrap_or_default()
    }

    fn try_read(table: &[u8], fib: &Fib) -> Option<Lists> {
        let (fc, lcb) = fib.pair(PLF_LST)?;
        let (lfo_fc, _) = fib.pair(PLF_LFO)?;
        let count = i16_at(table, fc)?.max(0) as usize;
        // The levels follow the LSTF array, after the PlfLst itself.
        let mut at = fc + lcb;
        let mut lists = Vec::with_capacity(count);
        for k in 0..count {
            let lstf = table.get(fc + 2 + k * 28..fc + 2 + k * 28 + 28)?;
            let lsid = u32_at(lstf, 0)? as i32;
            let simple = lstf[26] & 1 != 0;
            let mut levels = Vec::new();
            for _ in 0..if simple { 1 } else { 9 } {
                let lvlf = table.get(at..at + 28)?;
                let (cb_chpx, cb_papx) = (lvlf[24] as usize, lvlf[25] as usize);
                let papx = table.get(at + 28..at + 28 + cb_papx)?.to_vec();
                let xst = at + 28 + cb_papx + cb_chpx;
                let cch = u16_at(table, xst)? as usize;
                let text = (0..cch).map_while(|i| u16_at(table, xst + 2 + i * 2)).collect();
                levels.push(Level { start: u32_at(lvlf, 0)? as i32, nfc: lvlf[4], papx, text });
                at = xst + 2 + cch * 2;
            }
            lists.push((lsid, levels));
        }
        let n = u32_at(table, lfo_fc)? as usize;
        let overrides = (0..n.min(10_000)).map_while(|i| u32_at(table, lfo_fc + 4 + i * 16).map(|v| v as i32)).collect();
        Some(Lists { lists, overrides })
    }

    fn list(&self, ilfo: u16) -> Option<&(i32, Vec<Level>)> {
        let lsid = *self.overrides.get((ilfo as usize).checked_sub(1)?)?;
        self.lists.iter().find(|(id, _)| *id == lsid)
    }

    fn level(&self, ilfo: u16, ilvl: u8) -> Option<&Level> {
        let (_, levels) = self.list(ilfo)?;
        levels.get(ilvl as usize).or_else(|| levels.first())
    }

    /// The label of the next paragraph at (`ilfo`, `ilvl`), counting it.
    fn label(&self, ilfo: u16, ilvl: u8, counters: &mut Vec<(i32, [i32; 9])>) -> Option<String> {
        let (lsid, levels) = self.list(ilfo)?;
        let lvl = (ilvl as usize).min(levels.len().saturating_sub(1));
        let i = match counters.iter().position(|(id, _)| id == lsid) {
            Some(i) => i,
            None => {
                let mut c = [0; 9];
                for (k, l) in levels.iter().enumerate() {
                    c[k] = l.start - 1;
                }
                counters.push((*lsid, c));
                counters.len() - 1
            }
        };
        let c = &mut counters[i].1;
        c[lvl] += 1;
        for (k, v) in c.iter_mut().enumerate().skip(lvl + 1) {
            *v = levels.get(k).map_or(0, |l| l.start - 1);
        }
        let level = &levels[lvl];
        if level.nfc == 255 {
            return None;
        }
        let mut out = String::new();
        for &u in &level.text {
            match u {
                0..=8 => {
                    let k = u as usize;
                    let nfc = levels.get(k).map_or(0, |l| l.nfc);
                    out.push_str(&number(c[k].max(1), nfc));
                }
                // Symbol-font bullets live in the private use area.
                0xF000..=0xF0FF => out.push(labels::symbol_bullet(char::from_u32(u as u32).unwrap_or('\u{2022}'))),
                _ => out.push(char::from_u32(u as u32).unwrap_or('\u{2022}')),
            }
        }
        let out = out.trim().to_string();
        (!out.is_empty()).then_some(out)
    }
}

/// `n` in list number format `nfc`.
fn number(n: i32, nfc: u8) -> String {
    match nfc {
        1 => labels::roman(n.into()),
        2 => labels::roman(n.into()).to_ascii_lowercase(),
        3 => labels::letters(n.into()),
        4 => labels::letters(n.into()).to_ascii_lowercase(),
        23 => "\u{2022}".to_string(),
        _ => n.to_string(),
    }
}
