//! RAR archives, versions 1.5-4 and 5: the block headers are walked through the map, each
//! file's data skipped by its stored size. Nothing is decompressed, so no RAR decoder is
//! needed (or its licence). An archive whose headers are encrypted can't be listed.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::{dos_time, listing, name as oem_name, u16_at, u32_at, u64_at, End, Entry, FileBytes};

const SIG4: &[u8] = b"Rar!\x1a\x07\x00";
const SIG5: &[u8] = b"Rar!\x1a\x07\x01\x00";
const ENCRYPTED: &str = "This archive's file names are encrypted, so they can't be listed";

#[derive(Clone, Copy)]
enum Version {
    Four,
    Five,
}

pub struct Entries {
    map: FileBytes,
    pos: usize,
    version: Version,
    done: bool,
    /// Set by the end-of-archive block.
    ended: bool,
}

impl Entries {
    pub fn new(map: FileBytes) -> Result<Entries, String> {
        let (version, pos) = if map.starts_with(SIG5) {
            (Version::Five, SIG5.len())
        } else if map.starts_with(SIG4) {
            (Version::Four, SIG4.len())
        } else {
            return Err("This isn't a RAR file, or it is damaged".to_string());
        };
        let e = Entries { map, pos, version, done: false, ended: false };
        if e.encrypted() {
            return Err(ENCRYPTED.to_string());
        }
        Ok(e)
    }

    /// True if the first block says the headers that follow are encrypted.
    fn encrypted(&self) -> bool {
        let b = &self.map[..];
        match self.version {
            Version::Five => {
                let mut at = self.pos + 4;
                let Some(_size) = vint(b, &mut at) else { return false };
                vint(b, &mut at) == Some(4)
            }
            // The archive header (type 0x73) with its "block headers encrypted" flag.
            Version::Four => b.get(self.pos + 2) == Some(&0x73) && u16_at(b, self.pos + 3).is_some_and(|f| f & 0x0080 != 0),
        }
    }

    fn next5(&mut self) -> Option<Option<Entry>> {
        let b = &self.map[..];
        let mut at = self.pos.checked_add(4)?; // CRC32
        let size = usize::try_from(vint(b, &mut at)?).ok()?;
        let start = at;
        let end = start.checked_add(size)?;
        if size == 0 || end > b.len() {
            return None;
        }
        let typ = vint(b, &mut at)?;
        let flags = vint(b, &mut at)?;
        let extra = if flags & 0x1 != 0 { usize::try_from(vint(b, &mut at)?).ok()? } else { 0 };
        let data = if flags & 0x2 != 0 { vint(b, &mut at)? } else { 0 };
        self.pos = end.checked_add(usize::try_from(data).ok()?)?;
        match typ {
            2 => {}
            5 => {
                self.ended = true; // end of archive
                return None;
            }
            _ => return Some(None),
        }
        let file_flags = vint(b, &mut at)?;
        let unpacked = vint(b, &mut at)?;
        let _attributes = vint(b, &mut at)?;
        let mut mtime = None;
        if file_flags & 0x2 != 0 {
            mtime = Some(u64::from(u32_at(b, at)?));
            at += 4;
        }
        if file_flags & 0x4 != 0 {
            at += 4;
        }
        let _compression = vint(b, &mut at)?;
        let _host = vint(b, &mut at)?;
        let name_len = usize::try_from(vint(b, &mut at)?).ok()?;
        let name = String::from_utf8_lossy(b.get(at..at.checked_add(name_len)?)?).into_owned();
        if file_flags & 0x1 != 0 {
            return Some(None); // a folder: its files carry its name in their paths
        }
        let extra_area = b.get(end.checked_sub(extra)?..end)?;
        let modified = extra_mtime(extra_area)
            .or_else(|| mtime.and_then(|s| UNIX_EPOCH.checked_add(Duration::from_secs(s))));
        let size = (file_flags & 0x8 == 0).then_some(unpacked);
        Some(Some(Entry { name, is_dir: false, size, modified, local: None }))
    }

    fn next4(&mut self) -> Option<Option<Entry>> {
        let b = &self.map[..];
        let p = self.pos;
        let typ = *b.get(p.checked_add(2)?)?;
        let flags = u16_at(b, p + 3)?;
        let head = usize::from(u16_at(b, p + 5)?);
        if head < 7 {
            return None;
        }
        let mut add = if flags & 0x8000 != 0 { u64::from(u32_at(b, p + 7)?) } else { 0 };
        if typ == 0x74 && flags & 0x100 != 0 {
            add += u64::from(u32_at(b, p + 32)?) << 32;
        }
        self.pos = p.checked_add(head)?.checked_add(usize::try_from(add).ok()?)?;
        match typ {
            0x74 => {}
            0x7b => {
                self.ended = true; // end of archive
                return None;
            }
            _ => return Some(None),
        }
        if flags & 0xE0 == 0xE0 {
            return Some(None); // a folder
        }
        let mut unpacked = u64::from(u32_at(b, p + 11)?);
        let ftime = u32_at(b, p + 20)?;
        let name_len = usize::from(u16_at(b, p + 26)?);
        let mut name_at = p + 32;
        if flags & 0x100 != 0 {
            unpacked += u64::from(u32_at(b, p + 36)?) << 32;
            name_at += 8;
        }
        let raw = b.get(name_at..name_at + name_len)?;
        let name = if flags & 0x200 != 0 {
            match memchr::memchr(0, raw) {
                Some(z) => unicode_name(&raw[..z], &raw[z + 1..]),
                None => String::from_utf8_lossy(raw).into_owned(),
            }
        } else {
            oem_name(raw, false)
        };
        Some(Some(Entry {
            name: name.replace('\\', "/"),
            is_dir: false,
            size: Some(unpacked),
            modified: None,
            local: dos_time((ftime >> 16) as u16, ftime as u16),
        }))
    }
}

