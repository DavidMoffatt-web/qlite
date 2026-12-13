//! tar: 512-byte headers, each followed by its file's data rounded up to 512 bytes. Read
//! from any [`Skip`] reader: a map (data skipped for free) or a decoder (data decompressed
//! and dropped). Long names come from GNU `L` records and pax `path` records.

use std::{
    io,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use super::{listing, stream::Skip, End, Entry};

const BLOCK: u64 = 512;
/// Longest long-name or pax record read; a bigger one is skipped.
const MAX_META: u64 = 64 * 1024;

/// True if `h` is a tar header: a stored checksum that matches (old tars have no magic).
pub fn is_header(h: &[u8]) -> bool {
    if h.len() < 512 {
        return false;
    }
    let Some(stored) = octal(&h[148..156]) else { return false };
    let sum: u64 = h[..512].iter().enumerate().map(|(i, &c)| if (148..156).contains(&i) { 32 } else { u64::from(c) }).sum();
    // An all-zero block sums to 256 and stores nothing: the end, not a header.
    sum == stored && h[0] != 0
}

/// A number field: octal text (NUL or space padded), or base-256 when the top bit is set.
fn octal(f: &[u8]) -> Option<u64> {
    if f.first().is_some_and(|&c| c & 0x80 != 0) {
        return f[1..].iter().try_fold(u64::from(f[0] & 0x7F), |n, &c| n.checked_mul(256)?.checked_add(u64::from(c)));
    }
    let t: &[u8] = {
        let start = f.iter().position(|&c| c != b' ' && c != 0)?;
        let rest = &f[start..];
        &rest[..rest.iter().position(|&c| c == b' ' || c == 0).unwrap_or(rest.len())]
    };
    t.iter().try_fold(0u64, |n, &c| if (b'0'..=b'7').contains(&c) { n.checked_mul(8)?.checked_add(u64::from(c - b'0')) } else { None })
}

fn text(f: &[u8]) -> String {
    let end = memchr::memchr(0, f).unwrap_or(f.len());
    String::from_utf8_lossy(&f[..end]).into_owned()
}

fn padded(size: u64) -> u64 {
    size.div_ceil(BLOCK) * BLOCK
}

pub struct Entries<R: Skip> {
    r: R,
    /// Set once the walk stops: how it ended.
    end: Option<End>,
    /// Set by a GNU long-name record or a pax header, for the entry that follows.
    long_name: Option<String>,
    pax_size: Option<u64>,
    pax_mtime: Option<u64>,
    /// The last entry's data (with its padding), not yet passed over: [`extract`] reads it
    /// instead when the entry is the one wanted.
    data: (u64, u64),
}

impl<R: Skip> Entries<R> {
    pub fn new(r: R) -> Entries<R> {
        Entries { r, end: None, long_name: None, pax_size: None, pax_mtime: None, data: (0, 0) }
    }

    /// The data of a metadata record, or `None` (and skipped) if too big.
    fn meta(&mut self, size: u64) -> io::Result<Option<Vec<u8>>> {
        if size > MAX_META {
            self.r.skip(padded(size))?;
            return Ok(None);
        }
        let mut data = vec![0u8; size as usize];
        self.r.read_exact(&mut data)?;
        self.r.skip(padded(size) - size)?;
        Ok(Some(data))
    }

    fn pax(&mut self, data: &[u8]) {
        // Records: "<len> <key>=<value>\n".
        let mut rest = data;
        while let Some(sp) = memchr::memchr(b' ', rest) {
            let Some(len) = std::str::from_utf8(&rest[..sp]).ok().and_then(|s| s.parse::<usize>().ok()) else { break };
            let Some(rec) = rest.get(sp + 1..len) else { break };
            let rec = rec.strip_suffix(b"\n").unwrap_or(rec);
            if let Some(eq) = memchr::memchr(b'=', rec) {
                let (key, value) = (&rec[..eq], &rec[eq + 1..]);
                let value = String::from_utf8_lossy(value);
                match key {
                    b"path" => self.long_name = Some(value.into_owned()),
                    b"size" => self.pax_size = value.parse().ok(),
                    b"mtime" => self.pax_mtime = value.split('.').next().and_then(|s| s.parse().ok()),
                    _ => {}
                }
            }
            rest = &rest[len..];
        }
    }

    /// The next file, or how the tar ended.
    fn step(&mut self) -> Result<Entry, End> {
        self.entry().unwrap_or(Err(End::Damaged))
    }

    fn entry(&mut self) -> io::Result<Result<Entry, End>> {
        loop {
            let (_, padded_len) = std::mem::take(&mut self.data);
            if padded_len > 0 {
                self.r.skip(padded_len)?;
            }
            let mut h = [0u8; 512];
            let got = fill(&mut self.r, &mut h)?;
            if got == 0 {
                return Ok(Err(End::Complete)); // no end blocks, but nothing cut short either
            }
            if got < h.len() {
                return Ok(Err(End::Damaged));
            }
            if !is_header(&h) {
                // Two zero blocks end a tar (one is enough here); anything else is damage.
                return Ok(Err(if h.iter().all(|&c| c == 0) { End::Complete } else { End::Damaged }));
            }
            let size = octal(&h[124..136]).unwrap_or(0);
            let typ = h[156];
            match typ {
                b'L' => {
                    if let Some(d) = self.meta(size)? {
                        self.long_name = Some(text(&d));
                    }
                    continue;
                }
                b'x' => {
                    if let Some(d) = self.meta(size)? {
                        self.pax(&d);
                    }
                    continue;
                }
                b'g' | b'K' => {
                    self.r.skip(padded(size))?;
                    continue;
                }
                _ => {}
            }
            let ustar = &h[257..262] == b"ustar";
            let name = self.long_name.take().unwrap_or_else(|| {
                let name = text(&h[..100]);
                let prefix = if ustar { text(&h[345..500]) } else { String::new() };
                if prefix.is_empty() { name } else { format!("{prefix}/{name}") }
            });
            let size = self.pax_size.take().unwrap_or(size);
            let mtime = self.pax_mtime.take().or_else(|| octal(&h[136..148]));
            let is_dir = typ == b'5' || name.ends_with('/');
            // Links, devices and fifos carry no data; only regular files (and old-style '7').
            let has_data = matches!(typ, b'0' | 0 | b'7');
            if has_data {
                self.data = (size, padded(size));
            }
            if is_dir || matches!(typ, b'3' | b'4' | b'6') {
                continue; // folders show in their files' paths, like a zip's
            }
            let name = name.trim_start_matches("./").to_string();
            return Ok(Ok(Entry {
                name,
                is_dir: false,
                size: has_data.then_some(size),
                modified: mtime.and_then(|s| UNIX_EPOCH.checked_add(Duration::from_secs(s))).filter(|t| *t > UNIX_EPOCH && *t < SystemTime::now() + Duration::from_secs(86_400 * 366 * 100)),
                local: None,
            }));
        }
    }
}

/// Reads as much of `buf` as there is, returning how much.
fn fill(r: &mut impl io::Read, buf: &mut [u8]) -> io::Result<usize> {
    let mut got = 0;
    while got < buf.len() {
        match r.read(&mut buf[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(got)
}

impl<R: Skip> Iterator for Entries<R> {
    type Item = Entry;

    fn next(&mut self) -> Option<Entry> {
        if self.end.is_some() {
            return None;
        }
        match self.step() {
            Ok(e) => Some(e),
            Err(end) => {
                self.end = Some(end);
                None
            }
        }
    }
}

impl<R: Skip + Send> listing::Entries for Entries<R> {
    fn end(&self) -> End {
        self.end.unwrap_or(End::Complete)
    }
}

/// Copies the files `wanted` (as [`Entries`] names them) out of the tar read from `r`, in
/// one walk of its headers, stopping once all are found.
pub fn extract<R: Skip>(r: R, wanted: &[String], limit: u64, sink: listing::Sink<'_>) -> Result<(), String> {
    let mut entries = Entries::new(r);
    let mut left: Vec<&String> = wanted.iter().collect();
    while !left.is_empty() {
        let Ok(e) = entries.step() else { break };
        let Some(i) = left.iter().position(|w| **w == e.name) else { continue };
        left.swap_remove(i);
        let (size, padded_len) = entries.data;
        if size > limit {
            sink(&e.name, Err(listing::too_large(limit)))?;
            continue;
        }
        let mut part = io::Read::take(io::Read::by_ref(&mut entries.r), size);
        let handed = sink(&e.name, Ok(&mut part));
        // What the sink didn't read is passed over before the next header.
        let read = size - part.limit();
        entries.data = (0, padded_len - read);
        handed?;
    }
    Ok(())
}
