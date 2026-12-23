//! Photo decoders and throwaway media players (`media_pipe`) for sandboxed Viewers, started by
//! the Helper. A sandboxed Viewer may start
//! no process at all (so a file that takes it over can't either); when it needs a decoder it
//! makes the two pipes and asks the Helper, which starts `qlite.exe --decode-photo...` at low
//! integrity on those pipes and gives the Viewer a handle that can only end or wait for it.
//!
//! At most `MAX_PHOTOS` decoders and `MAX_PLAYERS` players run at once, for all Viewers together.
//!
//! The Helper's end is a message-only window on a thread of its own, so a slow process start
//! never holds up the keyboard hook.

use std::{
    ffi::OsStr,
    fs::File,
    io,
    os::windows::{ffi::OsStrExt, io::FromRawHandle},
    path::Path,
};

use qlite::{
    handover::{DECODER_BROKER_CLASS, SPAWN_DECODER},
    helper::intake::{self, Request},
    photo_pipe::{PhotoInput, Pipes, Process},
};
use windows::{
    core::PCWSTR,
    Win32::{
        Foundation::{CloseHandle, DuplicateHandle, DUPLICATE_SAME_ACCESS, HANDLE, HWND, LPARAM, LRESULT, WAIT_TIMEOUT, WPARAM},
        Storage::FileSystem::{GetFileType, FILE_TYPE_PIPE},
        System::{
            DataExchange::COPYDATASTRUCT,
            LibraryLoader::GetModuleHandleW,
            Pipes::CreatePipe,
            Threading::{
                GetCurrentProcess, GetCurrentProcessId, OpenProcess, TerminateProcess, WaitForSingleObject,
                PROCESS_DUP_HANDLE, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
            },
        },
        UI::WindowsAndMessaging::{
            ChangeWindowMessageFilterEx, CreateWindowExW, DefWindowProcW, DispatchMessageW, FindWindowExW, GetMessageW, RegisterClassW,
            SendMessageTimeoutW, TranslateMessage, HWND_MESSAGE, MSG, MSGFLT_ALLOW, SMTO_ABORTIFHUNG, SMTO_BLOCK, WINDOW_EX_STYLE, WINDOW_STYLE,
            WM_COPYDATA, WNDCLASSW,
        },
    },
};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

// ---- the Helper's end ---------------------------------------------------------------------

/// Starts the broker's thread and window. Called once by the Helper.
pub fn start() {
    let _ = std::thread::Builder::new().name("decoder-broker".into()).spawn(|| unsafe {
        let class = wide(DECODER_BROKER_CLASS);
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: hinst.into(), lpszClassName: PCWSTR(class.as_ptr()), ..Default::default() };
        RegisterClassW(&wc);
        let Ok(h) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class.as_ptr()),
            PCWSTR::null(),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            None,
            hinst,
            None,
        ) else {
            return;
        };
        // Viewers are at low integrity: WM_COPYDATA from them is dropped unless allowed.
        let _ = ChangeWindowMessageFilterEx(h, WM_COPYDATA, MSGFLT_ALLOW, None);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    });
}

