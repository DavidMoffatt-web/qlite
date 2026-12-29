//! Camera RAW files, shown by the JPEG the camera stores inside them.
//!
//! Every RAW format keeps a finished JPEG next to the sensor data (for the camera's own
//! screen), usually at full size. Developing the sensor data would cost hundreds of MB and
//! seconds; the JPEG is decoded like any photo, read straight from inside the file, scaled to
//! the window as it decodes. Only the few KB of the file's directories are read here.
//!
//! Where the JPEG is: TIFF-based files (cr2, nef, arw, dng, pef, srw, rw2...) list it in an
//! image directory, as a JPEG strip or a "JPEG interchange format" offset; Fujifilm's raf
//! gives its offset in a fixed header; Canon's cr3 (an MP4-like box file) holds a full-size
//! one as its first track and a smaller one in a `PRVW` box. Where none of those is found,
//! the start of the file is searched for a JPEG. Lossless JPEG (the sensor data of cr2 and
//! dng) is told apart by its frame marker and passed over.

use std::{
    io::{Read, Seek, SeekFrom},
    path::Path,
};

use super::platform::Platform;
use super::{
    image::{fit_within, Source},
    Bitmap, Color, Document, Format, OpenContext, Rect, Size,
};

pub const EXTENSIONS: &[&str] = &[
    "cr2", "cr3", "nef", "nrw", "arw", "srf", "sr2", "dng", "raf", "rw2", "rwl", "orf", "pef", "srw", "3fr", "erf", "kdc",
    "mef", "mos", "iiq",
];

pub const FORMAT: Format = Format { name: "raw", extensions: EXTENSIONS, folders: false, open };

fn open(path: &Path, ctx: &OpenContext) -> Result<Box<dyn Document>, String> {
    super::image::open_picture(path, open_source(path, ctx.host.platform)?)
}

/// The JPEG inside a RAW file, opened for decoding at any size by `platform`.
pub fn open_source(path: &Path, platform: &Platform) -> Result<Box<dyn Source>, String> {
    let mut f = crate::documents::file_access::open(path).map_err(|e| e.to_string())?;
    let found = find_preview(&mut f).ok_or("No preview picture was found inside this camera RAW file")?;
    let inner = (platform.open_image_part)(path, found.offset, found.len, found.orientation)?;
    Ok(scaled_to_sensor(inner, found.sensor))
}

/// A preview smaller than the photo (some DNGs keep only a 256-pixel one) offered at the
/// photo's size, so it fills the window like the photo would, enlarged as it is decoded.
pub fn scaled_to_sensor(inner: Box<dyn Source>, sensor: Option<(u32, u32)>) -> Box<dyn Source> {
    let shown = inner.size();
    let long = shown.width.max(shown.height).max(1) as f64;
    match sensor.map(|(w, h)| w.max(h) as f64) {
        Some(photo) if photo > long => {
            let k = photo / long;
            let size = Size { width: (shown.width as f64 * k).round() as i32, height: (shown.height as f64 * k).round() as i32 };
            Box::new(Enlarged { inner, size })
        }
        _ => inner,
    }
}

/// A picture offered at a larger `size` than its own: every decode is a scaled render.
struct Enlarged {
    inner: Box<dyn Source>,
    size: Size,
}

impl Source for Enlarged {
    fn size(&self) -> Size {
        self.size
    }

    fn decode(&mut self, max: Size, bg: Color) -> Result<Bitmap, String> {
        let full = fit_within(self.size, max);
        self.inner.render_page(0, full, Rect::new(0, 0, full.width, full.height), bg)
    }

    fn render_page(&mut self, index: usize, full: Size, src: Rect, bg: Color) -> Result<Bitmap, String> {
        self.inner.render_page(index, full, src, bg)
    }
}

/// Where a RAW file's best JPEG is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preview {
    pub offset: u64,
    pub len: u64,
    pub width: u32,
    pub height: u32,
    /// The camera's EXIF orientation (1-8) when the RAW file gives it: the JPEG inside often
    /// has none of its own.
    pub orientation: Option<u16>,
    /// The photo's own size (the largest image the directories list), when they say.
    pub sensor: Option<(u32, u32)>,
}

/// Bytes of a file searched for a JPEG when its directories name none.
const SCAN_BYTES: u64 = 16 * 1024 * 1024;

