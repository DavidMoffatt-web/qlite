//! Windows checks of `src/win/directory_opus.rs`, compiled into the binary's tests (see the
//! `#[path]` there): the question and the answer cross between two threads' windows, with a
//! stand-in for Opus that answers as `dopusrt.exe /info` output looks.

use super::*;
use std::{path::PathBuf, sync::mpsc};

const ANSWER_XML: &[u8] = b"<?xml version=\"1.0\" encoding=\"UTF-8\"?><results command=\"listsel\"><items><item path=\"C:\\a\\caf\xC3\xA9.txt\"/></items></results>\0";
/// Posted by the stand-in to itself: answer the window in WPARAM now.
const LATER: u32 = WM_APP + 1;

unsafe fn answer(to: HWND) {
    let data = COPYDATASTRUCT { dwData: OPUS_INFO, cbData: ANSWER_XML.len() as u32, lpData: ANSWER_XML.as_ptr() as *mut _ };
    SendMessageTimeoutW(to, WM_COPYDATA, WPARAM(0), LPARAM(std::ptr::from_ref(&data) as isize), SMTO_ABORTIFHUNG, 1000, None);
}

thread_local! {
    static ASKED: Cell<u32> = const { Cell::new(0) };
}

/// Answers the first question before returning, the second after, and never the third.
unsafe extern "system" fn opus_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let asker = HWND(wparam.0 as *mut _);
    match msg {
        WM_COPYDATA => {
            let data = &*(lparam.0 as *const COPYDATASTRUCT);
            let text = std::slice::from_raw_parts(data.lpData.cast::<u16>(), data.cbData as usize / 2);
            if data.dwData == 0x15 && String::from_utf16_lossy(text) == "listsel\0" {
                ASKED.set(ASKED.get() + 1);
                match ASKED.get() {
                    1 => answer(asker),
                    2 => {
                        let _ = PostMessageW(hwnd, LATER, wparam, LPARAM(0));
                    }
                    _ => {}
                }
            }
            LRESULT(1)
        }
        LATER => {
            std::thread::sleep(Duration::from_millis(50));
            answer(asker);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[test]
fn opus_is_asked_and_its_answer_read_at_once_later_or_never() {
    assert_eq!(selection(), Selection::Unknown, "Opus isn't running");
    let (ready, is_ready) = mpsc::channel();
    std::thread::spawn(move || unsafe {
        let hinst = GetModuleHandleW(None).unwrap();
        let class = w!("DOpus.ParentWindow");
        let wc = WNDCLASSW { lpfnWndProc: Some(opus_proc), hInstance: hinst.into(), lpszClassName: class, ..Default::default() };
        RegisterClassW(&wc);
        let _hwnd = CreateWindowExW(WINDOW_EX_STYLE(0), class, w!("Directory Opus"), WS_POPUP, 0, 0, 0, 0, None, None, hinst, None).unwrap();
        ready.send(()).unwrap();
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            DispatchMessageW(&msg);
        }
    });
    is_ready.recv().unwrap();
    let file = Selection::One(PathBuf::from("C:\\a\\café.txt"));
    assert_eq!(selection(), file, "answered while the question is sent");
    assert_eq!(selection(), file, "answered after");
    let asked = Instant::now();
    assert_eq!(selection(), Selection::Unknown, "never answered");
    assert!(asked.elapsed() < WAIT * 3, "the wait ends");
}
