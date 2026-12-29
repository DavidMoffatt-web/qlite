//! The Win32 side of [`qlite::quicklook_pipe`]: with `[apps] quicklook_apps` on, the Helper
//! answers on QuickLook's pipe, so apps that hand their selected file to QuickLook (RustyFiles,
//! Arke) reach qlite instead.
//!
//! One thread, started only while the switch is on, waits in `ConnectNamedPipe`: nothing runs
//! while no app writes. A listening instance is always there (the next is made before a
//! connection is read), and each connection is read on its own short-lived thread, so a client
//! that never finishes holds up nobody else. Its lines become [`Event::Asked`]s for the Helper's
//! worker. The pipe is created as the first instance of its name, so if QuickLook (or anything
//! else) holds it already, qlite leaves it to them, logs why once, and tries again every few
//! seconds, taking it once QuickLook quits. Remote clients are refused, only this user (and
//! SYSTEM) may open the pipe at all, and a connection still open after a few seconds is ended.

use std::{
    fs::File,
    io::Read,
    os::windows::io::FromRawHandle,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex, OnceLock,
    },
    time::Duration,
};

use qlite::debug::Event as DebugEvent;
use qlite::helper::Event;
use qlite::preview_request::Asker;
use qlite::quicklook_pipe::{parse_all, pipe_name, MAX_BYTES};
use windows::{
    core::HSTRING,
    Win32::{
        Foundation::{CloseHandle, ERROR_PIPE_CONNECTED, HANDLE, INVALID_HANDLE_VALUE},
        Security::{
            Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1},
            PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES,
        },
        Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_INBOUND},
        System::{
            RemoteDesktop::ProcessIdToSessionId,
            Threading::{GetCurrentProcessId, GetCurrentThreadId, OpenThread, THREAD_TERMINATE},
            IO::CancelSynchronousIo,
        },
        System::Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeServerSessionId, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
        },
    },
};

use super::{debug, trust};

/// Whether the switch is on now.
static WANTED: AtomicBool = AtomicBool::new(false);
/// Whether the listening thread is alive.
static RUNNING: AtomicBool = AtomicBool::new(false);
/// Whether qlite holds the pipe now (not while it waits for QuickLook to let go of it).
static HOLDING: AtomicBool = AtomicBool::new(false);
/// Where the messages go (the Helper's inbox).
static POST: OnceLock<fn(Event)> = OnceLock::new();

/// Listens while `on`, else stops listening. Called at start and whenever the settings change.
pub fn enable(on: bool, post: fn(Event)) {
    let _ = POST.set(post);
    WANTED.store(on, Ordering::SeqCst);
    if on {
        if !RUNNING.swap(true, Ordering::SeqCst) {
            if qlite::threads::spawn("quicklook-pipe", listen).is_err() {
                RUNNING.store(false, Ordering::SeqCst);
            }
        }
    } else if HOLDING.load(Ordering::SeqCst) {
        // The thread waits for a client: be one, so it wakes, sees the switch off and ends.
        // While someone else holds the pipe, connecting would reach them instead; the
        // thread's retry wait sees the switch go off by itself.
        let _ = qlite::threads::spawn("quicklook-poke", poke);
    }
}

fn name() -> Option<&'static str> {
    static NAME: OnceLock<Option<String>> = OnceLock::new();
    NAME.get_or_init(|| trust::user_sid().map(|sid| pipe_name(&sid))).as_deref()
}

