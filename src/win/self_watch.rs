//! The Helper moving over to a new qlite.exe by itself, so an update (the user's Update now,
//! or an administrator's `--admin-update` on a shared copy) reaches a running Helper without
//! anyone signing out.
//!
//! One thread of 64 KB, asleep in `ReadDirectoryChangesW` on the folder qlite.exe is in (as
//! `watch.rs` does for a pinned file): no polling, no network, nothing to do until something in
//! that folder is renamed or written under the name `qlite.exe` (or, once as the watch starts,
//! if qlite.exe was already replaced while the Helper started up). Then:
//! 1. wait for the file to settle: its size and time unchanged across 2 s, and a file there at
//!    all (an update renames the old one aside a moment before the new one takes its name);
//! 2. check it is a different file from the one this Helper started from, by identity (volume
//!    serial and file index, not the path, which an update keeps);
//! 3. wait for every Preview to close (a Preview runs from the old files), looking again every
//!    5 s. This is the only repeated wake-up, and only while an update is pending;
//! 4. start `qlite.exe --helper --restart <this pid> [--debug]`, check it is still running
//!    1.5 s later, and only then exit as the tray's Exit does. The new Helper waits for this
//!    process to end, then takes the single-instance lock (`helper::claim_helper`).
//!
//! A restart that can't happen (no MZ header, the spawn fails, the new one dies at once) is
//! logged and this Helper carries on; the same file isn't tried twice. A folder that refuses
//! change notifications (some network shares) just means no watching: the new version starts
//! the next time qlite does.

use std::{
    fs::File,
    os::windows::io::AsRawHandle,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

use qlite::debug::Event as DebugEvent;
use qlite::update::FileId;
use windows::Win32::{
    Foundation::{CloseHandle, HANDLE},
    Storage::FileSystem::{
        GetFileInformationByHandle, ReadDirectoryChangesW, BY_HANDLE_FILE_INFORMATION, FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE,
        FILE_NOTIFY_CHANGE_SIZE,
    },
};

use super::{debug, instance, watch};

/// How long the file must stay unchanged to count as written.
const SETTLE: Duration = Duration::from_secs(2);
/// How many times to look for it to settle before waiting for the next change instead.
const SETTLE_TRIES: u32 = 30;
/// How often to look again for open Previews.
const BUSY_WAIT: Duration = Duration::from_secs(5);
/// How many times to try opening the folder again after the watch fails, and how long to wait
/// before each (a share that blinked, a folder renamed away and back).
const REOPEN_TRIES: u32 = 3;
const REOPEN_WAIT: Duration = Duration::from_secs(30);
/// How long the new Helper must stay up before this one leaves.
const CHILD_UP: Duration = Duration::from_millis(1500);

fn look(path: &Path) -> Option<FileId> {
    let file = File::open(path).ok()?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }.ok()?;
    Some(FileId {
        serial: info.dwVolumeSerialNumber,
        index: u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow),
        size: u64::from(info.nFileSizeHigh) << 32 | u64::from(info.nFileSizeLow),
        written: u64::from(info.ftLastWriteTime.dwHighDateTime) << 32 | u64::from(info.ftLastWriteTime.dwLowDateTime),
    })
}

fn is_program(path: &Path) -> bool {
    qlite::update::program_at(path).unwrap_or(false)
}

/// The file this process's qlite.exe is now, for [`start`]. The Helper takes it first thing,
/// before the lock, the hook or the message loop, so an update that lands while it starts up
/// still counts as a change.
pub fn started_from() -> Option<FileId> {
    look(&std::env::current_exe().ok()?)
}

/// Starts watching the folder of the running exe, which was `started` (from [`started_from`])
/// when this Helper began; `exit` makes this Helper exit once the new one is up.
pub fn start(exit: fn(), started: Option<FileId>) {
    let Some(started) = started else { return };
    let _ = std::thread::Builder::new().name("self-restart".into()).stack_size(64 << 10).spawn(move || run(exit, started));
}

