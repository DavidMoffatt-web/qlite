//! Windows icons and cursors (.ico, .cur): the largest, richest picture in the file.
//!
//! An icon file holds the same picture at several sizes. Windows Imaging Component would show
//! the first one, often 16 x 16, so the file's directory is read here and only the best entry
//! goes to the decoder: PNG entries as they are, bitmap entries wrapped as a one-picture icon
//! (which is also how a cursor, whose header differs by one field, reaches the icon decoder).

use std::path::Path;

use super::platform::Platform;
use super::{
    codec::picture,
    image::Source,
    Bitmap, Color, Size,
};

/// One picture listed in an icon's directory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    pub width: u32,
    pub height: u32,
    /// Bits per pixel as listed (0 when the file doesn't say).
    pub bits: u16,
    pub offset: usize,
    pub len: usize,
}

/// Whether `bytes` start like an icon (type 1) or cursor (type 2) directory.
pub fn is_icon(bytes: &[u8]) -> bool {
    bytes.len() >= 6 && bytes[0..2] == [0, 0] && matches!(bytes[2..4], [1, 0] | [2, 0]) && u16::from_le_bytes([bytes[4], bytes[5]]) > 0
}

/// The entries of an icon or cursor whose data lies inside the file.
pub fn entries(bytes: &[u8]) -> Vec<Entry> {
    if !is_icon(bytes) {
        return Vec::new();
    }
    let count = u16::from_le_bytes([bytes[4], bytes[5]]) as usize;
    (0..count)
        .filter_map(|i| {
            let e = bytes.get(6 + i * 16..6 + i * 16 + 16)?;
            let side = |b: u8| if b == 0 { 256 } else { b as u32 };
            let len = u32::from_le_bytes(e[8..12].try_into().ok()?) as usize;
            let offset = u32::from_le_bytes(e[12..16].try_into().ok()?) as usize;
            (len > 0 && offset.checked_add(len)? <= bytes.len()).then_some(Entry {
                width: side(e[0]),
                height: side(e[1]),
                bits: u16::from_le_bytes([e[6], e[7]]),
                offset,
                len,
            })
        })
        .collect()
}

/// The entry to show: the most pixels, then the most colours. A PNG entry's real size comes
/// from its header (directories cap sizes at 256).
pub fn best(bytes: &[u8]) -> Option<Entry> {
    entries(bytes)
        .into_iter()
        .map(|mut e| {
            if let Some((w, h)) = picture::header_size(&bytes[e.offset..e.offset + e.len]) {
                if bytes[e.offset..].starts_with(b"\x89PNG") {
                    (e.width, e.height) = (w, h);
                }
            }
            if let Some(bits) = dib_bits(&bytes[e.offset..e.offset + e.len]) {
                e.bits = bits;
            }
            e
        })
        .max_by_key(|e| (e.width as u64 * e.height as u64, e.bits))
}

/// A bitmap entry's bits per pixel, from its BITMAPINFOHEADER.
fn dib_bits(data: &[u8]) -> Option<u16> {
    (data.len() >= 16 && u32::from_le_bytes(data[0..4].try_into().ok()?) >= 40).then(|| u16::from_le_bytes([data[14], data[15]]))
}

/// The best entry as something the image decoder reads: a PNG as it is, a bitmap as an icon
/// file holding only it.
pub fn best_picture(bytes: &[u8]) -> Option<(Vec<u8>, Size)> {
    let e = best(bytes)?;
    let data = &bytes[e.offset..e.offset + e.len];
    let size = Size { width: e.width as i32, height: e.height as i32 };
    if data.starts_with(b"\x89PNG") {
        return Some((data.to_vec(), size));
    }
    let mut out = Vec::with_capacity(22 + data.len());
    out.extend([0, 0, 1, 0, 1, 0]);
    let side = |v: u32| if v >= 256 { 0 } else { v as u8 };
    out.extend([side(e.width), side(e.height), 0, 0, 1, 0]);
    out.extend(e.bits.to_le_bytes());
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(22u32.to_le_bytes());
    out.extend(data);
    Some((out, size))
}

/// An icon or cursor file, opened at its best picture (decoded by `platform`).
pub fn open_source(path: &Path, platform: &'static Platform) -> Result<Box<dyn Source>, String> {
    super::picture_decoding::checked_len(path, super::picture_decoding::ICON_BYTES, "This icon file is too large to preview")?;
    let best = super::with_file_bytes(path, best_picture).map_err(|e| e.to_string())?;
    let (bytes, size) = best.ok_or("This icon file has no pictures in it")?;
    Ok(Box::new(Encoded { bytes, size, platform }))
}

/// A small encoded picture kept in memory and decoded again for each size asked.
pub struct Encoded {
    pub bytes: Vec<u8>,
    pub size: Size,
    pub platform: &'static Platform,
}

impl Source for Encoded {
    fn size(&self) -> Size {
        self.size
    }

    fn decode(&mut self, max: Size, bg: Color) -> Result<Bitmap, String> {
        super::picture_decoding::decode_by_windows(&self.bytes, max, bg, self.platform)
    }
}
