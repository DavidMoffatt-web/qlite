//! Illustrator (.ai) and EPS drawings.
//!
//! An Illustrator file saved by CS or later with "Create PDF Compatible File" (the default)
//! is a PDF with Illustrator's own data added after it, so it opens with the PDF reader and
//! looks as it does in Illustrator.
//!
//! EPS is PostScript, a programming language: drawing it needs a PostScript interpreter
//! (Ghostscript is tens of MB, under the AGPL). Instead, the preview picture most EPS files
//! carry is shown:
//!
//! - a TIFF after a binary "DOS EPS" header, which Illustrator, Photoshop, CorelDRAW and
//!   InDesign write on Windows by default. It is read in place by Windows Imaging Component,
//!   like a camera RAW's JPEG.
//! - an EPSI preview: a small grey bitmap written as hex in PostScript comments (ps2epsi,
//!   older Unix tools).
//!
//! A file with neither (EPS from Inkscape or a Mac without a TIFF preview, and Illustrator
//! files from before CS) gets a File card saying so. Previews are offered at a drawing's size
//! (see [`vector_size`]), so they fill the window as an SVG does.

use std::{
    io::{Read, Seek, SeekFrom},
    path::Path,
};

use super::{
    file_card,
    image::{fit_within, vector_size, Source},
    raw::scaled_to_sensor,
    Bitmap, Color, Document, Format, OpenContext, Size,
};

pub const EXTENSIONS: &[&str] = &["ai", "eps", "epsf", "epsi"];

pub const FORMAT: Format = Format { name: "eps", extensions: EXTENSIONS, folders: false, open };

/// The binary header Windows programs put in front of an EPS with a TIFF or WMF preview.
const DOS_EPS: [u8; 4] = [0xC5, 0xD0, 0xD3, 0xC6];

/// How far into the PostScript an EPSI preview is looked for: it comes right after the
/// header comments, and a big one is a few hundred KB of hex.
const EPSI_SCAN: u64 = 4 * 1024 * 1024;

/// Largest EPSI preview read, in pixels: real ones are a few hundred pixels a side.
const EPSI_PIXELS: usize = 4096 * 4096;

pub const NO_PREVIEW: &str = "This file has no preview picture saved in it, and drawing PostScript needs a program qlite doesn't include";

fn open(path: &Path, ctx: &OpenContext) -> Result<Box<dyn Document>, String> {
    let mut f = crate::documents::file_access::open(path).map_err(|e| format!("This file can't be read: {e}"))?;
    let mut head = Vec::with_capacity(1024);
    (&mut f).take(1024).read_to_end(&mut head).map_err(|e| format!("This file can't be read: {e}"))?;
    if is_pdf(&head) {
        return pdf(path, ctx);
    }
    let mut ps = (0u64, u64::MAX);
    if let Some(dos) = DosHeader::parse(&head) {
        if dos.tiff.1 > 0 {
            let inner = (ctx.host.platform.open_image_part)(path, dos.tiff.0 as u64, dos.tiff.1 as u64, None)?;
            return super::image::open_picture(path, enlarged(inner));
        }
        ps = (dos.ps.0 as u64, dos.ps.1 as u64);
    }
    f.seek(SeekFrom::Start(ps.0)).map_err(|e| e.to_string())?;
    let mut text = Vec::new();
    f.take(ps.1.min(EPSI_SCAN)).read_to_end(&mut text).map_err(|e| e.to_string())?;
    match Epsi::find(&text) {
        Some(epsi) => super::image::open_picture(path, enlarged(Box::new(epsi))),
        None => Ok(file_card::open(path, Some(NO_PREVIEW))),
    }
}

/// True if the file is a PDF: a PDF-compatible Illustrator file starts as one.
fn is_pdf(head: &[u8]) -> bool {
    memchr::memmem::find(head, b"%PDF-").is_some()
}

#[cfg(windows)]
fn pdf(path: &Path, ctx: &OpenContext) -> Result<Box<dyn Document>, String> {
    (super::pdf::FORMAT.open)(path, ctx)
}

#[cfg(not(windows))]
fn pdf(path: &Path, _ctx: &OpenContext) -> Result<Box<dyn Document>, String> {
    Ok(file_card::open(path, Some("PDFs are drawn by pdfium, which needs Windows")))
}

/// A preview offered at a drawing's size, so it fills the window instead of sitting small in
/// the middle of it.
fn enlarged(inner: Box<dyn Source>) -> Box<dyn Source> {
    let big = vector_size(inner.size());
    scaled_to_sensor(inner, Some((big.width as u32, big.height as u32)))
}

