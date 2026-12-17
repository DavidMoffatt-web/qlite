//! "Open in its default app" (see `qlite::open_file`): the Viewer asks the Helper, which
//! opens the file only if it handed that Viewer that very file and Windows doesn't count its
//! type as dangerous.

use std::path::Path;

use qlite::open_file::{self, OpenRequest, OPEN_FILE};
use windows::{
    core::PCWSTR,
    Win32::{
        Foundation::HWND,
        System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED},
        UI::{
            Shell::{AssocIsDangerous, ShellExecuteW},
            WindowsAndMessaging::{AllowSetForegroundWindow, GetWindowThreadProcessId, SW_SHOWNORMAL},
        },
    },
};

/// Whether the title bar offers Open for `path`.
pub fn offered(path: &Path) -> bool {
    open_file::offered(path)
}

/// The Viewer: asks the Helper to open `path`, which this window shows. True if it was taken
/// (or, with no Helper and no sandbox, opened here).
pub fn ask(hwnd: HWND, path: &Path) -> bool {
    if !offered(path) {
        return false;
    }
    if let Some(helper) = super::instance::helper_window() {
        unsafe {
            // The app that opens may come to the front: the click that asked was the user's.
            let mut pid = 0;
            GetWindowThreadProcessId(helper, Some(&mut pid));
            let _ = AllowSetForegroundWindow(pid);
        }
        let data = open_file::request(hwnd.0 as isize, path);
        if super::instance::send(helper, OPEN_FILE, Some(Path::new(&data))) {
            return true;
        }
    }
    // No Helper took it: a Viewer with the user's full rights may open it itself.
    if super::sandbox::active() || super::container::active() {
        return false;
    }
    let path = path.to_path_buf();
    spawn_open(path)
}

/// The Helper got [`OPEN_FILE`] (spelling checked): opens the file if `req.hwnd` is a Preview
/// of ours that it handed `req.path`. On the keyboard hook's thread: quick checks only; the
/// opening runs on a thread of its own.
pub fn requested(req: OpenRequest) -> bool {
    let Some(pid) = super::copy_out::our_preview(HWND(req.hwnd as *mut _)) else { return false };
    if !super::copy_out::shows(pid, &req.path) {
        return false;
    }
    spawn_open(req.path)
}

/// Opens `path` with its type's default app, on a thread of its own (starting an app can be
/// slow), unless Windows counts the type as dangerous.
fn spawn_open(path: std::path::PathBuf) -> bool {
    // ShellExecute needs more than the usual small stack.
    std::thread::Builder::new()
        .name("open-file".into())
        .stack_size(256 << 10)
        .spawn(move || unsafe {
            let ext: Vec<u16> = match path.extension() {
                Some(e) => format!(".{}", e.to_string_lossy()).encode_utf16().chain(Some(0)).collect(),
                None => Vec::new(),
            };
            if !ext.is_empty() && AssocIsDangerous(PCWSTR(ext.as_ptr())).as_bool() {
                return;
            }
            let file: Vec<u16> = path.as_os_str().to_string_lossy().encode_utf16().chain(Some(0)).collect();
            let dir: Vec<u16> = path.parent().map(|p| p.as_os_str().to_string_lossy().into_owned()).unwrap_or_default().encode_utf16().chain(Some(0)).collect();
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            // The type's default verb (null), as a double-click in Explorer does.
            ShellExecuteW(None, PCWSTR::null(), PCWSTR(file.as_ptr()), PCWSTR::null(), PCWSTR(dir.as_ptr()), SW_SHOWNORMAL);
        })
        .is_ok()
}
