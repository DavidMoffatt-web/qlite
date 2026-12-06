//! qlite must never delete the user's files. The only deletes in the app are of the copies a
//! mail preview writes to its own new temp folder (`documents/mail/stack.rs`), the two
//! `.old` files an update leaves beside qlite.exe (`update_cleanup.rs`, which deletes those
//! names and no others), and the `.new-<pid>` temp copies a failed update made itself with
//! `create_new` (`update.rs`). This guards against a recursive delete, or a delete anywhere else,
//! creeping back in.
//!
//! Nor may qlite replace a file that isn't its own: `rename` replaces an existing target and
//! `fs::write` / `File::create` truncate one. The second test lists the only source files that
//! use them, and why each is safe.

use std::path::Path;

fn sources(dir: &Path, out: &mut Vec<(String, String)>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            sources(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            let rel = p.strip_prefix(env!("CARGO_MANIFEST_DIR")).unwrap().to_string_lossy().replace('\\', "/");
            out.push((rel, std::fs::read_to_string(&p).unwrap()));
        }
    }
}

#[test]
fn the_app_deletes_nothing_but_its_own_copies_and_stale_update_files() {
    let mut files = Vec::new();
    sources(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut files);
    assert!(!files.is_empty());
    let deletes = ["remove_dir_all", "remove_file", "remove_dir(", "DeleteFile", "RemoveDirectory", "SHFileOperation", "IFileOperation", "MoveFileEx"];
    for (path, text) in &files {
        for d in deletes {
            if !text.contains(d) {
                continue;
            }
            let allowed = (path == "src/documents/mail/stack.rs" && matches!(d, "remove_file" | "remove_dir("))
                // Only `remove_file`, and only in the one function that deletes `STALE`.
                || (path == "src/update_cleanup.rs" && d == "remove_file")
                // Only `remove_file`, and only of the temp copies the same install created.
                || (path == "src/update.rs" && d == "remove_file");
            assert!(allowed, "{path} uses {d}: qlite must not delete files");
        }
    }
}

#[test]
fn the_update_cleanup_has_one_delete_and_it_is_of_a_name_from_stale() {
    let text = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/update_cleanup.rs")).unwrap();
    assert_eq!(text.matches("remove_file(").count(), 1, "one call site");
    assert!(text.contains("for name in STALE {\n        match std::fs::remove_file(dir.join(name))"), "it deletes dir.join(name) for a name in STALE");
}

#[test]
fn an_install_deletes_only_the_temp_copies_it_created() {
    let text = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/update.rs")).unwrap();
    assert_eq!(text.matches("remove_file(").count(), 1, "one call site");
    assert!(text.contains("impl Drop for Made {\n    fn drop(&mut self) {\n        for path in &self.0 {\n            let _ = std::fs::remove_file(path);"), "it deletes only what Made holds");
    assert_eq!(text.matches("made.0.push(").count(), 1, "one place adds to Made");
    assert!(
        text.contains(".create_new(true).open(&path)?;\n            made.0.push(path.clone());"),
        "a path joins Made only once create_new has made that file"
    );
}

/// The files that may rename over, or write into, a path that might already exist, and what
/// keeps each from touching a file that isn't qlite's.
const REPLACERS: [(&str, &str); 4] = [
    // Renames only between names of qlite's own files, and overwrites a target only after
    // checking it is qlite's: an `.old` or `.swap` that starts with `MZ`, a LICENSE.txt or
    // THIRD-PARTY-NOTICES.txt that is qlite's, and `<name>.new-<pid>` made with `create_new`.
    ("src/update.rs", "rename"),
    // Writes the user's settings file, and its `settings.toml.new`, in the user's own folder.
    ("src/settings.rs", "rename+write"),
    // Sets qlite's own `qlite-debug.log` aside as `qlite-debug.old.log` past 10 MB.
    ("src/win/debug.rs", "rename"),
    // Writes `qlite-error.log` in qlite's own log folder.
    ("src/win/mod.rs", "write"),
];

#[test]
fn the_app_replaces_only_files_it_owns() {
    let mut files = Vec::new();
    sources(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut files);
    for (path, text) in &files {
        let uses = |what: &str| match what {
            "rename" => text.contains("rename("),
            _ => text.contains("fs::write(") || text.contains("File::create("),
        };
        let allowed = REPLACERS.iter().find(|(p, _)| p == path).map_or("", |(_, kinds)| *kinds);
        assert!(!uses("rename") || allowed.contains("rename"), "{path} renames over a path: add it to REPLACERS only if it can't replace a file that isn't qlite's");
        assert!(!uses("write") || allowed.contains("write"), "{path} writes with fs::write or File::create (which truncate): use create_new, or add it to REPLACERS with why it is safe");
    }
    // The list is kept honest: every entry is a file that does what it says.
    for (path, kinds) in REPLACERS {
        let text = &files.iter().find(|(p, _)| p == path).unwrap_or_else(|| panic!("{path} is gone")).1;
        assert!(!kinds.contains("rename") || text.contains("rename("), "{path} no longer renames");
        assert!(!kinds.contains("write") || text.contains("fs::write(") || text.contains("File::create("), "{path} no longer writes");
    }
}
