//! "Copy to...": files picked in an archive's listing are unpacked by the Preview into a
//! staging folder of its own (`qlite-archive-<pid>-<n>\out-<n>` in its temporary folder),
//! then copied from there to a folder the user picks. A sandboxed Preview can't write
//! outside its temporary folder, so the Helper does that copy ([`crate::handover::COPY_OUT`]).
//!
//! The copy reads only plain files and folders under the staging folder (never a link out
//! of it, each checked on the open handle it is then read through: [`Open`]), and never
//! replaces anything: a name that is taken gets " (2)", " (3)"... The
//! Helper never opens the archive itself; whatever a damaged or hostile archive does, it does
//! to the sandboxed Preview.
//!
//! Each copied file carries the archive's Mark-of-the-Web, as Explorer and 7-Zip do for
//! files taken out of a downloaded archive, so an .exe from a downloaded zip still meets
//! SmartScreen and a document still opens in Protected View. The mark is read from the file
//! the Helper itself handed that Preview ([`read_origin`], [`mark_for`]), never from a path
//! the Preview names.

use crate::cut::Cut;
use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};

/// Deepest folder copied.
const MAX_DEPTH: usize = 64;
/// Most files and folders copied in one go.
const MAX_ITEMS: usize = 100_000;

/// Free space always left over on the destination: 64 MB, or 1% of what is free if that is
/// less (a small stick still takes a file that nearly fills it).
const MARGIN: u64 = 64 << 20;

/// What a copy did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Copied {
    pub files: usize,
    pub bytes: u64,
    /// Copies that couldn't be given their mark, on a volume that can hold one.
    pub unmarked: usize,
    /// Sparse staged files left out.
    pub sparse: usize,
}

impl Copied {
    /// "Copied 3 files (1.2 MB) to D:\Docs", with a plain note after it when some copies
    /// couldn't be marked as downloaded or some files were left out.
    pub fn message(&self, to: &Path) -> String {
        let files = if self.files == 1 { "1 file".to_string() } else { format!("{} files", self.files) };
        let mut text = format!("Copied {files} ({}) to {}", crate::documents::file_card::size_text(self.bytes), to.display());
        let mut notes = Vec::new();
        if self.unmarked == 1 {
            notes.push("1 couldn't be marked as downloaded".to_string());
        } else if self.unmarked > 1 {
            notes.push(format!("{} couldn't be marked as downloaded", self.unmarked));
        }
        if self.sparse == 1 {
            notes.push("1 sparse file was skipped".to_string());
        } else if self.sparse > 1 {
            notes.push(format!("{} sparse files were skipped", self.sparse));
        }
        if !notes.is_empty() {
            text.push_str(&format!(" ({})", notes.join(", ")));
        }
        text
    }
}

/// What the destination volume can do, read once from the open destination folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Volume {
    /// Whether it holds named streams (NTFS does; FAT and exFAT don't). A copy there can't
    /// carry a mark, and that is not counted as a failure.
    pub streams: bool,
    /// Free space for this user, if it could be read; `None` skips the space check.
    pub free: Option<u64>,
}

impl Volume {
    /// A volume nothing is known about: no mark expected, no space check.
    pub const UNKNOWN: Volume = Volume { streams: false, free: None };
}

/// Whether `needed` bytes fit in `free`, keeping [`MARGIN`] (or 1% of `free`, if less) back.
pub fn fits(needed: u64, free: u64) -> bool {
    needed <= free.saturating_sub(MARGIN.min(free / 100))
}

/// The alternate stream Windows keeps a file's Mark-of-the-Web in.
pub const ZONE_STREAM: &str = ":Zone.Identifier";
/// Longest mark copied as it is; a longer one is replaced by a plain mark of its zone.
pub const MARK_CAP: usize = 4096;
/// The Internet zone. Zones 3 (Internet) and 4 (Restricted) are carried to the copies.
pub const INTERNET: u32 = 3;

/// What is known about where the shown archive came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// Its mark could not be read, or the Helper doesn't know which file it is: treated as
    /// from the Internet.
    Unknown,
    /// Its `Zone.Identifier` text, or `None` for a file with no mark (made on this PC).
    Read(Option<String>),
}