/// A variable-length number: 7 bits a byte, low bits first, high bit set on all but the last.
fn vint(b: &[u8], at: &mut usize) -> Option<u64> {
    let mut n = 0u64;
    for shift in (0..64).step_by(7) {
        let c = *b.get(*at)?;
        *at += 1;
        n |= u64::from(c & 0x7F) << shift;
        if c & 0x80 == 0 {
            return Some(n);
        }
    }
    None
}

/// The modification time from a RAR5 file's extra area (the "file time" record), if any.
fn extra_mtime(area: &[u8]) -> Option<SystemTime> {
    let mut at = 0;
    while at < area.len() {
        let size = usize::try_from(vint(area, &mut at)?).ok()?;
        let rec_end = at.checked_add(size)?;
        let mut r = at;
        let typ = vint(area, &mut r)?;
        if typ == 3 {
            let flags = vint(area, &mut r)?;
            if flags & 0x2 == 0 {
                return None;
            }
            return if flags & 0x1 != 0 {
                UNIX_EPOCH.checked_add(Duration::from_secs(u64::from(u32_at(area, r)?)))
            } else {
                filetime(u64_at(area, r)?)
            };
        }
        at = rec_end;
    }
    None
}

/// A Windows FILETIME (100 ns ticks since 1601).
fn filetime(t: u64) -> Option<SystemTime> {
    const TO_UNIX: u64 = 11_644_473_600;
    let secs = (t / 10_000_000).checked_sub(TO_UNIX)?;
    UNIX_EPOCH.checked_add(Duration::from_secs(secs))
}

/// A RAR 1.5-4 Unicode name: the OEM name, then a packed form that says, character by
/// character, how to build each UTF-16 unit from it.
fn unicode_name(oem: &[u8], enc: &[u8]) -> String {
    let mut out: Vec<u16> = Vec::with_capacity(oem.len());
    let Some(&high) = enc.first() else { return oem_name(oem, false) };
    let high = u16::from(high) << 8;
    let (mut i, mut flags, mut bits) = (1, 0u8, 0);
    let byte = |i: usize| enc.get(i).copied().map(u16::from);
    while i < enc.len() && out.len() < 1024 {
        if bits == 0 {
            flags = enc[i];
            i += 1;
            bits = 8;
        }
        let step = match flags >> 6 {
            0 => byte(i).map(|c| {
                out.push(c);
                1
            }),
            1 => byte(i).map(|c| {
                out.push(c | high);
                1
            }),
            2 => byte(i).zip(byte(i + 1)).map(|(lo, hi)| {
                out.push(lo | hi << 8);
                2
            }),
            _ => byte(i).map(|len| {
                if len & 0x80 != 0 {
                    let corr = enc.get(i + 1).copied().unwrap_or(0);
                    for _ in 0..(len & 0x7F) + 2 {
                        let Some(&c) = oem.get(out.len()) else { break };
                        out.push(u16::from(c.wrapping_add(corr)) | high);
                    }
                    2
                } else {
                    for _ in 0..len + 2 {
                        let Some(&c) = oem.get(out.len()) else { break };
                        out.push(u16::from(c));
                    }
                    1
                }
            }),
        };
        let Some(step) = step else { break };
        i += step;
        flags <<= 2;
        bits -= 2;
    }
    String::from_utf16_lossy(&out)
}

/// Old tools leave out the end-of-archive block, so running out of file exactly at a block's
/// end is complete too. Anything else that stops the walk is damage.
impl listing::Entries for Entries {
    fn end(&self) -> End {
        if self.ended || self.pos == self.map.len() {
            End::Complete
        } else {
            End::Damaged
        }
    }
}

impl Iterator for Entries {
    type Item = Entry;

    fn next(&mut self) -> Option<Entry> {
        while !self.done {
            let step = match self.version {
                Version::Five => self.next5(),
                Version::Four => self.next4(),
            };
            match step {
                Some(Some(e)) => return Some(e),
                Some(None) => continue,
                None => self.done = true,
            }
        }
        None
    }
}
