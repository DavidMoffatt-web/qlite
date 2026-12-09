//! Reading the selection through an app's copy-path keys ([`qlite::file_managers::Read::CopyPathKeys`]:
//! File Pilot and One Commander, opt-in under `[apps]`). Neither offers other programs a way to
//! ask what is selected, so on Space the Helper does what QuickLook does for File Pilot. It
//! sets the user's clipboard aside, presses the app's copy-path keys (Ctrl+Shift+C in both),
//! reads the path the app puts on the clipboard, and puts the user's clipboard back. Only
//! Space reads it, never the arrows or clicks, so the clipboard is borrowed once per preview.
//! Everything 1.4 is read the same way, through its own "copy full name" command
//! ([`selection_by`]).

use std::time::{Duration, Instant};

use qlite::{file_managers::parse_copied, helper::Selection};
use windows::{
    core::w,
    Win32::{
        Foundation::{HANDLE, HGLOBAL, HWND},
        System::{
            DataExchange::*,
            Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE},
            Ole::CF_UNICODETEXT,
        },
        UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
};

/// Marks the key presses sent here, so the Helper's own hook passes them by ('QLFP').
pub const INJECTED: usize = 0x514C_4650;

/// Whether the window's thread shows a text caret: File Pilot is drawn by hand and One
/// Commander is WPF, so neither has standard edit windows, and a caret is the one sign that
/// the user is typing (a name, a path, a search) rather than browsing.
pub fn caret_showing(hwnd: HWND) -> bool {
    unsafe {
        let tid = GetWindowThreadProcessId(hwnd, None);
        let mut gti = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        if GetGUIThreadInfo(tid, &mut gti).is_err() {
            return false;
        }
        !gti.hwndCaret.0.is_null() || gti.flags.0 & GUI_CARETBLINKING.0 != 0
    }
}

/// Clipboard formats whose data is not a block of memory (bitmaps, metafiles, palettes,
/// owner-drawn and private GDI formats): Windows makes the bitmap ones again from CF_DIB.
fn memory_format(format: u32) -> bool {
    !matches!(format, 2 | 3 | 9 | 14 | 0x80 | 0x82 | 0x83 | 0x8E | 0x300..=0x3FF)
}

/// What was on the clipboard, format by format.
struct Saved(Vec<(u32, Vec<u8>)>);

/// Opens the clipboard for `owner`, trying for a short while: another program may hold it.
unsafe fn open(owner: HWND) -> bool {
    let start = Instant::now();
    loop {
        if OpenClipboard(owner).is_ok() {
            return true;
        }
        if start.elapsed() > Duration::from_millis(200) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

unsafe fn save() -> Saved {
    let mut saved = Vec::new();
    let mut format = EnumClipboardFormats(0);
    while format != 0 {
        if memory_format(format) {
            if let Ok(h) = GetClipboardData(format) {
                let g = HGLOBAL(h.0);
                let p = GlobalLock(g) as *const u8;
                if !p.is_null() {
                    saved.push((format, std::slice::from_raw_parts(p, GlobalSize(g)).to_vec()));
                    let _ = GlobalUnlock(g);
                }
            }
        }
        format = EnumClipboardFormats(format);
    }
    Saved(saved)
}

unsafe fn put(format: u32, bytes: &[u8]) {
    let Ok(g) = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1)) else { return };
    let p = GlobalLock(g) as *mut u8;
    if p.is_null() {
        return;
    }
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
    let _ = GlobalUnlock(g);
    // On success the clipboard owns the memory.
    let _ = SetClipboardData(format, HANDLE(g.0));
}

/// Puts the saved clipboard back, kept out of clipboard history and clipboard managers: to
/// the user it is the clipboard they had.
unsafe fn restore(saved: &Saved) {
    let _ = EmptyClipboard();
    for (format, bytes) in &saved.0 {
        put(*format, bytes);
    }
    if !saved.0.is_empty() {
        let no = 0u32.to_ne_bytes();
        put(RegisterClipboardFormatW(w!("CanIncludeInClipboardHistory")), &no);
        put(RegisterClipboardFormatW(w!("CanUploadToCloudClipboard")), &no);
        put(RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing")), &no);
    }
}

unsafe fn text() -> Option<String> {
    let h = GetClipboardData(CF_UNICODETEXT.0 as u32).ok()?;
    let g = HGLOBAL(h.0);
    let p = GlobalLock(g) as *const u16;
    if p.is_null() {
        return None;
    }
    let len = GlobalSize(g) / 2;
    let wide = std::slice::from_raw_parts(p, len);
    let end = wide.iter().position(|&c| c == 0).unwrap_or(len);
    let s = String::from_utf16_lossy(&wide[..end]);
    let _ = GlobalUnlock(g);
    Some(s)
}

/// Presses and lets go of Ctrl+Shift+C in the foreground app, marked as qlite's.
unsafe fn press_copy_path() {
    let key = |vk: VIRTUAL_KEY, up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) },
                time: 0,
                dwExtraInfo: INJECTED,
            },
        },
    };
    let inputs = [
        key(VK_CONTROL, false),
        key(VK_SHIFT, false),
        key(VK_C, false),
        key(VK_C, true),
        key(VK_SHIFT, true),
        key(VK_CONTROL, true),
    ];
    SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
}

/// The file selected in the app. `owner` is a window on a thread that runs a message
/// loop: the clipboard's owner gets messages when someone else empties it.
pub fn selection(owner: HWND) -> Selection {
    selection_by(owner, || unsafe { press_copy_path() })
}

/// The file selected in the app, with `copy` making the app put its path on the clipboard.
pub fn selection_by(owner: HWND, copy: impl FnOnce()) -> Selection {
    unsafe {
        if !open(owner) {
            return Selection::Unknown;
        }
        let saved = save();
        let _ = EmptyClipboard();
        let _ = CloseClipboard();
        let before = GetClipboardSequenceNumber();

        copy();
        let start = Instant::now();
        while GetClipboardSequenceNumber() == before && start.elapsed() < Duration::from_millis(400) {
            std::thread::sleep(Duration::from_millis(5));
        }
        let copied = GetClipboardSequenceNumber() != before;

        if !open(owner) {
            // Couldn't get it back: the user's clipboard stays as File Pilot left it.
            return Selection::Unknown;
        }
        let got = if copied { text() } else { None };
        restore(&saved);
        let _ = CloseClipboard();
        drop(saved);

        match got {
            None => Selection::Unknown,
            Some(t) => parse_copied(&t),
        }
    }
}
