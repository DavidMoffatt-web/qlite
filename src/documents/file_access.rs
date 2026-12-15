//! How documents reach the files they show. A reader never opens a file by name itself: it
//! calls [`open`] (or [`metadata`], [`read`], [`exists`], [`list_folder`], ...), and the
//! [`Broker`] this process uses answers. There are two in the Viewer:
//!
//! - [`Direct`], the default: plain `std::fs` calls, by name.
//! - the container's (`win/container.rs`), in a Viewer in an AppContainer, which can't open
//!   the user's files by name: it uses the handles it was given and asks the Helper for more.
//!
//! and a third for tests, [`TestBroker`], which serves one folder and logs what was asked.
//!
//! A reader that must hand Windows (or a decoder process) a path rather than bytes asks
//! [`by_name`] first; nothing outside this module asks which broker it is.

use std::{
    cell::RefCell,
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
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
    /// Whatever is at the path, file or folder, for its metadata or to pass on to another
    /// Viewer: one question, where asking for a file and then a folder would be two.
    Any,
    /// A picture that the document in the given file links to (Markdown, SVG, a notebook).
    Picture(&'a Path),
}

/// One entry of a folder listed through [`list_folder`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderEntry {
    pub name: String,
    pub is_dir: bool,
    /// None where it couldn't be read.
    pub size: Option<u64>,
    pub modified: Option<std::time::SystemTime>,
}

/// A folder's entries, read as they are wanted.
pub type Entries = Box<dyn Iterator<Item = FolderEntry> + Send>;

/// How this process reaches the user's files.
pub trait Broker: Send + Sync {
    /// Whether a reader may hand `path` itself to Windows or to a decoder process, which then
    /// open it by name. False where only this process's handles reach the file.
    fn by_name(&self) -> bool;
    /// Opens `path` for reading.
    fn open(&self, path: &Path, want: Want<'_>) -> io::Result<File>;
    /// The entries of folder `path`.
    fn list(&self, path: &Path) -> io::Result<Entries>;
    /// The metadata of `path`, file or folder.
    fn metadata(&self, path: &Path) -> io::Result<std::fs::Metadata> {
        self.open(path, Want::Any)?.metadata()
    }
    /// Whether [`Broker::allow_servers`] asks the user itself, in a window the document can't
    /// draw over, so the document shouldn't ask first.
    fn asks_user(&self) -> bool;
    /// Whether the document in `from` may load pictures from `servers` (`\\host`) after all.
    /// Where the broker doesn't ask the user, the document's own question was the answer.
    fn allow_servers(&self, from: &Path, servers: &[String]) -> Allow;
    /// `path` may have been replaced (a pinned window's file was saved): later opens should
    /// reach the new file.
    fn refresh(&self, _path: &Path) {}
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

/// Files by name: what every Viewer but a contained one does.
pub struct Direct;

impl Broker for Direct {
    fn by_name(&self) -> bool {
        true
    }

    fn open(&self, path: &Path, want: Want<'_>) -> io::Result<File> {
        match want {
            Want::File | Want::OwnFile | Want::Picture(_) => File::open(path),
            Want::Folder => open_folder_to_list(path),
            Want::Any => open_shared(path),
        }
    }

    fn list(&self, path: &Path) -> io::Result<Entries> {
        let dir = std::fs::read_dir(path)?;
        Ok(Box::new(dir.flatten().map(|e| {
            // On Windows both come from the directory enumeration itself, with no extra I/O.
            let is_dir = e.file_type().is_ok_and(|t| t.is_dir());
            let meta = e.metadata().ok();
            FolderEntry {
                name: e.file_name().to_string_lossy().into_owned(),
                is_dir,
                size: meta.as_ref().map(|m| m.len()),
                modified: meta.as_ref().and_then(|m| m.modified().ok()),
            }
        })))
    }

    fn metadata(&self, path: &Path) -> io::Result<std::fs::Metadata> {
        std::fs::metadata(path)
    }

    fn asks_user(&self) -> bool {
        false
    }

    fn allow_servers(&self, _: &Path, _: &[String]) -> Allow {
        Allow::Yes
    }
}

/// Opens `path` to read, sharing it as `File::open` does (others may still write, rename or
/// delete it). A folder opens too, for listing and watching.
pub fn open_shared(path: &Path) -> io::Result<File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_BACKUP_SEMANTICS: without it Windows won't open a folder.
        options.custom_flags(0x0200_0000);
    }
    options.open(path)
}

