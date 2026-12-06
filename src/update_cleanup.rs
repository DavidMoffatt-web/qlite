//! The one place qlite deletes anything of its own making outside a mail preview's temp copies:
//! the two `.old` files an update leaves beside qlite.exe. An update renames the running
//! `qlite.exe` and `pdfium.dll` aside (they can't be overwritten in use) and the new Helper,
//! once it is up, removes them. Only these two names, in the folder of the running exe,
//! errors ignored. `tests/file_safety.rs` allows deleting in this file and nowhere else.
//!
//! Only after a user's own Update now. The Helper that Update now's settings window waits for
//! finds [`INTENT`] held; an administrator's `--admin-update` (or a plain start) never makes
//! it, so on a shared copy the one previous version stays for `--admin-update --rollback`,
//! even where a user could delete it.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

/// The session-local named mutex Update now holds while the Helper it started takes over: the
/// sign that this update is the user's own and its `.old` files are theirs to clean up.
pub const INTENT: &str = "Local\\qlite-clean-old";

/// Exactly the files [`remove_old`] may delete.
pub const STALE: [&str; 2] = ["qlite.exe.old", "pdfium.dll.old"];

/// How long to wait before the second try, for an old copy a pinned Preview still runs from.
const RETRY_AFTER: Duration = Duration::from_secs(5);

/// Deletes the [`STALE`] files in `dir` if they exist. True when none is left.
pub fn remove_old(dir: &Path) -> bool {
    let mut left = false;
    for name in STALE {
        match std::fs::remove_file(dir.join(name)) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => left = true,
        }
    }
    !left
}

/// Whether `dir` can be trusted to be qlite's folder: a full path, not the empty one the exe's
/// folder becomes when it can't be found (which would make `.old` names relative to wherever
/// the process happens to be).
pub fn usable_dir(dir: &Path) -> bool {
    !dir.as_os_str().is_empty() && dir.is_absolute()
}

/// After the Helper is up: [`remove_old`] on a small thread of its own, once more after a few
/// seconds if a file was still in use. Costs the Helper no memory once it ends. Does nothing
/// unless `dir` is [`usable_dir`].
pub fn start(dir: PathBuf) {
    if !usable_dir(&dir) {
        return;
    }
    let _ = std::thread::Builder::new().name("stale-update-files".into()).stack_size(128 << 10).spawn(move || {
        if !remove_old(&dir) {
            std::thread::sleep(RETRY_AFTER);
            remove_old(&dir);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cleanup_sign_is_session_local_so_one_user_cannot_set_it_for_another() {
        assert!(INTENT.starts_with("Local\\"));
    }

    #[test]
    fn only_the_two_old_copies_of_the_swapped_programs_are_ever_deleted() {
        assert_eq!(STALE, ["qlite.exe.old", "pdfium.dll.old"]);
        for name in STALE {
            let stem = name.strip_suffix(".old").unwrap();
            assert!(crate::update::FILES.contains(&stem), "{name} must be the old copy of one of the update's files");
            assert!(!name.contains(['/', '\\']), "{name} must be a bare file name");
        }
    }
}
