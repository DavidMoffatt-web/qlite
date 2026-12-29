//! Single instance per user session (session-local named mutexes) and the Viewer hand-over:
//! a WM_COPYDATA message carrying a path to the Preview window, and the ready event.
//! The protocol is `qlite::handover`; this is only the Win32 plumbing.

use std::{
    ffi::OsString,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};

use qlite::preview_request::PreviewRequest;
use qlite::handover::{HELPER_WINDOW_CLASS, PINNED_PROP, PREVIEW_REQUEST, REQUEST_WINDOW_CLASS, VIEWER_READY_EVENT, VIEWER_WINDOW_CLASS};
use windows::{
    core::{PCWSTR, PWSTR},
    Win32::{
        Foundation::{GetLastError, ERROR_ALREADY_EXISTS, ERROR_TIMEOUT, HANDLE, HWND, LPARAM, WPARAM},
        System::{
            DataExchange::COPYDATASTRUCT,
            Threading::{
                CreateEventW, CreateMutexW, OpenEventW, OpenMutexW, OpenProcess, QueryFullProcessImageNameW, SetEvent, EVENT_MODIFY_STATE,
                PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION, SYNCHRONIZATION_SYNCHRONIZE,
            },
        },
        UI::WindowsAndMessaging::{
            FindWindowExW, GetPropW, GetWindowThreadProcessId, RemovePropW, SendMessageTimeoutW, SetPropW, HWND_MESSAGE,
            SMTO_ABORTIFHUNG, WM_CLOSE, WM_COPYDATA,
        },
    },
};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// Creates (or opens) the named mutex. The handle is kept for the life of the process and
/// released by Windows at exit. Returns whether another process already held the name.
pub fn claim(name: &str) -> (Option<HANDLE>, bool) {
    let name = wide(name);
    unsafe {
        let handle = CreateMutexW(None, false, PCWSTR(name.as_ptr())).ok();
        let existed = GetLastError() == ERROR_ALREADY_EXISTS;
        (handle, existed)
    }
}

/// The Helper's end of [`VIEWER_READY_EVENT`] (auto-reset): signalled once per Viewer
/// window. None if it can't be made, and the Helper then gives up on a starting Viewer after
/// its timeout instead.
pub fn ready_event() -> Option<HANDLE> {
    let name = wide(VIEWER_READY_EVENT);
    let event = unsafe { CreateEventW(None, false, false, PCWSTR(name.as_ptr())).ok() }?;
    // Viewers started at low integrity open it to signal it.
    super::sandbox::label_low_object(event);
    Some(event)
}

/// The ready event, opened early by [`hold_ready`].
static READY: std::sync::OnceLock<isize> = std::sync::OnceLock::new();

/// Opens the ready event now, for [`signal_ready`] to use later: a Viewer about to sandbox
/// itself can't open the Helper's event afterwards, but a handle it already holds still works.
pub fn hold_ready() {
    // A Viewer in an AppContainer can't open it by name: the Helper passed a handle.
    if let Some(h) = super::container::ready_handle() {
        let _ = READY.set(h.0 as isize);
        return;
    }
    let name = wide(VIEWER_READY_EVENT);
    if let Ok(h) = unsafe { OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(name.as_ptr())) } {
        let _ = READY.set(h.0 as isize);
    }
}

/// The Viewer's end: says its window exists. With no Helper running there is no event, and
/// nothing to do.
pub fn signal_ready() {
    if let Some(&h) = READY.get() {
        unsafe {
            let _ = SetEvent(HANDLE(h as _));
        }
        return;
    }
    let name = wide(VIEWER_READY_EVENT);
    unsafe {
        if let Ok(h) = OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(name.as_ptr())) {
            let _ = SetEvent(h);
            let _ = windows::Win32::Foundation::CloseHandle(h);
        }
    }
}

/// Whether some process in this session holds the named mutex (a Viewer starting up counts).
pub fn held(name: &str) -> bool {
    let name = wide(name);
    unsafe {
        match OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, PCWSTR(name.as_ptr())) {
            Ok(h) => {
                let _ = windows::Win32::Foundation::CloseHandle(h);
                true
            }
            Err(_) => false,
        }
    }
}

/// Releases a mutex taken with [`claim`] (a Viewer whose window was pinned).
pub fn release(handle: HANDLE) {
    unsafe {
        let _ = windows::Win32::Foundation::CloseHandle(handle);
    }
}

