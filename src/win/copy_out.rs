//! "Copy to..." on Windows (see `qlite::copy_out`). The Viewer asks the Helper
//! ([`COPY_OUT`]), which shows the folder dialog over the Preview and copies the unpacked
//! files out of the Viewer's staging folder: a sandboxed Viewer can write nowhere else. An
//! unsandboxed Viewer with no Helper does both itself.
//!
//! The copies carry the archive's Mark-of-the-Web. Which archive that is comes from what
//! this process itself handed (or, in the Viewer, opened): [`note_shown`] keeps the last two
//! files per Viewer process, while that process lives (the one before counts only for a
//! moment after the move). A Preview's message only names its
//! window, and is never believed about which file it shows.
//!
//! Every message could come from any low-integrity process, so the Helper only acts on what it
//! checks itself, by handle: the window must be a Preview of a process running this qlite.exe;
//! the staging folder is opened once, when the request arrives, must be that process's own
//! (`qlite-archive-<pid>-n`) and is held, so it can't be renamed or swapped during the folder
//! dialog; each file and folder in it is opened without following a link and checked on the
//! open handle ([`open_plain`]); the picked folder is opened right after the dialog and held,
//! and refused inside qlite's own low-integrity folder. The dialog and the copy run in a
//! short-lived `--copy-out` process ([`serve`]), so the Helper's memory stays as it was.

use std::{
    fs::{File, OpenOptions},
    io,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

use qlite::{
    copy_out::{self, Opened},
    handover::{self, CopyOutcome, COPY_DONE, COPY_OUT},
    settings::Seen,
};
use windows::{
    core::{HSTRING, PCWSTR},
    Win32::{
        Foundation::{CloseHandle, HANDLE, HWND, WAIT_OBJECT_0},
        Storage::FileSystem::{
            GetDiskFreeSpaceExW, GetFileInformationByHandle, GetFinalPathNameByHandleW, GetVolumeInformationByHandleW, BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_NAME_NORMALIZED, FILE_SHARE_READ, FILE_SHARE_WRITE,
        },
        System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE},
        System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED},
        UI::{
            Shell::{FileOpenDialog, IFileOpenDialog, FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, SIGDN_FILESYSPATH},
            WindowsAndMessaging::{AllowSetForegroundWindow, GetClassNameW, GetWindowThreadProcessId, IsWindow},
        },
    },
};

type Done = Box<dyn FnOnce(CopyOutcome) + Send>;

/// Most Viewer processes remembered: the live one, the pinned ones and a few gone ones not
/// yet noticed.
const MAX_SHOWN: usize = 8;

/// What a Viewer process was handed.
struct Shown {
    pid: u32,
    /// A handle to wait on, held so that the pid can't be reused while remembered; 0 for this
    /// process itself.
    process: isize,
    /// The file it shows now, since when, and the one before, in case it moved on just as
    /// "Copy to..." was asked.
    now: PathBuf,
    since: std::time::Instant,
    before: Option<PathBuf>,
}

/// How long after a Viewer moves on the file before still counts for a "Copy to..." mark.
/// The listing asks only while it is still shown, so this only covers a message in flight;
/// any longer and a local archive would take the mark of whatever was previewed before it.
const BEFORE_COUNTS: std::time::Duration = std::time::Duration::from_secs(2);

impl Shown {
    fn alive(&self) -> bool {
        self.process == 0 || unsafe { WaitForSingleObject(HANDLE(self.process as *mut _), 0) } != WAIT_OBJECT_0
    }

    fn close(&self) {
        if self.process != 0 {
            unsafe {
                let _ = CloseHandle(HANDLE(self.process as *mut _));
            }
        }
    }
}

/// Files handed to each Viewer, by process.
static SHOWN: Mutex<Vec<Shown>> = Mutex::new(Vec::new());

