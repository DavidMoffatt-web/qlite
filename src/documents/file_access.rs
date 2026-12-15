//! How documents open the file they show. A reader never opens a file by name itself: it
//! calls [`open`] (or [`metadata`], [`read`], [`exists`]), so that a Viewer in an
//! AppContainer, which can't open the user's files by name, can get them another way (from
//! the Helper, as handles) while every other Viewer opens them as before.
//!
//! The way is a hook the Viewer installs once at start ([`set_broker`]); with none, these are
//! plain `std::fs` calls.

use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::Path,
    sync::OnceLock,
};

/// What a [`Broker`] is asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Want<'a> {
    /// The file, to read.
    File,
    /// The file, to read through a handle of its own (one whose position no other reader
    /// moves), for code that reads it by its position, like Windows' signature check.
    OwnFile,
    /// A folder, to list or watch.
    Folder,
    /// A picture that the document in the given file links to (Markdown, SVG, a notebook).
    Picture(&'a Path),
}

/// One entry of a folder listed through a handle ([`list_folder`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderEntry {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<std::time::SystemTime>,
}

/// A folder's entries, read as they are wanted.
pub type Entries = Box<dyn Iterator<Item = FolderEntry> + Send>;

/// How a Viewer that can't open the user's files by name (one in an AppContainer) reaches
/// them: the handles it was given, and the Helper, which opens what it may for it.
pub struct Broker {
    /// Opens `path` for reading.
    pub open: fn(&Path, Want<'_>) -> io::Result<File>,
    /// Lists the folder open in the handle given.
    pub list: fn(File) -> io::Result<Entries>,
    /// Asks the user (through the Helper, not this Viewer) whether the document in the file
    /// may load pictures from these computers (`\\host`).
    pub allow_servers: fn(&Path, &[String]) -> Allow,
}

/// Whether a document may load pictures from more computers ([`allow_servers`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Allow {
    Yes,
    No,
    /// The Helper is asking the user, in a window of its own. The answer comes to the
    /// Viewer's window later, under this number, and the document asks again then.
    Asking(u32),
}

static BROKER: OnceLock<Broker> = OnceLock::new();

/// Installs the Viewer's way of opening files. Once per process; later calls are ignored.
pub fn set_broker(broker: Broker) {
    let _ = BROKER.set(broker);
}

/// Whether files are opened through a [`Broker`] (a Viewer in an AppContainer).
pub fn brokered() -> bool {
    BROKER.get().is_some()
}

fn opener() -> Option<fn(&Path, Want<'_>) -> io::Result<File>> {
    BROKER.get().map(|b| b.open)
}

/// Opens `path` for reading, at its start. Each call reads from its own position, even when
/// the handle underneath is a copy of one the Viewer was given (copies share Windows' file
/// position, so such an [`Opened`] reads at its own offset instead).
pub fn open(path: &Path) -> io::Result<Opened> {
    match opener() {
        Some(o) => Ok(Opened::Shared { file: o(path, Want::File)?, pos: 0 }),
        None => File::open(path).map(Opened::Own),
    }
}

/// Opens `path` through a handle no other reader shares, for code that moves the handle's
/// position itself.
pub fn open_own(path: &Path) -> io::Result<File> {
    match opener() {
        Some(o) => o(path, Want::OwnFile),
        None => File::open(path),
    }
}

/// Opens the picture at `path` that the document in `from` links to. The link was judged
/// already (`super::linked`); a [`Broker`]'s Helper judges it again.
pub fn open_picture(from: &Path, path: &Path) -> io::Result<Opened> {
    match opener() {
        Some(o) => Ok(Opened::Shared { file: o(path, Want::Picture(from))?, pos: 0 }),
        None => File::open(path).map(Opened::Own),
    }
}

/// Whether the document in `from` may load pictures from `servers` after all. Without a
/// [`Broker`] the Viewer's own question was the answer: yes.
pub fn allow_servers(from: &Path, servers: &[String]) -> Allow {
    match BROKER.get() {
        Some(b) => (b.allow_servers)(from, servers),
        None => Allow::Yes,
    }
}

/// The entries of folder `path`, through a [`Broker`]; `Unsupported` without one (list it
/// by name instead).
pub fn list_folder(path: &Path) -> io::Result<Entries> {
    match BROKER.get() {
        Some(b) => (b.list)((b.open)(path, Want::Folder)?),
        None => Err(io::Error::from(io::ErrorKind::Unsupported)),
    }
}

/// A file opened by [`open`]: read it, seek in it, or map it through [`Opened::file`].
#[derive(Debug)]
pub enum Opened {
    /// Opened by name: an ordinary file.
    Own(File),
    /// A copy of a handle shared with other readers: every read says where it reads.
    Shared { file: File, pos: u64 },
}

