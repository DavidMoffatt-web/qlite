//! Archives: the files inside, listed like a folder (path, size, date), capped the same way.
//! Listing extracts nothing. A file clicked in the listing of a zip, 7z, tar (compressed or
//! not) or disc image is copied to a temporary file, capped at [`listing::INSIDE_CAP`], and
//! previewed in the listing's place until Back (see `listing::Extract`). RAR files only list.
//!
//! - Zip, and the packages that are zips under another name (jar, apk, nupkg, vsix, whl, cbz,
//!   appx, msix...): only the central directory at the end of the file is read, straight from
//!   a memory map and one entry at a time, so a zip of any size costs the pages of its
//!   directory that are listed. Nothing is decompressed until a file is opened.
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

use std::{collections::HashMap, path::Path, sync::Arc};

use crate::documents::FileBytes;

use super::{
    listing::{self, Cost, End, Entry, Whole},
    locale::{self, CivilTime},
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
    if [&b"PK\x03\x04"[..], b"PK\x05\x06", b"PK\x07\x08", b"Cr24"].iter().any(|m| b.starts_with(m)) {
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
    let file = crate::documents::file_access::open(path).map_err(|e| format!("This archive can't be read: {e}"))?;
    let len = file.metadata().map_err(|e| format!("This archive can't be read: {e}"))?.len();
    if len == 0 {
        return if img { Ok(crate::documents::unclaimed(path, ctx)) } else { Err("This file is empty".to_string()) };
    }
    // SAFETY: read-only map; a file truncated under us faults like any other read error would.
    let map = crate::documents::map_file(file.file(), ctx).map_err(|e| format!("This archive can't be read: {e}"))?;
    let kind = kind_of(&map);
    if img && kind != Some(Kind::Iso) {
        drop(map);
        return Ok(crate::documents::unclaimed(path, ctx));
    }
    match kind {
        Some(Kind::Zip) => {
            let p = path.to_path_buf();
            let extract: listing::Extract = Arc::new(move |wanted, limit, sink| extract_zip(&p, wanted, limit, sink));
            let p = path.to_path_buf();
            let again: listing::Again = Arc::new(move || Ok(Box::new(Entries::new(reopen(&p)?)?)));
            Ok(listing::new_with(Entries::new(map)?, Cost::Cheap, "zip", "This zip file is empty", ctx, Some(extract), Some(again)))
        }
        Some(Kind::SevenZ) => {
            let p = path.to_path_buf();
            let extract: listing::Extract = Arc::new(move |wanted, limit, sink| sevenz::extract(&p, wanted, limit, sink));
            let p = path.to_path_buf();
            let again: listing::Again = Arc::new(move || Ok(Box::new(Whole(sevenz::entries(&reopen(&p)?)?.into_iter()))));
            Ok(listing::new_with(Whole(sevenz::entries(&map)?.into_iter()), Cost::Cheap, "7z", EMPTY, ctx, Some(extract), Some(again)))
        }
        Some(Kind::Rar) => {
            let p = path.to_path_buf();
            let again: listing::Again = Arc::new(move || Ok(Box::new(rar::Entries::new(reopen(&p)?)?)));
            Ok(listing::new_with(rar::Entries::new(map)?, Cost::Cheap, "rar", EMPTY, ctx, None, Some(again)))
        }
        Some(Kind::Tar) => {
            let p = path.to_path_buf();
            let extract: listing::Extract = Arc::new(move |wanted, limit, sink| tar::extract(stream::MapReader::new(reopen(&p)?.into()), wanted, limit, sink));
            let p = path.to_path_buf();
            let again: listing::Again = Arc::new(move || Ok(Box::new(tar::Entries::new(stream::MapReader::new(reopen(&p)?.into())))));
            // Its headers are spread through the whole file: past the first ones, only on "Show all".
            Ok(listing::new_with(tar::Entries::new(stream::MapReader::new(map.into())), Cost::Headers, "tar", EMPTY, ctx, Some(extract), Some(again)))
        }
        Some(Kind::Iso) => {
            let p = path.to_path_buf();
            let extract: listing::Extract = Arc::new(move |wanted, limit, sink| iso::extract(&p, wanted, limit, sink));
            let p = path.to_path_buf();
            let again: listing::Again = Arc::new(move || Ok(Box::new(iso::entries(reopen(&p)?)?)));
            Ok(listing::new_with(iso::entries(map)?, Cost::Cheap, "iso", "This disc image is empty", ctx, Some(extract), Some(again)))
        }
        Some(k @ (Kind::Gzip | Kind::Xz | Kind::Bzip2)) => stream::open(map, k, path, ctx),
        None => Err("This isn't an archive qlite can list, or it is damaged".to_string()),
    }
}

/// Maps the archive at `p` again (for "Show all", or to copy a file out of a tar).
fn reopen(p: &Path) -> Result<FileBytes, String> {
    let file = crate::documents::file_access::open(p).map_err(|e| format!("This archive can't be read: {e}"))?;
    crate::documents::map_file(file.file(), &OpenContext::default()).map_err(|e| format!("This archive can't be read: {e}"))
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
        let (pos, end, _) = directory(&map).ok_or("This isn't a zip file, or it is damaged")?;
        Ok(Entries { map, pos, end })
    }
}

