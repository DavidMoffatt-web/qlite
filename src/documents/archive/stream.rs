//! Compressed single-file streams: gzip, xz and bzip2. A tar inside is listed entry by entry
//! as it is decompressed, on a thread of its own (see [`folder::listing_in_background`]);
//! anything else is listed as the one file inside.

use std::{
    io::{self, Read},
    path::Path,
    sync::Arc,
};

use super::{folder, tar, u32_at, Document, Entry, FileBytes, Kind, OpenContext, EMPTY};

/// Most memory an xz decoder may take for its dictionary (xz -9 needs 64 MB). A file that
/// needs more is refused rather than read.
const XZ_MEM_LIMIT_KB: u32 = 65 * 1024;

/// Reads a mapped file from the start. Skipping is free: it only moves the position.
pub struct MapReader {
    map: Arc<FileBytes>,
    pos: usize,
}

impl MapReader {
    pub fn new(map: Arc<FileBytes>) -> MapReader {
        MapReader { map, pos: 0 }
    }
}

impl Read for MapReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let rest = self.map.get(self.pos..).unwrap_or(&[]);
        let n = rest.len().min(buf.len());
        buf[..n].copy_from_slice(&rest[..n]);
        self.pos += n;
        Ok(n)
    }
}

/// A reader that can pass over bytes it does not need. Decoders have to decompress them.
pub trait Skip: Read {
    fn skip(&mut self, n: u64) -> io::Result<()> {
        let skipped = io::copy(&mut self.take(n), &mut io::sink())?;
        if skipped < n {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok(())
    }
}

impl Skip for MapReader {
    fn skip(&mut self, n: u64) -> io::Result<()> {
        let to = usize::try_from(n).ok().and_then(|n| self.pos.checked_add(n)).filter(|&to| to <= self.map.len());
        match to {
            Some(to) => {
                self.pos = to;
                Ok(())
            }
            None => Err(io::ErrorKind::UnexpectedEof.into()),
        }
    }
}

impl Skip for Box<dyn Read + Send> {}

fn decoder(map: &Arc<FileBytes>, kind: Kind) -> Box<dyn Read + Send> {
    let from = MapReader::new(Arc::clone(map));
    match kind {
        Kind::Gzip => Box::new(flate2::read::MultiGzDecoder::new(from)),
        Kind::Xz => Box::new(lzma_rust2::XzReader::new_mem_limit(from, true, XZ_MEM_LIMIT_KB)),
        _ => Box::new(bzip2::read::MultiBzDecoder::new(from)),
    }
}

pub fn open(map: FileBytes, kind: Kind, path: &Path, ctx: &OpenContext) -> Result<Box<dyn Document>, String> {
    let map = Arc::new(map);
    // Is it a tar? Its first header is in the first 512 bytes out.
    let mut head = [0u8; 512];
    let mut got = 0;
    let mut first = decoder(&map, kind);
    while got < head.len() {
        match first.read(&mut head[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(e) => return Err(format!("This archive can't be read: {e}")),
        }
    }
    drop(first);
    if got == head.len() && tar::is_header(&head) {
        let entries = tar::Entries::new(decoder(&map, kind));
        // Inside an email nothing repaints the listing as it fills in, so it is read there
        // and then (attachments are small).
        if ctx.embedded_rows.is_some() {
            return Ok(folder::listing(entries, "tar", EMPTY));
        }
        return Ok(folder::listing_in_background(entries, "tar", EMPTY));
    }
    Ok(folder::listing(std::iter::once(single(&map, kind, path)), "compressed", EMPTY))
}

/// The one file inside a compressed file that holds no tar: its stored name (gzip) or the
/// file's own name less the compression's extension, and its size when the format says.
fn single(map: &FileBytes, kind: Kind, path: &Path) -> Entry {
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let (name, size) = match kind {
        Kind::Gzip => (gzip_name(map), gzip_size(map)),
        Kind::Xz => (None, lzma_rust2::xz_uncompressed_size(&mut io::Cursor::new(&map[..])).ok()),
        _ => (None, None),
    };
    Entry { name: name.filter(|n| !n.is_empty()).unwrap_or(stem), is_dir: false, size, modified: None, local: None }
}

/// The original file name a gzip header may carry (Latin-1, NUL-terminated).
fn gzip_name(b: &[u8]) -> Option<String> {
    let flags = *b.get(3)?;
    if flags & 0x08 == 0 {
        return None;
    }
    let mut at = 10;
    if flags & 0x04 != 0 {
        let xlen = u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?) as usize;
        at += 2 + xlen;
    }
    let rest = b.get(at..)?;
    let end = memchr::memchr(0, rest)?.min(1024);
    let name: String = rest[..end].iter().map(|&c| c as char).collect();
    // Only the file name: a stored path is not shown as one.
    Some(name.rsplit(['/', '\\']).next().unwrap_or(&name).to_string())
}

/// A one-member gzip's size before compression, from its trailer (modulo 4 GB, so only
/// trusted when the compressed file is smaller than that).
fn gzip_size(b: &[u8]) -> Option<u64> {
    if b.len() < 18 || b.len() as u64 >= u32::MAX as u64 {
        return None;
    }
    u32_at(b, b.len() - 4).map(u64::from)
}