/// The Viewer process `pid` was just started on, or handed, `path` (in a Viewer: it opened
/// `path` itself). A few microseconds; a new Viewer also costs one `OpenProcess`.
pub fn note_shown(pid: u32, path: &Path) {
    if pid == 0 {
        return;
    }
    let mut shown = SHOWN.lock().unwrap_or_else(|p| p.into_inner());
    shown.retain(|s| {
        let keep = s.alive();
        if !keep {
            s.close();
        }
        keep
    });
    if let Some(s) = shown.iter_mut().find(|s| s.pid == pid) {
        if s.now != path {
            s.before = Some(std::mem::replace(&mut s.now, path.to_path_buf()));
            s.since = std::time::Instant::now();
        }
        return;
    }
    let process = if pid == std::process::id() {
        0
    } else {
        match unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) } {
            Ok(h) => h.0 as isize,
            Err(_) => return,
        }
    };
    if shown.len() >= MAX_SHOWN {
        shown.remove(0).close();
    }
    shown.push(Shown { pid, process, now: path.to_path_buf(), since: std::time::Instant::now(), before: None });
}

/// The files the Viewer process `pid` was handed (empty when unknown).
fn shown_by(pid: u32) -> Vec<PathBuf> {
    let shown = SHOWN.lock().unwrap_or_else(|p| p.into_inner());
    let Some(s) = shown.iter().find(|s| s.pid == pid && s.alive()) else { return Vec::new() };
    let before = s.before.clone().filter(|_| s.since.elapsed() < BEFORE_COUNTS);
    [Some(s.now.clone()), before].into_iter().flatten().collect()
}

/// Whether the Viewer process `pid` shows `path` now: this process handed it that file, or
/// (in a Viewer) opened it. Windows paths compare without regard to case.
pub(super) fn shows(pid: u32, path: &Path) -> bool {
    let shown = SHOWN.lock().unwrap_or_else(|p| p.into_inner());
    let lower = |p: &Path| p.as_os_str().to_string_lossy().to_lowercase();
    shown.iter().any(|s| s.pid == pid && s.alive() && lower(&s.now) == lower(path))
}

/// The mark for copies out of what `pid` shows (see [`copy_out::mark_for`]). Reads the files'
/// marks, which on a slow share can take a moment: never on the keyboard hook's thread.
fn mark_of(files: &[PathBuf]) -> Option<String> {
    let origins: Vec<copy_out::Origin> = files.iter().map(|f| copy_out::read_origin(f)).collect();
    copy_out::mark_for(&origins)
}

/// Copies waiting for the Helper's [`COPY_DONE`], by staging folder.
static PENDING: Mutex<Vec<(PathBuf, Done)>> = Mutex::new(Vec::new());

/// The document layer's `copy_out` hook, in the Viewer.
pub fn start(staging: &Path, items: usize, done: Done) {
    let hwnd = super::platform::wake_window();
    if let Some(helper) = super::instance::helper_window() {
        PENDING.lock().unwrap_or_else(|p| p.into_inner()).push((staging.to_path_buf(), done));
        // The Helper's folder dialog may come to the front: the click that asked is ours.
        unsafe {
            let mut pid = 0;
            GetWindowThreadProcessId(helper, Some(&mut pid));
            let _ = AllowSetForegroundWindow(pid);
        }
        let data = handover::copy_out_request(hwnd.0 as isize, items, staging);
        if super::instance::send(helper, COPY_OUT, Some(Path::new(&data))) {
            return;
        }
        let Some(done) = take(staging) else { return };
        return fallback(hwnd, items, staging, done);
    }
    fallback(hwnd, items, staging, done);
}

/// No Helper took it: an unsandboxed Viewer copies by itself, on a thread of its own.
fn fallback(hwnd: HWND, items: usize, staging: &Path, done: Done) {
    if super::sandbox::active() {
        return done(CopyOutcome::Failed("qlite's background helper isn't running, so the files can't be copied out".to_string()));
    }
    let Some(held) = hold_staging(staging, std::process::id()) else {
        return done(CopyOutcome::Failed("Couldn't read the unpacked files".to_string()));
    };
    let owner = hwnd.0 as isize;
    let files = shown_by(std::process::id());
    let _ = std::thread::Builder::new()
        .name("copy-out".into())
        .spawn(move || done(run(HWND(owner as *mut _), items, &held, mark_of(&files).as_deref())));
}

fn take(staging: &Path) -> Option<Done> {
    let mut pending = PENDING.lock().unwrap_or_else(|p| p.into_inner());
    let at = pending.iter().position(|(s, _)| s == staging)?;
    Some(pending.remove(at).1)
}