impl Opened {
    /// The file underneath, for mapping it or reading its metadata. Never read through it
    /// directly: a shared one's position belongs to every copy.
    pub fn file(&self) -> &File {
        match self {
            Opened::Own(f) | Opened::Shared { file: f, .. } => f,
        }
    }

    pub fn metadata(&self) -> io::Result<std::fs::Metadata> {
        self.file().metadata()
    }
}

#[cfg(windows)]
fn read_at(file: &File, buf: &mut [u8], at: u64) -> io::Result<usize> {
    std::os::windows::fs::FileExt::seek_read(file, buf, at)
}

#[cfg(unix)]
fn read_at(file: &File, buf: &mut [u8], at: u64) -> io::Result<usize> {
    std::os::unix::fs::FileExt::read_at(file, buf, at)
}

impl Read for Opened {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Opened::Own(f) => f.read(buf),
            Opened::Shared { file, pos } => {
                let n = match read_at(file, buf, *pos) {
                    Ok(n) => n,
                    // Windows says end of file this way for a read that starts past it.
                    Err(e) if e.raw_os_error() == Some(38) => 0,
                    Err(e) => return Err(e),
                };
                *pos += n as u64;
                Ok(n)
            }
        }
    }
}

impl Seek for Opened {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        match self {
            Opened::Own(f) => f.seek(to),
            Opened::Shared { file, pos } => {
                let next = match to {
                    SeekFrom::Start(n) => Some(n),
                    SeekFrom::Current(d) => pos.checked_add_signed(d),
                    SeekFrom::End(d) => file.metadata()?.len().checked_add_signed(d),
                };
                *pos = next.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "seek before the start"))?;
                Ok(*pos)
            }
        }
    }
}

/// Opens folder `path` for listing or watching, where the platform can; `Unsupported` when
/// it must be opened by name (no [`Broker`]).
pub fn open_folder(path: &Path) -> io::Result<File> {
    match opener() {
        Some(o) => o(path, Want::Folder),
        None => Err(io::Error::from(io::ErrorKind::Unsupported)),
    }
}

/// The metadata of `path` (a file, or a folder).
pub fn metadata(path: &Path) -> io::Result<std::fs::Metadata> {
    match opener() {
        Some(o) => o(path, Want::File).or_else(|_| o(path, Want::Folder))?.metadata(),
        None => std::fs::metadata(path),
    }
}

/// The whole file.
pub fn read(path: &Path) -> io::Result<Vec<u8>> {
    let mut f = open(path)?;
    let mut bytes = Vec::with_capacity(f.metadata().map_or(0, |m| m.len() as usize));
    f.read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Whether `path` exists (and can be opened).
pub fn exists(path: &Path) -> bool {
    match opener() {
        Some(_) => metadata(path).is_ok(),
        None => path.exists(),
    }
}

/// Whether `path` is a folder.
pub fn is_dir(path: &Path) -> bool {
    match opener() {
        Some(o) => o(path, Want::Folder).and_then(|f| f.metadata()).is_ok_and(|m| m.is_dir()),
        None => path.is_dir(),
    }
}

/// Types a Viewer in an AppContainer can't show as well as any other Viewer yet, by
/// [`super::Format`] name: audio and video (Media Foundation opens them by name); and
/// HEIC/HEIF/AVIF, whose codecs come from Store packages. Everything else reads its file, and
/// anything beside it (pictures a document links to, checksum files, the folder to watch), through
/// [`open`] and the [`Broker`].
/// Formats (by name) and extensions a contained Viewer can't show yet. Empty since audio and
/// video read through a handle and the decoders for HEIC/AVIF run contained too.
const NOT_IN_CONTAINER: &[&str] = &[];
const NOT_IN_CONTAINER_EXT: &[&str] = &[];

/// Whether a Viewer in an AppContainer can show `path` as well as any other Viewer, judged by
/// its name alone (nothing is opened): files no reader claims get a File card, which needs
/// only the file.
pub fn container_ready(path: &Path) -> bool {
    let ext = super::extension(path);
    if NOT_IN_CONTAINER_EXT.contains(&ext.as_str()) {
        return false;
    }
    if ext.is_empty() {
        return true;
    }
    super::formats().iter().find(|f| f.extensions.contains(&ext.as_str())).is_none_or(|f| !NOT_IN_CONTAINER.contains(&f.name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn container_ready_by_type() {
        for ok in [
            "a.pdf", "a.jpg", "a.png", "a.docx", "a.xlsx", "a.txt", "a.rs", "a.eml", "a.unknownext", "README", "a.md", "a.svg", "a.exe",
            "a.zip", "a.7z", "a.ipynb", "a.mp3", "a.mp4", "a.HEIC", "a.avif",
        ] {
            assert!(container_ready(Path::new(ok)), "{ok}");
        }
    }

    #[test]
    fn left_out_names_are_real_formats() {
        for name in NOT_IN_CONTAINER {
            assert!(super::super::formats().iter().any(|f| f.name == *name), "{name}");
        }
    }
}