/// Opens folder `path` to list or watch it and nothing more (FILE_LIST_DIRECTORY on Windows),
/// sharing it as [`open_shared`] does.
fn open_folder_to_list(path: &Path) -> io::Result<File> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new().access_mode(0x0001).custom_flags(0x0200_0000).open(path)
    }
    #[cfg(not(windows))]
    open_shared(path)
}

static BROKER: OnceLock<Box<dyn Broker>> = OnceLock::new();

thread_local! {
    static SCOPED: RefCell<Option<Arc<dyn Broker>>> = const { RefCell::new(None) };
}

/// Installs this process's broker (a contained Viewer's), before anything reads a file. Once
/// per process; later calls are ignored. Without one, files are opened [`Direct`]ly.
pub fn set_broker(broker: Box<dyn Broker>) {
    let _ = BROKER.set(broker);
}

/// Runs everything on this thread through `broker` until the returned guard drops: for tests,
/// which run a reader as a contained Viewer would without being one.
pub fn scoped(broker: Arc<dyn Broker>) -> Scoped {
    let before = SCOPED.with(|s| s.borrow_mut().replace(broker));
    Scoped(before)
}

/// Puts back the broker [`scoped`] replaced.
pub struct Scoped(Option<Arc<dyn Broker>>);

impl Drop for Scoped {
    fn drop(&mut self) {
        let before = self.0.take();
        SCOPED.with(|s| *s.borrow_mut() = before);
    }
}

fn with<T>(f: impl FnOnce(&dyn Broker) -> T) -> T {
    let scoped = SCOPED.with(|s| s.borrow().clone());
    match &scoped {
        Some(b) => f(b.as_ref()),
        None => f(BROKER.get().map_or(&Direct as &dyn Broker, |b| b.as_ref())),
    }
}

/// Whether a reader may hand Windows (or a decoder process) the path itself, rather than the
/// bytes or a handle it reads through this module. False in a contained Viewer.
pub fn by_name() -> bool {
    with(|b| b.by_name())
}

/// Opens `path` for reading, at its start. Each call reads from its own position, even when
/// the handle underneath is a copy of one the Viewer was given (copies share Windows' file
/// position, so such an [`Opened`] reads at its own offset instead).
pub fn open(path: &Path) -> io::Result<Opened> {
    with(|b| match b.by_name() {
        true => b.open(path, Want::File).map(Opened::Own),
        false => Ok(Opened::Shared { file: b.open(path, Want::File)?, pos: 0 }),
    })
}

/// Opens `path` through a handle no other reader shares, for code that moves the handle's
/// position itself.
pub fn open_own(path: &Path) -> io::Result<File> {
    with(|b| b.open(path, Want::OwnFile))
}

/// A handle on `path`, file or folder, to pass to another process (a contained Viewer).
pub fn open_to_pass(path: &Path) -> io::Result<File> {
    with(|b| b.open(path, Want::Any))
}

/// Opens the picture at `path` that the document in `from` links to. The link was judged
/// already (`super::linked`); a contained Viewer's Helper judges it again.
pub fn open_picture(from: &Path, path: &Path) -> io::Result<Opened> {
    with(|b| match b.by_name() {
        true => b.open(path, Want::Picture(from)).map(Opened::Own),
        false => Ok(Opened::Shared { file: b.open(path, Want::Picture(from))?, pos: 0 }),
    })
}

/// Whether the document in `from` may load pictures from `servers` after all; see
/// [`asks_user`].
pub fn allow_servers(from: &Path, servers: &[String]) -> Allow {
    with(|b| b.allow_servers(from, servers))
}

/// Whether [`allow_servers`] asks the user itself (a contained Viewer's Helper does, in a
/// window of its own). If not, the document asks before calling it.
pub fn asks_user() -> bool {
    with(|b| b.asks_user())
}

/// The entries of folder `path`.
pub fn list_folder(path: &Path) -> io::Result<Entries> {
    with(|b| b.list(path))
}

/// Opens folder `path` for listing or watching.
pub fn open_folder(path: &Path) -> io::Result<File> {
    with(|b| b.open(path, Want::Folder))
}

/// `path` may have been replaced (a pinned window's file was saved): reach the new file from
/// now on. Nothing to do when files are opened by name.
pub fn refresh(path: &Path) {
    with(|b| b.refresh(path))
}

/// The metadata of `path` (a file, or a folder).
pub fn metadata(path: &Path) -> io::Result<std::fs::Metadata> {
    with(|b| b.metadata(path))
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
    metadata(path).is_ok()
}

