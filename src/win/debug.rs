//! Debug mode, Windows side: stamps `qlite::debug` events with the time, process and role,
//! gathers this process's numbers for the events that carry them, and appends the lines to
//! qlite-debug.log.
//!
//! Call sites write `debug::emit(|| Event::..)`. While debug mode is off that is one relaxed
//! atomic load and a branch: the closure never runs, so nothing is formatted or allocated.
//!
//! Lines are written straight to the file (one small append each, no buffer), so nothing is
//! lost when the process exits or dies; the Helper and its Viewers share the file. The log is
//! in a folder a sandboxed Viewer can't write in, so the Helper hands each Viewer it starts
//! at low integrity a handle that may only add to the end of the log ([`for_viewer`]); a
//! Viewer that lowers itself opens the log before it does.

use std::{
    fs::File,
    io::Write,
    os::windows::io::{AsRawHandle, FromRawHandle},
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex, OnceLock,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use qlite::debug::{Event, Metrics, Stamp, LOG_FILE};
use windows::Win32::{
    Foundation::{DuplicateHandle, DUPLICATE_HANDLE_OPTIONS, FILETIME, HANDLE},
    Storage::FileSystem::{GetFileType, FILE_APPEND_DATA, FILE_TYPE_DISK, SYNCHRONIZE},
    System::{
        ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX},
        RemoteDesktop::ProcessIdToSessionId,
        Threading::{
            GetCurrentProcess, GetCurrentProcessId, GetGuiResources, GetProcessHandleCount, GetProcessTimes,
            GR_GDIOBJECTS, GR_USEROBJECTS,
        },
    },
    UI::WindowsAndMessaging::{GetSystemMetrics, SM_CMONITORS, SM_REMOTESESSION},
};

static ON: AtomicBool = AtomicBool::new(false);
/// The size past which a process starting in debug mode sets the log aside.
const MAX_LOG_BYTES: u64 = 10 << 20;
static ROLE: OnceLock<&'static str> = OnceLock::new();
static FILE: Mutex<Option<File>> = Mutex::new(None);

/// Turns debug mode on for this process and logs a `start` event with the machine facts
/// that matter on a Shared host.
pub fn init(role: &'static str, on: bool) {
    let _ = ROLE.set(role);
    // Taken (and closed, if debug mode is off) whatever happens next.
    let given = given_handle();
    if !on {
        return;
    }
    let file = match given {
        Some(file) => file,
        None => {
            // Debug mode can be on for good (an experimental file manager support turns it
            // on), so the log is kept small: past 10 MB it becomes qlite-debug.old.log and a
            // new one starts.
            let path = super::log_path(LOG_FILE);
            if std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_LOG_BYTES) {
                let _ = std::fs::rename(&path, path.with_extension("old.log"));
            }
            match super::trust::open_checked(&path, super::trust::How::Append, super::trust::Whose::Anyone) {
                Ok(file) => file,
                Err(_) => return,
            }
        }
    };
    *FILE.lock().unwrap_or_else(|e| e.into_inner()) = Some(file);
    if role == "helper" {
        start_later_writer();
    }
    ON.store(true, Ordering::Relaxed);

    let mut session = 0u32;
    unsafe {
        let _ = ProcessIdToSessionId(GetCurrentProcessId(), &mut session);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
    emit(|| Event::Start {
        version: env!("CARGO_PKG_VERSION"),
        args: &args,
        session,
        remote_session: unsafe { GetSystemMetrics(SM_REMOTESESSION) } != 0,
        monitors: unsafe { GetSystemMetrics(SM_CMONITORS) },
        exe: &exe,
    });
}

/// The variable that tells a Viewer the Helper started at low integrity which handle it was
/// given for the log.
const HANDLE_ENV: &str = "QLITE_DEBUG_LOG";

