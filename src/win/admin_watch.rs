//! The Helper following the administrator's settings file (`%ProgramData%\qlite\settings.toml`)
//! while it runs, so a change made in the administrator's settings window reaches every
//! signed-in user within a second or two, without anyone restarting qlite.
//!
//! One thread of 64 KB, asleep in `WaitForSingleObject` on a change notification: no polling,
//! nothing to do until something in that folder is written, renamed or has its permissions
//! changed. Then it waits half a second for the writer to finish (the file is written beside
//! and renamed over), reads the file the way every process does (`trust::admin_settings`, so
//! one an administrator doesn't own still counts for nothing), and only if what it honours
//! differs from last time asks the Helper to read its settings again. Without the folder it
//! watches `%ProgramData%` for folders appearing, so a file made after the Helper started is
//! picked up too. A folder that refuses change notifications just means no following: the
//! file is read again the next time qlite starts, as before.

use std::{path::Path, time::Duration};

use qlite::debug::Event as DebugEvent;
use windows::{
    core::PCWSTR,
    Win32::{
        Foundation::{HANDLE, WAIT_OBJECT_0},
        Storage::FileSystem::{
            FindCloseChangeNotification, FindFirstChangeNotificationW, FindNextChangeNotification, FILE_NOTIFY_CHANGE, FILE_NOTIFY_CHANGE_DIR_NAME,
            FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SECURITY,
        },
        System::Threading::{WaitForSingleObject, INFINITE},
    },
};

use super::{debug, trust};

/// How long after a change to read the file: the window writes `settings.toml.new` and
/// renames it over, two changes a moment apart.
const SETTLE: Duration = Duration::from_millis(500);

/// Starts following the administrator's file; `reload` is the Helper's own settings reload.
pub fn start(reload: fn()) {
    let Some(dir) = qlite::settings::admin_dir() else { return };
    let _ = std::thread::Builder::new().name("admin-watch".into()).stack_size(64 << 10).spawn(move || run(&dir, reload));
}

fn run(dir: &Path, reload: fn()) {
    let Some(parent) = dir.parent() else { return };
    let mut honoured = trust::admin_settings();
    loop {
        // The folder itself when it is there; else ProgramData, for the folder to appear.
        let there = dir.is_dir();
        let (target, filter) = if there {
            (dir, FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_SECURITY)
        } else {
            (parent, FILE_NOTIFY_CHANGE_DIR_NAME)
        };
        let Some(change) = watch(target, filter) else {
            debug::emit(|| DebugEvent::AdminWatchFailed);
            return;
        };
        loop {
            if unsafe { WaitForSingleObject(change, INFINITE) } != WAIT_OBJECT_0 {
                close(change);
                return;
            }
            std::thread::sleep(SETTLE);
            let now = trust::admin_settings();
            if now != honoured {
                honoured = now;
                debug::emit(|| DebugEvent::AdminSettingsChanged);
                reload();
            }
            // The folder came or went: watch the other place.
            if dir.is_dir() != there || unsafe { FindNextChangeNotification(change) }.is_err() {
                break;
            }
        }
        close(change);
    }
}

fn watch(dir: &Path, filter: FILE_NOTIFY_CHANGE) -> Option<HANDLE> {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(Some(0)).collect();
    unsafe { FindFirstChangeNotificationW(PCWSTR(wide.as_ptr()), false, filter) }.ok().filter(|h| !h.is_invalid())
}

fn close(change: HANDLE) {
    unsafe {
        let _ = FindCloseChangeNotification(change);
    }
}
