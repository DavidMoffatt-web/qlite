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

/// Gives the new file `file` the mark `mark`. A volume that can't hold one (FAT, some shares)
/// leaves the copy unmarked, as Explorer does; the stream is made new, never replaced.
fn write_mark(file: &Path, mark: &str) {
    use io::Write;
    let mut stream = file.as_os_str().to_owned();
    stream.push(ZONE_STREAM);
    if let Ok(mut f) = File::options().write(true).create_new(true).open(Path::new(&stream)) {
        let _ = f.write_all(mark.as_bytes());
    }
}

/// What [`Open`] found at a path.
pub enum Opened {
    /// A plain file, open for reading.
    File(File),
    /// A plain folder, held open while its contents are copied.
    Dir(File),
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

/// Copies everything in `staging` into `dest`, each top-level file or folder under a name
/// not taken there yet. Each file copied gets `mark` (see [`mark_for`]), if there is one.
/// Everything read is opened with `open`, and only plain files and folders are copied.
pub fn copy_into(staging: &Path, dest: &Path, mark: Option<&str>, open: Open) -> Result<Copied, String> {
    let mut done = Copied::default();
    let mut items = 0;
    let mut children: Vec<_> = fs::read_dir(staging).map_err(|e| format!("Couldn't read the unpacked files: {e}"))?.flatten().collect();
    children.sort_by_key(|c| c.file_name());
    for child in children {
        let name = child.file_name();
        match open(&child.path()).map_err(|e| e.to_string())? {
            Opened::Dir(held) => {
                let made = make_unique(dest, &name.to_string_lossy(), |p| fs::create_dir(p))?;
                copy_dir(&child.path(), &made, 1, &mut done, &mut items, mark, open)?;
                drop(held);
            }
            Opened::File(src) => {
                let (made, f) = make_unique_file(dest, &name.to_string_lossy())?;
                copy_file(src, f, &made, &mut done, mark)?;
            }
            Opened::Skip => {}
        }
    }
    Ok(done)
}

/// Copies the contents of `from` into the new, empty folder `to`.
fn copy_dir(from: &Path, to: &Path, depth: usize, done: &mut Copied, items: &mut usize, mark: Option<&str>, open: Open) -> Result<(), String> {
    if depth > MAX_DEPTH {
        return Err("The folders go too deep to copy".to_string());
    }
    for child in fs::read_dir(from).map_err(|e| e.to_string())?.flatten() {
        *items += 1;
        if *items > MAX_ITEMS {
            return Err(format!("More than {MAX_ITEMS} files and folders: stopped"));
        }
        // A link (or junction) is neither a file nor a folder here, and is never followed.
        let target = to.join(child.file_name());
        match open(&child.path()).map_err(|e| e.to_string())? {
            Opened::Dir(held) => {
                fs::create_dir(&target).map_err(|e| format!("Couldn't make {}: {e}", target.display()))?;
                copy_dir(&child.path(), &target, depth + 1, done, items, mark, open)?;
                drop(held);
            }
            Opened::File(src) => {
                let f = File::options().write(true).create_new(true).open(&target).map_err(|e| format!("Couldn't write {}: {e}", target.display()))?;
                copy_file(src, f, &target, done, mark)?;
            }
            Opened::Skip => {}
        }
    }
    Ok(())
}

/// Copies the open file `src` into the new file `to` (named `name`).
fn copy_file(mut src: File, mut to: File, name: &Path, done: &mut Copied, mark: Option<&str>) -> Result<(), String> {
    // Marked before any byte is written, so the file is never there unmarked once filled.
    if let Some(m) = mark {
        write_mark(name, m);
    }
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