/// Whether `path` is a folder.
pub fn is_dir(path: &Path) -> bool {
    metadata(path).is_ok_and(|m| m.is_dir())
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
    /// directly: a shared one's position belongs to every copy (see [`read_exact_at`]).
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
    match std::os::windows::fs::FileExt::seek_read(file, buf, at) {
        // Windows says end of file this way for a read that starts past it.
        Err(e) if e.raw_os_error() == Some(38) => Ok(0),
        r => r,
    }
}

#[cfg(unix)]
fn read_at(file: &File, buf: &mut [u8], at: u64) -> io::Result<usize> {
    std::os::unix::fs::FileExt::read_at(file, buf, at)
}

/// Fills `buf` from `file` at offset `at`, saying where each read is, so a handle shared with
/// other readers reads the right bytes whatever they do.
pub fn read_exact_at(file: &File, mut buf: &mut [u8], mut at: u64) -> io::Result<()> {
    while !buf.is_empty() {
        match read_at(file, buf, at) {
            Ok(0) => return Err(io::Error::from(io::ErrorKind::UnexpectedEof)),
            Ok(n) => {
                buf = &mut buf[n..];
                at += n as u64;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

impl Read for Opened {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Opened::Own(f) => f.read(buf),
            Opened::Shared { file, pos } => {
                let n = read_at(file, buf, *pos)?;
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

/// What a [`TestBroker`] was asked, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Asked {
    File(PathBuf),
    OwnFile(PathBuf),
    Folder(PathBuf),
    Any(PathBuf),
    Picture { from: PathBuf, path: PathBuf },
    List(PathBuf),
    AllowServers(PathBuf, Vec<String>),
    Refresh(PathBuf),
}

/// A broker for tests that behaves as a contained Viewer's does: nothing by name, only what is
/// inside one folder, every request logged (each one would be a wait on the Helper).
pub struct TestBroker {
    root: PathBuf,
    /// What [`Broker::allow_servers`] answers.
    pub allow: bool,
    log: Mutex<Vec<Asked>>,
}

impl TestBroker {
    /// Serves what is inside `root`, and nothing else.
    pub fn new(root: &Path) -> Self {
        TestBroker { root: root.to_path_buf(), allow: false, log: Mutex::new(Vec::new()) }
    }

    /// What was asked so far, in order.
    pub fn asked(&self) -> Vec<Asked> {
        self.log.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    fn note(&self, asked: Asked) {
        self.log.lock().unwrap_or_else(|p| p.into_inner()).push(asked);
    }

    fn inside(&self, path: &Path) -> io::Result<()> {
        match path.starts_with(&self.root) && !path.components().any(|c| c == std::path::Component::ParentDir) {
            true => Ok(()),
            false => Err(io::Error::new(io::ErrorKind::PermissionDenied, "outside the test folder")),
        }
    }
}

impl Broker for TestBroker {
    fn by_name(&self) -> bool {
        false
    }

    fn open(&self, path: &Path, want: Want<'_>) -> io::Result<File> {
        let p = path.to_path_buf();
        self.note(match want {
            Want::File => Asked::File(p),
            Want::OwnFile => Asked::OwnFile(p),
            Want::Folder => Asked::Folder(p),
            Want::Any => Asked::Any(p),
            Want::Picture(from) => Asked::Picture { from: from.to_path_buf(), path: p },
        });
        self.inside(path)?;
        let file = open_shared(path)?;
        let is_dir = file.metadata()?.is_dir();
        match want {
            Want::Folder if !is_dir => Err(io::Error::new(io::ErrorKind::NotADirectory, "not a folder")),
            Want::File | Want::OwnFile | Want::Picture(_) if is_dir => Err(io::Error::new(io::ErrorKind::IsADirectory, "a folder")),
            _ => Ok(file),
        }
    }

    fn list(&self, path: &Path) -> io::Result<Entries> {
        self.note(Asked::List(path.to_path_buf()));
        self.inside(path)?;
        Direct.list(path)
    }

    fn asks_user(&self) -> bool {
        true
    }

    fn allow_servers(&self, from: &Path, servers: &[String]) -> Allow {
        self.note(Asked::AllowServers(from.to_path_buf(), servers.to_vec()));
        if self.allow { Allow::Yes } else { Allow::No }
    }

    fn refresh(&self, path: &Path) {
        self.note(Asked::Refresh(path.to_path_buf()));
    }
}