/// The zone a `Zone.Identifier` text names (`ZoneId=` under `[ZoneTransfer]`).
pub fn zone_id(text: &str) -> Option<u32> {
    let mut in_section = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_section = line.eq_ignore_ascii_case("[ZoneTransfer]");
        } else if in_section {
            if let Some((k, v)) = line.split_once('=') {
                if k.trim().eq_ignore_ascii_case("ZoneId") {
                    return v.trim().parse().ok();
                }
            }
        }
    }
    None
}

/// A plain mark for `zone`.
fn plain_mark(zone: u32) -> String {
    format!("[ZoneTransfer]\r\nZoneId={zone}\r\n")
}

/// The mark to give every copied file, from what is known about the archive (the file the
/// Preview shows now and, in case it moved on a moment ago, the one before): the strongest
/// of them. A mark of zone 3 or 4 is copied as it is (its HostUrl and ReferrerUrl too);
/// zones below 3 and unmarked files give no mark; no origin at all counts as unknown.
pub fn mark_for(origins: &[Origin]) -> Option<String> {
    let unknown = [Origin::Unknown];
    let origins = if origins.is_empty() { &unknown[..] } else { origins };
    let mut best: Option<(u32, String)> = None;
    for o in origins {
        let (zone, text) = match o {
            Origin::Unknown => (INTERNET, plain_mark(INTERNET)),
            Origin::Read(None) => continue,
            Origin::Read(Some(t)) => match zone_id(t) {
                Some(z) if z >= INTERNET && t.len() <= MARK_CAP => (z, t.clone()),
                Some(z) if z >= INTERNET => (z, plain_mark(z)),
                _ => continue,
            },
        };
        // Strongest zone wins; at the same zone a real mark beats a made-up one.
        if best.as_ref().is_none_or(|(z, t)| zone > *z || (zone == *z && *t == plain_mark(*z))) {
            best = Some((zone, text));
        }
    }
    best.map(|(_, t)| t)
}

/// Reads the mark of `file` (the archive). No such stream, or a file system without streams
/// (FAT, some shares), is no mark; anything else that stops the read is [`Origin::Unknown`].
pub fn read_origin(file: &Path) -> Origin {
    use io::Read;
    let mut stream = file.as_os_str().to_owned();
    stream.push(ZONE_STREAM);
    let mut f = match File::open(Path::new(&stream)) {
        Ok(f) => f,
        // 123 = ERROR_INVALID_NAME: no alternate streams on that volume.
        Err(e) if e.kind() == io::ErrorKind::NotFound || e.raw_os_error() == Some(123) => return Origin::Read(None),
        Err(_) => return Origin::Unknown,
    };
    let mut bytes = Vec::new();
    match (&mut f).take(MARK_CAP as u64 + 1).read_to_end(&mut bytes) {
        Ok(_) => Origin::Read(Some(String::from_utf8_lossy(&bytes).into_owned())),
        Err(_) => Origin::Unknown,
    }
}

/// Gives the new file `file` the mark `mark`; false if that didn't work. A volume that can't
/// hold one (FAT, some shares) leaves the copy unmarked, as Explorer does; the stream is made
/// new, never replaced.
fn write_mark(file: &Path, mark: &str) -> bool {
    use io::Write;
    let mut stream = file.as_os_str().to_owned();
    stream.push(ZONE_STREAM);
    match File::options().write(true).create_new(true).open(Path::new(&stream)) {
        Ok(mut f) => f.write_all(mark.as_bytes()).is_ok(),
        Err(_) => false,
    }
}

/// What [`Open`] found at a path.
pub enum Opened {
    /// A plain file, open for reading.
    File(File),
    /// A plain folder, held open while its contents are copied.
    Dir(File),
    /// A sparse file (its length says more than is stored): not copied, but counted.
    Sparse,
    /// A link, a junction, a second name of a file (hard link) or anything else: not copied.
    Skip,
}

