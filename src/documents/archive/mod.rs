//! Archives: the files inside, listed like a folder (path, size, date), capped the same way.
//! Nothing is ever extracted to disk.
//!
//! - Zip, and the packages that are zips under another name (jar, apk, nupkg, vsix, whl, cbz,
//!   appx, msix...): only the central directory at the end of the file is read, straight from
//!   a memory map and one entry at a time, so a zip of any size costs the pages of its
//!   directory that are listed. Nothing is decompressed.
//! - RAR (4 and 5): the block headers are walked through the map; file data is skipped,
//!   never decompressed. See [`rar`].
//! - 7z: the header at the end of the file is read (usually LZMA-packed, so it is
//!   decompressed, within a memory limit). See [`sevenz`].
//! - tar, and tar inside gzip, xz or bzip2: a plain tar's headers are walked through the map.
//!   A compressed one has to be decompressed to reach each header, so it is read on a thread
//!   of its own and the listing fills in as it goes. A compressed file that is not a tar is
//!   listed as the one file inside it. See [`tar`].
//!
//! - Disc images (ISO 9660, Joliet, UDF): the directories are walked through the map. See
//!   [`iso`].
//!
//! The kind of archive is told by its first bytes, not its extension: a .cbr is often a zip.

use std::{fs::File, path::Path};

use crate::documents::FileBytes;

use super::{
    listing::{self, Cost, End, Entry, Whole},
    platform::{self, CivilTime},
    Document, Format, OpenContext,
};

mod iso;
mod rar;
mod sevenz;
mod stream;
mod tar;

pub const EXTENSIONS: &[&str] = &[
    "zip",
    // Zips under other names: Java, Android/iOS apps, NuGet, VS Code/Visual Studio extensions,
    // Python wheels and zipapps, browser extensions, comic books, Windows app packages.
    "jar", "war", "ear", "apk", "aab", "xapk", "ipa", "nupkg", "snupkg", "vsix", "whl", "egg", "pyz", "crx", "xpi",
    "cbz", "appx", "appxbundle", "msix", "msixbundle",
    "7z", "cb7",
    "rar", "cbr",
    "tar", "cbt", "gz", "tgz", "xz", "txz", "bz2", "tbz", "tbz2",
    // Disc images; a .img is listed only if it holds one.
    "iso", "img",
];

/// The settings switch keeps the name it had when only zips were listed.
pub const FORMAT: Format = Format { name: "zip", extensions: EXTENSIONS, folders: false, open };

/// What an archive's first bytes say it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Zip,
    SevenZ,
    Rar,
    Tar,
    Gzip,
    Xz,
    Bzip2,
    Iso,
}

fn kind_of(b: &[u8]) -> Option<Kind> {
    if b.starts_with(b"PK") || b.starts_with(b"Cr24") {
        Some(Kind::Zip)
    } else if b.starts_with(sevenz::SIGNATURE) {
        Some(Kind::SevenZ)
    } else if b.starts_with(b"Rar!\x1a\x07") {
        Some(Kind::Rar)
    } else if b.starts_with(&[0x1f, 0x8b]) {
        Some(Kind::Gzip)
    } else if b.starts_with(&[0xFD, b'7', b'z', b'X', b'Z', 0]) {
        Some(Kind::Xz)
    } else if b.starts_with(b"BZh") {
        Some(Kind::Bzip2)
    } else if iso::is_image(b) {
        Some(Kind::Iso)
    } else if b.get(..512).is_some_and(tar::is_header) {
        Some(Kind::Tar)
    } else if directory(b).is_some() {
        Some(Kind::Zip) // a self-extracting zip, or one with something stuck on the front
    } else {
        None
    }
}

const EMPTY: &str = "This archive is empty";

const EOCD: u32 = 0x0605_4b50;
const EOCD64_LOCATOR: u32 = 0x0706_4b50;
const EOCD64: u32 = 0x0606_4b50;
const CENTRAL: u32 = 0x0201_4b50;
/// The end record is 22 bytes plus a comment of up to 64 KB.
const EOCD_SEARCH: usize = 22 + 0xFFFF;

fn open(path: &Path, ctx: &OpenContext) -> Result<Box<dyn Document>, String> {
    // Many files that aren't disc images end in .img (disk images, firmware, pictures): those
    // show as if no format claimed them.
    let img = crate::documents::has_extension(path, "img");
    let file = File::open(path).map_err(|e| format!("This archive can't be read: {e}"))?;
    let len = file.metadata().map_err(|e| format!("This archive can't be read: {e}"))?.len();
    if len == 0 {
        return if img { Ok(crate::documents::unclaimed(path, ctx)) } else { Err("This file is empty".to_string()) };
    }
    // SAFETY: read-only map; a file truncated under us faults like any other read error would.
    let map = crate::documents::map_file(&file, ctx).map_err(|e| format!("This archive can't be read: {e}"))?;
    let kind = kind_of(&map);
    if img && kind != Some(Kind::Iso) {
        drop(map);
        return Ok(crate::documents::unclaimed(path, ctx));
    }
    match kind {
        Some(Kind::Zip) => Ok(listing::new(Entries::new(map)?, Cost::Cheap, "zip", "This zip file is empty", ctx)),
        Some(Kind::SevenZ) => Ok(listing::new(Whole(sevenz::entries(&map)?.into_iter()), Cost::Cheap, "7z", EMPTY, ctx)),
        Some(Kind::Rar) => Ok(listing::new(rar::Entries::new(map)?, Cost::Cheap, "rar", EMPTY, ctx)),
        Some(Kind::Tar) => Ok(listing::new(tar::Entries::new(stream::MapReader::new(map.into())), Cost::Cheap, "tar", EMPTY, ctx)),
        Some(Kind::Iso) => Ok(listing::new(iso::entries(map)?, Cost::Cheap, "iso", "This disc image is empty", ctx)),
        Some(k @ (Kind::Gzip | Kind::Xz | Kind::Bzip2)) => stream::open(map, k, path, ctx),
        None => Err("This isn't an archive qlite can list, or it is damaged".to_string()),
    }
}

/// The central directory's entries, read lazily from the map. Folders are skipped: every file
/// is listed under its full path inside the zip.
pub struct Entries {
    map: FileBytes,
    pos: usize,
    end: usize,
}

pub(super) fn u16_at(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?))
}
pub(super) fn u32_at(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?))
}
pub(super) fn u64_at(b: &[u8], i: usize) -> Option<u64> {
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
    let mut start = usize::try_from(offset).ok()?;
    let size = usize::try_from(size).ok()?;
    // A zip with something in front of it (a browser extension's header, a self-extractor's
    // program) stores offsets from its own start: its directory then ends where the end
    // record begins.
    if u32_at(b, start) != Some(CENTRAL) && !zip64 {
        start = at.checked_sub(size)?;
    }
    let end = start.checked_add(size)?.min(b.len());
    if start > end {
        return None;
    }
    Some((start, end))
}

/// The DOS date and time a zip entry carries, which is local time already.
pub(super) fn dos_time(date: u16, time: u16) -> Option<CivilTime> {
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

/// The directory ends where its size says; a record that breaks off before that is damage.
impl listing::Entries for Entries {
    fn end(&self) -> End {
        if self.pos >= self.end {
            End::Complete
        } else {
            End::Damaged
        }
    }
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