/// The largest ordinary (baseline or progressive) JPEG in a RAW file.
pub fn find_preview<R: Read + Seek>(r: &mut R) -> Option<Preview> {
    let mut head = [0u8; 16];
    r.seek(SeekFrom::Start(0)).ok()?;
    let n = read_up_to(r, &mut head);
    let head = &head[..n];
    let mut orientation = None;
    let mut sensor = None;
    let mut spots: Vec<(u64, u64)> = Vec::new();
    if head.starts_with(b"FUJIFILMCCD-RAW") {
        let b = read_at(r, 84, 8)?;
        let be = |i: usize| u32::from_be_bytes(b[i..i + 4].try_into().unwrap()) as u64;
        spots.push((be(0), be(4)));
    } else if head.get(4..8) == Some(b"ftyp") {
        cr3_spots(r, &mut spots, &mut orientation);
    } else if let Some(t) = Tiff::new(head) {
        sensor = t.walk(r, &mut spots, &mut orientation);
    }
    let mut best = best_of(r, &spots);
    if best.is_none() {
        best = scan(r);
    }
    best.map(|(offset, len, width, height)| Preview { offset, len, width, height, orientation, sensor })
}

/// Of the places listed, the ordinary JPEG with the most pixels: (offset, len, w, h).
fn best_of<R: Read + Seek>(r: &mut R, spots: &[(u64, u64)]) -> Option<(u64, u64, u32, u32)> {
    spots
        .iter()
        .filter(|(_, len)| *len > 2)
        .filter_map(|&(offset, len)| {
            let (w, h) = jpeg_frame(r, offset, len)?;
            Some((offset, len, w, h))
        })
        .max_by_key(|&(_, _, w, h)| w as u64 * h as u64)
}

fn read_up_to<R: Read>(r: &mut R, buf: &mut [u8]) -> usize {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..]) {
            Ok(0) | Err(_) => break,
            Ok(k) => n += k,
        }
    }
    n
}

fn read_at<R: Read + Seek>(r: &mut R, offset: u64, len: usize) -> Option<Vec<u8>> {
    r.seek(SeekFrom::Start(offset)).ok()?;
    let mut b = vec![0u8; len];
    (read_up_to(r, &mut b) == len).then_some(b)
}

/// Width and height of an ordinary JPEG at `offset` (at most `len` bytes), from its frame
/// header. `None` if it isn't a JPEG, or is a lossless, arithmetic-coded or hierarchical one
/// (which Windows can't decode: a RAW file's sensor data).
pub fn jpeg_frame<R: Read + Seek>(r: &mut R, offset: u64, len: u64) -> Option<(u32, u32)> {
    let end = offset.checked_add(len)?;
    let mut at = offset;
    if read_at(r, at, 2)? != [0xFF, 0xD8] {
        return None;
    }
    at += 2;
    for _ in 0..256 {
        if at + 4 > end {
            return None;
        }
        let m = read_at(r, at, 4)?;
        if m[0] != 0xFF {
            return None;
        }
        let marker = m[1];
        if marker == 0xFF {
            at += 1;
            continue;
        }
        let seg = u16::from_be_bytes([m[2], m[3]]) as u64;
        match marker {
            0xC0..=0xC2 => {
                let f = read_at(r, at + 5, 4)?;
                let h = u16::from_be_bytes([f[0], f[1]]) as u32;
                let w = u16::from_be_bytes([f[2], f[3]]) as u32;
                return (w > 0 && h > 0).then_some((w, h));
            }
            0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF | 0xDA | 0xD9 => return None,
            _ => at += 2 + seg,
        }
    }
    None
}

/// A TIFF header's byte order and first directory (also Panasonic's and Olympus's variants).
struct Tiff {
    le: bool,
    first: u64,
}

/// Tags read from a TIFF directory.
const IMAGE_WIDTH: u16 = 256;
const IMAGE_LENGTH: u16 = 257;
const COMPRESSION: u16 = 259;
const STRIP_OFFSETS: u16 = 273;
const ORIENTATION: u16 = 274;
const STRIP_BYTE_COUNTS: u16 = 279;
const SUB_IFDS: u16 = 330;
const JPEG_OFFSET: u16 = 513;
const JPEG_LENGTH: u16 = 514;
const EXIF_IFD: u16 = 34665;
/// Panasonic rw2: the JPEG itself, as the tag's value.
const PANASONIC_JPEG: u16 = 0x2E;

