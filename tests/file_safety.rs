//! qlite must never delete the user's files. The only deletes in the app are of the copies a
//! mail preview writes to its own new temp folder (`documents/mail/stack.rs`). This guards
//! against a recursive delete, or a delete anywhere else, creeping back in.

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
fn the_app_deletes_nothing_but_its_own_attachment_copies() {
    let mut files = Vec::new();
    sources(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut files);
    assert!(!files.is_empty());
    let deletes = ["remove_dir_all", "remove_file", "remove_dir(", "DeleteFile", "RemoveDirectory", "SHFileOperation", "IFileOperation", "MoveFileEx"];
    for (path, text) in &files {
        for d in deletes {
            if !text.contains(d) {
                continue;
            }
            let allowed = path == "src/documents/mail/stack.rs" && matches!(d, "remove_file" | "remove_dir(");
            assert!(allowed, "{path} uses {d}: qlite must not delete files");
        }
    }
}