extern "system" fn proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_COPYDATA {
        let Some((tag, data)) = (unsafe { super::instance::received(lparam) }) else { return LRESULT(0) };
        let data = data.map(|d| d.to_string_lossy().into_owned());
        let handle = match intake::read(intake::Window::DecoderBroker, tag, data.as_deref()) {
            Some(Request::SpawnDecoder(r)) => unsafe { serve(&r, Started::Photo) },
            Some(Request::SpawnPlayer(r)) => unsafe { serve(&r, Started::Player) },
            Some(Request::PaneViewer { pid, file, host }) => unsafe { serve_pane(pid, file, host) },
            // Files for a Viewer in an AppContainer: on this thread too, so a slow share holds
            // up only the Viewer that asked (and decoders), never the keyboard hook.
            Some(Request::File(r)) => super::container::serve(&r),
            _ => None,
        };
        return LRESULT(handle.unwrap_or(0));
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Whether the broker may copy handles out of `process`: a process other than the Helper,
/// at low integrity, running this same qlite.exe. A sandboxed Viewer sends the request, but
/// nothing says who sent it, so the process it names is checked instead. Copying handles
/// only out of low-integrity processes means a request can never take anything from the
/// Helper, the settings window or another normal-integrity process: what a low process gets
/// from another low one it could have opened itself.
unsafe fn may_take_from(process: HANDLE, pid: u32) -> bool {
    pid != GetCurrentProcessId()
        && super::sandbox::integrity(process).is_some_and(|level| level <= super::sandbox::LOW_LEVEL)
        && super::instance::same_exe(process)
}

/// Whether `handle` (now ours) is a pipe: the decoder is given nothing else.
unsafe fn is_pipe(handle: HANDLE) -> bool {
    GetFileType(handle) == FILE_TYPE_PIPE
}

/// Most photo decoders the broker keeps running at once, for all Viewers together. A Viewer uses
/// one at a time, or two while a document's pictures decode beside its main photo; each
/// decoder may take up to its own memory cap, so a Viewer taken over can't ask for dozens and
/// fill a shared host's memory.
const MAX_PHOTOS: usize = 4;

/// Most players at once, counted apart from the decoders so that videos left open never keep a
/// photo from showing: one for each pinned window and the live Preview, and one more for the
/// next file, which opens before the one it replaces is let go.
const MAX_PLAYERS: usize = qlite::handover::MAX_PINNED + 2;

/// Most Viewers in preview panes at once: one for each Outlook or Explorer window that shows
/// one, and a few that are closing.
const MAX_PANES: usize = 8;

/// The decoders and players started and maybe still running (process handles as numbers). Only the
/// broker's thread touches it.
static RUNNING: std::sync::Mutex<Vec<(isize, Started)>> = std::sync::Mutex::new(Vec::new());

/// Forgets processes that have exited; whether there is room for one more of `what`.
unsafe fn room_for_one(what: Started) -> bool {
    let mut running = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
    running.retain(|&(h, _)| {
        let gone = WaitForSingleObject(HANDLE(h as *mut _), 0) != WAIT_TIMEOUT;
        if gone {
            let _ = CloseHandle(HANDLE(h as *mut _));
        }
        !gone
    });
    let most = match what {
        Started::Photo => MAX_PHOTOS,
        Started::Player => MAX_PLAYERS,
        Started::Pane => MAX_PANES,
    };
    running.iter().filter(|(_, w)| *w == what).count() < most
}

/// What the broker starts on a Viewer's pipes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Started {
    /// `--decode-photo...`: one photo, then it exits.
    Photo,
    /// `--play-media`: a throwaway player for a file whose decoder writes code as it runs.
    /// It may make code (and nothing else the photo decoder may not), and reads the file
    /// through its pipe, so it is given no path.
    Player,
    /// A Viewer whose window goes in another program's preview pane.
    Pane,
}