/// Opens what is at a path without following a link at its last step, and says what it
/// opened, from the open handle. On Windows the handle is also held without letting anyone
/// rename or delete it (`win::copy_out::open_plain`), so a folder being copied stays the
/// folder that was checked, and so does every folder above it.
pub type Open = fn(&Path) -> io::Result<Opened>;

/// [`Open`] by looking first (`symlink_metadata`), then opening: for tests and platforms
/// where nobody else can write the staging folder.
pub fn open_portable(path: &Path) -> io::Result<Opened> {
    let meta = fs::symlink_metadata(path)?;
    Ok(if meta.is_dir() {
        Opened::Dir(open_dir(path)?)
    } else if meta.is_file() {
        Opened::File(File::open(path)?)
    } else {
        Opened::Skip
    })
}

/// Opens a folder for [`Opened::Dir`]: Windows opens a folder only with backup semantics.
fn open_dir(path: &Path) -> io::Result<File> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        File::options().read(true).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(path)
    }
    #[cfg(not(windows))]
    File::open(path)
}

/// The names a staged file or folder is made under at the destination: the same rule an
/// archive's listing uses when unpacking, so nothing odd for Windows (a trailing dot or
/// space, `CON`, `a:b`) is created by name.
fn dest_name(name: &std::ffi::OsStr) -> String {
    crate::documents::listing::safe_name(&name.to_string_lossy())
}

/// Adds up the sizes of the plain files under `dir` (as the open handles say), with the same
/// limits as the copy. Sparse files, links and the like aren't counted: they aren't copied.
fn total_size(dir: &Path, depth: usize, items: &mut usize, open: Open) -> Result<u64, String> {
    if depth > MAX_DEPTH {
        return Err("The folders go too deep to copy".to_string());
    }
    let mut total = 0u64;
    for child in fs::read_dir(dir).map_err(|e| e.to_string())?.flatten() {
        *items += 1;
        if *items > MAX_ITEMS {
            return Err(format!("More than {MAX_ITEMS} files and folders: stopped"));
        }
        match open(&child.path()).map_err(|e| e.to_string())? {
            Opened::Dir(_held) => total = total.saturating_add(total_size(&child.path(), depth + 1, items, open)?),
            Opened::File(src) => total = total.saturating_add(src.metadata().map_err(|e| e.to_string())?.len()),
            Opened::Sparse | Opened::Skip => {}
        }
    }
    Ok(total)
}

/// Copies everything in `staging` into `dest`, each top-level file or folder under a name
/// not taken there yet. Each file copied gets `mark` (see [`mark_for`]), if there is one.
/// Everything read is opened with `open`, and only plain files and folders are copied.
/// `volume` is what `dest` is on: nothing is copied if the files wouldn't fit in its free
/// space, and a mark that can't be written only counts as failed where the volume holds one.
pub fn copy_into(staging: &Path, dest: &Path, mark: Option<&str>, open: Open, volume: Volume) -> Result<Copied, String> {
    if let Some(free) = volume.free {
        let needed = total_size(staging, 1, &mut 0, open)?;
        if !fits(needed, free) {
            let size = crate::documents::file_card::size_text;
            return Err(format!("Not enough free space at the destination: needs {}, has {}", size(needed), size(free)));
        }
    }
    let mut done = Copied::default();
    let mut items = 0;
    let mut cx = Cx { mark, marks_hold: volume.streams, open };
    let mut children: Vec<_> = fs::read_dir(staging).map_err(|e| format!("Couldn't read the unpacked files: {e}"))?.flatten().collect();
    children.sort_by_key(|c| c.file_name());
    for child in children {
        let name = dest_name(&child.file_name());
        match open(&child.path()).map_err(|e| e.to_string())? {
            Opened::Dir(held) => {
                let made = make_unique(dest, &name, |p| fs::create_dir(p))?;
                copy_dir(&child.path(), &made, 1, &mut done, &mut items, &mut cx)?;
                drop(held);
            }
            Opened::File(src) => {
                let (made, f) = make_unique_file(dest, &name)?;
                copy_file(src, f, &made, &mut done, &cx)?;
            }
            Opened::Sparse => done.sparse += 1,
            Opened::Skip => {}
        }
    }
    Ok(done)
}