/// Where the central directory starts and ends. Its entries are read until it ends rather
/// than counted, since some tools write the 16-bit count modulo 65536.
fn directory(b: &[u8]) -> Option<(usize, usize, usize)> {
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
    let mut shift = 0;
    let size = usize::try_from(size).ok()?;
    // A zip with something in front of it (a browser extension's header, a self-extractor's
    // program) stores offsets from its own start: its directory then ends where the end
    // record begins.
    if u32_at(b, start) != Some(CENTRAL) && !zip64 {
        let corrected = at.checked_sub(size)?;
        shift = corrected.checked_sub(start).unwrap_or(0);
        start = corrected;
    }
    let end = start.checked_add(size)?.min(b.len());
    if start > end {
        return None;
    }
    Some((start, end, shift))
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

/// `CP_OEMCP`: whichever OEM code page this PC uses (437 or 850 in the West, 936 in China,
/// 932 in Japan).
const OEM: u32 = 1;

/// A name stored with no word on its code page. Archive tools on Windows write those in the OEM
/// code page of the PC they run on, so this PC's own is the best guess. Where that can't read
/// it, code page 437, which gives every byte a character and so keeps different names apart.
pub(super) fn oem_name(raw: &[u8]) -> String {
    if raw.is_ascii() {
        return String::from_utf8_lossy(raw).into_owned();
    }
    let decode = locale::get().codepage_decode;
    let oem = decode(OEM, raw).filter(|s| !s.contains(char::REPLACEMENT_CHARACTER));
    oem.or_else(|| decode(437, raw)).unwrap_or_else(|| raw.iter().map(|&c| c as char).collect())
}

/// True if `raw`, whose zip entry doesn't say it is UTF-8, is UTF-8 all the same. macOS writes
/// such names. From a Unix system, being valid is enough. From Windows, it also takes a
/// character of three bytes or more: the two GBK characters of 图片 ("picture") happen to be
/// valid two-byte UTF-8 too.
fn unmarked_utf8(raw: &[u8], unix: bool) -> bool {
    std::str::from_utf8(raw).is_ok() && (unix || raw.iter().any(|&b| b >= 0xE0))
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

/// One central directory record: what the listing shows, and where the file's data is.
struct Record {
    raw_name: std::ops::Range<usize>,
    extra: std::ops::Range<usize>,
    utf8: bool,
    /// Made on Unix or macOS.
    unix: bool,
    encrypted: bool,
    method: u16,
    time: u16,
    date: u16,
    size: u64,
    packed: u64,
    /// Where the file's local header is.
    local: u64,
    /// Where the next record starts.
    next: usize,
}

impl Record {
    fn read(b: &[u8], p: usize) -> Option<Record> {
        if u32_at(b, p)? != CENTRAL {
            return None;
        }
        let host = *b.get(p + 5)?;
        let flags = u16_at(b, p + 8)?;
        let method = u16_at(b, p + 10)?;
        let (time, date) = (u16_at(b, p + 12)?, u16_at(b, p + 14)?);
        let (packed, size) = (u32_at(b, p + 20)?, u32_at(b, p + 24)?);
        let (name_len, extra_len, comment_len) = (u16_at(b, p + 28)? as usize, u16_at(b, p + 30)? as usize, u16_at(b, p + 32)? as usize);
        let local = u32_at(b, p + 42)?;
        let name_at = p + 46;
        b.get(name_at..name_at + name_len)?;
        let extra_at = name_at + name_len..name_at + name_len + extra_len;
        let extra = b.get(extra_at.clone())?;
        // Zip64: the fields that overflowed come from the extra field, in this order.
        let mut z = extra_field(extra, 0x0001).unwrap_or(&[]).chunks_exact(8).map(|c| u64::from_le_bytes(c.try_into().unwrap()));
        let size = if size == 0xFFFF_FFFF { z.next().unwrap_or(u64::from(size)) } else { u64::from(size) };
        let packed = if packed == 0xFFFF_FFFF { z.next().unwrap_or(u64::from(packed)) } else { u64::from(packed) };
        let local = if local == 0xFFFF_FFFF { z.next().unwrap_or(u64::from(local)) } else { u64::from(local) };
        Some(Record {
            raw_name: name_at..name_at + name_len,
            extra: extra_at,
            utf8: flags & 0x0800 != 0,
            unix: matches!(host, 3 | 19), // Unix, macOS
            encrypted: flags & 0x0001 != 0,
            method,
            time,
            date,
            size,
            packed,
            local,
            next: name_at + name_len + extra_len + comment_len,
        })
    }

    /// The entry's path. `b` is the directory it was read from.
    fn name(&self, b: &[u8]) -> String {
        let raw = &b[self.raw_name.clone()];
        if self.utf8 || raw.is_ascii() || unmarked_utf8(raw, self.unix) {
            return String::from_utf8_lossy(raw).into_owned();
        }
        unicode_path(&b[self.extra.clone()], raw).unwrap_or_else(|| oem_name(raw))
    }
}

/// The data of the extra field `wanted`.
fn extra_field(extra: &[u8], wanted: u16) -> Option<&[u8]> {
    let mut i = 0;
    while i + 4 <= extra.len() {
        let (id, len) = (u16_at(extra, i)?, u16_at(extra, i + 2)? as usize);
        if id == wanted {
            return extra.get(i + 4..i + 4 + len);
        }
        i += 4 + len;
    }
    None
}

/// The UTF-8 copy of the name `raw` that some tools (WinRAR, Info-ZIP) store beside it. It
/// carries a checksum of `raw`: a tool that renamed the entry without knowing of the copy
/// leaves one that no longer matches.
fn unicode_path(extra: &[u8], raw: &[u8]) -> Option<String> {
    let field = extra_field(extra, 0x7075)?;
    let mut crc = flate2::Crc::new();
    crc.update(raw);
    if field.first() != Some(&1) || u32_at(field, 1)? != crc.sum() {
        return None;
    }
    String::from_utf8(field.get(5..)?.to_vec()).ok().filter(|s| !s.is_empty())
}

impl Iterator for Entries {
    type Item = Entry;

    fn next(&mut self) -> Option<Entry> {
        loop {
            let b = &self.map[..self.end];
            let r = Record::read(b, self.pos)?;
            self.pos = r.next;
            // Asked of the decoded name: the second byte of a Chinese or Japanese character can
            // be a backslash's.
            let name = r.name(b);
            if name.ends_with(['/', '\\']) {
                continue; // a folder: its files carry its name in their paths
            }
            return Some(Entry { name, is_dir: false, size: Some(r.size), modified: None, local: dos_time(r.date, r.time) });
        }
    }
}

/// Copies the files `wanted` (as [`Entries`] names them) out of the zip at `path`: stored or
/// deflated, as nearly every zip is. The directory is read once, then each file straight from
/// the map.
fn extract_zip(path: &Path, wanted: &[String], limit: u64, sink: listing::Sink<'_>) -> Result<(), String> {
    let file = crate::documents::file_access::open(path).map_err(|e| format!("This archive can't be read: {e}"))?;
    let map = crate::documents::map_file(file.file(), &OpenContext::default()).map_err(|e| format!("This archive can't be read: {e}"))?;
    let (mut pos, end, shift) = directory(&map).ok_or("This isn't a zip file, or it is damaged")?;
    let b = &map[..end];
    let mut found: HashMap<&str, Record> = HashMap::new();
    while found.len() < wanted.len() {
        let Some(r) = Record::read(b, pos) else { break };
        pos = r.next;
        let n = r.name(b);
        if let Some(w) = wanted.iter().find(|w| **w == n) {
            found.entry(w.as_str()).or_insert(r);
        }
    }
    for w in wanted {
        let Some(r) = found.remove(w.as_str()) else { continue };
        if r.encrypted {
            sink(w, Err("This file is encrypted in the archive".to_string()))?;
            continue;
        }
        if r.size > limit {
            sink(w, Err(listing::too_large(limit)))?;
            continue;
        }
        // The local header repeats the name and has its own extra field before the data.
        let data = usize::try_from(r.local).ok().and_then(|at| at.checked_add(shift)).and_then(|at| {
            let local = map.get(at..at + 30).filter(|h| u32_at(h, 0) == Some(0x0403_4b50))?;
            let data_at = at + 30 + u16_at(local, 26)? as usize + u16_at(local, 28)? as usize;
            map.get(data_at..data_at.checked_add(usize::try_from(r.packed).ok()?)?)
        });
        let Some(mut data) = data else {
            sink(w, Err("This archive is damaged".to_string()))?;
            continue;
        };
        match r.method {
            0 => sink(w, Ok(&mut data))?,
            8 => sink(w, Ok(&mut flate2::read::DeflateDecoder::new(data)))?,
            m => sink(w, Err(format!("This file is packed in a way qlite can't unpack (zip method {m})")))?,
        }
    }
    Ok(())
}
