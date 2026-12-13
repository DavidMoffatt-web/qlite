//! "Copy to...": files picked in an archive's listing are unpacked by the Preview into a
//! staging folder of its own (`qlite-archive-<pid>-<n>\out-<n>` in its temporary folder),
//! then copied from there to a folder the user picks. A sandboxed Preview can't write
//! outside its temporary folder, so the Helper does that copy ([`crate::handover::COPY_OUT`]).
//!
//! The copy reads only plain files and folders under the staging folder (never a link out
//! of it), and never replaces anything: a name that is taken gets " (2)", " (3)"... The
//! Helper never opens the archive itself; whatever a damaged or hostile archive does, it does
//! to the sandboxed Preview.

use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};

/// Deepest folder copied.
const MAX_DEPTH: usize = 64;
/// Most files and folders copied in one go.
const MAX_ITEMS: usize = 100_000;

/// What a copy did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Copied {
    pub files: usize,
    pub bytes: u64,
}

impl Copied {
    /// "Copied 3 files (1.2 MB) to D:\Docs".
    pub fn message(&self, to: &Path) -> String {
        let files = if self.files == 1 { "1 file".to_string() } else { format!("{} files", self.files) };
        format!("Copied {files} ({}) to {}", crate::documents::file_card::size_text(self.bytes), to.display())
    }
}

/// Copies everything in `staging` into `dest`, each top-level file or folder under a name
/// not taken there yet.
pub fn copy_into(staging: &Path, dest: &Path) -> Result<Copied, String> {
    let mut done = Copied::default();
    let mut items = 0;
    let mut children: Vec<_> = fs::read_dir(staging).map_err(|e| format!("Couldn't read the unpacked files: {e}"))?.flatten().collect();
    children.sort_by_key(|c| c.file_name());
    for child in children {
        let name = child.file_name();
        let meta = fs::symlink_metadata(child.path()).map_err(|e| e.to_string())?;
        if meta.is_dir() {
            let made = make_unique(dest, &name.to_string_lossy(), |p| fs::create_dir(p))?;
            copy_dir(&child.path(), &made, 1, &mut done, &mut items)?;
        } else if meta.is_file() {
            let (made, f) = make_unique_file(dest, &name.to_string_lossy())?;
            copy_file(&child.path(), f, &made, &mut done)?;
        }
    }
    Ok(done)
}

/// Copies the contents of `from` into the new, empty folder `to`.
fn copy_dir(from: &Path, to: &Path, depth: usize, done: &mut Copied, items: &mut usize) -> Result<(), String> {
    if depth > MAX_DEPTH {
        return Err("The folders go too deep to copy".to_string());
    }
    for child in fs::read_dir(from).map_err(|e| e.to_string())?.flatten() {
        *items += 1;
        if *items > MAX_ITEMS {
            return Err(format!("More than {MAX_ITEMS} files and folders: stopped"));
        }
        // symlink_metadata: a link (or junction) is neither a file nor a folder here, and is
        // never followed.
        let meta = fs::symlink_metadata(child.path()).map_err(|e| e.to_string())?;
        let target = to.join(child.file_name());
        if meta.is_dir() {
            fs::create_dir(&target).map_err(|e| format!("Couldn't make {}: {e}", target.display()))?;
            copy_dir(&child.path(), &target, depth + 1, done, items)?;
        } else if meta.is_file() {
            let f = File::options().write(true).create_new(true).open(&target).map_err(|e| format!("Couldn't write {}: {e}", target.display()))?;
            copy_file(&child.path(), f, &target, done)?;
        }
    }
    Ok(())
}

fn copy_file(from: &Path, mut to: File, name: &Path, done: &mut Copied) -> Result<(), String> {
    let mut src = File::open(from).map_err(|e| e.to_string())?;
    let n = io::copy(&mut src, &mut to).map_err(|e| format!("Couldn't write {}: {e}", name.display()))?;
    done.files += 1;
    done.bytes += n;
    Ok(())
}

/// `name`, or "name (2)", "name (3)"... (before the extension for a file): the first that
/// `make` creates in `dir`. `make` must fail on a name that exists (create_dir, create_new).
fn make_unique(dir: &Path, name: &str, make: impl Fn(&Path) -> io::Result<()>) -> Result<PathBuf, String> {
    for n in 1..1000 {
        let p = dir.join(numbered(name, n));
        match make(&p) {
            Ok(()) => return Ok(p),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("Couldn't write {}: {e}", p.display())),
        }
    }
    Err(format!("Too many copies of {name} there already"))
}

fn make_unique_file(dir: &Path, name: &str) -> Result<(PathBuf, File), String> {
    let cell = std::cell::RefCell::new(None);
    let p = make_unique(dir, name, |p| {
        *cell.borrow_mut() = Some(File::options().write(true).create_new(true).open(p)?);
        Ok(())
    })?;
    Ok((p, cell.into_inner().expect("made")))
}

/// `name` for the first copy, then "stem (n).ext".
pub fn numbered(name: &str, n: usize) -> String {
    if n == 1 {
        return name.to_string();
    }
    match name.rfind('.').filter(|&i| i > 0) {
        Some(i) => format!("{} ({n}){}", &name[..i], &name[i..]),
        None => format!("{name} ({n})"),
    }
}

/// True if `staging` is a Preview's staging folder: `<root>\qlite-archive-<pid>-<n>\out-<n>`
/// for one of `roots` (the temporary folders a Preview uses). The Helper copies from nowhere
/// else. The path is checked as Windows resolves it, so a link can't point it elsewhere.
pub fn is_staging(staging: &Path, roots: &[PathBuf]) -> bool {
    let Ok(real) = fs::canonicalize(staging) else { return false };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let out = real.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_prefix("out-"));
    let archive = real.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()).and_then(|n| n.strip_prefix("qlite-archive-"));
    let named = out.is_some_and(digits) && archive.and_then(|a| a.split_once('-')).is_some_and(|(a, b)| digits(a) && digits(b));
    let root = real.parent().and_then(Path::parent);
    named && root.is_some_and(|root| roots.iter().any(|r| fs::canonicalize(r).ok().as_deref() == Some(root)))
}
