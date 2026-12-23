//! Photoshop files (.psd, and .psb for large documents): the flattened picture Photoshop
//! saves after the layers, which is what the document looks like.
//!
//! The picture is stored a channel at a time, row by row, raw or PackBits-compressed. It is
//! read through once per decode and averaged down to the window's size as it goes, so memory
//! is the window's pixels whatever the document's size. A file saved with "Maximize
//! compatibility" off has a blank white flattened picture: then its layers are stacked
//! instead (8-bit RGB and grey), through their transparency and opacity but without blend
//! modes, masks or effects, so it is close to, not exactly, what Photoshop shows.

use std::{
    io::{BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

use super::{
    image::{fit_within, Source},
    Bitmap, Color, Document, Format, OpenContext, Size,
};

pub const EXTENSIONS: &[&str] = &["psd", "psb"];

pub const FORMAT: Format = Format { name: "psd", extensions: EXTENSIONS, folders: false, open };

fn open(path: &Path, _ctx: &OpenContext) -> Result<Box<dyn Document>, String> {
    super::image::open_picture(path, Box::new(Psd::open(path)?))
}

/// Whether `header` starts like a Photoshop file.
pub fn is_psd(header: &[u8]) -> bool {
    header.len() >= 6 && &header[0..4] == b"8BPS" && matches!(header[4..6], [0, 1] | [0, 2])
}

/// Colour modes, as the header numbers them.
const BITMAP: u16 = 0;
const GRAY: u16 = 1;
const INDEXED: u16 = 2;
const RGB: u16 = 3;
const CMYK: u16 = 4;
const MULTICHANNEL: u16 = 7;
const DUOTONE: u16 = 8;
const LAB: u16 = 9;

/// A Photoshop file's header and where its flattened picture starts.
pub struct Psd {
    path: PathBuf,
    width: u32,
    height: u32,
    channels: u16,
    depth: u16,
    mode: u16,
    /// An indexed picture's colours: 256 reds, then 256 greens, then 256 blues.
    palette: Option<Vec<u8>>,
    /// PSB: larger counts and lengths.
    big: bool,
    /// Where the image data section (its compression field) starts.
    data_at: u64,
    /// Where the layer and mask section's contents start (after its length).
    layers_at: u64,
}

fn bad() -> String {
    "This Photoshop file is damaged or not one qlite can read".to_string()
}

fn be16(b: &[u8]) -> u16 {
    u16::from_be_bytes([b[0], b[1]])
}

fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

/// The longest side a document (or one of its layers) can have.
fn side_limit(big: bool) -> u32 {
    if big {
        300_000
    } else {
        30_000
    }
}

/// The most bytes PackBits can take for a row of `n` bytes: a count byte per 128 literal
/// bytes at worst, with some slack for writers that pad.
fn packed_limit(n: usize) -> usize {
    n + n.div_ceil(128) + 16
}

/// The fewest bytes PackBits can say a row of `n` bytes in: two per run of 128.
fn packed_least(n: usize) -> usize {
    n.div_ceil(128) * 2
}

/// Whether rows of these packed lengths can be a picture's, each `row_bytes` unpacked: at
/// least half are long enough to fill their row. A few damaged rows still show, but a small file
/// can't claim a huge picture of rows that aren't there and have every one of them averaged.
fn rows_there(mut lens: impl ExactSizeIterator<Item = usize>, row_bytes: usize) -> bool {
    let (n, least) = (lens.len(), packed_least(row_bytes));
    let needed = n.div_ceil(2);
    let mut full = 0;
    lens.any(|l| {
        full += usize::from(l >= least);
        full >= needed
    })
}

/// The most layer samples read for one picture, whatever the file's size (about ten seconds'
/// work); a larger file gets [`SAMPLES_PER_BYTE`].
const LAYER_SAMPLES: u64 = 4 << 30;
/// As many as PackBits can pack in a byte.
const SAMPLES_PER_BYTE: u64 = 64;

/// Reads one packed row of `len` bytes into `packed` and unpacks it into `row`. A row
/// claiming more than PackBits could need is read only that far and the rest skipped, so a
/// damaged length can't ask for gigabytes.
fn read_packed_row<R: Read + Seek>(r: &mut R, len: usize, packed: &mut Vec<u8>, row: &mut [u8]) -> Result<(), String> {
    let keep = len.min(packed_limit(row.len()));
    packed.resize(keep, 0);
    r.read_exact(packed).map_err(|_| bad())?;
    if len > keep {
        r.seek(SeekFrom::Current((len - keep) as i64)).map_err(|_| bad())?;
    }
    unpack_bits(packed, row);
    Ok(())
}

fn read_exact_at<R: Read + Seek>(r: &mut R, at: u64, buf: &mut [u8]) -> Result<(), String> {
    r.seek(SeekFrom::Start(at)).map_err(|e| e.to_string())?;
    r.read_exact(buf).map_err(|_| bad())
}

impl Psd {
    /// Reads the header and the lengths of the sections before the picture (a few KB).
    pub fn open(path: &Path) -> Result<Self, String> {
        let mut r = BufReader::new(crate::documents::file_access::open(path).map_err(|e| e.to_string())?);
        let mut psd = Self::read(&mut r)?;
        psd.path = path.to_path_buf();
        Ok(psd)
    }

    fn read<R: Read + Seek>(r: &mut R) -> Result<Self, String> {
        let mut h = [0u8; 26];
        read_exact_at(r, 0, &mut h)?;
        if !is_psd(&h) {
            return Err(bad());
        }
        let big = h[5] == 2;
        let channels = be16(&h[12..]);
        let (height, width) = (be32(&h[14..]), be32(&h[18..]));
        let (depth, mode) = (be16(&h[22..]), be16(&h[24..]));
        let limit = side_limit(big);
        if channels == 0 || channels > 56 || width == 0 || height == 0 || width > limit || height > limit {
            return Err(bad());
        }
        if !matches!(depth, 1 | 8 | 16 | 32) || !matches!(mode, BITMAP | GRAY | INDEXED | RGB | CMYK | MULTICHANNEL | DUOTONE | LAB) {
            return Err("This Photoshop file's colour mode can't be previewed".to_string());
        }
        let needed = match mode {
            RGB | LAB => 3,
            CMYK => 4,
            _ => 1,
        };
        if channels < needed || (depth == 1) != (mode == BITMAP) {
            return Err(bad());
        }
        let mut len = [0u8; 8];
        let mut at = 26u64;
        // Colour mode data (an indexed picture's palette).
        read_exact_at(r, at, &mut len[..4])?;
        let colour_len = be32(&len) as u64;
        let palette = if mode == INDEXED && colour_len >= 768 {
            let mut p = vec![0u8; 768];
            read_exact_at(r, at + 4, &mut p)?;
            Some(p)
        } else if mode == INDEXED {
            return Err(bad());
        } else {
            None
        };
        at += 4 + colour_len;
        // Image resources.
        read_exact_at(r, at, &mut len[..4])?;
        at += 4 + be32(&len) as u64;
        // Layers and masks: skipped, read only when the flattened picture is blank.
        let layers_at = at + if big { 8 } else { 4 };
        if big {
            read_exact_at(r, at, &mut len)?;
            at = at.saturating_add(8).saturating_add(u64::from_be_bytes(len));
        } else {
            read_exact_at(r, at, &mut len[..4])?;
            at += 4 + be32(&len) as u64;
        }
        Ok(Psd { path: PathBuf::new(), width, height, channels, depth, mode, palette, big, data_at: at, layers_at })
    }

    /// The flattened picture averaged down to `target`, read from `r`.
    fn decode_from<R: Read + Seek>(&self, r: &mut R, target: Size) -> Result<Bitmap, String> {
        let (w, h) = (self.width as usize, self.height as usize);
        let (tw, th) = (target.width.max(1) as usize, target.height.max(1) as usize);
        let mut c = [0u8; 2];
        read_exact_at(r, self.data_at, &mut c)?;
        let compression = be16(&c);
        let row_bytes = (w * self.depth as usize).div_ceil(8);
        // Where each channel's rows start, and (RLE) how long each row is.
        let used = match self.mode {
            RGB | LAB => 3,
            CMYK => 4,
            _ => 1,
        };
        let channels = self.channels as usize;
        let (starts, lengths): (Vec<u64>, Option<Vec<u32>>) = match compression {
            0 => ((0..used).map(|ch| self.data_at + 2 + (ch * h * row_bytes) as u64).collect(), None),
            1 => {
                // The table lists every channel's rows; only the colour channels' are read.
                let width = if self.big { 4 } else { 2 };
                let mut table = vec![0u8; used * h * width];
                read_exact_at(r, self.data_at + 2, &mut table)?;
                let lens: Vec<u32> = table.chunks_exact(width).map(|b| if width == 4 { be32(b) } else { be16(b) as u32 }).collect();
                if !rows_there(lens.iter().map(|&l| l as usize), row_bytes) {
                    return Err(bad());
                }
                let mut at = self.data_at + 2 + (channels * h * width) as u64;
                let mut starts = Vec::with_capacity(used);
                for ch in 0..used {
                    starts.push(at);
                    at += lens[ch * h..(ch + 1) * h].iter().map(|&l| l as u64).sum::<u64>();
                }
                (starts, Some(lens))
            }
            _ => return Err("This Photoshop file's picture is stored in a way qlite can't read (zip)".to_string()),
        };

        // Which output column each source column lands in, and how many land in each.
        let col: Vec<u32> = (0..w).map(|x| (x * tw / w) as u32).collect();
        let mut per_col = vec![0u32; tw];
        for &c in &col {
            per_col[c as usize] += 1;
        }
        // Output planes: one for each colour the mode has (indexed gives three).
        let planes_n = if self.mode == INDEXED { 3 } else { used };
        let mut planes = vec![vec![0u8; tw * th]; planes_n];
        let mut packed = Vec::new();
        let mut row = vec![0u8; row_bytes];
        let mut values = vec![0u8; w];
        for ch in 0..used {
            r.seek(SeekFrom::Start(starts[ch])).map_err(|e| e.to_string())?;
            let fed: Vec<usize> = if self.mode == INDEXED { vec![0, 1, 2] } else { vec![ch] };
            let mut acc = vec![vec![0u32; tw]; fed.len()];
            let mut rows_in = 0u32;
            for y in 0..h {
                match &lengths {
                    None => r.read_exact(&mut row).map_err(|_| bad())?,
                    Some(lens) => read_packed_row(r, lens[ch * h + y] as usize, &mut packed, &mut row)?,
                }
                self.to_bytes(&row, &mut values);
                for (k, &plane) in fed.iter().enumerate() {
                    let a = &mut acc[k];
                    match &self.palette {
                        Some(p) => values.iter().zip(&col).for_each(|(&v, &c)| a[c as usize] += p[plane * 256 + v as usize] as u32),
                        None => values.iter().zip(&col).for_each(|(&v, &c)| a[c as usize] += v as u32),
                    }
                }
                rows_in += 1;
                let oy = y * th / h;
                let last = y + 1 == h || (y + 1) * th / h != oy;
                if last {
                    for (k, &plane) in fed.iter().enumerate() {
                        let out = &mut planes[plane][oy * tw..(oy + 1) * tw];
                        for ((o, a), &n) in out.iter_mut().zip(&acc[k]).zip(&per_col) {
                            let d = n * rows_in;
                            *o = if d == 0 { 0 } else { ((*a + d / 2) / d) as u8 };
                        }
                        acc[k].fill(0);
                    }
                    rows_in = 0;
                }
            }
        }
        Ok(self.to_bitmap(&planes, tw, th))
    }

    /// One row of a channel as 8-bit values.
    fn to_bytes(&self, row: &[u8], out: &mut [u8]) {
        match self.depth {
            1 => {
                // Bitmap mode: 1 is black.
                for (x, o) in out.iter_mut().enumerate() {
                    *o = if row[x / 8] & (0x80 >> (x % 8)) != 0 { 0 } else { 255 };
                }
            }
            8 => out.copy_from_slice(&row[..out.len()]),
            16 => out.iter_mut().zip(row.chunks_exact(2)).for_each(|(o, v)| *o = v[0]),
            _ => out.iter_mut().zip(row.chunks_exact(4)).for_each(|(o, v)| {
                // 32-bit documents are linear light, 0 to 1.
                let f = f32::from_be_bytes([v[0], v[1], v[2], v[3]]).clamp(0.0, 1.0);
                *o = (f.powf(1.0 / 2.2) * 255.0 + 0.5) as u8;
            }),
        }
    }

    fn to_bitmap(&self, planes: &[Vec<u8>], tw: usize, th: usize) -> Bitmap {
        let mut bgrx = Vec::with_capacity(tw * th * 4);
        for i in 0..tw * th {
            let (r, g, b) = match self.mode {
                RGB | INDEXED => (planes[0][i], planes[1][i], planes[2][i]),
                CMYK => {
                    // Stored as 255 minus the ink.
                    let k = planes[3][i] as u32;
                    let ink = |v: u8| ((v as u32 * k + 127) / 255) as u8;
                    (ink(planes[0][i]), ink(planes[1][i]), ink(planes[2][i]))
                }
                LAB => lab_to_rgb(planes[0][i], planes[1][i], planes[2][i]),
                _ => (planes[0][i], planes[0][i], planes[0][i]),
            };
            bgrx.extend([b, g, r, 0]);
        }
        Bitmap { alpha: false, width: tw as i32, height: th as i32, bgrx }
    }
}

impl Source for Psd {
    fn size(&self) -> Size {
        Size { width: self.width as i32, height: self.height as i32 }
    }

    fn decode(&mut self, max: Size, _bg: Color) -> Result<Bitmap, String> {
        let target = fit_within(self.size(), max);
        let mut r = BufReader::with_capacity(256 * 1024, crate::documents::file_access::open(&self.path).map_err(|e| e.to_string())?);
        self.decode_or_layers(&mut r, target)
    }
}

impl Psd {
    /// The flattened picture; if it is blank white (saved with "Maximize compatibility"
    /// off) and the file has layers, the layers stacked instead.
    fn decode_or_layers<R: Read + Seek>(&self, r: &mut R, target: Size) -> Result<Bitmap, String> {
        let flat = self.decode_from(r, target)?;
        if flat.bgrx.chunks_exact(4).all(|p| p[..3] == [255, 255, 255]) {
            if let Ok(Some(stacked)) = self.stack_layers(r, target) {
                return Ok(stacked);
            }
        }
        Ok(flat)
    }

    /// The visible layers drawn one over another on white, each through its own transparency
    /// and opacity, averaged down to `target` as they are read. Blend modes, masks, effects
    /// and adjustment layers are not applied, so this is an approximation of what Photoshop
    /// shows. `None` if there are no layers this can draw (8-bit RGB or grey only).
    fn stack_layers<R: Read + Seek>(&self, r: &mut R, target: Size) -> Result<Option<Bitmap>, String> {
        if self.depth != 8 || !matches!(self.mode, RGB | GRAY) {
            return Ok(None);
        }
        let len_size = if self.big { 8 } else { 4 };
        let mut b = [0u8; 8];
        read_exact_at(r, self.layers_at, &mut b[..len_size])?;
        let info_len = if self.big { u64::from_be_bytes(b) } else { be32(&b) as u64 };
        if info_len < 2 {
            return Ok(None);
        }
        let info_end = (self.layers_at + len_size as u64).saturating_add(info_len);
        let mut at = self.layers_at + len_size as u64;
        read_exact_at(r, at, &mut b[..2])?;
        let count = (be16(&b) as i16).unsigned_abs() as usize;
        at += 2;
        if count == 0 || count > 10_000 {
            return Ok(None);
        }
        let mut layers = Vec::with_capacity(count);
        for _ in 0..count {
            let mut rec = [0u8; 18];
            read_exact_at(r, at, &mut rec)?;
            let rect = [0, 4, 8, 12].map(|i| be32(&rec[i..]) as i32);
            let n = be16(&rec[16..]) as usize;
            at += 18;
            if n > 56 {
                return Err(bad());
            }
            let mut channels = Vec::with_capacity(n);
            for _ in 0..n {
                let mut c = [0u8; 10];
                read_exact_at(r, at, &mut c[..2 + len_size])?;
                let len = if self.big { u64::from_be_bytes(c[2..10].try_into().unwrap()) } else { be32(&c[2..]) as u64 };
                channels.push((be16(&c) as i16, len));
                at += 2 + len_size as u64;
            }
            let mut blend = [0u8; 16];
            read_exact_at(r, at, &mut blend)?;
            let (opacity, flags) = (blend[8], blend[10]);
            let extra = be32(&blend[12..]) as u64;
            let section = if extra <= 1 << 20 {
                let mut e = vec![0u8; extra as usize];
                read_exact_at(r, at + 16, &mut e)?;
                section_type(&e)
            } else {
                0
            };
            at = at.saturating_add(16 + extra);
            layers.push(Layer { top: rect[0], left: rect[1], bottom: rect[2], right: rect[3], channels, opacity, visible: flags & 2 == 0, section });
        }
        hide_inside_hidden_groups(&mut layers);
        let (w, h) = (self.width as usize, self.height as usize);
        let (tw, th) = (target.width.max(1) as usize, target.height.max(1) as usize);
        let colours: &[i16] = if self.mode == RGB { &[0, 1, 2] } else { &[0] };
        let mut canvas = vec![255u8; tw * th * 3];
        let mut drew = false;
        let file_len = r.seek(SeekFrom::End(0)).map_err(|e| e.to_string())?;
        let mut samples_left = LAYER_SAMPLES.max(file_len.saturating_mul(SAMPLES_PER_BYTE));
        for layer in &layers {
            let data_at = at;
            at = layer.channels.iter().fold(at, |a, c| a.saturating_add(c.1));
            if at > info_end {
                return Err(bad());
            }
            // Corners are checked in 64 bits: a layer wider or taller than a document can be
            // is damaged, and is skipped rather than given buffers its size.
            let limit = side_limit(self.big) as i64;
            let (lw, lh) = ((layer.right as i64 - layer.left as i64).max(0), (layer.bottom as i64 - layer.top as i64).max(0));
            if lw > limit || lh > limit {
                continue;
            }
            let (lw, lh) = (lw as usize, lh as usize);
            if !layer.visible || layer.opacity == 0 || lw == 0 || lh == 0 || !colours.iter().all(|id| layer.channels.iter().any(|c| c.0 == *id)) {
                continue;
            }
            // Past the limit, the layers so far are the picture.
            let Some(left) = samples_left.checked_sub((lw * lh * (colours.len() + 1)) as u64) else { break };
            samples_left = left;
            let geo = Geometry { lw, lh, left: layer.left, top: layer.top, w, h, tw, th };
            let mut planes: Vec<(i16, Plane)> = Vec::new();
            let mut ch_at = data_at;
            let mut damaged = false;
            for &(id, len) in &layer.channels {
                // Each once: a layer that lists a channel again is damaged.
                if (colours.contains(&id) || id == -1) && !planes.iter().any(|p| p.0 == id) {
                    match self.layer_plane(r, ch_at, len, &geo)? {
                        Some(plane) => planes.push((id, plane)),
                        None => damaged = true,
                    }
                }
                ch_at = ch_at.saturating_add(len);
            }
            if damaged {
                continue;
            }
            let plane = |id: i16| planes.iter().find(|p| p.0 == id).map(|p| &p.1);
            let Some(first) = plane(0) else { continue };
            let alpha = plane(-1);
            for y in 0..first.h {
                for x in 0..first.w {
                    let i = y * first.w + x;
                    let (cx, cy) = (first.x0 + x, first.y0 + y);
                    if !first.seen[i] {
                        continue;
                    }
                    let a = alpha.map_or(255, |p| p.data[i] as u32) * layer.opacity as u32 / 255;
                    let o = (cy * tw + cx) * 3;
                    for c in 0..3 {
                        let src = plane(colours[c.min(colours.len() - 1)]).map_or(0, |p| p.data[i]) as u32;
                        canvas[o + c] = ((src * a + canvas[o + c] as u32 * (255 - a) + 127) / 255) as u8;
                    }
                }
            }
            drew = true;
        }
        if !drew {
            return Ok(None);
        }
        let mut bgrx = Vec::with_capacity(tw * th * 4);
        for p in canvas.chunks_exact(3) {
            bgrx.extend([p[2], p[1], p[0], 0]);
        }
        Ok(Some(Bitmap { alpha: false, width: tw as i32, height: th as i32, bgrx }))
    }

    /// One layer channel (its compression field at `at`, `len` bytes in all) averaged down
    /// to the part of the target the layer covers.
    /// `None` if the channel's length can't be right for the layer's size (the layer is
    /// skipped).
    fn layer_plane<R: Read + Seek>(&self, r: &mut R, at: u64, len: u64, g: &Geometry) -> Result<Option<Plane>, String> {
        let mut c = [0u8; 2];
        read_exact_at(r, at, &mut c)?;
        let (lw, lh) = (g.lw, g.lh);
        let mut rows: Box<dyn FnMut(&mut R, &mut [u8]) -> Result<(), String>> = match be16(&c) {
            0 => Box::new(|r: &mut R, row: &mut [u8]| r.read_exact(row).map_err(|_| bad())),
            1 => {
                let width = if self.big { 4 } else { 2 };
                let mut table = vec![0u8; lh * width];
                r.read_exact(&mut table).map_err(|_| bad())?;
                let lens: Vec<usize> = table.chunks_exact(width).map(|b| if width == 4 { be32(b) as usize } else { be16(b) as usize }).collect();
                if !rows_there(lens.iter().copied(), lw) {
                    return Ok(None);
                }
                let mut y = 0;
                let mut packed = Vec::new();
                Box::new(move |r: &mut R, row: &mut [u8]| {
                    let len = *lens.get(y).ok_or_else(bad)?;
                    y += 1;
                    read_packed_row(r, len, &mut packed, row)
                })
            }
            kind @ (2 | 3) => {
                // Deflate never grows data by more than a few bytes per 16 KB block.
                let zipped_limit = (lw * lh) as u64 + (lw * lh / 1024) as u64 + 1024;
                if lw * lh > 256 * 1024 * 1024 || len.saturating_sub(2) > zipped_limit {
                    return Ok(None);
                }
                let mut zipped = vec![0u8; len.saturating_sub(2) as usize];
                r.read_exact(&mut zipped).map_err(|_| bad())?;
                let mut all = Vec::with_capacity(lw * lh);
                flate2::read::ZlibDecoder::new(&zipped[..]).take((lw * lh) as u64).read_to_end(&mut all).map_err(|_| bad())?;
                all.resize(lw * lh, 0);
                let mut y = 0;
                Box::new(move |_: &mut R, row: &mut [u8]| {
                    row.copy_from_slice(&all[y * lw..(y + 1) * lw]);
                    if kind == 3 {
                        for x in 1..row.len() {
                            row[x] = row[x].wrapping_add(row[x - 1]);
                        }
                    }
                    y += 1;
                    Ok(())
                })
            }
            _ => return Err(bad()),
        };
        // The target columns and rows the layer covers, clipped to the canvas.
        let col = |x: i64| (x.clamp(0, g.w as i64) as usize * g.tw / g.w).min(g.tw - 1);
        let row_of = |y: i64| (y.clamp(0, g.h as i64) as usize * g.th / g.h).min(g.th - 1);
        let (x0, x1) = (col(g.left as i64), col(g.left as i64 + lw as i64 - 1));
        let (y0, y1) = (row_of(g.top as i64), row_of(g.top as i64 + lh as i64 - 1));
        let (pw, ph) = (x1 - x0 + 1, y1 - y0 + 1);
        let inside = |x: usize| {
            let cx = g.left as i64 + x as i64;
            (0..g.w as i64).contains(&cx).then(|| col(cx) - x0)
        };
        let cols: Vec<Option<usize>> = (0..lw).map(inside).collect();
        let mut sums = vec![0u32; pw * ph];
        let mut counts = vec![0u32; pw * ph];
        let mut row = vec![0u8; lw];
        for y in 0..lh {
            rows(r, &mut row)?;
            let cy = g.top as i64 + y as i64;
            if !(0..g.h as i64).contains(&cy) {
                continue;
            }
            let py = row_of(cy) - y0;
            for (x, c) in cols.iter().enumerate() {
                if let Some(c) = c {
                    sums[py * pw + c] += row[x] as u32;
                    counts[py * pw + c] += 1;
                }
            }
        }
        let data = sums.iter().zip(&counts).map(|(s, n)| if *n == 0 { 0 } else { ((s + n / 2) / n) as u8 }).collect();
        let seen = counts.iter().map(|n| *n > 0).collect();
        Ok(Some(Plane { x0, y0, w: pw, h: ph, data, seen }))
    }
}

struct Layer {
    top: i32,
    left: i32,
    bottom: i32,
    right: i32,
    /// Channel id (0-2 colours, -1 transparency, -2/-3 masks) and its data's length.
    channels: Vec<(i16, u64)>,
    opacity: u8,
    visible: bool,
    /// Group markers: 1 or 2 opens a group (this record carries its name and visibility),
    /// 3 is the end of one; 0 is an ordinary layer.
    section: u32,
}

/// A layer's group marker, from its `lsct` (or `lsdk`) additional information.
fn section_type(extra: &[u8]) -> u32 {
    [&b"8BIMlsct"[..], &b"8BIMlsdk"[..]]
        .iter()
        .find_map(|key| memchr::memmem::find(extra, key))
        .and_then(|i| extra.get(i + 12..i + 16))
        .map_or(0, be32)
}

/// Layers are listed bottom first, and a group's own record (its visibility) comes after
/// its layers, its end marker before them. Walking from the top, a layer inside a hidden
/// group is hidden too.
fn hide_inside_hidden_groups(layers: &mut [Layer]) {
    let mut shown = vec![true];
    for layer in layers.iter_mut().rev() {
        let inside = *shown.last().unwrap_or(&true);
        match layer.section {
            1 | 2 => shown.push(inside && layer.visible),
            3 => {
                if shown.len() > 1 {
                    shown.pop();
                }
            }
            _ => layer.visible &= inside,
        }
    }
}

/// A layer's size and place, the document's size and the target's.
struct Geometry {
    lw: usize,
    lh: usize,
    left: i32,
    top: i32,
    w: usize,
    h: usize,
    tw: usize,
    th: usize,
}

/// A layer channel averaged down: the target pixels from (`x0`, `y0`), `w` x `h`, and which
/// of them the layer covers at all.
struct Plane {
    x0: usize,
    y0: usize,
    w: usize,
    h: usize,
    data: Vec<u8>,
    seen: Vec<bool>,
}

/// Decodes a Photoshop file held in memory (tests, and pictures inside other files).
pub fn decode_bytes(bytes: &[u8], max: Size) -> Result<Bitmap, String> {
    let mut r = std::io::Cursor::new(bytes);
    let psd = Psd::read(&mut r)?;
    psd.decode_or_layers(&mut r, fit_within(psd.size(), max))
}

/// PackBits: a count byte n, then n+1 literal bytes (n < 128) or one byte repeated 257-n
/// times (n > 128). Fills `out`; a short or damaged row leaves the rest as it was.
fn unpack_bits(src: &[u8], out: &mut [u8]) {
    let (mut i, mut o) = (0, 0);
    while i < src.len() && o < out.len() {
        let n = src[i] as i8;
        i += 1;
        if n >= 0 {
            let k = (n as usize + 1).min(src.len() - i).min(out.len() - o);
            out[o..o + k].copy_from_slice(&src[i..i + k]);
            i += n as usize + 1;
            o += k;
        } else if n != -128 && i < src.len() {
            let k = (1 - n as isize) as usize;
            let k = k.min(out.len() - o);
            out[o..o + k].fill(src[i]);
            i += 1;
            o += k;
        }
    }
}

/// CIE L*a*b* (Photoshop's 8-bit encoding) to sRGB, D65.
fn lab_to_rgb(l: u8, a: u8, b: u8) -> (u8, u8, u8) {
    let l = l as f32 * 100.0 / 255.0;
    let (a, b) = (a as f32 - 128.0, b as f32 - 128.0);
    let fy = (l + 16.0) / 116.0;
    let (fx, fz) = (fy + a / 500.0, fy - b / 200.0);
    let f = |t: f32| if t > 6.0 / 29.0 { t * t * t } else { 3.0 * (6.0f32 / 29.0).powi(2) * (t - 4.0 / 29.0) };
    let (x, y, z) = (0.950_47 * f(fx), f(fy), 1.088_83 * f(fz));
    let lin = [3.2406 * x - 1.5372 * y - 0.4986 * z, -0.9689 * x + 1.8758 * y + 0.0415 * z, 0.0557 * x - 0.2040 * y + 1.0570 * z];
    let g = |c: f32| {
        let c = c.clamp(0.0, 1.0);
        let s = if c <= 0.003_130_8 { 12.92 * c } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
        (s * 255.0 + 0.5) as u8
    };
    (g(lin[0]), g(lin[1]), g(lin[2]))
}
