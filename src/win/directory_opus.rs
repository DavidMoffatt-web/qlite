//! Reading the selection in Directory Opus ([`qlite::file_managers::Read::OpusMessage`],
//! opt-in under `[apps]`). Opus answers questions sent to its main window as WM_COPYDATA,
//! which is how QuickLook asks it too: the question is `listsel` (as in `dopusrt.exe /info`),
//! and Opus sends the answer, XML in UTF-8, back to the asking window the same way. Neither the
//! clipboard nor another process is needed.

use std::{
    cell::Cell,
    time::{Duration, Instant},
};

use qlite::ui_cell::UiCell;
use qlite::{file_managers::parse_opus, helper::Selection};
use windows::{
    core::w,
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        System::{DataExchange::COPYDATASTRUCT, LibraryLoader::GetModuleHandleW},
        UI::WindowsAndMessaging::*,
    },
};

/// `COPYDATASTRUCT::dwData` of a question to Opus.
const OPUS_INFO: usize = 0x15;
/// How long Opus has to take the question, and then to answer it.
const WAIT: Duration = Duration::from_millis(500);
/// The longest answer read: more than this is thousands of selected files.
const MAX_ANSWER: usize = 4 << 20;

thread_local! {
    /// This thread's message-only window for answers, made at the first question.
    static WINDOW: Cell<Option<HWND>> = const { Cell::new(None) };
    static WAITING: Cell<bool> = const { Cell::new(false) };
    static ANSWER: UiCell<Vec<u8>> = const { UiCell::empty() };
}

/// What is selected in Opus's active window. Runs on the Helper's worker, never in the
/// keyboard hook.
pub fn selection() -> Selection {
    unsafe {
        let Some(own) = window() else { return Selection::Unknown };
        let Ok(opus) = FindWindowW(w!("DOpus.ParentWindow"), None) else { return Selection::Unknown };
        ANSWER.with(|a| a.borrow_mut().take());
        WAITING.set(true);
        let answer = ask(own, opus);
        WAITING.set(false);
        answer.map_or(Selection::Unknown, |a| parse_opus(String::from_utf8_lossy(&a).trim_end_matches('\0')))
    }
}

#[expect(clippy::disallowed_methods, reason = "the answer is sent back while this waits, so messages must run; ANSWER is a UiCell")]
unsafe fn ask(own: HWND, opus: HWND) -> Option<Vec<u8>> {
    let question: Vec<u16> = "listsel\0".encode_utf16().collect();
    let data = COPYDATASTRUCT { dwData: OPUS_INFO, cbData: (question.len() * 2) as u32, lpData: question.as_ptr() as *mut _ };
    let start = Instant::now();
    // Without SMTO_BLOCK, an answer sent before this returns is taken in here.
    let sent = SendMessageTimeoutW(
        opus,
        WM_COPYDATA,
        WPARAM(own.0 as usize),
        LPARAM(std::ptr::from_ref(&data) as isize),
        SMTO_ABORTIFHUNG,
        WAIT.as_millis() as u32,
        None,
    );
    if sent.0 == 0 && ANSWER.with(|a| a.borrow().is_none()) {
        return None;
    }
    loop {
        if let Some(answer) = ANSWER.with(|a| a.borrow_mut().take()) {
            return Some(answer);
        }
        let left = (WAIT * 2).saturating_sub(start.elapsed());
        if left.is_zero() {
            return None;
        }
        // Peeking hands over messages other threads sent; none are posted to this window.
        MsgWaitForMultipleObjects(None, false, left.as_millis() as u32 + 1, QS_SENDMESSAGE);
        let mut msg = MSG::default();
        let _ = PeekMessageW(&mut msg, own, 0, 0, PM_REMOVE);
    }
}

unsafe fn window() -> Option<HWND> {
    if let Some(hwnd) = WINDOW.get() {
        return Some(hwnd);
    }
    let hinst = GetModuleHandleW(None).ok()?;
    let class = w!("qlite_directory_opus");
    let wc = WNDCLASSW { lpfnWndProc: Some(window_proc), hInstance: hinst.into(), lpszClassName: class, ..Default::default() };
    RegisterClassW(&wc);
    let hwnd = CreateWindowExW(WINDOW_EX_STYLE(0), class, None, WINDOW_STYLE(0), 0, 0, 0, 0, HWND_MESSAGE, None, hinst, None).ok()?;
    WINDOW.set(Some(hwnd));
    Some(hwnd)
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg != WM_COPYDATA {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    // Taken only while a question is open, and only the first answer to it.
    if lparam.0 != 0 && WAITING.replace(false) {
        // SAFETY: Windows hands WM_COPYDATA over with a valid struct and `cbData` readable bytes.
        let data = &*(lparam.0 as *const COPYDATASTRUCT);
        let len = data.cbData as usize;
        let bytes = if data.lpData.is_null() || len > MAX_ANSWER { Vec::new() } else { std::slice::from_raw_parts(data.lpData.cast::<u8>(), len).to_vec() };
        ANSWER.with(|a| *a.borrow_mut() = Some(bytes));
    }
    LRESULT(1)
}

/// Checks against a stand-in for Opus's window (`cargo test --bin qlite` on Windows).
#[cfg(test)]
#[path = "../../tests/win/directory_opus_checks.rs"]
mod checks;
