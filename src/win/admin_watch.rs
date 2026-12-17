//! The Helper following the administrator's settings file (`%ProgramData%\qlite\settings.toml`)
//! while it runs, so a change made in the administrator's settings window reaches every
//! signed-in user within a second or two, without anyone restarting qlite.
//!
//! One thread of 64 KB, asleep in `WaitForSingleObject` on a change notification: no polling,
//! nothing to do until something in that folder is written, renamed or has its permissions
//! changed. Then it waits half a second for the writer to finish (the file is written beside
//! and renamed over), reads the file the way every process does (`trust::read_admin_file`, so
//! one an administrator doesn't own still counts for nothing), and only if what it honours
//! differs from last time asks the Helper to read its settings again. What it read is held
//! (`trust::hold`) for the Helper's own reads, so starting a Viewer opens nothing; a file
//! that couldn't be read for a moment keeps what was honoured (`AdminFileState::after`).
//! Without the folder it watches `%ProgramData%` for folders appearing, so a file made after the Helper started is
//! picked up too. A folder that refuses change notifications just means no following: the
//! file is read again the next time qlite starts, as before.

use std::{path::Path, time::Duration};

use qlite::debug::Event as DebugEvent;
use qlite::settings::AdminFileState;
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

/// Starts following the administrator's file; `reload` is the Helper's own settings reload,
/// called when what it honours changed. `touched` is called when the file was written again
/// with the same text: the administrator window does that to make every user's qlite look at
/// the test users list again (after making the test copy, or on Save with the list unchanged).
pub fn start(reload: fn(), touched: fn()) {
    let Some(dir) = qlite::settings::admin_dir() else { return };
    let _ = std::thread::Builder::new().name("admin-watch".into()).stack_size(64 << 10).spawn(move || run(&dir, reload, touched));
}

fn run(dir: &Path, reload: fn(), touched: fn()) {
    let Some(parent) = dir.parent() else { return };
    let mut held = trust::read_admin_file();
    trust::hold(Some(held.clone()));
    // Any way out of here: the Helper reads the file itself again.
    struct Release;
    impl Drop for Release {
        fn drop(&mut self) {
            trust::hold(None);
        }
    }
    let _release = Release;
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
            let read = trust::read_admin_file();
            let now = read.clone().after(&held);
            if let AdminFileState::Ignored(why) = &read {
                if now != held {
                    debug::emit(|| DebugEvent::AdminSettingsIgnored { reason: why.reason() });
                } else if now.text().is_some() {
                    debug::emit(|| DebugEvent::AdminSettingsKept { reason: why.reason() });
                }
            }
            if now != held {
                let reload_needed = now.text() != held.text();
                held = now;
                trust::hold(Some(held.clone()));
                if reload_needed {
                    debug::emit(|| DebugEvent::AdminSettingsChanged);
                    reload();
                }
            } else if now.text().is_some() {
                touched();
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