impl Tiff {
    fn new(head: &[u8]) -> Option<Tiff> {
        let le = match head.get(0..2)? {
            b"II" => true,
            b"MM" => false,
            _ => return None,
        };
        let magic: [u8; 2] = head.get(2..4)?.try_into().ok()?;
        let magic = if le { u16::from_le_bytes(magic) } else { u16::from_be_bytes(magic) };
        // 42 is TIFF; 0x55 Panasonic; 0x4F52 and 0x5352 Olympus.
        if !matches!(magic, 42 | 0x55 | 0x4F52 | 0x5352) {
            return None;
        }
        let b = head.get(4..8)?.try_into().ok()?;
        let first = if le { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) } as u64;
        Some(Tiff { le, first })
    }

    fn u16(&self, b: &[u8]) -> u16 {
        let b = [b[0], b[1]];
        if self.le { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) }
    }

    fn u32(&self, b: &[u8]) -> u32 {
        let b = [b[0], b[1], b[2], b[3]];
        if self.le { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) }
    }

    /// Every JPEG the directories name, and IFD0's orientation. Follows the chain of
    /// directories, their SubIFDs and the EXIF directory, at most 32 directories in all.
    /// Returns the largest image size any directory gives.
    fn walk<R: Read + Seek>(&self, r: &mut R, spots: &mut Vec<(u64, u64)>, orientation: &mut Option<u16>) -> Option<(u32, u32)> {
        let mut largest: Option<(u32, u32)> = None;
        let mut queue = vec![(self.first, true)];
        let mut seen = Vec::new();
        while let Some((at, ifd0)) = queue.pop() {
            if at == 0 || seen.contains(&at) || seen.len() >= 32 {
                continue;
            }
            seen.push(at);
            let Some(n) = read_at(r, at, 2).map(|b| self.u16(&b) as usize) else { continue };
            if n == 0 || n > 1000 {
                continue;
            }
            let Some(table) = read_at(r, at + 2, n * 12 + 4) else { continue };
            let entry = |tag: u16| table[..n * 12].chunks_exact(12).find(|e| self.u16(&e[0..2]) == tag);
            // A tag's values: up to `max` integers (SHORT or LONG), inline or at an offset.
            let values = |r: &mut R, e: &[u8], max: usize| -> Vec<u64> {
                let (kind, count) = (self.u16(&e[2..4]), self.u32(&e[4..8]) as usize);
                let width = match kind {
                    3 => 2,
                    4 | 13 => 4,
                    _ => return Vec::new(),
                };
                let count = count.min(max);
                let bytes = if count * width <= 4 { Some(e[8..8 + count * width].to_vec()) } else { read_at(r, self.u32(&e[8..12]) as u64, count * width) };
                bytes
                    .map(|b| b.chunks_exact(width).map(|c| if width == 2 { self.u16(c) as u64 } else { self.u32(c) as u64 }).collect())
                    .unwrap_or_default()
            };
            let first = |r: &mut R, tag: u16| entry(tag).and_then(|e| values(r, e, 1).first().copied());
            if let (Some(w), Some(h)) = (first(r, IMAGE_WIDTH), first(r, IMAGE_LENGTH)) {
                let (w, h) = (w.min(100_000) as u32, h.min(100_000) as u32);
                if largest.is_none_or(|(lw, lh)| w as u64 * h as u64 > lw as u64 * lh as u64) {
                    largest = Some((w, h));
                }
            }
            if ifd0 {
                *orientation = first(r, ORIENTATION).map(|v| v as u16).filter(|v| (1..=8).contains(v));
            }
            if let (Some(o), Some(l)) = (first(r, JPEG_OFFSET), first(r, JPEG_LENGTH)) {
                spots.push((o, l));
            }
            let compression = first(r, COMPRESSION);
            if matches!(compression, Some(6 | 7)) {
                if let (Some(o), Some(c)) = (entry(STRIP_OFFSETS), entry(STRIP_BYTE_COUNTS)) {
                    let (o, c) = (values(r, o, 2), values(r, c, 2));
                    if o.len() == 1 && c.len() == 1 {
                        spots.push((o[0], c[0]));
                    }
                }
            }
            if let Some(e) = entry(PANASONIC_JPEG) {
                if self.u16(&e[2..4]) == 7 && self.u32(&e[4..8]) > 4 {
                    spots.push((self.u32(&e[8..12]) as u64, self.u32(&e[4..8]) as u64));
                }
            }
            if let Some(e) = entry(SUB_IFDS) {
                queue.extend(values(r, e, 16).into_iter().map(|v| (v, false)));
            }
            if let Some(v) = first(r, EXIF_IFD) {
                queue.push((v, false));
            }
            let next = self.u32(&table[n * 12..n * 12 + 4]) as u64;
            queue.push((next, false));
        }
        largest
    }
}

