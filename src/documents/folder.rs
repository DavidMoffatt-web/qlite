//! Folders: a [`listing`] of the folder's contents (name, size, date). `open` only opens the
//! directory; the listing reads its first entries when first viewed and counts the rest on a
//! thread, so a network folder with 100,000 files neither stalls the Preview nor fills its
//! memory.

use std::{path::Path, sync::Arc};

use super::{
    listing::{self, Cost, Whole},
    Document, Format, OpenContext,
};

pub use super::listing::{Entry, CAP};

pub const EXTENSIONS: &[&str] = &[];

pub const FORMAT: Format = Format { name: "folder", extensions: EXTENSIONS, folders: true, open };

fn open(path: &Path, ctx: &OpenContext) -> Result<Box<dyn Document>, String> {
    let entries = list(path)?;
    let p = path.to_path_buf();
    let again: listing::Again = Arc::new(move || list(&p));
    Ok(listing::new_with(entries, Cost::Cheap, "folder", "This folder is empty", ctx, None, Some(again)))
}

/// The folder's entries, in the order the directory gives them.
fn list(path: &Path) -> Result<Box<dyn listing::Entries>, String> {
    let entries = super::file_access::list_folder(path).map_err(|e| format!("This folder can't be read: {e}"))?;
    Ok(Box::new(Whole(entries.map(|e| Entry { name: e.name, is_dir: e.is_dir, size: e.size, modified: e.modified, local: None }))))
}

/// A folder listing of `entries`, in the order the directory gives them (no "Show all").
pub fn from_entries(entries: impl Iterator<Item = Entry> + Send + 'static, ctx: &OpenContext) -> Box<dyn Document> {
    listing::new(Whole(entries), Cost::Cheap, "folder", "This folder is empty", ctx)
}
