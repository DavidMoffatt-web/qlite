//! Disc images (.iso, and .img when it holds one): the files on the disc, read through the
//! map. A file is copied out only when it is opened from the listing ([`extract`]).
//!
//! Three directory formats, best first:
//!
//! - **UDF**: DVDs and Windows install images, whose ISO 9660 side often holds only a
//!   README. Plain (type 1) partitions; a Blu-ray's metadata partition falls back to the
//!   ISO 9660 side.
//! - **Joliet**: ISO 9660 with long Unicode names.
//! - **ISO 9660** itself: short upper-case names.
//!
//! Directories are walked depth first, one at a time, each read only when the walk reaches
//! it; a directory seen before (a loop in a damaged image) is not read again.

use std::{collections::HashSet, io};

use super::{listing, u16_at, u32_at, End, Entry, FileBytes};
use crate::documents::locale::CivilTime;

const SECTOR: usize = 2048;
/// Directories deeper than this are not entered.
const MAX_DEPTH: usize = 64;
/// A directory larger than this is read only this far.
const MAX_DIR: usize = 16 << 20;
/// Most bytes of UDF directories copied out at once, across the whole walk (ISO directories
/// are read in place from the map and cost nothing).
const MAX_HELD: usize = 16 << 20;

/// True if `b` is a disc image: an ISO 9660 or UDF volume descriptor where the first one goes.
pub fn is_image(b: &[u8]) -> bool {
    (16..24).any(|s| {
        let id = b.get(s * SECTOR + 1..s * SECTOR + 6);
        matches!(id, Some(b"CD001" | b"BEA01" | b"NSR02" | b"NSR03"))
    })
}

pub fn entries(map: FileBytes) -> Result<Entries, String> {
    let fs = match udf_root(&map) {
        Some((part, block, root)) => Fs::Udf { part, block, root },
        None => {
            let (root, joliet) = iso_root(&map).ok_or("This disc image has no file system qlite can read")?;
            Fs::Iso { root, joliet }
        }
    };
    let mut e = Entries { map, fs, stack: Vec::new(), seen: HashSet::new(), damaged: false, held: 0, last: None };
    e.enter(String::new(), e.root(), 0);
    Ok(e)
}

/// Where a directory's contents are: for ISO 9660 its extent and size, for UDF the block of
/// its file entry.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Dir(u64, u64);

enum Fs {
    Iso { root: Dir, joliet: bool },
    /// Partition start (in blocks), block size, root directory's file entry block.
    Udf { part: u64, block: usize, root: u64 },
}

/// A directory's records: a range of the map (ISO), or copied out of the extents a UDF
/// directory is split over.
enum Records {
    Mapped(std::ops::Range<usize>),
    Owned(Vec<u8>),
}

impl Records {
    fn bytes<'a>(&'a self, map: &'a [u8]) -> &'a [u8] {
        match self {
            Records::Mapped(r) => &map[r.clone()],
            Records::Owned(v) => v,
        }
    }
}

/// A directory being listed: its path, its records, and how far through them the walk is.
struct Open {
    path: String,
    data: Records,
    pos: usize,
    depth: usize,
}

pub struct Entries {
    map: FileBytes,
    fs: Fs,
    stack: Vec<Open>,
    seen: HashSet<Dir>,
    damaged: bool,
    /// Bytes of [`Records::Owned`] on the stack.
    held: usize,
    /// Where the last file returned is on the disc.
    last: Option<Loc>,
}

/// Where a file's data is: an ISO 9660 extent and size, or a UDF file entry's block.
#[derive(Clone, Copy)]
enum Loc {
    Iso(u64, u64),
    Udf(u64),
}

impl listing::Entries for Entries {
    fn end(&self) -> End {
        if self.damaged {
            End::Damaged
        } else {
            End::Complete
        }
    }
}

impl Entries {
    fn root(&self) -> Dir {
        match self.fs {
            Fs::Iso { root, .. } => root,
            Fs::Udf { root, .. } => Dir(root, 0),
        }
    }

