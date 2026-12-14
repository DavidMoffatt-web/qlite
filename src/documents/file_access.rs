//! How documents open the file they show. A reader never opens a file by name itself: it
//! calls [`open`] (or [`metadata`], [`read`], [`exists`]), so that a Viewer in an
//! AppContainer, which can't open the user's files by name, can get them another way (from
//! the Helper, as handles) while every other Viewer opens them as before.
//!
//! The way is a hook the Viewer installs once at start ([`set_opener`]); with none, these are
//! plain `std::fs` calls.

use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::Path,
    sync::OnceLock,
};

/// What a [`Opener`] is asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Want {
    /// The file, to read.
    File,
    /// A folder, to list or watch.
    Folder,
}

/// Opens `path` for reading, in a Viewer that can't simply open it by name.
pub type Opener = fn(&Path, Want) -> io::Result<File>;

static OPENER: OnceLock<Opener> = OnceLock::new();

/// Installs the Viewer's way of opening files. Once per process; later calls are ignored.
pub fn set_opener(opener: Opener) {
    let _ = OPENER.set(opener);
}

/// Whether files are opened through an [`Opener`] (a Viewer in an AppContainer).
pub fn brokered() -> bool {
    OPENER.get().is_some()
}

/// Opens `path` for reading, at its start. Each call reads from its own position, even when
/// the handle underneath is a copy of one the Viewer was given (copies share Windows' file
/// position, so such an [`Opened`] reads at its own offset instead).
pub fn open(path: &Path) -> io::Result<Opened> {
    match OPENER.get() {
        Some(o) => Ok(Opened::Shared { file: o(path, Want::File)?, pos: 0 }),
        None => File::open(path).map(Opened::Own),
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
/// it must be opened by name (no [`Opener`]).
pub fn open_folder(path: &Path) -> io::Result<File> {
    match OPENER.get() {
        Some(o) => o(path, Want::Folder),
        None => Err(io::Error::from(io::ErrorKind::Unsupported)),
    }
}

/// The metadata of `path` (a file, or a folder).
pub fn metadata(path: &Path) -> io::Result<std::fs::Metadata> {
    match OPENER.get() {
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
    match OPENER.get() {
        Some(_) => metadata(path).is_ok(),
        None => path.exists(),
    }
}

/// Whether `path` is a folder.
pub fn is_dir(path: &Path) -> bool {
    match OPENER.get() {
        Some(o) => o(path, Want::Folder).and_then(|f| f.metadata()).is_ok_and(|m| m.is_dir()),
        None => path.is_dir(),
    }
}

/// Types whose readers read the one file they show and nothing beside it, so a Viewer in an
/// AppContainer, which is given only that file, shows them in full. Left out, by
/// [`super::Format`] name: folders (listed by name), Markdown (pictures beside it), SVG and
/// programs (files beside them), archives (other volumes), audio and video (Media Foundation
/// opens them by name); and HEIC/HEIF/AVIF, whose codecs come from Store packages.
const NOT_IN_CONTAINER: &[&str] = &["folder", "markdown", "svg", "program", "zip", "audio", "video"];
const NOT_IN_CONTAINER_EXT: &[&str] = &["heic", "heif", "hif", "avif"];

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
        for ok in ["a.pdf", "a.jpg", "a.png", "a.docx", "a.xlsx", "a.txt", "a.rs", "a.eml", "a.unknownext", "README"] {
            assert!(container_ready(Path::new(ok)), "{ok}");
        }
        for no in ["a.md", "a.svg", "a.exe", "a.zip", "a.7z", "a.mp3", "a.mp4", "a.HEIC", "a.avif"] {
            assert!(!container_ready(Path::new(no)), "{no}");
        }
    }

    #[test]
    fn left_out_names_are_real_formats() {
        for name in NOT_IN_CONTAINER {
            assert!(super::super::formats().iter().any(|f| f.name == *name), "{name}");
        }
    }
}
