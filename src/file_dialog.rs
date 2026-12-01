//! Standard Open/Save dialogs, as plain logic.
//!
//! A dialog's shell view lives in the app that opened it, so the Helper cannot ask it for
//! the selection the way it asks Explorer. It reads what the dialog shows instead (the
//! address bar's text and the selected item's name, via UI Automation in
//! `src/win/helper.rs`) and these functions turn that into a path.

use std::path::{Path, PathBuf};

/// What a dialog's address bar shows, from its text: a localized label, `": "`, then either
/// a path (`"Address: C:\Users\u"`) or, for a folder Windows names for you, its display
/// name (`"Address: Downloads"`, `"Address: Libraries\Documents"`, the OneDrive root as
/// `"Address: Name - Personal"`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Address {
    Path(PathBuf),
    /// The last segment of a display-name address: the name of a known folder or library,
    /// which the Win32 side resolves to folders only when Space is pressed. Virtual places
    /// with no files (This PC, Home) resolve to nothing.
    Named(String),
}

/// The [`Address`] in an address bar's text; `None` when it is empty.
pub fn address(text: &str) -> Option<Address> {
    let shown = text.split_once(": ").map_or(text, |(_label, rest)| rest).trim();
    if shown.is_empty() {
        return None;
    }
    let b = shown.as_bytes();
    let drive = b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\';
    let unc = shown.starts_with("\\\\");
    if drive || unc {
        return Some(Address::Path(PathBuf::from(shown)));
    }
    let last = shown.rsplit('\\').find(|s| !s.is_empty())?;
    Some(Address::Named(last.to_string()))
}

/// The folder in a dialog's address bar when it shows a path; `None` for a named folder.
pub fn folder_from_address(text: &str) -> Option<PathBuf> {
    match address(text)? {
        Address::Path(p) => Some(p),
        Address::Named(_) => None,
    }
}

/// [`item_in`] across the folders a named address stands for (a library has several),
/// first match wins.
pub fn item_in_any(folders: &[PathBuf], name: &str) -> Option<PathBuf> {
    folders.iter().find_map(|f| item_in(f, name))
}

/// The item a dialog shows as `name` in `folder`. With "Hide extensions for known file
/// types" on, the name lacks its extension: then the one file whose stem it is, if exactly
/// one is.
pub fn item_in(folder: &Path, name: &str) -> Option<PathBuf> {
    if name.is_empty() {
        return None;
    }
    let exact = folder.join(name);
    if exact.exists() {
        return Some(exact);
    }
    let mut matches = std::fs::read_dir(folder)
        .ok()?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.file_stem().is_some_and(|s| s == name));
    let only = matches.next()?;
    matches.next().is_none().then_some(only)
}