/// The Viewer got [`COPY_DONE`]: tells the listing (which deletes its staging folder).
pub fn finished(data: &str) -> bool {
    let Some((staging, outcome)) = handover::parse_copy_done(data) else { return false };
    match take(&staging) {
        Some(done) => {
            done(outcome);
            true
        }
        None => false,
    }
}

/// The staging roots as text, worked out once (a path on a slow drive must not cost the
/// keyboard hook's thread anything later).
pub fn plausible_roots() -> &'static [String] {
    static ROOTS: OnceLock<Vec<String>> = OnceLock::new();
    ROOTS.get_or_init(|| staging_roots().iter().map(|r| r.to_string_lossy().into_owned()).collect())
}

/// Whether a [`COPY_OUT`] request's staging folder sits under one of the staging roots,
/// judged by its spelling alone: no file is opened. On the keyboard hook's thread.
pub fn plausible(req: &handover::CopyOutRequest) -> bool {
    req.staging.to_str().is_some_and(|s| copy_out::under_a_root(s, plausible_roots()))
}

/// Pids of Previews that have a "Copy to..." running.
static BUSY: Mutex<Vec<u32>> = Mutex::new(Vec::new());

/// A Preview's turn at "Copy to...", given back when dropped (so on every way out).
struct Turn(u32);

impl Turn {
    /// None if `pid` has a copy running already.
    fn take(pid: u32) -> Option<Turn> {
        let mut busy = BUSY.lock().unwrap_or_else(|p| p.into_inner());
        if busy.contains(&pid) {
            return None;
        }
        busy.push(pid);
        Some(Turn(pid))
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        BUSY.lock().unwrap_or_else(|p| p.into_inner()).retain(|&p| p != self.0);
    }
}

/// The Helper's worker got [`COPY_OUT`] (its spelling already checked on the hook's thread):
/// checks the rest, then starts the process that asks for a folder and copies. A Preview that
/// is refused here is told so the way a failed copy is.
pub fn requested(req: handover::CopyOutRequest) {
    let hwnd = HWND(req.hwnd as *mut _);
    // Not a Preview of ours: nobody to answer.
    let Some(pid) = our_preview(hwnd) else { return };
    let reply = req.staging.clone();
    if let Err(why) = start_copy(req, pid) {
        let data = handover::copy_done(&reply, &CopyOutcome::Failed(why.to_string()));
        super::instance::send(hwnd, COPY_DONE, Some(Path::new(&data)));
    }
}

fn start_copy(req: handover::CopyOutRequest, pid: u32) -> Result<(), &'static str> {
    // One at a time per Preview, until its process is done.
    let turn = Turn::take(pid).ok_or("A copy is already running: finish or cancel it first")?;
    // Opened now and held until the copy is over: what is checked is what is copied.
    let held = hold_staging(&req.staging, pid).ok_or("Couldn't read the unpacked files")?;
    // The files this Helper handed that process: a Viewer it never handed anything gets
    // copies marked as from the Internet.
    let args = qlite::cli::CopyOutArgs { window: req.hwnd, items: req.items, staging: held.path.clone(), reply: req.staging, archives: shown_by(pid) };
    // The dialog and the copy run in a short-lived process of their own: a shell folder dialog
    // loads about 10 MB the Helper would otherwise keep until it restarts.
    let exe = std::env::current_exe().map_err(|_| "Couldn't start the copy")?;
    let mut command = std::process::Command::new(exe);
    command.args(qlite::cli::copy_out_args(&args));
    let spawned = {
        let _spawning = super::low_spawn::spawn_lock();
        command.spawn()
    };
    let mut child = spawned.map_err(|_| "Couldn't start the copy")?;
    unsafe {
        // The click that asked was the user's: let the dialog come to the front.
        let _ = AllowSetForegroundWindow(child.id());
    }
    // Holds the staging folder and the Preview's turn until that process is done; answers for
    // it if it died without answering.
    let waiter = std::thread::Builder::new().name("copy-out".into()).stack_size(64 << 10).spawn(move || {
        let answered = child.wait().is_ok_and(|s| s.success());
        drop(held);
        drop(turn);
        if !answered {
            let failed = CopyOutcome::Failed("The copy stopped unexpectedly".to_string());
            let data = handover::copy_done(&args.reply, &failed);
            super::instance::send(HWND(args.window as *mut _), COPY_DONE, Some(Path::new(&data)));
        }
    });
    // No thread to wait: the child runs on by itself and answers for itself.
    let _ = waiter;
    Ok(())
}