/// Every Preview window in this session, live and pinned, front to back. Window lookup is
/// per desktop, so other users' Previews on a Shared host are never found.
pub fn preview_windows() -> Vec<HWND> {
    let class = wide(VIEWER_WINDOW_CLASS);
    let mut found = Vec::new();
    let mut after = HWND::default();
    unsafe {
        while let Ok(h) = FindWindowExW(None, after, PCWSTR(class.as_ptr()), PCWSTR::null()) {
            if h.0.is_null() {
                break;
            }
            found.push(h);
            after = h;
        }
    }
    found
}

/// The live Preview window in this session, if any: the one Preview window not pinned.
pub fn viewer_window() -> Option<HWND> {
    preview_windows().into_iter().find(|&h| !is_pinned(h))
}

/// The pinned Preview windows in this session.
pub fn pinned_windows() -> Vec<HWND> {
    preview_windows().into_iter().filter(|&h| is_pinned(h)).collect()
}

/// [`viewer_window`], but only a window of a process running this same qlite.exe: the one
/// files are handed to. Any program may register a window of the Preview's class, and it
/// would otherwise be sent every file the user selects.
pub fn our_viewer_window() -> Option<HWND> {
    preview_windows().into_iter().find(|&h| !is_pinned(h) && runs_our_exe(h))
}

/// [`pinned_windows`] of processes running this same qlite.exe.
pub fn our_pinned_windows() -> Vec<HWND> {
    pinned_windows().into_iter().filter(|&h| runs_our_exe(h)).collect()
}

/// Whether the process that owns `hwnd` runs this same qlite.exe.
fn runs_our_exe(hwnd: HWND) -> bool {
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return false };
        let same = same_exe(process);
        let _ = windows::Win32::Foundation::CloseHandle(process);
        same
    }
}

/// Whether `process` (opened with at least query-limited rights) runs this same qlite.exe.
pub fn same_exe(process: HANDLE) -> bool {
    static OURS: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let ours = OURS.get_or_init(|| std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default());
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    if unsafe { QueryFullProcessImageNameW(process, PROCESS_NAME_FORMAT(0), PWSTR(buf.as_mut_ptr()), &mut len) }.is_err() {
        return false;
    }
    let theirs = String::from_utf16_lossy(&buf[..len as usize]);
    !ours.is_empty() && theirs.eq_ignore_ascii_case(ours)
}

pub fn is_pinned(hwnd: HWND) -> bool {
    let prop = wide(PINNED_PROP);
    unsafe { !GetPropW(hwnd, PCWSTR(prop.as_ptr())).0.is_null() }
}

/// Marks this window pinned (or not), for [`viewer_window`] and [`pinned_windows`].
pub fn set_pinned(hwnd: HWND, pinned: bool) {
    let prop = wide(PINNED_PROP);
    unsafe {
        if pinned {
            let _ = SetPropW(hwnd, PCWSTR(prop.as_ptr()), HANDLE(std::ptr::dangling_mut()));
        } else {
            let _ = RemovePropW(hwnd, PCWSTR(prop.as_ptr()));
        }
    }
}

/// The Helper's message-only window, where Viewers report pin changes.
pub fn helper_window() -> Option<HWND> {
    let class = wide(HELPER_WINDOW_CLASS);
    unsafe {
        FindWindowExW(HWND_MESSAGE, None, PCWSTR(class.as_ptr()), PCWSTR::null()).ok().filter(|h| !h.0.is_null())
    }
}

/// How a window answered a message sent with [`send_answer`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Yes,
    /// It answered no (a window pinned a moment ago takes no file), or is gone.
    No,
    /// It is not answering messages: hung, or busy for longer than the wait.
    Silent,
}

/// Sends a tagged WM_COPYDATA (see `qlite::handover`), with a path or nothing. True if the
/// window answered nonzero.
pub fn send(hwnd: HWND, tag: usize, path: Option<&Path>) -> bool {
    send_answer(hwnd, tag, path) == Answer::Yes
}

/// [`send`], telling a window that said no from one that said nothing.
pub fn send_answer(hwnd: HWND, tag: usize, path: Option<&Path>) -> Answer {
    match send_value(hwnd, tag, path) {
        Ok(0) => Answer::No,
        Ok(_) => Answer::Yes,
        Err(answer) => answer,
    }
}

