//! A Helper moving to the copy of qlite its user belongs on, on a shared host with a test
//! copy (see `qlite::test_copy`): a user on the administrator's `test_users` list runs the
//! test copy, everyone else the main one. Looked at once the Helper is up and again whenever
//! the administrator's file changes (`admin_watch.rs`), so taking a user on or off the list
//! moves them within seconds, once their Previews close. Usually nothing to do: one read of
//! a file already read, and no thread unless a move is due.

use std::sync::atomic::{AtomicBool, Ordering};

use qlite::debug::Event as DebugEvent;

use super::{debug, self_watch, trust};

/// A move is under way (waiting for Previews to close): a second look starts nothing.
static MOVING: AtomicBool = AtomicBool::new(false);

/// Moves this Helper to the other copy if the list says it belongs there; `exit` makes it
/// exit once the other one is up.
pub fn check(exit: fn()) {
    // Only an administrator's file can move anyone: without one, every copy stays put.
    let file = trust::admin_file();
    let Some(admin) = file.text() else { return };
    let Some(here) = std::env::current_exe().ok().and_then(|e| e.parent().map(std::path::Path::to_path_buf)) else { return };
    let users = qlite::test_copy::users(admin);
    let var = |name| std::env::var(name).unwrap_or_default();
    let listed = qlite::test_copy::listed(&users, &var("USERDOMAIN"), &var("USERNAME"));
    let Some(dir) = qlite::test_copy::move_to(&here, listed, qlite::test_copy::has_exe) else { return };
    // Both copies' folders must be ones only administrators can change; otherwise stay put.
    if !trust::admin_only_folder(&here) || !trust::admin_only_folder(&dir) {
        debug::emit(|| DebugEvent::CopyMoveSkipped { reason: "a copy's folder isn't locked down to administrators" });
        return;
    }
    if MOVING.swap(true, Ordering::Relaxed) {
        return;
    }
    let _ = std::thread::Builder::new().name("copy-move".into()).stack_size(64 << 10).spawn(move || {
        let exe = dir.join("qlite.exe");
        let shown = exe.display();
        debug::emit(|| DebugEvent::CopyMove { to: &shown });
        if !self_watch::hand_over(&exe, exit) {
            MOVING.store(false, Ordering::Relaxed);
        }
    });
}