/// For a Viewer the Helper is about to start at low integrity, in debug mode: an inheritable
/// copy of the log's handle that may only add to the end, and the variable that names it. The
/// caller closes the handle once the Viewer is started. Done per start (microseconds), so the
/// Helper holds no inheritable handle any other program it starts could pick up.
pub fn for_viewer() -> Option<(HANDLE, (&'static str, String))> {
    if !on() {
        return None;
    }
    let guard = FILE.lock().unwrap_or_else(|e| e.into_inner());
    let file = guard.as_ref()?;
    let mut copy = HANDLE::default();
    unsafe {
        let me = GetCurrentProcess();
        let access = FILE_APPEND_DATA.0 | SYNCHRONIZE.0;
        DuplicateHandle(me, HANDLE(file.as_raw_handle()), me, &mut copy, access, true, DUPLICATE_HANDLE_OPTIONS(0)).ok()?;
    }
    Some((copy, (HANDLE_ENV, (copy.0 as usize).to_string())))
}

/// The log handle the Helper gave this Viewer, if any (see [`for_viewer`]). Only a file on a
/// disk is taken; the variable is cleared so no process this one starts sees it.
fn given_handle() -> Option<File> {
    let value = std::env::var(HANDLE_ENV).ok()?;
    std::env::remove_var(HANDLE_ENV);
    let raw = value.parse::<usize>().ok().filter(|&h| h != 0)?;
    let handle = HANDLE(raw as *mut _);
    if unsafe { GetFileType(handle) } != FILE_TYPE_DISK {
        return None;
    }
    Some(unsafe { File::from_raw_handle(handle.0) })
}

/// Turns debug mode on or off in a running Helper (the settings window saved). Turning it on
/// opens the log as [`init`] does; off just stops writing.
pub fn set_on(on: bool) {
    if on && !self::on() {
        init(ROLE.get().copied().unwrap_or("helper"), true);
    } else if !on && self::on() {
        ON.store(false, Ordering::Relaxed);
        *FILE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

#[inline]
pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// Logs the event `make` builds, only in debug mode. `make` does not run while debug mode is
/// off, so put every bit of work the record needs (formatting, metadata, timing) inside it.
#[inline]
pub fn emit<'a>(make: impl FnOnce() -> Event<'a>) {
    if on() {
        write(&make());
    }
}

/// [`emit`] for the Helper's keyboard and mouse hooks. A low-level hook holds up every key
/// press and click on the machine until it returns, so the hook never waits on the log
/// file (a profile folder on a Shared host can be slow): the line is made here and written
/// by a thread of its own.
#[inline]
pub fn emit_later<'a>(make: impl FnOnce() -> Event<'a>) {
    if on() {
        later(&make());
    }
}

#[inline(never)]
fn later(event: &Event) {
    if let Some(tx) = LATER.get() {
        let _ = tx.lock().unwrap_or_else(|e| e.into_inner()).send(line_of(event));
    }
}

/// The writer behind [`emit_later`], started with debug mode so a hook never starts a thread.
static LATER: OnceLock<Mutex<std::sync::mpsc::Sender<String>>> = OnceLock::new();

fn start_later_writer() {
    if LATER.get().is_some() {
        return;
    }
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        for line in rx {
            if let Some(f) = FILE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                let _ = f.write_all(line.as_bytes());
            }
        }
    });
    let _ = LATER.set(Mutex::new(tx));
}

/// Kept out of line so `emit` stays a load and a branch at every call site.
#[inline(never)]
fn write(event: &Event) {
    let line = line_of(event);
    if let Some(f) = FILE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        let _ = f.write_all(line.as_bytes());
    }
}

fn line_of(event: &Event) -> String {
    let stamp = Stamp {
        t: SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0),
        pid: std::process::id(),
        role: ROLE.get().copied().unwrap_or("?"),
        ms: super::start_time().elapsed().as_secs_f64() * 1000.0,
    };
    let m = event.carries_metrics().then(metrics);
    event.line(&stamp, m.as_ref())
}

/// Logs the process numbers every `every` on a background thread (the Helper's idle check).
pub fn heartbeat(every: Duration) {
    if !on() {
        return;
    }
    std::thread::spawn(move || loop {
        std::thread::sleep(every);
        emit(|| Event::Heartbeat);
    });
}

/// This process's memory, handle and CPU numbers now.
pub fn metrics() -> Metrics {
    unsafe {
        let process = GetCurrentProcess();
        let mut c = PROCESS_MEMORY_COUNTERS_EX {
            cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
            ..Default::default()
        };
        let _ = GetProcessMemoryInfo(
            process,
            (&mut c as *mut PROCESS_MEMORY_COUNTERS_EX).cast::<PROCESS_MEMORY_COUNTERS>(),
            c.cb,
        );
        let mut handles = 0u32;
        let _ = GetProcessHandleCount(process, &mut handles);
        let (mut created, mut exited, mut kernel, mut user) =
            (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
        let cpu_ms = match GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user) {
            Ok(()) => (ticks(kernel) + ticks(user)) as f64 / 10_000.0,
            Err(_) => 0.0,
        };
        Metrics {
            working_set: c.WorkingSetSize as u64,
            peak_working_set: c.PeakWorkingSetSize as u64,
            private: c.PrivateUsage as u64,
            page_faults: c.PageFaultCount,
            handles,
            gdi_objects: GetGuiResources(process, GR_GDIOBJECTS),
            user_objects: GetGuiResources(process, GR_USEROBJECTS),
            cpu_ms,
        }
    }
}

/// 100 ns units.
fn ticks(t: FILETIME) -> u64 {
    (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)
}
