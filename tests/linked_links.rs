//! Links a previewed file makes to other files (`documents::linked`), through real folders:
//! symbolic links on the way are judged by where they lead.

mod support;

use qlite::documents::linked::{Check, Target, Trusted};
use support::TempDir;

#[cfg(unix)]
#[test]
fn a_symbolic_link_is_judged_by_its_target() {
    use std::os::unix::fs::symlink;
    let dir = TempDir::new("links");
    std::fs::create_dir_all(dir.join("doc")).unwrap();
    std::fs::create_dir_all(dir.join("pics")).unwrap();
    std::fs::write(dir.join("pics/a.png"), b"x").unwrap();
    // Local targets, relative or absolute, file or folder, are followed.
    symlink("../pics/a.png", dir.join("doc/rel.png")).unwrap();
    symlink(dir.join("pics"), dir.join("doc/pics")).unwrap();
    // A link to another computer is skipped like a link written in the file.
    symlink(r"\\evil\share\a.png", dir.join("doc/far.png")).unwrap();
    symlink("//evil2/share", dir.join("doc/far")).unwrap();
    // A loop ends.
    symlink("loop", dir.join("doc/loop")).unwrap();

    let check = Check::new(&dir.join("doc"), Trusted::default());
    assert_eq!(check.resolve("rel.png"), Target::Open(dir.join("doc/../pics/a.png")));
    assert_eq!(check.resolve("pics/a.png"), Target::Open(dir.join("pics/a.png")));
    assert_eq!(check.resolve("far.png"), Target::Skipped(r"\\evil".into()));
    assert_eq!(check.resolve("far/a.png"), Target::Skipped(r"\\evil2".into()));
    assert_eq!(check.resolve("loop"), Target::Never);
    assert_eq!(check.skipped(), vec![r"\\evil".to_string(), r"\\evil2".to_string()]);

    // A trusted server's link is looked for (missing from here, so not opened).
    let trusting = Check::new(&dir.join("doc"), Trusted { servers: vec!["evil".into()], this_file: Vec::new() });
    assert_eq!(trusting.resolve("far.png"), Target::Never);
    assert!(trusting.skipped().is_empty());
}
