//! qlite must never delete the user's files. The only deletes in the app are of the copies a
//! mail preview writes to its own new temp folder (`documents/mail/stack.rs`), the copy of a
//! file opened from an archive listing (`documents/listing.rs`, likewise), the two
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
                // The copy of a file opened from an archive, in its own new temp folder; see
                // the test below.
                || (path == "src/documents/listing.rs" && matches!(d, "remove_file" | "remove_dir("))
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

#[test]
fn an_archive_listing_deletes_only_the_copies_it_made() {
    let text = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/documents/listing.rs")).unwrap();
    // Every file is made with create_new in a folder made with create_dir, under a folder made
    // with create_dir: none of them can be something that was there before.
    assert_eq!(text.matches(".create_new(true).open(&file)").count(), 1, "a file opened from the listing");
    assert_eq!(text.matches(".create_new(true).open(&p)").count(), 1, "a file unpacked for Copy to");
    assert_eq!(text.matches("remove_file(").count(), 3, "the copy on Back, a copy that failed partway, and Made::clean");
    assert!(text.contains("impl Drop for TempCopy {\n    fn drop(&mut self) {\n        if !delete_copy(&self.0) {"), "Back deletes the file it opened");
    assert_eq!(text.matches("delete_copy(").count(), 3, "its definition, TempCopy's drop, and the second try");
    // What is tried again was a TempCopy's or an OwnFolder's own path, and nothing else.
    assert_eq!(text.matches(".push(Left::").count(), 2);
    assert_eq!(text.matches(".push(Left::Copy(self.0.clone()))").count(), 1, "from TempCopy's drop");
    assert_eq!(text.matches(".push(Left::Folder(self.0.clone()))").count(), 1, "from OwnFolder's drop");
    assert_eq!(text.matches("TempCopy(").count(), 2, "TempCopy's own definition, and the file open_inside just made");
    assert!(text.contains("Ok(file) => (self.open_copy(&file, at.all), Some(TempCopy(file))),"));
    assert!(text.contains("Ok(()) => Ok(file),\n                Err(e) => {\n                    let _ = std::fs::remove_file(&file);"), "a failed copy deletes only itself");
    // Copy to deletes only what it recorded in Made: the files it made with create_new and
    // the folders it made with create_dir.
    assert!(text.contains("fn clean(&mut self) {\n        for f in self.files.drain(..) {\n            let _ = std::fs::remove_file(f);"));
    assert_eq!(text.matches(".files.push(").count(), 1, "one place records a made file");
    assert!(text.contains("File::options().write(true).create_new(true).open(&p).ok().map(|f| (p, f))"), "and it made it with create_new");
    assert_eq!(text.matches(".dirs.push(").count(), 1, "one place records a made folder");
    assert!(text.contains("Ok(()) => job.made.lock().unwrap_or_else(|p| p.into_inner()).dirs.push(dir.clone()),"), "right after create_dir made it");
    // Folders are removed only when empty (remove_dir, never remove_dir_all).
    assert_eq!(text.matches("remove_dir(").count(), 6, "the copy's folder twice, the preview's folder three times, Made's folders once");
}

/// The files that may rename over, or write into, a path that might already exist, and what
/// keeps each from touching a file that isn't qlite's.
const REPLACERS: [(&str, &str); 5] = [
    // Renames only between names of qlite's own files, and overwrites a target only after
    // checking it is qlite's: an `.old` or `.swap` that starts with `MZ`, a LICENSE.txt or
    // THIRD-PARTY-NOTICES.txt that is qlite's, and `<name>.new-<pid>` made with `create_new`.
    ("src/update.rs", "rename"),
    // Writes the user's settings file, and its `settings.toml.new`, in the user's own folder.
    ("src/settings.rs", "rename+write"),
    // Sets qlite's own `qlite-debug.log` aside as `qlite-debug.old.log` past 10 MB.
    ("src/win/debug.rs", "rename"),
    // `open_checked`'s Replace cuts a file short only once the open file has passed the checks
    // (not a link, not a hard link); used for `qlite-error.log` in qlite's own log folder.
    ("src/win/trust.rs", "write"),
    // Renames `settings.toml.new` over the administrator's `settings.toml` in
    // `%ProgramData%\qlite`, both opened through `open_checked` (administrator-owned, no link)
    // first: only the administrator's own file is replaced.
    ("src/win/admin_window.rs", "rename"),
];

#[test]
fn the_app_replaces_only_files_it_owns() {
    let mut files = Vec::new();
    sources(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut files);
    for (path, text) in &files {
        let uses = |what: &str| match what {
            "rename" => text.contains("rename("),
            _ => text.contains("fs::write(") || text.contains("File::create(") || text.contains("set_len(0)"),
        };
        let allowed = REPLACERS.iter().find(|(p, _)| p == path).map_or("", |(_, kinds)| *kinds);
        assert!(!uses("rename") || allowed.contains("rename"), "{path} renames over a path: add it to REPLACERS only if it can't replace a file that isn't qlite's");
        assert!(!uses("write") || allowed.contains("write"), "{path} writes with fs::write or File::create (which truncate): use create_new, or add it to REPLACERS with why it is safe");
    }
    // The list is kept honest: every entry is a file that does what it says.
    for (path, kinds) in REPLACERS {
        let text = &files.iter().find(|(p, _)| p == path).unwrap_or_else(|| panic!("{path} is gone")).1;
        assert!(!kinds.contains("rename") || text.contains("rename("), "{path} no longer renames");
        assert!(!kinds.contains("write") || text.contains("fs::write(") || text.contains("File::create(") || text.contains("set_len(0)"), "{path} no longer writes");
    }
}
