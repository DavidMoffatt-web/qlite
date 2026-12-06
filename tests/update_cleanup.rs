//! After an update, the new Helper deletes the two `.old` files and nothing else.

mod support;

use qlite::update_cleanup::{remove_old, usable_dir, STALE};
use support::TempDir;

#[test]
fn only_the_two_old_files_go() {
    let dir = TempDir::new("cleanup");
    let keep = ["qlite.exe", "pdfium.dll", "settings.toml", "LICENSE.txt", "other.old", "qlite.exe.new", "qlite.exe.old.bak", "notes.txt"];
    for name in keep.iter().chain(STALE.iter()) {
        std::fs::write(dir.join(name), "x").unwrap();
    }
    assert!(remove_old(dir.path()));
    for name in keep {
        assert!(dir.join(name).exists(), "{name} must stay");
    }
    for name in STALE {
        assert!(!dir.join(name).exists(), "{name} should be gone");
    }
    // Nothing to delete is fine, and a folder with an `.old` name in the way is left alone.
    assert!(remove_old(dir.path()));
    std::fs::create_dir(dir.join(STALE[0])).unwrap();
    std::fs::write(dir.join(STALE[0]).join("inside"), "x").unwrap();
    assert!(!remove_old(dir.path()));
    assert!(dir.join(STALE[0]).join("inside").exists());
}

#[test]
fn only_a_full_path_is_a_folder_to_clean() {
    assert!(!usable_dir(std::path::Path::new("")), "exe_dir() is empty when the exe can't be found");
    assert!(!usable_dir(std::path::Path::new("bin")));
    assert!(!usable_dir(std::path::Path::new(".")));
    assert!(usable_dir(TempDir::new("cleanup-abs").path()));
}
