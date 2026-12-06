//! The one way a Viewer writes the settings file, and the lock every writer holds.

use std::path::Path;

use windows::{
    core::PCWSTR,
    Win32::{
        Foundation::{CloseHandle, WAIT_ABANDONED, WAIT_OBJECT_0},
        System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject},
    },
};

use qlite::handover::{save_message, SAVE_SETTING, VIEW};
use qlite::settings::{self, Change};

/// Makes `change` in the settings file. The Helper writes it when one is running: a
/// sandboxed Viewer can't, and one writer keeps saves in order and off this window's thread.
/// With no Helper (or one that didn't take it), an unsandboxed Viewer writes the file itself.
pub fn save(change: Change) {
    if let (Some(helper), Some(data)) = (super::instance::helper_window(), save_message(&change)) {
        if super::instance::send(helper, SAVE_SETTING, Some(Path::new(&data))) {
            return;
        }
    }
    if super::sandbox::active() {
        return;
    }
    if let Some(path) = settings::default_path() {
        // Never a value the administrator's file sets, as when the Helper saves.
        let edits = settings::unlocked(change.edits(), &super::locked_keys());
        let _ = locked(|| settings::save_edits(&path, &edits));
    }
    // No Helper to tell the other Previews (it does when there is one): tell them here.
    if let (Change::View(..), Some(data)) = (&change, save_message(&change)) {
        for hwnd in super::instance::viewer_window().into_iter().chain(super::instance::pinned_windows()) {
            super::instance::send(hwnd, VIEW, Some(Path::new(&data)));
        }
    }
}

/// Runs `f`, a read, change and write of the settings file, holding the session's settings
/// lock ([`settings::SETTINGS_LOCK`]), so the Helper and the settings window never interleave
/// two saves and lose one. Waits up to two seconds for the other writer; after that, or if
/// the lock can't be made, it saves anyway rather than drop the user's change.
pub fn locked<R>(f: impl FnOnce() -> R) -> R {
    let name: Vec<u16> = settings::SETTINGS_LOCK.encode_utf16().chain(Some(0)).collect();
    let Ok(mutex) = (unsafe { CreateMutexW(None, false, PCWSTR(name.as_ptr())) }) else {
        return f();
    };
    let wait = unsafe { WaitForSingleObject(mutex, 2000) };
    let held = wait == WAIT_OBJECT_0 || wait == WAIT_ABANDONED;
    let out = f();
    unsafe {
        if held {
            let _ = ReleaseMutex(mutex);
        }
        let _ = CloseHandle(mutex);
    }
    out
}