/// What every file of one copy shares.
struct Cx<'a> {
    mark: Option<&'a str>,
    /// Whether the destination volume can hold a mark.
    marks_hold: bool,
    open: Open,
}

/// Copies the contents of `from` into the new, empty folder `to`.
fn copy_dir(from: &Path, to: &Path, depth: usize, done: &mut Copied, items: &mut usize, cx: &mut Cx) -> Result<(), String> {
    if depth > MAX_DEPTH {
        return Err("The folders go too deep to copy".to_string());
    }
    for child in fs::read_dir(from).map_err(|e| e.to_string())?.flatten() {
        *items += 1;
        if *items > MAX_ITEMS {
            return Err(format!("More than {MAX_ITEMS} files and folders: stopped"));
        }
        // A link (or junction) is neither a file nor a folder here, and is never followed.
        // Every name is made safe, and numbered if two come out the same.
        let name = dest_name(&child.file_name());
        match (cx.open)(&child.path()).map_err(|e| e.to_string())? {
            Opened::Dir(held) => {
                let made = make_unique(to, &name, |p| fs::create_dir(p))?;
                copy_dir(&child.path(), &made, depth + 1, done, items, cx)?;
                drop(held);
            }
            Opened::File(src) => {
                let (made, f) = make_unique_file(to, &name)?;
                copy_file(src, f, &made, done, cx)?;
            }
            Opened::Sparse => done.sparse += 1,
            Opened::Skip => {}
        }
    }
    Ok(())
}

/// Copies the open file `src` into the new file `to` (named `name`). No more is copied than
/// the file's length when it was opened, so a file still growing can't fill the volume.
fn copy_file(src: File, mut to: File, name: &Path, done: &mut Copied, cx: &Cx) -> Result<(), String> {
    use io::Read;
    // Marked before any byte is written, so the file is never there unmarked once filled. A
    // copy that couldn't be marked is kept, and counted where the volume could have held one.
    if let Some(m) = cx.mark {
        if !write_mark(name, m) && cx.marks_hold {
            done.unmarked += 1;
        }
    }
    let len = src.metadata().map_err(|e| format!("Couldn't read {}: {e}", name.display()))?.len();
    let n = io::copy(&mut src.take(len), &mut to).map_err(|e| format!("Couldn't write {}: {e}", name.display()))?;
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
        Some(i) => format!("{} ({n}){}", name.cut(..i), name.cut(i..)),
        None => format!("{name} ({n})"),
    }
}

/// True if `staging` is a Preview's staging folder: `<root>\qlite-archive-<pid>-<n>\out-<n>`
/// for one of `roots` (the temporary folders a Preview uses). The Helper copies from nowhere
/// else. The path is checked as Windows resolves it, so a link can't point it elsewhere.
pub fn is_staging(staging: &Path, roots: &[PathBuf]) -> bool {
    staging_pid(staging, roots).is_some()
}

/// The Preview process a staging folder belongs to (the `<pid>` in its name), if it is one
/// ([`is_staging`]). The Helper copies only from the staging folder of the Preview that asks.
pub fn staging_pid(staging: &Path, roots: &[PathBuf]) -> Option<u32> {
    let real = fs::canonicalize(staging).ok()?;
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let out = real.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_prefix("out-"));
    let archive = real.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()).and_then(|n| n.strip_prefix("qlite-archive-"));
    let pid = archive.and_then(|a| a.split_once('-')).filter(|(a, b)| digits(a) && digits(b)).and_then(|(a, _)| a.parse().ok());
    let named = out.is_some_and(digits) && pid.is_some();
    let root = real.parent().and_then(Path::parent);
    (named && root.is_some_and(|root| roots.iter().any(|r| fs::canonicalize(r).ok().as_deref() == Some(root)))).then_some(pid?)
}