/// Canon cr3: the full-size JPEG (the first track's only sample), the `PRVW` box's smaller
/// one, and the orientation from the `CMT1` box (a TIFF directory).
fn cr3_spots<R: Read + Seek>(r: &mut R, spots: &mut Vec<(u64, u64)>, orientation: &mut Option<u16>) {
    const CANON: [u8; 16] = [0x85, 0xc0, 0xb6, 0x87, 0x82, 0x0f, 0x11, 0xe0, 0x81, 0x11, 0xf4, 0xce, 0x46, 0x2b, 0x6a, 0x48];
    const PREVIEW: [u8; 16] = [0xea, 0xf4, 0x2b, 0x5e, 0x1c, 0x98, 0x4b, 0x88, 0xb9, 0xfb, 0xb7, 0xdc, 0x40, 0x6e, 0x4d, 0x16];
    let Ok(file_len) = r.seek(SeekFrom::End(0)) else { return };
    for (kind, start, end) in boxes(r, 0, file_len) {
        match &kind {
            b"moov" => {
                for (kind, s, e) in boxes(r, start, end) {
                    match &kind {
                        b"uuid" if read_at(r, s, 16).as_deref() == Some(&CANON) => {
                            if let Some((_, s, _)) = boxes(r, s + 16, e).into_iter().find(|b| &b.0 == b"CMT1") {
                                if let Some(head) = read_at(r, s, 8) {
                                    if let Some(t) = Tiff::new(&head) {
                                        let mut sub = SubReader { r: &mut *r, base: s };
                                        t.ifd0_orientation(&mut sub, orientation);
                                    }
                                }
                            }
                        }
                        b"trak" => {
                            if let Some(spot) = first_sample(r, s, e) {
                                spots.push(spot);
                            }
                        }
                        _ => {}
                    }
                }
            }
            b"uuid" if read_at(r, start, 16).as_deref() == Some(&PREVIEW) => {
                // uuid, then 8 bytes, then the PRVW box: size, "PRVW", 4 bytes, 2, width,
                // height, 2, the JPEG's length, the JPEG.
                let Some(b) = read_at(r, start + 24, 24) else { continue };
                if &b[4..8] == b"PRVW" {
                    let len = u32::from_be_bytes(b[20..24].try_into().unwrap()) as u64;
                    spots.push((start + 48, len));
                }
            }
            _ => {}
        }
    }
}

impl Tiff {
    /// Only IFD0's orientation (CMT1 holds no pictures).
    fn ifd0_orientation<R: Read + Seek>(&self, r: &mut R, orientation: &mut Option<u16>) {
        let Some(n) = read_at(r, self.first, 2).map(|b| self.u16(&b) as usize) else { return };
        let Some(table) = read_at(r, self.first + 2, n.min(1000) * 12) else { return };
        for e in table.chunks_exact(12) {
            if self.u16(&e[0..2]) == ORIENTATION && self.u16(&e[2..4]) == 3 {
                *orientation = Some(self.u16(&e[8..10])).filter(|v| (1..=8).contains(v));
            }
        }
    }
}

/// A reader whose offsets start at `base` of another (a TIFF block inside a box).
struct SubReader<'a, R> {
    r: &'a mut R,
    base: u64,
}

impl<R: Read> Read for SubReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.r.read(buf)
    }
}

impl<R: Seek> Seek for SubReader<'_, R> {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        match pos {
            SeekFrom::Start(v) => self.r.seek(SeekFrom::Start(self.base + v)).map(|p| p - self.base),
            other => self.r.seek(other).map(|p| p.saturating_sub(self.base)),
        }
    }
}

/// The boxes between `start` and `end`: (type, content start, content end).
fn boxes<R: Read + Seek>(r: &mut R, start: u64, end: u64) -> Vec<([u8; 4], u64, u64)> {
    let mut out = Vec::new();
    let mut at = start;
    while at + 8 <= end && out.len() < 256 {
        let Some(h) = read_at(r, at, 8) else { break };
        let kind: [u8; 4] = h[4..8].try_into().unwrap();
        let mut size = u32::from_be_bytes(h[0..4].try_into().unwrap()) as u64;
        let mut header = 8;
        if size == 1 {
            let Some(big) = read_at(r, at + 8, 8) else { break };
            size = u64::from_be_bytes(big.try_into().unwrap());
            header = 16;
        } else if size == 0 {
            size = end - at;
        }
        if size < header || at + size > end {
            break;
        }
        out.push((kind, at + header, at + size));
        at += size;
    }
    out
}

