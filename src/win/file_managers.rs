//! The Win32 side of [`qlite::file_managers`]: which file manager the window in front is,
//! where its focus is, and the selection read the ways that need no shell (Everything's
//! hidden window, the copy-path keys). The shell and dialog reads live in `helper.rs`.

use std::sync::atomic::{AtomicU16, AtomicU64, Ordering};

use qlite::file_managers::{by_class, by_exe, window_text_path, ExeCache, FileManager, Switches, XAML_ITEMS_VIEW};
use qlite::helper::{Focus, Selection};
use windows::{
    core::{PCWSTR, PWSTR},
    Win32::{
        Foundation::{CloseHandle, HWND, LPARAM, WPARAM},
        System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION},
        UI::WindowsAndMessaging::{
            FindWindowExW, GetClassNameW, GetParent, GetWindowTextW, GetWindowThreadProcessId, SendMessageTimeoutW, SMTO_ABORTIFHUNG,
            WM_COMMAND,
        },
    },
};

use super::copy_path;

/// The `[apps]` switches ([`Switches::bits`]), set when the Helper starts and whenever the
/// settings change.
static SWITCHES: AtomicU16 = AtomicU16::new(0);
/// The last process looked up by exe name ([`ExeCache::bits`]): the hook asks on every key
/// it cares about, and the foreground app rarely changes between presses.
static EXE_CACHE: AtomicU64 = AtomicU64::new(0);

/// A hidden child window Everything keeps while its result list has the keyboard focus. Its
/// text is the focused result's full path.
const EVERYTHING_RESULTS: &str = "EVERYTHING_RESULT_LIST_FOCUS";

/// Everything's "Copy Full Name to Clipboard" command (File menu), the way QuickLook reads
/// Everything 1.4, which has no hidden result-list window.
const EVERYTHING_COPY_FULL_NAME: usize = 41007;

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
    // A dialog owned by a Preview is qlite's own "Copy to..." folder dialog: the Preview
    // stays on its archive, whatever is clicked or selected there.
    if fg_class == "#32770" && owned_by_preview(fg) {
        return None;
    }
    let on = switches();
    if on.any_copy_path() {
        if let Some(m) = by_process(fg, on) {
            return Some(m);
        }
    }
    by_class(fg_class, on)
}

/// Whether `dialog`'s owner window is a Preview (a window of the Viewer's class).
fn owned_by_preview(dialog: HWND) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GetWindow, GW_OWNER};
    unsafe { GetWindow(dialog, GW_OWNER) }.is_ok_and(|owner| !owner.0.is_null() && class_of(owner) == qlite::handover::VIEWER_WINDOW_CLASS)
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

/// Whether the process that owns `hwnd` runs elevated while this one doesn't. Windows then
/// keeps this process's keys, messages and window reads from it without a word (UIPI), so
/// qlite can't preview from it. A process that opens but whose token doesn't is taken as
/// elevated: that is what a higher integrity level looks like from here.
pub fn elevated_beyond_us(hwnd: HWND) -> bool {
    use windows::Win32::{
        Foundation::HANDLE,
        Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY},
        System::Threading::OpenProcessToken,
    };
    if super::trust::elevated() {
        return false;
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid == 0 {
        return false;
    }
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return false };
        let mut token = HANDLE::default();
        let opened = OpenProcessToken(process, TOKEN_QUERY, &mut token).is_ok();
        let _ = CloseHandle(process);
        if !opened {
            return true;
        }
        let mut info = TOKEN_ELEVATION::default();
        let mut len = 0u32;
        let got = GetTokenInformation(
            token,
            TokenElevation,
            Some(std::ptr::from_mut(&mut info).cast()),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        );
        let _ = CloseHandle(token);
        got.is_ok() && info.TokenIsElevated != 0
    }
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
    // Explorer's Home and Gallery draw their list with XAML: the focus sits in a XAML
    // island's input window inside the shell view.
    let items_class = if focus_class == XAML_INPUT_CLASS && below_shell_view(fg, focused) { XAML_ITEMS_VIEW } else { &focus_class };
    let focus = Focus::inside(manager, items_class, || match manager {
        Some(FileManager::Everything) => everything_results(fg).is_some(),
        _ => copy_path::caret_showing(fg),
    });
    (focus, fg_class, focus_class)
}

/// The window a XAML island takes keyboard input in.
const XAML_INPUT_CLASS: &str = "InputSiteWindowClass";
/// The shell's folder view, which holds the items list (classic or XAML).
const SHELL_VIEW_CLASS: &str = "SHELLDLL_DefView";

/// Is `focused` inside a shell folder view below the top-level window `fg`?
fn below_shell_view(fg: HWND, mut focused: HWND) -> bool {
    while !focused.0.is_null() && focused != fg {
        if class_of(focused) == SHELL_VIEW_CLASS {
            return true;
        }
        focused = unsafe { GetParent(focused) }.unwrap_or_default();
    }
    false
}

/// Everything's hidden "result list has the focus" window, a child of its search window.
fn everything_results(everything: HWND) -> Option<HWND> {
    let class: Vec<u16> = EVERYTHING_RESULTS.encode_utf16().chain(Some(0)).collect();
    unsafe { FindWindowExW(everything, None, PCWSTR(class.as_ptr()), PCWSTR::null()) }.ok().filter(|h| !h.0.is_null())
}

/// The selection in a window whose hidden child holds the focused item's path (Everything
/// 1.5): no clipboard, no COM. Everything 1.4 has no such window, so it is asked to copy
/// the selected path, and the clipboard is put back after (Space only: see
/// [`qlite::file_managers::FocusOn::ItemsSpaceOnly`]). `owner` is the clipboard owner for that.
#[expect(clippy::disallowed_methods, reason = "on the Helper's worker, which has no window")]
pub fn window_text_selection(fg: HWND, owner: Option<HWND>) -> Selection {
    let Some(results) = everything_results(fg) else {
        let Some(owner) = owner else { return Selection::Unknown };
        return copy_path::selection_by(owner, || unsafe {
            SendMessageTimeoutW(fg, WM_COMMAND, WPARAM(EVERYTHING_COPY_FULL_NAME), LPARAM(0), SMTO_ABORTIFHUNG, 300, None);
        });
    };
    let mut buf = vec![0u16; 32_768];
    let n = unsafe { GetWindowTextW(results, &mut buf) }.max(0) as usize;
    window_text_path(&String::from_utf16_lossy(&buf[..n]))
}