/// Whether `text` could be a Preview's staging folder, judged by its spelling alone (nothing
/// is opened, so a path on a slow share costs nothing): a drive path `X:\...` with plain
/// components (no `/`, no `.` or `..`, no empty ones, no further `:`, no `\\?\`, `\\.\` or
/// share forms) ending in `qlite-archive-<pid>-<n>\out-<n>`.
pub fn staging_shape(text: &str) -> bool {
    let b = text.as_bytes();
    if b.len() < 4 || !b[0].is_ascii_alphabetic() || b[1] != b':' || b[2] != b'\\' {
        return false;
    }
    if text.contains(['/', '\0']) || text.cut(2..).contains(':') {
        return false;
    }
    let parts: Vec<&str> = text.cut(3..).split('\\').collect();
    if parts.len() < 2 || parts.iter().any(|p| p.is_empty() || *p == "." || *p == ".." || p.ends_with([' ', '.'])) {
        return false;
    }
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let out = parts[parts.len() - 1].strip_prefix("out-").is_some_and(digits);
    let archive = parts[parts.len() - 2]
        .strip_prefix("qlite-archive-")
        .and_then(|a| a.split_once('-'))
        .is_some_and(|(pid, n)| digits(pid) && digits(n));
    out && archive
}

/// Whether `text` starts with one of `roots` followed by a backslash, compared by spelling
/// (case-insensitive, as Windows names are) with no file access.
pub fn under_a_root(text: &str, roots: &[String]) -> bool {
    let lower = text.to_lowercase();
    roots.iter().any(|r| {
        let r = r.trim_end_matches('\\').to_lowercase();
        !r.is_empty() && lower.strip_prefix(&r).is_some_and(|rest| rest.starts_with('\\'))
    })
}

#[cfg(test)]
mod shape_tests {
    use super::*;

    #[test]
    fn accepts_staging_folders() {
        for ok in [
            r"C:\Users\me\AppData\Local\Temp\qlite-archive-1234-1\out-1",
            r"d:\tmp\qlite-archive-7-12\out-3",
            r"C:\Users\ME~1\AppData\LocalLow\qlite\tmp\qlite-archive-99-2\out-10",
        ] {
            assert!(staging_shape(ok), "{ok}");
        }
    }

    #[test]
    fn refuses_other_shapes() {
        for bad in [
            "",
            r"C:\qlite-archive-1-1",
            r"\\server\share\qlite-archive-1-1\out-1",
            r"\\?\C:\t\qlite-archive-1-1\out-1",
            r"\\.\C:\t\qlite-archive-1-1\out-1",
            r"C:/t/qlite-archive-1-1/out-1",
            r"C:\t\qlite-archive-1-1\..\qlite-archive-1-1\out-1",
            r"C:\t\.\qlite-archive-1-1\out-1",
            r"C:\t\\qlite-archive-1-1\out-1",
            r"C:\t\qlite-archive-1-1\out-1\",
            r"C:\t:x\qlite-archive-1-1\out-1",
            r"C:\t\qlite-archive-1-1\out-1:stream",
            r"C:\t\qlite-archive-1-1\out-",
            r"C:\t\qlite-archive-1-1\out-1x",
            r"C:\t\qlite-archive-x-1\out-1",
            r"C:\t\qlite-archive-1\out-1",
            r"C:\t\other\out-1",
            r"C:\t\qlite-archive-1-1\out-1 ",
            r"relative\t\qlite-archive-1-1\out-1",
            "C:\\t\\qlite-archive-1-1\\out-1\0",
        ] {
            assert!(!staging_shape(bad), "{bad:?}");
        }
    }

    #[test]
    fn root_prefix_is_whole_component_and_case_blind() {
        let roots = vec![r"C:\Users\Me\AppData\Local\Temp".to_string(), r"C:\Low\tmp\".to_string()];
        assert!(under_a_root(r"c:\users\me\appdata\local\temp\qlite-archive-1-1\out-1", &roots));
        assert!(under_a_root(r"C:\Low\tmp\qlite-archive-1-1\out-1", &roots));
        assert!(!under_a_root(r"C:\Users\Me\AppData\Local\Temporary\qlite-archive-1-1\out-1", &roots));
        assert!(!under_a_root(r"C:\Users\Me\AppData\Local\Temp", &roots));
        assert!(!under_a_root(r"D:\x", &roots));
        assert!(!under_a_root(r"C:\x", &[String::new()]));
    }
}