    fn enter(&mut self, path: String, dir: Dir, depth: usize) {
        if depth > MAX_DEPTH || !self.seen.insert(dir) {
            return;
        }
        let data = match self.fs {
            Fs::Iso { .. } => {
                let start = (dir.0 as usize).saturating_mul(SECTOR);
                let len = (dir.1 as usize).min(MAX_DIR);
                let range = start..start.saturating_add(len);
                self.map.get(range.clone()).map(|_| Records::Mapped(range))
            }
            Fs::Udf { part, block, .. } => {
                let room = MAX_DIR.min(MAX_HELD - self.held);
                if room == 0 {
                    self.damaged = true;
                    return;
                }
                let data = udf_file(&self.map, part, block, dir.0).map(|f| udf_data(&self.map, part, block, &f, room));
                if let Some(d) = &data {
                    self.held += d.len();
                }
                data.map(Records::Owned)
            }
        };
        match data {
            Some(data) => self.stack.push(Open { path, data, pos: 0, depth }),
            None => self.damaged = true,
        }
    }

    /// The next record of the directory on top of the stack: an entry, a directory to enter
    /// (`Err`), or `None` when that directory is finished.
    fn next_iso(&mut self, joliet: bool) -> Option<Result<Entry, (String, Dir)>> {
        let top = self.stack.last_mut()?;
        let b = top.data.bytes(&self.map);
        loop {
            if top.pos >= b.len() {
                return None;
            }
            let len = b[top.pos] as usize;
            if len == 0 {
                // Records never cross a sector: the rest of this one is padding.
                top.pos = (top.pos / SECTOR + 1) * SECTOR;
                continue;
            }
            let r = b.get(top.pos..top.pos + len)?;
            top.pos += len;
            if len < 34 {
                continue;
            }
            let name_len = r[32] as usize;
            let raw = r.get(33..33 + name_len)?;
            if raw == [0] || raw == [1] {
                continue; // . and ..
            }
            let extent = u32_at(r, 2)? as u64;
            let size = u32_at(r, 10)? as u64;
            let flags = r[25];
            let mut name = if joliet {
                let units = raw.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]]));
                char::decode_utf16(units).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)).collect()
            } else {
                raw.iter().map(|&c| c as char).collect::<String>()
            };
            if let Some(p) = name.rfind(';') {
                name.truncate(p);
            }
            if !joliet && name.ends_with('.') {
                name.pop();
            }
            let path = join(&top.path, &name);
            if flags & 0x02 != 0 {
                return Some(Err((path, Dir(extent, size))));
            }
            let local = iso_time(&r[18..25]);
            self.last = Some(Loc::Iso(extent, size));
            return Some(Ok(Entry { name: path, is_dir: false, size: Some(size), modified: None, local }));
        }
    }

    fn next_udf(&mut self, part: u64, block: usize) -> Option<Result<Entry, (String, Dir)>> {
        let top = self.stack.last_mut()?;
        loop {
            let b = top.data.bytes(&self.map);
            let p = top.pos;
            if p + 38 > b.len() || u16_at(b, p)? != 257 {
                return None;
            }
            let chars = b[p + 18];
            let name_len = b[p + 19] as usize;
            let icb = u32_at(b, p + 24)? as u64;
            let iu_len = u16_at(b, p + 36)? as usize;
            let raw = b.get(p + 38 + iu_len..p + 38 + iu_len + name_len)?;
            top.pos = (p + 38 + iu_len + name_len + 3) & !3;
            // Deleted or the parent.
            if chars & 0x04 != 0 || chars & 0x08 != 0 {
                continue;
            }
            let path = join(&top.path, &udf_name(raw));
            if chars & 0x02 != 0 {
                return Some(Err((path, Dir(icb, 0))));
            }
            let fe = udf_file(&self.map, part, block, icb);
            self.last = Some(Loc::Udf(icb));
            let size = fe.as_ref().map(|f| f.size);
            let local = fe.as_ref().and_then(|f| f.time);
            return Some(Ok(Entry { name: path, is_dir: false, size, modified: None, local }));
        }
    }
}

impl Iterator for Entries {
    type Item = Entry;

    fn next(&mut self) -> Option<Entry> {
        loop {
            let depth = self.stack.last()?.depth;
            let step = match self.fs {
                Fs::Iso { joliet, .. } => self.next_iso(joliet),
                Fs::Udf { part, block, .. } => self.next_udf(part, block),
            };
            match step {
                Some(Ok(e)) => return Some(e),
                Some(Err((path, dir))) => self.enter(path, dir, depth + 1),
                None => {
                    if let Some(Open { data: Records::Owned(v), .. }) = self.stack.pop() {
                        self.held -= v.len();
                    }
                }
            }
        }
    }
}

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_string()
    } else {
        format!("{dir}/{name}")
    }
}