fn poke() {
    let Some(name) = name() else { return };
    // A listening instance is always there while the thread serves; a busy moment is retried.
    for _ in 0..25 {
        if !HOLDING.load(Ordering::SeqCst) || WANTED.load(Ordering::SeqCst) {
            return;
        }
        if std::fs::OpenOptions::new().write(true).open(name).is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Why [`serve`] stopped.
enum Stop {
    /// Switched off.
    Off,
    /// Someone else holds the pipe (QuickLook, or another qlite): try again later.
    Taken(String),
    /// It can never work (no SID to name the pipe after).
    Never(String),
}

/// How long to wait before trying for a pipe someone else holds, so qlite takes it once
/// QuickLook quits.
const RETRY: Duration = Duration::from_secs(5);

fn listen() {
    let mut logged_taken = false;
    loop {
        let stop = serve();
        HOLDING.store(false, Ordering::SeqCst);
        match stop {
            Stop::Off => {}
            Stop::Never(error) => {
                debug::emit(|| DebugEvent::PipeFailed { error: &error });
                RUNNING.store(false, Ordering::SeqCst);
                return;
            }
            Stop::Taken(error) => {
                // Logged once per stretch, then retried quietly while the switch stays on.
                if !logged_taken {
                    debug::emit(|| DebugEvent::PipeFailed { error: &error });
                    logged_taken = true;
                    if let (true, Some(post)) = (held_elsewhere(), POST.get()) {
                        post(Event::PipeHeldElsewhere);
                    }
                }
                if wait_while_on(RETRY) {
                    continue;
                }
            }
        }
        RUNNING.store(false, Ordering::SeqCst);
        // Switched back on as this thread was leaving: carry on, unless another thread has.
        if !WANTED.load(Ordering::SeqCst) || RUNNING.swap(true, Ordering::SeqCst) {
            return;
        }
        logged_taken = false;
    }
}

/// Whether the pipe someone else holds belongs to a process outside this session: on a
/// Shared host, another account that made it first. The pipe's default security lets only
/// its maker's account write to it, so a pipe this user can't open is someone else's too.
fn held_elsewhere() -> bool {
    let Some(name) = name() else { return false };
    match std::fs::OpenOptions::new().write(true).open(name) {
        Ok(pipe) => unsafe {
            use std::os::windows::io::AsRawHandle;
            let (mut theirs, mut ours) = (0u32, 0u32);
            GetNamedPipeServerSessionId(HANDLE(pipe.as_raw_handle()), &mut theirs).is_ok()
                && ProcessIdToSessionId(GetCurrentProcessId(), &mut ours).is_ok()
                && theirs != ours
        },
        Err(e) => e.raw_os_error() == Some(5),
    }
}

/// Sleeps up to `total`, in short steps; false as soon as the switch goes off.
fn wait_while_on(total: Duration) -> bool {
    let step = Duration::from_millis(250);
    let mut waited = Duration::ZERO;
    while waited < total {
        if !WANTED.load(Ordering::SeqCst) {
            return false;
        }
        std::thread::sleep(step);
        waited += step;
    }
    WANTED.load(Ordering::SeqCst)
}

/// The pipe's security: only this user and SYSTEM may open it, for reading or writing. With
/// none given, Windows lets every account read it, so another user on a Shared host could hold
/// connections open. No label, so it stays at medium integrity: sandboxed processes can't
/// write to it. Made once and kept (as an address) for the process's life.
fn only_this_user() -> Option<usize> {
    static SD: OnceLock<Option<usize>> = OnceLock::new();
    *SD.get_or_init(|| {
        let sid = trust::user_sid()?;
        let sddl = HSTRING::from(format!("D:P(A;;GA;;;SY)(A;;GA;;;{sid})"));
        let mut sd = PSECURITY_DESCRIPTOR::default();
        unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(&sddl, SDDL_REVISION_1, &mut sd, None) }.ok()?;
        Some(sd.0 as usize)
    })
}

/// A new listening instance of the pipe. The first is created as the first instance of its
/// name, so a pipe someone else made is left to them.
fn instance(wide: &HSTRING, first: bool) -> Result<HANDLE, windows::core::Error> {
    let mut mode = PIPE_ACCESS_INBOUND;
    if first {
        mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
    }
    let sd = only_this_user().ok_or_else(windows::core::Error::from_win32)?;
    let attributes = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd as *mut _,
        bInheritHandle: false.into(),
    };
    let pipe = unsafe {
        CreateNamedPipeW(
            wide,
            mode,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            0,
            4096,
            0,
            Some(&attributes),
        )
    };
    if pipe.is_invalid() || pipe == INVALID_HANDLE_VALUE {
        Err(windows::core::Error::from_win32())
    } else {
        Ok(pipe)
    }
}

/// Connections being read now. Each has its own short-lived thread, so a client that connects
/// and never finishes holds up only itself; past this many, new ones are closed unread.
static READERS: AtomicUsize = AtomicUsize::new(0);
const MAX_READERS: usize = 4;

/// How long one connection may take to say everything and close: apps write one short line
/// and close at once, so a connection still open after this is idle on purpose and is ended.
const READ_TIMEOUT: Duration = Duration::from_secs(5);