/// The "Copy to..." process the Helper starts ([`qlite::cli::Role::CopyOut`]): checks the
/// request again (anyone can start it, at their own level), asks for a folder over the
/// Preview, copies, tells the Preview, and exits 0 once it has answered.
pub fn serve(args: &qlite::cli::CopyOutArgs) -> i32 {
    let hwnd = HWND(args.window as *mut _);
    let outcome = match our_preview(hwnd).and_then(|pid| hold_staging(&args.staging, pid)) {
        Some(held) => run(hwnd, args.items, &held, mark_of(&args.archives).as_deref()),
        None => CopyOutcome::Failed("Couldn't read the unpacked files".to_string()),
    };
    let data = handover::copy_done(&args.reply, &outcome);
    if super::instance::send(hwnd, COPY_DONE, Some(Path::new(&data))) {
        0
    } else {
        1
    }
}

/// The process behind `hwnd`, if it is a Preview window (the live one or a pinned one) of a
/// process running this same qlite.exe. Any program may register a window of that class.
pub(super) fn our_preview(hwnd: HWND) -> Option<u32> {
    let mut name = [0u16; 64];
    unsafe {
        if !IsWindow(hwnd).as_bool() {
            return None;
        }
        let n = GetClassNameW(hwnd, &mut name) as usize;
        if String::from_utf16_lossy(&name[..n]) != handover::VIEWER_WINDOW_CLASS {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let ours = super::instance::same_exe(process);
        let _ = CloseHandle(process);
        ours.then_some(pid)
    }
}

/// The temporary folders a Preview stages in: a sandboxed one's under LocalLow, one in the
/// AppContainer its own, an unsandboxed one's the usual one.
fn staging_roots() -> Vec<PathBuf> {
    super::low_dir().map(|d| d.join("tmp")).into_iter().chain(super::container::temp_folder()).chain([std::env::temp_dir()]).collect()
}

/// A staging folder, opened once and held open (nobody can rename or delete it, or any
/// folder above it, meanwhile), by its real path.
struct Held {
    _dir: File,
    path: PathBuf,
}

/// Opens `staging` without following a link and holds it, if, as Windows resolves the open
/// folder, it is a staging folder of the Preview process `pid`.
fn hold_staging(staging: &Path, pid: u32) -> Option<Held> {
    let Ok(Opened::Dir(dir)) = open_plain(staging) else { return None };
    let path = final_path(&dir)?;
    (copy_out::staging_pid(&path, &staging_roots())? == pid).then_some(Held { _dir: dir, path })
}

/// [`copy_out::Open`] on Windows: opens without following a link at the last step, and
/// without letting anyone rename or delete what is open, then asks the open handle what it
/// is. A link, a junction or a second name of a file (hard link) is skipped.
pub fn open_plain(path: &Path) -> io::Result<Opened> {
    let f = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(HANDLE(f.as_raw_handle()), &mut info) }.map_err(io::Error::other)?;
    const REPARSE_POINT: u32 = 0x400;
    const DIRECTORY: u32 = 0x10;
    const SPARSE_FILE: u32 = 0x200;
    let attributes = info.dwFileAttributes;
    if !(Seen { owner: None, reparse: attributes & REPARSE_POINT != 0, links: info.nNumberOfLinks }).plain() {
        return Ok(Opened::Skip);
    }
    Ok(if attributes & DIRECTORY != 0 {
        Opened::Dir(f)
    } else if attributes & SPARSE_FILE != 0 {
        Opened::Sparse
    } else {
        Opened::File(f)
    })
}