/// Starts a Viewer in the AppContainer for the file the preview handler `pid` has open in
/// `file`; the Viewer's handle in the handler, or None. The process must run this same
/// qlite.exe and the file be a copy the handler made, so a stranger can have nothing shown but
/// what it could write there itself.
unsafe fn serve_pane(pid: u32, file: isize, host: qlite::pane::Host) -> Option<isize> {
    if pid == GetCurrentProcessId() || !room_for_one(Started::Pane) {
        return None;
    }
    let handler = OpenProcess(PROCESS_DUP_HANDLE | PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
    let out = (|| {
        if !super::instance::same_exe(handler) {
            return None;
        }
        let (_file, path) = super::container::take_anchor(handler, file)?;
        if !super::pane::is_copy(&path) {
            super::trace("pane viewer refused: not a handler's copy");
            return None;
        }
        let started = match super::pane::start_viewer(&path, host) {
            Ok(s) => s,
            Err(why) => {
                super::trace(&format!("pane viewer: {why}"));
                return None;
            }
        };
        let mut theirs = HANDLE::default();
        let rights = PROCESS_TERMINATE | PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION;
        let given = DuplicateHandle(GetCurrentProcess(), started, handler, &mut theirs, rights.0, false, Default::default());
        if given.is_err() {
            let _ = TerminateProcess(started, 1);
        }
        RUNNING.lock().unwrap_or_else(|e| e.into_inner()).push((started.0 as isize, Started::Pane));
        given.ok().map(|()| theirs.0 as isize)
    })();
    let _ = CloseHandle(handler);
    out
}

/// Starts a decoder on the Viewer's pipe ends; the decoder's handle in the Viewer, or None.
unsafe fn serve(r: &qlite::handover::DecoderRequest, what: Started) -> Option<isize> {
    if !room_for_one(what) {
        return None;
    }
    let viewer = OpenProcess(PROCESS_DUP_HANDLE | PROCESS_QUERY_LIMITED_INFORMATION, false, r.pid).ok()?;
    let out = (|| {
        if !may_take_from(viewer, r.pid) {
            return None;
        }
        // Held while the inheritable copies below exist (see `low_spawn::spawn_lock`).
        let _spawning = super::low_spawn::spawn_lock();
        let me = GetCurrentProcess();
        let mut input = HANDLE::default();
        let mut output = HANDLE::default();
        DuplicateHandle(viewer, HANDLE(r.stdin as *mut _), me, &mut input, 0, true, DUPLICATE_SAME_ACCESS).ok()?;
        if DuplicateHandle(viewer, HANDLE(r.stdout as *mut _), me, &mut output, 0, true, DUPLICATE_SAME_ACCESS).is_err() {
            let _ = CloseHandle(input);
            return None;
        }
        if !is_pipe(input) || !is_pipe(output) {
            let _ = CloseHandle(input);
            let _ = CloseHandle(output);
            return None;
        }
        // A Viewer in an AppContainer gets a decoder in the container too, and sends it the
        // photo: one started by path, at plain low integrity, would read a file the Viewer
        // can't, and a decoder bug would lead out of the container.
        let contained = super::container::is_contained_process(viewer);
        if contained && r.path.is_some() {
            let _ = CloseHandle(input);
            let _ = CloseHandle(output);
            return None;
        }
        let exe = std::env::current_exe().ok();
        let mut args: Vec<&OsStr> = Vec::new();
        match (what, &r.path) {
            (Started::Player, None) => args.push(OsStr::new("--play-media")),
            (Started::Player, Some(_)) => {
                let _ = CloseHandle(input);
                let _ = CloseHandle(output);
                return None;
            }
            (Started::Photo, Some(path)) => {
                args.push(OsStr::new("--decode-photo"));
                args.push(path.as_os_str());
            }
            (Started::Photo, None) => args.push(OsStr::new("--decode-photo-stdin")),
            (Started::Pane, _) => return None,
        }
        let env = [(super::sandbox::DECODER_ENV, OsStr::new("1"))];
        let started = exe.ok_or_else(String::new).and_then(|exe| {
            if contained {
                super::container::start_decoder(&exe, &args, &env, (input, output))
            } else {
                super::low_spawn::start(&exe, &args, &env, Some((input, output)), None, true)
            }
        });
        let _ = CloseHandle(input);
        let _ = CloseHandle(output);
        let started = started.ok()?;
        // The Viewer's handle may only end the decoder and wait for it.
        let mut theirs = HANDLE::default();
        let given = DuplicateHandle(
            me,
            started.process,
            viewer,
            &mut theirs,
            (PROCESS_TERMINATE | PROCESS_SYNCHRONIZE).0,
            false,
            Default::default(),
        );
        if given.is_err() {
            let _ = TerminateProcess(started.process, 1);
        }
        // Kept until it has exited, to count it (see `room_for_one`).
        RUNNING.lock().unwrap_or_else(|e| e.into_inner()).push((started.process.0 as isize, what));
        given.ok().map(|()| theirs.0 as isize)
    })();
    let _ = CloseHandle(viewer);
    out
}

// ---- the Viewer's end ---------------------------------------------------------------------

/// The Helper's broker window, if a Helper is running.
pub fn window() -> Option<HWND> {
    let class = wide(DECODER_BROKER_CLASS);
    unsafe { FindWindowExW(HWND_MESSAGE, None, PCWSTR(class.as_ptr()), PCWSTR::null()).ok().filter(|h| !h.0.is_null()) }
}

/// Sends the broker a tagged WM_COPYDATA with `data` and waits up to `timeout_ms` for the
/// answer, or None if none came. Every ask the Viewer makes of the Helper goes through here.
///
/// The wait takes no message sent to this thread meanwhile (`SMTO_BLOCK`): the Viewer often
/// asks in the middle of opening a file, with its state borrowed, and a hand-over or settings
/// change handled then would borrow it again and abort the Viewer. A Viewer that waits longer
/// than the Helper's hand-over allows is ended as stuck instead, as one reading a slow share
/// by itself is.
pub fn ask(broker: HWND, tag: usize, data: &str, timeout_ms: u32) -> Option<usize> {
    let data: Vec<u16> = OsStr::new(data).encode_wide().collect();
    let cds = COPYDATASTRUCT { dwData: tag, cbData: (data.len() * 2) as u32, lpData: data.as_ptr() as *mut _ };
    let mut result = 0usize;
    let flags = SMTO_ABORTIFHUNG | SMTO_BLOCK;
    let ok = unsafe {
        SendMessageTimeoutW(broker, WM_COPYDATA, WPARAM(0), LPARAM(&cds as *const COPYDATASTRUCT as isize), flags, timeout_ms, Some(&mut result))
    };
    (ok.0 != 0).then_some(result)
}

/// A decoder the Helper started for this Viewer. Our handle can end it and wait for it.
struct Brokered(HANDLE);

impl Process for Brokered {
    fn end(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = TerminateProcess(self.0, 1);
                WaitForSingleObject(self.0, 5000);
                let _ = CloseHandle(self.0);
            }
            self.0 = HANDLE::default();
        }
    }
}