/// A track's first sample: offset (`co64`/`stco`) and size (`stsz`).
fn first_sample<R: Read + Seek>(r: &mut R, start: u64, end: u64) -> Option<(u64, u64)> {
    let find = |r: &mut R, s: u64, e: u64, kind: &[u8; 4]| boxes(r, s, e).into_iter().find(|b| &b.0 == kind).map(|b| (b.1, b.2));
    let (s, e) = find(r, start, end, b"mdia")?;
    let (s, e) = find(r, s, e, b"minf")?;
    let (s, e) = find(r, s, e, b"stbl")?;
    let offset = if let Some((s, _)) = find(r, s, e, b"co64") {
        u64::from_be_bytes(read_at(r, s + 8, 8)?.try_into().ok()?)
    } else {
        let (s, _) = find(r, s, e, b"stco")?;
        u32::from_be_bytes(read_at(r, s + 8, 4)?.try_into().ok()?) as u64
    };
    let (s, _) = find(r, s, e, b"stsz")?;
    let b = read_at(r, s + 4, 12)?;
    let fixed = u32::from_be_bytes(b[0..4].try_into().ok()?) as u64;
    let size = if fixed != 0 { fixed } else { u32::from_be_bytes(b[8..12].try_into().ok()?) as u64 };
    Some((offset, size))
}

/// The largest ordinary JPEG starting in the first [`SCAN_BYTES`] of the file, found by its
/// markers, for RAW files whose directories don't name it (it sits in maker notes).
fn scan<R: Read + Seek>(r: &mut R) -> Option<(u64, u64, u32, u32)> {
    let file_len = r.seek(SeekFrom::End(0)).ok()?;
    let limit = file_len.min(SCAN_BYTES);
    let mut best: Option<(u64, u64, u32, u32)> = None;
    let mut chunk = vec![0u8; 1 << 20];
    // Each start is followed to its end, so a damaged file full of starts with no end would be
    // read to its end from every one of them.
    let mut left = file_len + 4 * SCAN_BYTES;
    let mut pos = 0u64;
    while pos < limit {
        let Some(n) = r.seek(SeekFrom::Start(pos)).ok().map(|_| read_up_to(r, &mut chunk)) else { break };
        if n < 4 {
            break;
        }
        let mut i = 0;
        let mut next = pos + (n as u64).saturating_sub(3);
        while let Some(k) = memchr::memmem::find(&chunk[i..n], b"\xFF\xD8\xFF") {
            let at = pos + (i + k) as u64;
            if at >= limit {
                break;
            }
            if let Some(len) = jpeg_length(r, at, file_len - at, &mut left) {
                if let Some((w, h)) = jpeg_frame(r, at, len) {
                    if best.is_none_or(|b| w as u64 * h as u64 > b.2 as u64 * b.3 as u64) {
                        best = Some((at, len, w, h));
                    }
                    next = next.max(at + len);
                }
            }
            i += k + 3;
        }
        pos = next;
    }
    best
}

/// How long the JPEG at `offset` is: its segments, then its coded data up to the end marker.
/// Stops once it has taken all of `left`, the bytes that may still be read (a small read counts
/// as 1 KB, for its trouble).
fn jpeg_length<R: Read + Seek>(r: &mut R, offset: u64, max: u64, left: &mut u64) -> Option<u64> {
    let end = offset + max;
    let mut at = offset + 2;
    // Segments up to the start of scan.
    loop {
        *left = left.checked_sub(1024)?;
        let m = read_at(r, at, 4)?;
        if m[0] != 0xFF {
            return None;
        }
        if m[1] == 0xFF {
            at += 1;
            continue;
        }
        at += 2 + u16::from_be_bytes([m[2], m[3]]) as u64;
        if m[1] == 0xDA {
            break;
        }
        if at >= end {
            return None;
        }
    }
    // Coded data: 0xFF is followed by 0x00 (a stuffed byte) or a restart marker, except at
    // a marker; a progressive JPEG has more scans, each with its own header.
    let mut buf = vec![0u8; 64 * 1024];
    while at < end {
        r.seek(SeekFrom::Start(at)).ok()?;
        let n = read_up_to(r, &mut buf);
        *left = left.checked_sub(n as u64 + 1024)?;
        if n < 2 {
            return None;
        }
        let mut i = 0;
        while i + 1 < n {
            if buf[i] == 0xFF {
                match buf[i + 1] {
                    0x00 | 0xD0..=0xD7 | 0xFF => {}
                    0xD9 => return Some(at + i as u64 + 2 - offset),
                    _ => {
                        // Another segment (DHT, SOS of the next scan...): skip its body.
                        let seg_at = at + i as u64;
                        let l = read_at(r, seg_at + 2, 2)?;
                        at = seg_at + 2 + u16::from_be_bytes([l[0], l[1]]) as u64;
                        i = usize::MAX;
                        break;
                    }
                }
            }
            i += 1;
        }
        if i != usize::MAX {
            at += (n - 1) as u64;
        }
    }
    None
}