/// Serves connections while the switch is on. A listening instance is always there: the next
/// one is made before the connected one is handed to its reader.
fn serve() -> Stop {
    let Some(name) = name() else { return Stop::Never("no user SID for the pipe's name".into()) };
    let wide = HSTRING::from(name);
    let mut next = match instance(&wide, true) {
        Ok(pipe) => pipe,
        Err(error) => return Stop::Taken(format!("{name} is taken (QuickLook running?): {error}")),
    };
    // Set before the switch is read again: switching off reads HOLDING after clearing
    // WANTED, so either it pokes or this sees the switch off.
    HOLDING.store(true, Ordering::SeqCst);
    if !WANTED.load(Ordering::SeqCst) {
        unsafe {
            let _ = CloseHandle(next);
        }
        return Stop::Off;
    }
    debug::emit(|| DebugEvent::PipeListening);
    loop {
        let connected = match unsafe { ConnectNamedPipe(next, None) } {
            Ok(()) => true,
            Err(e) => e.code() == ERROR_PIPE_CONNECTED.to_hresult(),
        };
        if !WANTED.load(Ordering::SeqCst) {
            unsafe {
                let _ = CloseHandle(next);
            }
            return Stop::Off;
        }
        let conn = next;
        next = match instance(&wide, false) {
            Ok(pipe) => pipe,
            Err(error) => {
                unsafe {
                    let _ = CloseHandle(conn);
                }
                return Stop::Taken(format!("{name}: no new instance: {error}"));
            }
        };
        if !connected || READERS.fetch_add(1, Ordering::SeqCst) >= MAX_READERS {
            if connected {
                READERS.fetch_sub(1, Ordering::SeqCst);
            }
            unsafe {
                let _ = CloseHandle(conn);
            }
            continue;
        }
        let raw = conn.0 as isize;
        // A small stack: the reader only holds a few small locals (its message buffer is on the
        // heap), so the default 2 MB would be wasted on each connection.
        let spawned = std::thread::Builder::new().name("quicklook-read".into()).stack_size(64 << 10).spawn(move || {
            read(raw);
            READERS.fetch_sub(1, Ordering::SeqCst);
        });
        if spawned.is_err() {
            // No thread to read it: give the slot back and close the connection.
            READERS.fetch_sub(1, Ordering::SeqCst);
            unsafe {
                let _ = CloseHandle(conn);
            }
        }
    }
}

/// Reads one connection to its end (the client closing it) and posts its messages.
fn read(raw: isize) {
    // Closing the File closes the pipe, which ends the connection.
    let mut file = unsafe { File::from_raw_handle(raw as *mut std::ffi::c_void) };
    // Set (under the lock) once the read is over, so the timer never cancels anything after.
    // A synchronous read holds the pipe's handle, so the timer can't disconnect it: it
    // cancels this thread's blocked read instead.
    let done = Arc::new(Mutex::new(false));
    let timer = Arc::clone(&done);
    let me = unsafe { OpenThread(THREAD_TERMINATE, false, GetCurrentThreadId()) }.ok().map(|h| h.0 as isize);
    // The timer waits on this channel: when the read is over the sender is dropped, which wakes
    // the timer at once, so it doesn't sit out the whole timeout.
    let (over, wake) = std::sync::mpsc::channel::<()>();
    if let Some(thread) = me {
        let spawned = std::thread::Builder::new().name("quicklook-timer".into()).stack_size(64 << 10).spawn(move || {
            // Only a full timeout means the read is still going; a closed channel means it ended.
            if wake.recv_timeout(READ_TIMEOUT) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
                // Again until the read is over: a cancel that lands between two reads is lost.
                loop {
                    let done = timer.lock().unwrap_or_else(|e| e.into_inner());
                    if *done {
                        break;
                    }
                    // The blocked read below fails, and the connection ends.
                    unsafe {
                        let _ = CancelSynchronousIo(HANDLE(thread as *mut _));
                    }
                    drop(done);
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
            unsafe {
                let _ = CloseHandle(HANDLE(thread as *mut _));
            }
        });
        if spawned.is_err() {
            // Without a timer a stalled client could hold this thread for good: drop the
            // connection (closing the File) instead of reading.
            unsafe {
                let _ = CloseHandle(HANDLE(thread as *mut _));
            }
            return;
        }
    }
    let mut bytes = Vec::new();
    // One byte past the limit tells a flood from a full-sized message.
    let finished = (&mut file).take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes).is_ok();
    *done.lock().unwrap_or_else(|e| e.into_inner()) = true;
    drop(over);
    drop(file);
    // A connection cut off (or broken) mid-line may hold half a path: nothing in it is used.
    if !finished {
        return;
    }
    if let Some(post) = POST.get() {
        for message in parse_all(&bytes) {
            post(Event::Asked(Asker::Pipe, message));
        }
    }
}