impl Drop for Brokered {
    fn drop(&mut self) {
        self.end();
    }
}

/// Asks the Helper for a decoder for `input`, on two new pipes.
pub fn spawn(broker: HWND, input: &PhotoInput) -> io::Result<Pipes> {
    let path: Option<&Path> = match input {
        PhotoInput::File(p) => Some(p),
        PhotoInput::Stdin => None,
    };
    on_new_pipes(broker, "photo decoder", |pid, stdin, stdout| (SPAWN_DECODER, qlite::handover::decoder_request(pid, stdin, stdout, path)))
}

/// Asks the Helper for a throwaway media player (`media_pipe`), on two new pipes.
pub fn spawn_player(broker: HWND) -> io::Result<Pipes> {
    on_new_pipes(broker, "media player", |pid, stdin, stdout| (qlite::handover::SPAWN_PLAYER, qlite::handover::player_request(pid, stdin, stdout)))
}

/// Makes the two pipes and asks the broker for a process on them with the message `ask`
/// makes from this process's id and the child's pipe ends.
fn on_new_pipes(broker: HWND, what: &str, ask_for: impl FnOnce(u32, isize, isize) -> (usize, String)) -> io::Result<Pipes> {
    unsafe {
        // The decoder reads child_in and writes child_out; this Viewer keeps the other ends.
        let (mut child_in, mut to_child) = (HANDLE::default(), HANDLE::default());
        let (mut from_child, mut child_out) = (HANDLE::default(), HANDLE::default());
        CreatePipe(&mut child_in, &mut to_child, None, 0).map_err(io::Error::other)?;
        if let Err(e) = CreatePipe(&mut from_child, &mut child_out, None, 0) {
            let _ = CloseHandle(child_in);
            let _ = CloseHandle(to_child);
            return Err(io::Error::other(e));
        }
        let (tag, request) = ask_for(GetCurrentProcessId(), child_in.0 as isize, child_out.0 as isize);
        let answer = ask(broker, tag, &request, 10_000);
        // The decoder has its own copies of these now (or none was started).
        let _ = CloseHandle(child_in);
        let _ = CloseHandle(child_out);
        let Some(result) = answer.filter(|&r| r != 0) else {
            let _ = CloseHandle(to_child);
            let _ = CloseHandle(from_child);
            return Err(io::Error::other(format!("the Helper didn't start a {what}")));
        };
        Ok(Pipes {
            stdin: Box::new(File::from_raw_handle(to_child.0)),
            stdout: Box::new(File::from_raw_handle(from_child.0)),
            process: Box::new(Brokered(HANDLE(result as *mut _))),
        })
    }
}
