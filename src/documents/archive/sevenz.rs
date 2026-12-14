//! 7z archives: the header at the end of the file names every file. It is usually packed
//! with LZMA, so reading it decompresses that header (never the files), with the decoder's
//! memory capped.

use std::{
    collections::BTreeMap,
    io::{self, BufReader, Cursor},
    path::Path,
};

use super::{listing, Entry};

pub const SIGNATURE: &[u8] = &[b'7', b'z', 0xBC, 0xAF, 0x27, 0x1C];

/// Most memory the header's decoder may take, in KB (a 64 MB dictionary is 7-Zip's -mx9).
const MEM_LIMIT_KB: usize = 65 * 1024;

fn read_error(e: sevenz_rust2::Error) -> String {
    match e {
        sevenz_rust2::Error::PasswordRequired => "This archive's file names are encrypted, so they can't be listed".to_string(),
        sevenz_rust2::Error::MaxMemLimited { .. } => "This archive's header needs too much memory to read".to_string(),
        e => format!("This 7z file can't be read: {e}"),
    }
}

pub fn entries(map: &[u8]) -> Result<Vec<Entry>, String> {
    let archive =
        sevenz_rust2::Archive::read_with_memory_limit(&mut Cursor::new(map), &sevenz_rust2::Password::empty(), MEM_LIMIT_KB).map_err(read_error)?;
    Ok(archive
        .files
        .into_iter()
        .filter(|f| !f.is_directory && !f.is_anti_item)
        .map(|f| Entry {
            modified: f.has_last_modified_date.then(|| f.last_modified_date.into()),
            size: Some(f.size),
            name: f.name,
            is_dir: false,
            local: None,
        })
        .collect())
}

/// Copies the files `wanted` (as [`entries`] names them) out of the 7z at `path`. Only the
/// blocks holding them are decoded, each once, from its start up to its last wanted file (a
/// solid block packs files back to back).
pub fn extract(path: &Path, wanted: &[String], limit: u64, sink: listing::Sink<'_>) -> Result<(), String> {
    let mut source = BufReader::with_capacity(64 * 1024, crate::documents::file_access::open(path).map_err(|e| format!("This archive can't be read: {e}"))?);
    let password = sevenz_rust2::Password::empty();
    let archive = sevenz_rust2::Archive::read_with_memory_limit(&mut source, &password, MEM_LIMIT_KB).map_err(read_error)?;
    // Each wanted file's index, grouped by its block.
    let mut blocks: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for w in wanted {
        let Some(index) = archive.files.iter().position(|f| !f.is_directory && !f.is_anti_item && f.name == *w) else { continue };
        let file = &archive.files[index];
        if file.size > limit {
            sink(w, Err(listing::too_large(limit)))?;
            continue;
        }
        match archive.stream_map.file_block_index.get(index).copied().flatten() {
            Some(block) => blocks.entry(block).or_default().push(index),
            None => sink(w, Ok(&mut io::empty()))?, // an empty file has no data
        }
    }
    for (block, mut indexes) in blocks {
        let mut failed = None;
        let decoded = sevenz_rust2::BlockDecoder::new_with_memory_limit(1, MEM_LIMIT_KB, block, &archive, &password, &mut source)
            .for_each_entries(&mut |entry, reader| {
                let Some(i) = indexes.iter().position(|&i| std::ptr::eq(entry, &archive.files[i])) else { return Ok(true) };
                indexes.swap_remove(i);
                if let Err(e) = sink(&entry.name, Ok(reader)) {
                    failed = Some(e);
                    return Ok(false);
                }
                Ok(!indexes.is_empty())
            });
        if let Some(e) = failed {
            return Err(e);
        }
        if let Err(e) = decoded {
            let why = match e {
                sevenz_rust2::Error::PasswordRequired => "This file is encrypted in the archive".to_string(),
                sevenz_rust2::Error::MaxMemLimited { .. } => "This file needs too much memory to unpack".to_string(),
                e => format!("This file can't be unpacked: {e}"),
            };
            for i in indexes {
                sink(&archive.files[i].name, Err(why.clone()))?;
            }
        }
    }
    Ok(())
}