fn run(exit: fn(), started: FileId) {
    let Ok(exe) = std::env::current_exe() else { return };
    let Some(dir) = exe.parent() else { return };
    let Some(mut handle) = watch::open_dir(dir) else { return };
    let name: Vec<u16> = "qlite.exe".encode_utf16().collect();
    let filter = FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_SIZE;
    // The file a restart was tried for and failed, so it isn't tried again.
    let mut failed: Option<FileId> = None;
    let mut buf = [0u32; 256];
    // Replaced while this Helper started up, before the watch began? Then no change will be
    // reported for it, so it is looked at once now, without waiting for one.
    let mut look_now = started.replaced_by(look(&exe).as_ref());
    loop {
        if std::mem::take(&mut look_now) {
            if let Some(new) = due(&exe, &started, failed.as_ref()) {
                if try_restart(&exe, exit, new, &mut failed) {
                    break;
                }
            }
            continue;
        }
        let mut bytes = 0u32;
        let read = unsafe { ReadDirectoryChangesW(handle, buf.as_mut_ptr().cast(), (buf.len() * 4) as u32, false, filter, Some(&mut bytes), None, None) };
        if read.is_err() {
            // The folder went away, or the share hiccuped: open it again a few times, slowly.
            unsafe {
                let _ = CloseHandle(handle);
            }
            match reopen(dir) {
                // Whatever happened to qlite.exe while nothing watched is looked at now.
                Some(h) => handle = h,
                None => {
                    debug::emit(|| DebugEvent::SelfRestartFailed { error: &"can't watch qlite's folder any more" });
                    return;
                }
            }
        } else if bytes != 0 && !watch::names_file(&buf, bytes as usize, &name) {
            // Zero bytes would be too many changes to list, and one may be qlite.exe.
            continue;
        }
        let Some(new) = due(&exe, &started, failed.as_ref()) else { continue };
        if try_restart(&exe, exit, new, &mut failed) {
            break;
        }
    }
    unsafe {
        let _ = CloseHandle(handle);
    }
}

/// Hands this Helper over to the copy of qlite at `exe` (the test copy, or back to the main
/// one): waits for every Preview to close, starts it as a restarted Helper and calls `exit`
/// once it is up. False, logged, if it couldn't (this Helper carries on).
pub fn hand_over(exe: &Path, exit: fn()) -> bool {
    while instance::viewer_window().is_some() || !instance::pinned_windows().is_empty() {
        std::thread::sleep(BUSY_WAIT);
    }
    let Some(new) = look(exe) else { return false };
    try_restart(exe, exit, new, &mut None)
}

/// Starts the new Helper from `new` (the file now at `exe`) and calls `exit` once it is up.
/// False, with `new` kept in `failed` so it isn't tried again, if it couldn't be.
fn try_restart(exe: &Path, exit: fn(), new: FileId, failed: &mut Option<FileId>) -> bool {
    let tried = if !is_program(exe) { Err("the new qlite.exe isn't a Windows program".to_string()) } else { restart(exe) };
    match tried {
        Ok(child_pid) => {
            debug::emit(|| DebugEvent::SelfRestart { child_pid });
            exit();
            true
        }
        Err(why) => {
            debug::emit(|| DebugEvent::SelfRestartFailed { error: &why });
            *failed = Some(new);
            false
        }
    }
}

/// The folder opened again, trying [`REOPEN_TRIES`] times with [`REOPEN_WAIT`] before each.
fn reopen(dir: &Path) -> Option<HANDLE> {
    for _ in 0..REOPEN_TRIES {
        std::thread::sleep(REOPEN_WAIT);
        if let Some(h) = watch::open_dir(dir) {
            return Some(h);
        }
    }
    None
}

/// Waits until qlite.exe has settled as a file other than `started` (and not `failed`) and no
/// Preview is open, and returns it. None if it settles as the same file, or never settles.
fn due(exe: &Path, started: &FileId, failed: Option<&FileId>) -> Option<FileId> {
    loop {
        let new = settled(exe)?;
        if new.same_file(started) || failed == Some(&new) {
            return None;
        }
        if instance::viewer_window().is_none() && instance::pinned_windows().is_empty() {
            return Some(new);
        }
        std::thread::sleep(BUSY_WAIT);
    }
}

/// The file at `exe` once it has stayed as it is for [`SETTLE`]. None if it keeps changing, or
/// isn't there, for [`SETTLE_TRIES`] looks.
fn settled(exe: &Path) -> Option<FileId> {
    for _ in 0..SETTLE_TRIES {
        let before = look(exe);
        std::thread::sleep(SETTLE);
        let after = look(exe);
        if after.is_some() && before == after {
            return after;
        }
    }
    None
}

/// Starts the new Helper with the flags this one has, and returns its process id once it has
/// stayed up for [`CHILD_UP`].
fn restart(exe: &Path) -> Result<u32, String> {
    let mut cmd = Command::new(exe);
    // Our process id: the new Helper waits for this one to exit before it takes the lock.
    cmd.args(["--helper", "--restart", &std::process::id().to_string()]);
    if qlite::cli::debug_flag(&std::env::args().skip(1).collect::<Vec<_>>()) {
        cmd.arg("--debug");
    }
    let spawned = {
        let _spawning = super::low_spawn::spawn_lock();
        cmd.spawn()
    };
    let mut child = spawned.map_err(|e| format!("couldn't start the new qlite.exe: {e}"))?;
    let until = Instant::now() + CHILD_UP;
    while Instant::now() < until {
        if let Ok(Some(status)) = child.try_wait() {
            return Err(format!("the new qlite.exe stopped at once ({status})"));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(child.id())
}
