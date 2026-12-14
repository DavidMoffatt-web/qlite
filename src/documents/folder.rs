//! Folders: a [`listing`] of the folder's contents (name, size, date). `open` only opens the
//! directory; the listing reads its first entries when first viewed and counts the rest on a
//! thread, so a network folder with 100,000 files neither stalls the Preview nor fills its
//! memory.

use std::path::Path;

use super::{
    listing::{self, Cost, Whole},
    Document, Format, OpenContext,
};

pub use super::listing::{Entry, CAP};

pub const EXTENSIONS: &[&str] = &[];

pub const FORMAT: Format = Format { name: "folder", extensions: EXTENSIONS, folders: true, open };

fn open(path: &Path, ctx: &OpenContext) -> Result<Box<dyn Document>, String> {
    // A Viewer in an AppContainer lists the folder through the handle it was given.
    if super::file_access::brokered() {
        let entries = super::file_access::list_folder(path)
            .map_err(|e| format!("This folder can't be read: {e}"))?;
        return Ok(from_entries(
            entries.map(|e| Entry {
                name: e.name,
                is_dir: e.is_dir,
                size: Some(e.size),
                modified: e.modified,
                local: None,
            }),
            ctx,
        ));
    }
    let dir = std::fs::read_dir(path).map_err(|e| format!("This folder can't be read: {e}"))?;
    Ok(from_entries(
        dir.flatten().map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            // On Windows both come from the directory enumeration itself, with no extra I/O.
            let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
            let meta = e.metadata().ok();
            let modified = meta.as_ref().and_then(|m| m.modified().ok());
            Entry { name, is_dir, size: meta.as_ref().map(|m| m.len()), modified, local: None }
        }),
        ctx,
    ))
}

/// A folder listing of `entries`, in the order the directory gives them.
pub fn from_entries(entries: impl Iterator<Item = Entry> + Send + 'static, ctx: &OpenContext) -> Box<dyn Document> {
    listing::new(Whole(entries), Cost::Cheap, "folder", "This folder is empty", ctx)
}
