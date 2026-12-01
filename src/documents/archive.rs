//! Zip archives: the files inside, listed like a folder (path, size, date), capped the same
//! way. Only the central directory at the end of the file is read, straight from a memory
//! map and one entry at a time, so a zip of any size costs the pages of its directory that
//! are listed. Nothing is ever extracted or decompressed.

use std::{fs::File, path::Path};

use crate::documents::FileBytes;

use super::{
    folder::{self, Entry},
    platform::{self, CivilTime},
    Document, Format, OpenContext,
};

pub const EXTENSIONS: &[&str] = &["zip"];

pub const FORMAT: Format = Format { name: "zip", extensions: EXTENSIONS, folders: false, open };

const EOCD: u32 = 0x0605_4b50;
const EOCD64_LOCATOR: u32 = 0x0706_4b50;
const EOCD64: u32 = 0x0606_4b50;
const CENTRAL: u32 = 0x0201_4b50;
/// The end record is 22 bytes plus a comment of up to 64 KB.
const EOCD_SEARCH: usize = 22 + 0xFFFF;

fn open(path: &Path, ctx: &OpenContext) -> Result<Box<dyn Document>, String> {
    let file = File::open(path).map_err(|e| format!("This zip file can't be read: {e}"))?;
    // SAFETY: read-only map; a file truncated under us faults like any other read error would.
    let map = crate::documents::map_file(&file, ctx).map_err(|e| format!("This zip file can't be read: {e}"))?;
    let entries = Entries::new(map)?;
    Ok(folder::listing(entries, "zip", "This zip file is empty"))
}

/// The central directory's entries, read lazily from the map. Folders are skipped: every file
/// is listed under its full path inside the zip.
pub struct Entries {
    map: FileBytes,
    pos: usize,
    end: usize,
}

fn u16_at(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?))
}
fn u32_at(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?))
}
fn u64_at(b: &[u8], i: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(i..i + 8)?.try_into().ok()?))
}

impl Entries {
    pub fn new(map: FileBytes) -> Result<Entries, String> {
        let (pos, end) = directory(&map).ok_or("This isn't a zip file, or it is damaged")?;
        Ok(Entries { map, pos, end })
    }
}

/// Where the central directory starts and ends. Its entries are read until it ends rather
/// than counted, since some tools write the 16-bit count modulo 65536.
fn directory(b: &[u8]) -> Option<(usize, usize)> {
    let from = b.len().saturating_sub(EOCD_SEARCH);
    let at = (from..b.len().saturating_sub(21)).rev().find(|&i| u32_at(b, i) == Some(EOCD))?;
    let count = u16_at(b, at + 10)?;
    let mut size = u32_at(b, at + 12)? as u64;
    let mut offset = u32_at(b, at + 16)? as u64;
    let zip64 = count == 0xFFFF || size == 0xFFFF_FFFF || offset == 0xFFFF_FFFF;
    if zip64 && at >= 20 && u32_at(b, at - 20) == Some(EOCD64_LOCATOR) {
        let z = usize::try_from(u64_at(b, at - 20 + 8)?).ok()?;
        if u32_at(b, z) == Some(EOCD64) {
            size = u64_at(b, z + 40)?;
            offset = u64_at(b, z + 48)?;
        }
    }
    let start = usize::try_from(offset).ok()?;
    let end = start.checked_add(usize::try_from(size).ok()?)?.min(b.len());
    if start > end {
        return None;
    }
    Some((start, end))
}

/// The DOS date and time a zip entry carries, which is local time already.
fn dos_time(date: u16, time: u16) -> Option<CivilTime> {
    let month = u32::from((date >> 5) & 0xF);
    let day = u32::from(date & 0x1F);
    if date == 0 || !(1..=12).contains(&month) || day == 0 {
        return None;
    }
    Some(CivilTime {
        year: 1980 + i64::from(date >> 9),
        month,
        day,
        hour: u32::from(time >> 11).min(23),
        minute: u32::from((time >> 5) & 0x3F).min(59),
    })
}

/// A name as stored: UTF-8 when the entry says so (or it is plain ASCII), else code page 437.
fn name(raw: &[u8], utf8: bool) -> String {
    if utf8 || raw.is_ascii() {
        return String::from_utf8_lossy(raw).into_owned();
    }
    (platform::get().codepage_decode)(437, raw).unwrap_or_else(|| raw.iter().map(|&c| c as char).collect())
}

/// The real uncompressed size from a Zip64 extra field, when the header says 0xFFFFFFFF.
fn zip64_size(extra: &[u8]) -> Option<u64> {
    let mut i = 0;
    while i + 4 <= extra.len() {
        let id = u16_at(extra, i)?;
        let len = u16_at(extra, i + 2)? as usize;
        if id == 0x0001 {
            return u64_at(extra, i + 4);
        }
        i += 4 + len;
    }
    None
}

impl Iterator for Entries {
    type Item = Entry;

    fn next(&mut self) -> Option<Entry> {
        loop {
            let b = &self.map[..self.end];
            let p = self.pos;
            if u32_at(b, p)? != CENTRAL {
                return None;
            }
            let flags = u16_at(b, p + 8)?;
            let (time, date) = (u16_at(b, p + 12)?, u16_at(b, p + 14)?);
            let size = u32_at(b, p + 24)?;
            let (name_len, extra_len, comment_len) =
                (u16_at(b, p + 28)? as usize, u16_at(b, p + 30)? as usize, u16_at(b, p + 32)? as usize);
            let name_at = p + 46;
            let raw = b.get(name_at..name_at + name_len)?;
            let extra = b.get(name_at + name_len..name_at + name_len + extra_len)?;
            self.pos = name_at + name_len + extra_len + comment_len;
            if raw.last() == Some(&b'/') || raw.last() == Some(&b'\\') {
                continue; // a folder: its files carry its name in their paths
            }
            let size = if size == 0xFFFF_FFFF { zip64_size(extra).unwrap_or(u64::from(size)) } else { u64::from(size) };
            return Some(Entry {
                name: name(raw, flags & 0x0800 != 0),
                is_dir: false,
                size: Some(size),
                modified: None,
                local: dos_time(date, time),
            });
        }
    }
}