/// The root directory of the Joliet descriptor if there is one, else of the primary one.
fn iso_root(b: &[u8]) -> Option<(Dir, bool)> {
    let mut primary = None;
    for s in 16..64 {
        let d = b.get(s * SECTOR..(s + 1) * SECTOR)?;
        if &d[1..6] != b"CD001" {
            break;
        }
        let root = Dir(u32_at(d, 156 + 2)? as u64, u32_at(d, 156 + 10)? as u64);
        match d[0] {
            1 => primary = primary.or(Some(root)),
            2 if matches!(&d[88..91], b"%/@" | b"%/C" | b"%/E") => return Some((root, true)),
            255 => break,
            _ => {}
        }
    }
    primary.map(|r| (r, false))
}

fn iso_time(t: &[u8]) -> Option<CivilTime> {
    let (month, day) = (u32::from(t[1]), u32::from(t[2]));
    if !(1..=12).contains(&month) || day == 0 || day > 31 {
        return None;
    }
    Some(CivilTime { year: 1900 + i64::from(t[0]), month, day, hour: u32::from(t[3]).min(23), minute: u32::from(t[4]).min(59) })
}

/// A UDF file entry: its size, date, and where its data is.
struct UdfFile {
    size: u64,
    time: Option<CivilTime>,
    /// Allocation descriptor kind: 0 short, 1 long, 3 data embedded in `ads`.
    kind: u16,
    ads: Vec<u8>,
}

/// The UDF partition start, block size and root directory's file entry, from the anchor at
/// sector 256 through the volume descriptors and the file set descriptor.
fn udf_root(b: &[u8]) -> Option<(u64, usize, u64)> {
    let avdp = b.get(256 * SECTOR..257 * SECTOR)?;
    if u16_at(avdp, 0)? != 2 {
        return None;
    }
    let (vds_len, vds_at) = (u32_at(avdp, 16)? as usize, u32_at(avdp, 20)? as usize);
    let (mut part, mut block, mut fsd, mut type1) = (None, SECTOR, None, true);
    for s in 0..(vds_len / SECTOR).min(64) {
        let d = b.get((vds_at + s) * SECTOR..(vds_at + s + 1) * SECTOR)?;
        match u16_at(d, 0)? {
            5 => part = part.or(Some(u32_at(d, 188)? as u64)),
            6 => {
                block = u32_at(d, 212)? as usize;
                fsd = Some(u32_at(d, 252)? as u64);
                // Each map: type 1 is a plain partition; type 2 (metadata, virtual,
                // sparable) is not read.
                let maps = u32_at(d, 268)?;
                let mut at = 440;
                for _ in 0..maps.min(8) {
                    let (kind, len) = (*d.get(at)?, *d.get(at + 1)? as usize);
                    type1 &= kind == 1;
                    at += len.max(1);
                }
            }
            8 => break,
            _ => {}
        }
    }
    if !type1 || block != SECTOR {
        return None;
    }
    let part = part?;
    let fsd_at = ((part + fsd?) as usize).checked_mul(block)?;
    let f = b.get(fsd_at..fsd_at + block)?;
    if u16_at(f, 0)? != 256 {
        return None;
    }
    Some((part, block, u32_at(f, 404)? as u64))
}

fn udf_file(b: &[u8], part: u64, block: usize, lbn: u64) -> Option<UdfFile> {
    let at = usize::try_from(part.checked_add(lbn)?).ok()?.checked_mul(block)?;
    let d = b.get(at..at.checked_add(block)?)?;
    let tag = u16_at(d, 0)?;
    let (time_at, ea_at, base) = match tag {
        261 => (84, 168, 176),
        266 => (92, 208, 216),
        _ => return None,
    };
    let kind = u16_at(d, 16 + 18)? & 7;
    let size = u64::from_le_bytes(d.get(56..64)?.try_into().ok()?);
    let ea = u32_at(d, ea_at)? as usize;
    let ad = u32_at(d, ea_at + 4)? as usize;
    let ads = d.get(base + ea..(base + ea).checked_add(ad)?)?.to_vec();
    let t = d.get(time_at..time_at + 12)?;
    let (year, month, day) = (i16::from_le_bytes([t[2], t[3]]), u32::from(t[4]), u32::from(t[5]));
    let time = ((1..=12).contains(&month) && (1..=31).contains(&day))
        .then(|| CivilTime { year: i64::from(year), month, day, hour: u32::from(t[6]).min(23), minute: u32::from(t[7]).min(59) });
    Some(UdfFile { size, time, kind, ads })
}

