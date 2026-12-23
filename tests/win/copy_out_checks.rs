//! Windows checks of `src/win/copy_out.rs`, compiled into the binary's tests (see the
//! `#[path]` there): links and junctions skipped by handle, the held staging folder pinned,
//! the zone mark in its stream.

use super::*;
use std::fs;

/// A fresh folder under the temporary folder, removed afterwards (test files only).
struct Scratch(PathBuf);
impl Scratch {
    fn new(tag: &str) -> Scratch {
        let p = std::env::temp_dir().join(format!("qlite-copytest-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        Scratch(p)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn junction(link: &Path, target: &Path) {
    let ok = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(link).arg(target).output().unwrap().status.success();
    assert!(ok, "mklink /J failed");
}

fn kind(p: &Path) -> &'static str {
    match open_plain(p).unwrap() {
        Opened::File(_) => "file",
        Opened::Dir(_) => "dir",
        Opened::Skip => "skip",
        Opened::Sparse => "sparse",
    }
}

#[test]
fn links_junctions_and_hard_links_are_skipped_by_handle() {
    let s = Scratch::new("open");
    fs::create_dir(s.0.join("d")).unwrap();
    fs::write(s.0.join("f.txt"), b"f").unwrap();
    junction(&s.0.join("j"), &s.0.join("d"));
    fs::write(s.0.join("h1.txt"), b"h").unwrap();
    fs::hard_link(s.0.join("h1.txt"), s.0.join("h2.txt")).unwrap();
    assert_eq!(kind(&s.0.join("d")), "dir");
    assert_eq!(kind(&s.0.join("f.txt")), "file");
    assert_eq!(kind(&s.0.join("j")), "skip");
    assert_eq!(kind(&s.0.join("h1.txt")), "skip");
    assert_eq!(kind(&s.0.join("h2.txt")), "skip");
}

#[test]
fn the_copy_takes_only_plain_files_and_marks_them() {
    let s = Scratch::new("copy");
    let staging = s.0.join("staging");
    let secret = s.0.join("secret");
    fs::create_dir_all(staging.join("sub")).unwrap();
    fs::create_dir(&secret).unwrap();
    fs::write(secret.join("s.txt"), b"secret").unwrap();
    fs::write(staging.join("setup.exe"), b"MZ").unwrap();
    fs::write(staging.join("sub").join("doc.txt"), b"doc").unwrap();
    junction(&staging.join("sub").join("j"), &secret);
    fs::hard_link(secret.join("s.txt"), staging.join("hard.txt")).unwrap();
    let out = s.0.join("out");
    fs::create_dir(&out).unwrap();
    let mark = "[ZoneTransfer]\r\nZoneId=3\r\nHostUrl=https://example.com/a.zip\r\n";
    let c = copy_out::copy_into(&staging, &out, Some(mark), open_plain, copy_out::Volume::UNKNOWN).unwrap();
    assert_eq!(c, copy_out::Copied { files: 2, bytes: 5, ..Default::default() });
    assert!(!out.join("sub").join("j").exists());
    assert!(!out.join("hard.txt").exists());
    let stream = |p: &Path| fs::read_to_string(format!("{}:Zone.Identifier", p.display())).unwrap();
    assert_eq!(stream(&out.join("setup.exe")), mark);
    assert_eq!(stream(&out.join("sub").join("doc.txt")), mark);
    // And read back the way the Helper reads an archive's mark.
    assert_eq!(copy_out::read_origin(&out.join("setup.exe")), copy_out::Origin::Read(Some(mark.to_string())));
    assert_eq!(copy_out::read_origin(&secret.join("s.txt")), copy_out::Origin::Read(None));
}

#[test]
fn a_held_staging_folder_is_the_senders_and_cant_be_moved() {
    let pid = std::process::id();
    let archive = std::env::temp_dir().join(format!("qlite-archive-{pid}-98765"));
    let _ = fs::remove_dir_all(&archive);
    let staging = archive.join("out-1");
    fs::create_dir_all(&staging).unwrap();
    fs::write(staging.join("a.txt"), b"a").unwrap();
    assert!(hold_staging(&staging, pid + 1).is_none(), "another process's staging folder");
    let held = hold_staging(&staging, pid).expect("own staging folder");
    assert!(fs::rename(&staging, archive.join("out-2")).is_err(), "staging folder renamed while held");
    let moved = std::env::temp_dir().join(format!("qlite-archive-{pid}-98766"));
    assert!(fs::rename(&archive, &moved).is_err(), "folder above renamed while held");
    drop(held);
    assert!(fs::rename(&staging, archive.join("out-2")).is_ok());
    let _ = fs::remove_dir_all(&archive);
}

#[test]
fn a_staging_folder_reached_through_a_junction_is_refused() {
    let pid = std::process::id();
    let s = Scratch::new("junction");
    let elsewhere = s.0.join(format!("qlite-archive-{pid}-1"));
    fs::create_dir_all(elsewhere.join("out-1")).unwrap();
    let link = std::env::temp_dir().join(format!("qlite-archive-{pid}-98767"));
    let _ = fs::remove_dir(&link);
    junction(&link, &elsewhere);
    assert!(hold_staging(&link.join("out-1"), pid).is_none());
    let _ = fs::remove_dir(&link);
}

#[test]
fn the_destination_is_refused_inside_qlites_low_folder() {
    let s = Scratch::new("dest");
    assert!(hold_destination(&s.0).is_ok());
    if let Some(low) = super::super::low_dir().filter(|d| d.is_dir()) {
        assert!(hold_destination(&low).is_err());
    }
}
