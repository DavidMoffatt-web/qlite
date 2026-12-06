//! 7z archives: the header at the end of the file names every file. It is usually packed
//! with LZMA, so reading it decompresses that header (never the files), with the decoder's
//! memory capped.

use std::io::Cursor;

use super::Entry;

pub const SIGNATURE: &[u8] = &[b'7', b'z', 0xBC, 0xAF, 0x27, 0x1C];

/// Most memory the header's decoder may take, in KB (a 64 MB dictionary is 7-Zip's -mx9).
const MEM_LIMIT_KB: usize = 65 * 1024;

pub fn entries(map: &[u8]) -> Result<Vec<Entry>, String> {
    let archive = sevenz_rust2::Archive::read_with_memory_limit(&mut Cursor::new(map), &sevenz_rust2::Password::empty(), MEM_LIMIT_KB)
        .map_err(|e| match e {
            sevenz_rust2::Error::PasswordRequired => "This archive's file names are encrypted, so they can't be listed".to_string(),
            sevenz_rust2::Error::MaxMemLimited { .. } => "This archive's header needs too much memory to read".to_string(),
            e => format!("This 7z file can't be read: {e}"),
        })?;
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
