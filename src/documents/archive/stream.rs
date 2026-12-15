//! Compressed single-file streams: gzip, xz and bzip2. A tar inside is listed entry by entry
//! as it is decompressed (a [`Cost::Slow`] listing, read on a thread of its own). Text inside
//! (a .log.gz) is shown as text, up to [`TEXT_CAP`]. Anything else is listed as the one file
//! inside.

use std::{
    io::{self, Read},
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        Arc,
    },
};

use super::{
    listing::{self, Cost, SizeJob},
    tar, Document, Entry, FileBytes, Kind, OpenContext, EMPTY,
};
use crate::documents::{show_all, text};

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

/// Where a compressed file's bytes are read from to decompress them.
#[derive(Clone)]
struct Packed {
    path: std::path::PathBuf,
    kind: Kind,
    /// Read from when the file can't be opened again.
    map: Arc<FileBytes>,
}

impl Packed {
    /// A decoder reading the file through ordinary reads rather than the map: decompressing
    /// a whole file (to list a tar, or to size the one file inside) would otherwise bring
    /// every page of the map into the Viewer's working set.
    fn decoder(&self) -> Box<dyn Read + Send> {
        let from: Box<dyn Read + Send> = match crate::documents::file_access::open(&self.path) {
            Ok(f) => Box::new(io::BufReader::with_capacity(64 * 1024, f)),
            Err(_) => Box::new(MapReader::new(Arc::clone(&self.map))),
        };
        match self.kind {
            Kind::Gzip => Box::new(flate2::read::MultiGzDecoder::new(from)),
            Kind::Xz => Box::new(lzma_rust2::XzReader::new_mem_limit(from, true, XZ_MEM_LIMIT_KB)),
            _ => Box::new(bzip2::read::MultiBzDecoder::new(from)),
        }
    }
}

/// Most text decompressed out of a compressed text file (a .log.gz) to show. The rest is
/// not shown, and not decompressed, unless "Show all" is chosen.
pub const TEXT_CAP: usize = 4 << 20;

/// Most text decompressed after "Show all".
pub const ALL_TEXT: usize = 1 << 30;

/// Bytes of a compressed file's start looked at to tell whether it is text.
const SNIFF: usize = 8 * 1024;

pub fn open(map: FileBytes, kind: Kind, path: &Path, ctx: &OpenContext) -> Result<Box<dyn Document>, String> {
    let map = Arc::new(map);
    let packed = Packed { path: path.to_path_buf(), kind, map: Arc::clone(&map) };
    // Is it a tar? Its first header is in the first 512 bytes out. Is it text? Its first
    // few KB say.
    let mut head = vec![0u8; SNIFF];
    let mut first = packed.decoder();
    let got = read_up_to(&mut first, &mut head).map_err(|e| format!("This archive can't be read: {e}"))?;
    head.truncate(got);
    drop(first);
    if head.len() >= 512 && tar::is_header(&head[..512]) {
        let entries = tar::Entries::new(packed.decoder());
        let from = packed.clone();
        let extract: listing::Extract = Arc::new(move |wanted, limit, sink| tar::extract(from.decoder(), wanted, limit, sink));
        let from = packed.clone();
        let again: listing::Again = Arc::new(move || Ok(Box::new(tar::Entries::new(from.decoder()))));
        return Ok(listing::new_with(entries, Cost::Slow, "tar", EMPTY, ctx, Some(extract), Some(again)));
    }
    let entry = single(&map, kind, path);
    if ctx.types.is_on("text") && crate::documents::looks_like_text(&head) {
        let ext = Path::new(&entry.name).extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
        let cap = if ctx.show_all { ALL_TEXT } else { TEXT_CAP };
        let (bytes, cut) = text_of(&packed, cap, entry.size.or_else(|| gzip_size(&map, kind)));
        let doc = text::from_bytes(Some(bytes), &ext);
        if cut && !ctx.show_all {
            // The text is held whole in memory: about its size, less what is shown already.
            let more = entry.size.or_else(|| gzip_size(&map, kind)).map(|n| n.saturating_sub(TEXT_CAP as u64)).filter(|&n| n > 0);
            return Ok(Box::new(doc.offering(show_all::cost_of(more, 1, (ALL_TEXT - TEXT_CAP) as u64))));
        }
        return Ok(Box::new(doc));
    }
    let size = entry.size.is_none().then(|| count_size(packed.clone()));
    let extract: listing::Extract = Arc::new(move |wanted, _limit, sink| match wanted.first() {
        Some(name) => sink(name, Ok(&mut packed.decoder())),
        None => Ok(()),
    });
    Ok(listing::single_with(entry, size, "compressed", ctx, Some(extract)))
}

