//! "Copy to..." on Windows (see `qlite::copy_out`). The Viewer asks the Helper
//! ([`COPY_OUT`]), which shows the folder dialog over the Preview and copies the unpacked
//! files out of the Viewer's staging folder: a sandboxed Viewer can write nowhere else. An
//! unsandboxed Viewer with no Helper does both itself.
//!
//! The copies carry the archive's Mark-of-the-Web. Which archive that is comes from what
//! this process itself handed (or, in the Viewer, opened): [`note_shown`] keeps the last two
//! files per Viewer process, while that process lives. A Preview's message only names its
//! window, and is never believed about which file it shows.

use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};

use qlite::{
    copy_out,
    handover::{self, CopyOutcome, COPY_DONE, COPY_OUT},
};
use windows::{
    core::{HSTRING, PCWSTR},
    Win32::{
        Foundation::{CloseHandle, HANDLE, HWND, WAIT_OBJECT_0},
        System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE},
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
    /// The file it shows now, and the one before, in case it moved on just as "Copy to..."
    /// was asked.
    now: PathBuf,
    before: Option<PathBuf>,
}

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
    shown.push(Shown { pid, process, now: path.to_path_buf(), before: None });
}

/// The files the Viewer process `pid` was handed (empty when unknown).
fn shown_by(pid: u32) -> Vec<PathBuf> {
    let shown = SHOWN.lock().unwrap_or_else(|p| p.into_inner());
    shown.iter().find(|s| s.pid == pid && s.alive()).map(|s| [Some(s.now.clone()), s.before.clone()].into_iter().flatten().collect()).unwrap_or_default()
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
    let staging = staging.to_path_buf();
    let owner = hwnd.0 as isize;
    let files = shown_by(std::process::id());
    let _ = std::thread::Builder::new()
        .name("copy-out".into())
        .spawn(move || done(run(HWND(owner as *mut _), items, &staging, mark_of(&files).as_deref())));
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

/// The Helper got [`COPY_OUT`]: checks it, then asks for a folder and copies on a thread of
/// its own (never on the keyboard hook's). False if refused.
pub fn requested(data: &str) -> bool {
    let Some(req) = handover::parse_copy_out(data) else { return false };
    let hwnd = HWND(req.hwnd as *mut _);
    if !is_preview_window(hwnd) {
        return false;
    }
    let roots: Vec<PathBuf> = qlite::settings::log_dir().map(|d| d.join("tmp")).into_iter().chain([std::env::temp_dir()]).collect();
    if !copy_out::is_staging(&req.staging, &roots) {
        return false;
    }
    // The files this Helper handed the process behind that window: a Viewer it never handed
    // anything gets copies marked as from the Internet.
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    let files = shown_by(pid);
    let owner = req.hwnd;
    std::thread::Builder::new()
        .name("copy-out".into())
        .spawn(move || {
            let hwnd = HWND(owner as *mut _);
            let outcome = run(hwnd, req.items, &req.staging, mark_of(&files).as_deref());
            let data = handover::copy_done(&req.staging, &outcome);
            super::instance::send(hwnd, COPY_DONE, Some(Path::new(&data)));
        })
        .is_ok()
}

/// A Preview window (the live one or a pinned one) of this session.
fn is_preview_window(hwnd: HWND) -> bool {
    let mut name = [0u16; 64];
    unsafe {
        if !IsWindow(hwnd).as_bool() {
            return false;
        }
        let n = GetClassNameW(hwnd, &mut name) as usize;
        String::from_utf16_lossy(&name[..n]) == handover::VIEWER_WINDOW_CLASS
    }
}

/// Asks for a folder (over `owner`) and copies the staging folder's contents there, each
/// file with `mark`.
fn run(owner: HWND, items: usize, staging: &Path, mark: Option<&str>) -> CopyOutcome {
    let title = if items == 1 { "Copy the selected item to".to_string() } else { format!("Copy the {items} selected items to") };
    let Some(dest) = pick_folder(owner, &title) else { return CopyOutcome::Cancelled };
    match copy_out::copy_into(staging, &dest, mark) {
        Ok(c) => CopyOutcome::Done(c.message(&dest)),
        Err(e) => CopyOutcome::Failed(e),
    }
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
