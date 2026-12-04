//! The Win32 side of [`qlite::file_managers`]: which file manager the window in front is,
//! where its focus is, and the selection read the ways that need no shell (Everything's
//! hidden window, the copy-path keys). The shell and dialog reads live in `helper.rs`.

use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};

use qlite::file_managers::{by_class, by_exe, window_text_path, ExeCache, FileManager, Switches};
use qlite::helper::{Focus, Selection};
use windows::{
    core::{PCWSTR, PWSTR},
    Win32::{
        Foundation::{CloseHandle, HWND},
        System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION},
        UI::WindowsAndMessaging::{FindWindowExW, GetClassNameW, GetWindowTextW, GetWindowThreadProcessId},
    },
};

use super::copy_path;

/// The `[apps]` switches ([`Switches::bits`]), set when the Helper starts and whenever the
/// settings change.
static SWITCHES: AtomicU8 = AtomicU8::new(0);
/// The last process looked up by exe name ([`ExeCache::bits`]): the hook asks on every key
/// it cares about, and the foreground app rarely changes between presses.
static EXE_CACHE: AtomicU64 = AtomicU64::new(0);

/// A hidden child window Everything keeps while its result list has the keyboard focus. Its
/// text is the focused result's full path.
const EVERYTHING_RESULTS: &str = "EVERYTHING_RESULT_LIST_FOCUS";

pub fn enable(on: Switches) {
    SWITCHES.store(on.bits(), Ordering::Relaxed);
}

fn switches() -> Switches {
    Switches::from_bits(SWITCHES.load(Ordering::Relaxed))
}

pub fn class_of(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    let n = unsafe { GetClassNameW(hwnd, &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..n])
}

/// The file manager this top-level window belongs to, if it's one that is on.
pub fn manager(fg: HWND, fg_class: &str) -> Option<FileManager> {
    let on = switches();
    if on.any_copy_path() {
        if let Some(m) = by_process(fg, on) {
            return Some(m);
        }
    }
    by_class(fg_class, on)
}

fn by_process(hwnd: HWND, on: Switches) -> Option<FileManager> {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid == 0 {
        return None;
    }
    if let Some(found) = ExeCache::from_bits(EXE_CACHE.load(Ordering::Relaxed)).recall(pid, on) {
        return found;
    }
    let found = image_name(pid).and_then(|n| by_exe(&n, on));
    EXE_CACHE.store(ExeCache::remember(pid, on, found).bits(), Ordering::Relaxed);
    found
}

fn image_name(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(h);
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        ok.then(|| path.rsplit('\\').next().unwrap_or_default().to_string())
    }
}

/// Where the focus is, for this top-level window and focused window, and their classes for
/// the debug log.
pub fn focus(fg: HWND, focused: HWND) -> (Focus, String, String) {
    let (fg_class, focus_class) = (class_of(fg), class_of(focused));
    let manager = manager(fg, &fg_class);
    let focus = Focus::inside(manager, &focus_class, || match manager {
        Some(FileManager::Everything) => everything_results(fg).is_some(),
        _ => copy_path::caret_showing(fg),
    });
    (focus, fg_class, focus_class)
}

/// Everything's hidden "result list has the focus" window, a child of its search window.
fn everything_results(everything: HWND) -> Option<HWND> {
    let class: Vec<u16> = EVERYTHING_RESULTS.encode_utf16().chain(Some(0)).collect();
    unsafe { FindWindowExW(everything, None, PCWSTR(class.as_ptr()), PCWSTR::null()) }.ok().filter(|h| !h.0.is_null())
}

/// The selection in a window whose hidden child holds the focused item's path (Everything).
/// No clipboard, no COM.
pub fn window_text_selection(fg: HWND) -> Selection {
    let Some(results) = everything_results(fg) else {
        return Selection::Unknown;
    };
    let mut buf = vec![0u16; 32_768];
    let n = unsafe { GetWindowTextW(results, &mut buf) }.max(0) as usize;
    window_text_path(&String::from_utf16_lossy(&buf[..n]))
}