/// Reads into `buf` until it is full or the data ends.
fn read_up_to(r: &mut impl Read, buf: &mut [u8]) -> io::Result<usize> {
    let mut got = 0;
    while got < buf.len() {
        match r.read(&mut buf[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(_) if got > 0 => break, // damaged further in: what came before is kept
            Err(e) => return Err(e),
        }
    }
    Ok(got)
}

/// The first `cap` bytes of a compressed text file, decompressed, and whether the cap cut it
/// short. Cut short (by the cap, or by damage), it ends at a line break with a note saying
/// so. `size`, if known, is how much the whole file decompresses to.
fn text_of(packed: &Packed, cap: usize, size: Option<u64>) -> (FileBytes, bool) {
    // Room for the cap up front, so it is never grown and copied: memory a big allocation
    // reserves but never writes costs no working set, and a small log takes only its size.
    // Past TEXT_CAP ("Show all") only the size the file gives, if it gives one: a gigabyte
    // reserved would count against the system's commit limit.
    let room = if cap <= TEXT_CAP { cap } else { size.map_or(TEXT_CAP, |n| (n as usize).saturating_add(1).min(cap)) };
    let mut out = Vec::with_capacity(room);
    let mut d = packed.decoder();
    let damaged = (&mut d).take(cap as u64).read_to_end(&mut out).is_err();
    let mut one = [0u8; 1];
    let cut = !damaged && out.len() == cap && !matches!(d.read(&mut one), Ok(0));
    // A note in UTF-16 text would need to be UTF-16 too; such logs are rare, so it gets none.
    let utf16 = out.starts_with(&[0xFF, 0xFE]) || out.starts_with(&[0xFE, 0xFF]);
    if (cut || damaged) && !utf16 {
        if let Some(nl) = memchr::memrchr(b'\n', &out) {
            out.truncate(nl + 1);
        }
        let note = if cut {
            format!("\n[Only the first {} of this compressed file is shown]\n", show_all::size_text(cap as u64))
        } else {
            "\n[The rest of this compressed file is damaged]\n".to_string()
        };
        out.extend_from_slice(note.as_bytes());
    }
    // A boxed slice gives back what was reserved and not used.
    (FileBytes::Owned(out.into_boxed_slice()), cut)
}

/// What a single-member gzip file says it decompresses to (its last four bytes, modulo
/// 4 GB): only a guess, for what "Show all" may cost.
fn gzip_size(map: &FileBytes, kind: Kind) -> Option<u64> {
    if !matches!(kind, Kind::Gzip) {
        return None;
    }
    let tail = map.get(map.len().checked_sub(4)?..)?;
    Some(u32::from_le_bytes(tail.try_into().ok()?) as u64)
}

/// A job that finds the size of the one file inside by decompressing it all (neither gzip nor
/// bzip2 records it reliably: a gzip trailer holds it modulo 4 GB, and only for the last
/// member).
fn count_size(packed: Packed) -> SizeJob {
    Box::new(move |stop: &AtomicBool| {
        let mut d = packed.decoder();
        let mut buf = vec![0u8; 64 * 1024];
        let mut n = 0u64;
        loop {
            if stop.load(Relaxed) {
                return Err(());
            }
            match d.read(&mut buf) {
                Ok(0) => return Ok(n),
                Ok(k) => n += k as u64,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return Err(()),
            }
        }
    })
}

/// The one file inside a compressed file that holds no tar: its stored name (gzip) or the
/// file's own name less the compression's extension, and its size when the format records
/// it (xz's index).
fn single(map: &FileBytes, kind: Kind, path: &Path) -> Entry {
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let (name, size) = match kind {
        Kind::Gzip => (gzip_name(map), None),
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
