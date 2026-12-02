//! File managers read through their copy-path keys (opt-in under `[apps]`): File Pilot
//! (`filepilot`) and One Commander (`onecommander`). Neither offers other programs a way to
//! ask what is selected, so on Space the Helper does what QuickLook does for File Pilot. It
//! sets the user's clipboard aside, presses the app's copy-path keys (Ctrl+Shift+C in both),
//! reads the path the app puts on the clipboard, and puts the user's clipboard back. Only
//! Space reads it, never the arrows or clicks, so the clipboard is borrowed once per preview.

use std::{
    path::PathBuf,
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
    time::{Duration, Instant},
};

use qlite::helper::Selection;
use windows::{
    core::{w, PWSTR},
    Win32::{
        Foundation::{CloseHandle, HANDLE, HGLOBAL, HWND},
        System::{
            DataExchange::*,
            Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE},
            Ole::CF_UNICODETEXT,
            Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION},
        },
        UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
};

/// Marks the key presses sent here, so the Helper's own hook passes them by ('QLFP').
pub const INJECTED: usize = 0x514C_4650;

/// Whether `[apps] filepilot` and `onecommander` are on (set once when the Helper starts).
static FILEPILOT: AtomicBool = AtomicBool::new(false);
static ONECOMMANDER: AtomicBool = AtomicBool::new(false);
/// The last process checked, and whether it was File Pilot: the hook asks on every key it
/// cares about, and the foreground app rarely changes between presses.
static LAST_PID: AtomicU32 = AtomicU32::new(0);
static LAST_WAS: AtomicBool = AtomicBool::new(false);

pub fn enable(filepilot: bool, onecommander: bool) {
    FILEPILOT.store(filepilot, Ordering::Relaxed);
    ONECOMMANDER.store(onecommander, Ordering::Relaxed);
}

/// Whether this top-level window belongs to an app read this way whose switch is on.
pub fn is_copy_path_app(hwnd: HWND) -> bool {
    let (fp, oc) = (FILEPILOT.load(Ordering::Relaxed), ONECOMMANDER.load(Ordering::Relaxed));
    if !fp && !oc {
        return false;
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid == 0 {
        return false;
    }
    if LAST_PID.load(Ordering::Relaxed) == pid {
        return LAST_WAS.load(Ordering::Relaxed);
    }
    let was = image_name(pid).is_some_and(|n| {
        let is = |name: &str| n.eq_ignore_ascii_case(name);
        (fp && (is("FPilot.exe") || is("FilePilot.exe"))) || (oc && is("OneCommander.exe"))
    });
    LAST_PID.store(pid, Ordering::Relaxed);
    LAST_WAS.store(was, Ordering::Relaxed);
    was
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
    unsafe {
        if !open(owner) {
            return Selection::Unknown;
        }
        let saved = save();
        let _ = EmptyClipboard();
        let _ = CloseClipboard();
        let before = GetClipboardSequenceNumber();

        press_copy_path();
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
            Some(t) => parse(&t),
        }
    }
}

/// The copied text: one path, maybe in quotes; one per line for several files.
fn parse(text: &str) -> Selection {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    match lines.as_slice() {
        [] => Selection::Nothing,
        [one] => {
            let path = PathBuf::from(one.trim_matches('"').trim());
            if path.is_absolute() {
                Selection::One(path)
            } else {
                Selection::Nothing
            }
        }
        _ => Selection::Many,
    }
}