/// Where an open file or folder really is (`\\?\C:\...`).
fn final_path(f: &File) -> Option<PathBuf> {
    let mut buf = vec![0u16; 1024];
    loop {
        let n = unsafe { GetFinalPathNameByHandleW(HANDLE(f.as_raw_handle()), &mut buf, FILE_NAME_NORMALIZED) } as usize;
        if n == 0 {
            return None;
        }
        if n < buf.len() {
            return Some(PathBuf::from(String::from_utf16_lossy(&buf[..n])));
        }
        buf.resize(n + 1, 0);
    }
}

/// The folder the user picked, opened right after the dialog (a link they picked, such as a
/// OneDrive folder, is followed: it is their choice) and held, so it stays the folder copied
/// into; with its real path. Refused inside qlite's own low-integrity folder, which any
/// sandboxed process may change under the copy, and in any folder labelled Low.
fn hold_destination(picked: &Path) -> Result<Held, String> {
    let dir = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
        .open(picked)
        .map_err(|e| format!("Couldn't open {}: {e}", picked.display()))?;
    let path = final_path(&dir).ok_or_else(|| format!("Couldn't open {}", picked.display()))?;
    let low = super::low_dir().and_then(|d| std::fs::canonicalize(d).ok());
    if low.is_some_and(|low| path.starts_with(low)) {
        return Err("qlite's own temporary folder can't take copies: pick another folder".to_string());
    }
    // Folders made in a Low folder are Low too, so a sandboxed process could swap one for a
    // link while files are copied into it by name.
    if super::sandbox::labelled_low_or_below(HANDLE(dir.as_raw_handle())) {
        return Err(format!("{} is open to sandboxed programs, so it can't take copies: pick another folder", picked.display()));
    }
    Ok(Held { _dir: dir, path })
}

/// Asks for a folder (over `owner`) and copies the staging folder's contents there, each
/// file with `mark`.
fn run(owner: HWND, items: usize, staging: &Held, mark: Option<&str>) -> CopyOutcome {
    let title = if items == 1 { "Copy the selected item to".to_string() } else { format!("Copy the {items} selected items to") };
    let Some(picked) = pick_folder(owner, &title) else { return CopyOutcome::Cancelled };
    let dest = match hold_destination(&picked) {
        Ok(d) => d,
        Err(e) => return CopyOutcome::Failed(e),
    };
    match copy_out::copy_into(&staging.path, &dest.path, mark, open_plain, volume_of(&dest)) {
        // Named as the user picked it, not by its \\?\ path.
        Ok(c) => CopyOutcome::Done(c.message(&picked)),
        Err(e) => CopyOutcome::Failed(e),
    }
}

/// What the volume under the held destination folder can do: whether it holds named streams
/// (the mark), and how much space is free for this user. Either that can't be read is left
/// as "no" and "unknown", so the copy goes on as it would without the check.
fn volume_of(dest: &Held) -> copy_out::Volume {
    const FILE_NAMED_STREAMS: u32 = 0x0004_0000;
    let mut flags = 0u32;
    let streams = unsafe { GetVolumeInformationByHandleW(HANDLE(dest._dir.as_raw_handle()), None, None, None, Some(&mut flags), None) }.is_ok()
        && flags & FILE_NAMED_STREAMS != 0;
    let mut free = 0u64;
    let path = HSTRING::from(dest.path.as_os_str());
    let free = unsafe { GetDiskFreeSpaceExW(PCWSTR(path.as_ptr()), Some(&mut free), None, None) }.is_ok().then_some(free);
    copy_out::Volume { streams, free }
}

fn pick_folder(owner: HWND, title: &str) -> Option<PathBuf> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let title = HSTRING::from(title);
        let _ = dialog.SetTitle(PCWSTR(title.as_ptr()));
        let _ = dialog.SetOkButtonLabel(windows::core::w!("Copy here"));
        if let Ok(options) = dialog.GetOptions() {
            let _ = dialog.SetOptions(options | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST);
        }
        dialog.Show(owner).ok()?;
        let item = dialog.GetResult().ok()?;
        let name = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = name.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(name.0 as *const _));
        path
    }
}

/// Checks on a real Windows file system (`cargo test --bin qlite` on Windows). Kept under
/// `tests/` because they make and remove scratch folders, which app code never does.
#[cfg(test)]
#[path = "../../tests/win/copy_out_checks.rs"]
mod tests;