/// Where the parts of a DOS EPS file are: (offset, length) of each.
#[derive(Debug, PartialEq, Eq)]
pub struct DosHeader {
    pub ps: (u32, u32),
    pub wmf: (u32, u32),
    pub tiff: (u32, u32),
}

impl DosHeader {
    pub fn parse(head: &[u8]) -> Option<DosHeader> {
        if !head.starts_with(&DOS_EPS) || head.len() < 28 {
            return None;
        }
        let u = |at: usize| u32::from_le_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]);
        Some(DosHeader { ps: (u(4), u(8)), wmf: (u(12), u(16)), tiff: (u(20), u(24)) })
    }
}

/// An EPSI preview, read into grey levels (0 white, 255 black, as EPSI has it).
pub struct Epsi {
    width: usize,
    height: usize,
    /// One byte per pixel, rows from the top.
    ink: Vec<u8>,
}

impl Epsi {
    /// The preview in PostScript `text`, if it has a readable one.
    pub fn find(text: &[u8]) -> Option<Epsi> {
        const BEGIN: &[u8] = b"%%BeginPreview:";
        let at = memchr::memmem::find(text, BEGIN)? + BEGIN.len();
        let rest = &text[at..];
        let line_end = memchr::memchr2(b'\n', b'\r', rest).unwrap_or(rest.len());
        let nums: Vec<usize> = std::str::from_utf8(&rest[..line_end]).ok()?.split_whitespace().filter_map(|n| n.parse().ok()).collect();
        let (&width, &height, &depth) = (nums.first()?, nums.get(1)?, nums.get(2)?);
        if width == 0 || height == 0 || !matches!(depth, 1 | 2 | 4 | 8) || width.checked_mul(height)? > EPSI_PIXELS {
            return None;
        }
        let body = &rest[line_end..];
        let end = memchr::memmem::find(body, b"%%EndPreview").unwrap_or(body.len());
        let row_bytes = (width * depth).div_ceil(8);
        let mut bytes = Vec::with_capacity(row_bytes * height);
        let mut high: Option<u8> = None;
        for &c in &body[..end] {
            let nibble = match c {
                b'0'..=b'9' => c - b'0',
                b'a'..=b'f' => c - b'a' + 10,
                b'A'..=b'F' => c - b'A' + 10,
                _ => continue, // the "%" each line starts with, spaces, line ends
            };
            match high.take() {
                None => high = Some(nibble),
                Some(h) => bytes.push(h << 4 | nibble),
            }
            if bytes.len() == row_bytes * height {
                break;
            }
        }
        if bytes.len() < row_bytes * height {
            return None;
        }
        let max = (1u16 << depth) - 1;
        let mut ink = Vec::with_capacity(width * height);
        for row in bytes.chunks_exact(row_bytes) {
            for x in 0..width {
                let bit = x * depth;
                let v = (row[bit / 8] >> (8 - depth - bit % 8)) as u16 & max;
                ink.push((v * 255 / max) as u8);
            }
        }
        Some(Epsi { width, height, ink })
    }
}

impl Source for Epsi {
    fn size(&self) -> Size {
        Size { width: self.width as i32, height: self.height as i32 }
    }

    fn decode(&mut self, max: Size, _bg: Color) -> Result<Bitmap, String> {
        let full = fit_within(self.size(), max);
        Ok(self.sampled(full, 0, 0, full.width, full.height))
    }

    fn render_page(&mut self, _index: usize, full: Size, src: super::Rect, _bg: Color) -> Result<Bitmap, String> {
        Ok(self.sampled(full, src.x, src.y, src.w, src.h))
    }
}

impl Epsi {
    /// The part (x, y, w, h) of the preview drawn at `full` size, nearest pixel.
    fn sampled(&self, full: Size, x0: i32, y0: i32, w: i32, h: i32) -> Bitmap {
        let (w, h) = (w.max(1), h.max(1));
        let mut bgrx = Vec::with_capacity(w as usize * h as usize * 4);
        for y in y0..y0 + h {
            let sy = ((y.max(0) as usize * self.height) / full.height.max(1) as usize).min(self.height - 1);
            for x in x0..x0 + w {
                let sx = ((x.max(0) as usize * self.width) / full.width.max(1) as usize).min(self.width - 1);
                let v = 255 - self.ink[sy * self.width + sx];
                bgrx.extend([v, v, v, 0]);
            }
        }
        Bitmap { alpha: false, width: w, height: h, bgrx }
    }
}