/// A file's contents (a directory's records), up to `max` bytes.
fn udf_data(b: &[u8], part: u64, block: usize, f: &UdfFile, max: usize) -> Vec<u8> {
    let pieces = udf_pieces(b, part, block, f, max);
    let mut out = Vec::with_capacity(pieces.iter().map(|p| p.len()).sum::<usize>().min(1 << 20));
    for p in pieces {
        out.extend_from_slice(p);
    }
    out
}

/// The parts of the map a file's contents are in, in order, up to `max` bytes in all.
fn udf_pieces<'a>(b: &'a [u8], part: u64, block: usize, f: &'a UdfFile, max: usize) -> Vec<&'a [u8]> {
    let want = (f.size as usize).min(max);
    if f.kind == 3 {
        return vec![&f.ads[..want.min(f.ads.len())]];
    }
    let step = if f.kind == 1 { 16 } else { 8 };
    let (mut pieces, mut got) = (Vec::new(), 0);
    for ad in f.ads.chunks_exact(step) {
        let (raw_len, lbn) = (u32_at(ad, 0).unwrap_or(0), u32_at(ad, 4).unwrap_or(0) as u64);
        let len = (raw_len & 0x3FFF_FFFF) as usize;
        // Recorded extents only; an extent that continues the list elsewhere is not followed.
        if raw_len >> 30 != 0 || len == 0 || got >= want {
            break;
        }
        let Some(at) = usize::try_from(part + lbn).ok().and_then(|s| s.checked_mul(block)) else { break };
        let take = len.min(want - got);
        match b.get(at..at.saturating_add(take)) {
            Some(bytes) => {
                pieces.push(bytes);
                got += take;
            }
            None => break,
        }
    }
    pieces
}

/// Copies the files `wanted` (as [`Entries`] names them) off the disc image at `path`: one
/// walk of the directories to find them, then each read from the map.
pub fn extract(path: &std::path::Path, wanted: &[String], limit: u64, sink: listing::Sink<'_>) -> Result<(), String> {
    let file = crate::documents::file_access::open(path).map_err(|e| format!("This disc image can't be read: {e}"))?;
    let map = crate::documents::map_file(file.file(), &crate::documents::OpenContext::default())
        .map_err(|e| format!("This disc image can't be read: {e}"))?;
    let mut entries = entries(map)?;
    let mut found: Vec<(String, Loc)> = Vec::new();
    while found.len() < wanted.len() {
        let Some(e) = entries.next() else { break };
        if let (true, Some(loc)) = (wanted.contains(&e.name), entries.last) {
            if !found.iter().any(|(n, _)| *n == e.name) {
                found.push((e.name, loc));
            }
        }
    }
    let b: &[u8] = &entries.map;
    for (name, loc) in found {
        match loc {
            Loc::Iso(extent, size) => {
                if size > limit {
                    sink(&name, Err(listing::too_large(limit)))?;
                    continue;
                }
                let at = usize::try_from(extent).ok().and_then(|e| e.checked_mul(SECTOR));
                match at.and_then(|at| b.get(at..at.checked_add(size as usize)?)) {
                    Some(mut data) => sink(&name, Ok(&mut data))?,
                    None => sink(&name, Err("The disc image ends partway through this file".to_string()))?,
                }
            }
            Loc::Udf(icb) => {
                let Fs::Udf { part, block, .. } = entries.fs else { continue };
                let Some(f) = udf_file(b, part, block, icb) else {
                    sink(&name, Err("This disc image is damaged".to_string()))?;
                    continue;
                };
                if f.size > limit {
                    sink(&name, Err(listing::too_large(limit)))?;
                    continue;
                }
                let pieces = udf_pieces(b, part, block, &f, f.size as usize);
                let mut data = Pieces(pieces);
                sink(&name, Ok(&mut data))?;
            }
        }
    }
    Ok(())
}

/// Slices of the map read one after another.
struct Pieces<'a>(Vec<&'a [u8]>);

impl io::Read for Pieces<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while let Some(first) = self.0.first_mut() {
            if first.is_empty() {
                self.0.remove(0);
                continue;
            }
            return first.read(buf);
        }
        Ok(0)
    }
}

/// A UDF file identifier: compression id 8 (one byte a character) or 16 (UTF-16BE).
fn udf_name(raw: &[u8]) -> String {
    match raw.split_first() {
        Some((16, rest)) => {
            let units = rest.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]]));
            char::decode_utf16(units).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)).collect()
        }
        Some((_, rest)) => rest.iter().map(|&c| c as char).collect(),
        None => String::new(),
    }
}