/// [`send`], with the window's whole answer; Err (No or Silent) if it gave none.
#[expect(clippy::disallowed_methods, reason = "a message that runs meanwhile finds a UiCell empty")]
pub fn send_value(hwnd: HWND, tag: usize, path: Option<&Path>) -> Result<usize, Answer> {
    let data: Vec<u16> = path.map(|p| p.as_os_str().encode_wide().collect()).unwrap_or_default();
    let cds = COPYDATASTRUCT {
        dwData: tag,
        cbData: (data.len() * 2) as u32,
        lpData: if data.is_empty() { std::ptr::null_mut() } else { data.as_ptr() as *mut _ },
    };
    let mut result = 0usize;
    unsafe {
        let ok = SendMessageTimeoutW(
            hwnd,
            WM_COPYDATA,
            WPARAM(0),
            LPARAM(&cds as *const COPYDATASTRUCT as isize),
            SMTO_ABORTIFHUNG,
            3000,
            Some(&mut result),
        );
        if ok.0 != 0 {
            Ok(result)
        } else if GetLastError() == ERROR_TIMEOUT {
            // Also what a window already marked as hung gives, without waiting.
            Err(Answer::Silent)
        } else {
            Err(Answer::No)
        }
    }
}

/// The tag and path (if any) of a WM_COPYDATA sent by [`send`].
///
/// # Safety
/// `lparam` must be the LPARAM of a WM_COPYDATA message being handled.
pub unsafe fn received(lparam: LPARAM) -> Option<(usize, Option<PathBuf>)> {
    let cds = (lparam.0 as *const COPYDATASTRUCT).as_ref()?;
    if cds.lpData.is_null() || cds.cbData == 0 {
        return Some((cds.dwData, None));
    }
    let units = std::slice::from_raw_parts(cds.lpData as *const u16, cds.cbData as usize / 2);
    Some((cds.dwData, Some(PathBuf::from(OsString::from_wide(units)))))
}

/// Closes the Preview window and returns once it is gone (or after 2 s if it is busy, or at
/// once if it has stopped answering).
///
/// Sent, not posted: a window handles messages sent to it before ones posted to it, so a
/// posted close could lose to the next file handed over (Space right after a click on empty
/// space closed the Preview): the window took the file, then closed with it. Once this
/// returns the window is gone, and the next file goes to a fresh Viewer.
#[expect(clippy::disallowed_methods, reason = "a message that runs meanwhile finds a UiCell empty")]
pub fn close(hwnd: HWND) {
    unsafe {
        let mut result = 0usize;
        let _ = SendMessageTimeoutW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG, 2000, Some(&mut result));
    }
}

/// Asks the Helper of this same qlite.exe for `request`. False if none runs or it didn't take
/// it (a path spelled a way it refuses, say): then the caller goes to the Preview itself.
pub fn ask_helper(request: &PreviewRequest) -> bool {
    let class = wide(REQUEST_WINDOW_CLASS);
    let found = unsafe { FindWindowExW(HWND_MESSAGE, None, PCWSTR(class.as_ptr()), PCWSTR::null()) };
    let Some(helper) = found.ok().filter(|h| !h.0.is_null() && runs_our_exe(*h)) else { return false };
    let mut request = request.clone();
    if let PreviewRequest::File { path, .. } = &mut request {
        // The Helper has another current folder.
        if let Ok(full) = std::path::absolute(&*path) {
            *path = full;
        }
    }
    let Some(data) = request.encode() else { return false };
    match send_answer(helper, PREVIEW_REQUEST, Some(Path::new(&data))) {
        Answer::Yes => true,
        Answer::No => false,
        // It may still take it: asking elsewhere too could show the file twice.
        Answer::Silent => true,
    }
}

/// `--switch <path>` and `--close` with no Helper to ask: tell the live Preview, if one is
/// open in this session, and never open one. Pinned windows are left alone.
pub fn remote(remote: &qlite::cli::Remote) {
    use qlite::cli::Remote;
    let Some(hwnd) = our_viewer_window() else { return };
    match remote {
        Remote::Switch(path, host) => {
            let _ = super::container::deliver(hwnd, qlite::handover::How::Switch, path, host.as_deref());
        }
        Remote::Close => close(hwnd),
        Remote::Nothing => {}
    }
}
