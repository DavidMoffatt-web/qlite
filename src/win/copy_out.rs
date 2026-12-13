//! "Copy to..." on Windows (see `qlite::copy_out`). The Viewer asks the Helper
//! ([`COPY_OUT`]), which shows the folder dialog over the Preview and copies the unpacked
//! files out of the Viewer's staging folder: a sandboxed Viewer can write nowhere else. An
//! unsandboxed Viewer with no Helper does both itself.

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
        Foundation::HWND,
        System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED},
        UI::{
            Shell::{FileOpenDialog, IFileOpenDialog, FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, SIGDN_FILESYSPATH},
            WindowsAndMessaging::{AllowSetForegroundWindow, GetClassNameW, GetWindowThreadProcessId, IsWindow},
        },
    },
};

type Done = Box<dyn FnOnce(CopyOutcome) + Send>;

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
    let _ = std::thread::Builder::new().name("copy-out".into()).spawn(move || done(run(HWND(owner as *mut _), items, &staging)));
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
    let owner = req.hwnd;
    std::thread::Builder::new()
        .name("copy-out".into())
        .spawn(move || {
            let hwnd = HWND(owner as *mut _);
            let outcome = run(hwnd, req.items, &req.staging);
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

/// Asks for a folder (over `owner`) and copies the staging folder's contents there.
fn run(owner: HWND, items: usize, staging: &Path) -> CopyOutcome {
    let title = if items == 1 { "Copy the selected item to".to_string() } else { format!("Copy the {items} selected items to") };
    let Some(dest) = pick_folder(owner, &title) else { return CopyOutcome::Cancelled };
    match copy_out::copy_into(staging, &dest) {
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
