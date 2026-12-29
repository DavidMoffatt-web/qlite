//! Updating: the newest tag from the `releases/latest` redirect, version order, the checksum
//! file, picking the four files out of the release zip, and swapping them into place.

mod support;

use qlite::update::{
    append_log, asset_present, needed_assets, digest_for, entry_is_safe, extract, extract_any, install, is_newer, log_line, open_local, pick_entries, resolve_location, rollback, sha256, split_https,
    tag_from_location, utc, verify, version_from_entries, feedback_url, newest_in_feed, Channel, FileId, InstallError, LogEntry, Pre, RollbackError, Version,
};
use qlite::update;
use support::{write_zip, TempDir};

fn hex(d: [u8; 32]) -> String {
    d.iter().map(|b| format!("{b:02x}")).collect()
}

fn v(a: u32, b: u32, c: u32) -> Version {
    Version(a, b, c, None)
}

#[test]
fn sha256_matches_the_published_test_vectors() {
    assert_eq!(hex(sha256(b"")), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
    assert_eq!(hex(sha256(b"abc")), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    assert_eq!(
        hex(sha256(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq")),
        "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
    );
    // 55, 56 and 64 bytes straddle the padding's one-block and two-block cases.
    assert_eq!(hex(sha256(&[b'a'; 55])), "9f4390f8d30c2dd92ec9f095b65e2b9ae9b0a925a5258e241c9f1e910f734318");
    assert_eq!(hex(sha256(&[b'a'; 56])), "b35439a4ac6f0948b6d6f9e3c6af0f5f590ce20f1bde7090ef7970686ec6738a");
    assert_eq!(hex(sha256(&[b'a'; 64])), "ffe054fe7ae0cb6dc65c3af9b61d5209f439851db43d0ba5997337df154668eb");
    assert_eq!(hex(sha256(&vec![b'a'; 1_000_000])), "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0");
}

#[test]
fn versions_compare_by_number_not_by_text() {
    assert_eq!(Version::parse("0.10.2"), Some(v(0, 10, 2)));
    assert!(v(0, 10, 0) > v(0, 9, 9));
    assert!(v(1, 0, 0) > v(0, 99, 99));
    for bad in ["", "1", "1.2", "1.2.3.4", "v1.2.3", "1.2.x", "1.2.3-rc1", "1..3", "-1.2.3", "1.2.99999999999"] {
        assert_eq!(Version::parse(bad), None, "{bad:?}");
    }
    assert_eq!(v(0, 1, 3).to_string(), "0.1.3");
    assert_eq!(v(0, 2, 0).zip_name(), "qlite-0.2.0-win-x64.zip");
    assert_eq!(
        v(0, 2, 0).asset_url("SHA256SUMS.txt"),
        "https://github.com/DavidMoffatt-web/qlite/releases/download/v0.2.0/SHA256SUMS.txt"
    );
}

#[test]
fn only_a_strictly_newer_release_offers_an_update() {
    let now = Version::current().expect("Cargo.toml's version is x.y.z");
    assert!(!is_newer(now));
    assert!(is_newer(Version(now.0, now.1, now.2 + 1, None)));
    assert!(is_newer(Version(now.0 + 1, 0, 0, None)));
    if now.2 > 0 {
        assert!(!is_newer(Version(now.0, now.1, now.2 - 1, None)));
    }
}

#[test]
fn the_tag_comes_from_the_redirect_location() {
    let abs = "https://github.com/DavidMoffatt-web/qlite/releases/tag/v0.2.0";
    assert_eq!(tag_from_location(abs), Some(v(0, 2, 0)));
    assert_eq!(tag_from_location("/DavidMoffatt-web/qlite/releases/tag/v0.2.0"), Some(v(0, 2, 0)));
    assert_eq!(tag_from_location(&format!("{abs}?expanded=true")), Some(v(0, 2, 0)));
    assert_eq!(tag_from_location(&abs.to_lowercase()), Some(v(0, 2, 0)), "GitHub's paths aren't case-sensitive");
    for bad in [
        "",
        "https://github.com/DavidMoffatt-web/qlite/releases",
        "https://github.com/DavidMoffatt-web/qlite/releases/tag/0.2.0",
        "https://github.com/DavidMoffatt-web/qlite/releases/tag/v0.2.0-rc1",
        "https://github.com/DavidMoffatt-web/qlite/releases/tag/v0.2.0/extra",
        "https://github.com/someone-else/qlite/releases/tag/v0.2.0",
        "http://github.com/DavidMoffatt-web/qlite/releases/tag/v0.2.0",
        "https://evil.example/DavidMoffatt-web/qlite/releases/tag/v0.2.0",
        "https://github.com.evil.example/DavidMoffatt-web/qlite/releases/tag/v0.2.0",
        "DavidMoffatt-web/qlite/releases/tag/v0.2.0",
    ] {
        assert_eq!(tag_from_location(bad), None, "{bad:?}");
    }
}

#[test]
fn redirects_are_followed_only_over_https() {
    let from = "https://github.com/DavidMoffatt-web/qlite/releases/download/v0.2.0/x.zip";
    assert_eq!(resolve_location(from, "https://release-assets.githubusercontent.com/a?b=c").as_deref(), Some("https://release-assets.githubusercontent.com/a?b=c"));
    assert_eq!(resolve_location(from, "/other/path?x=1").as_deref(), Some("https://github.com/other/path?x=1"));
    for bad in ["http://objects.githubusercontent.com/a", "//evil.example/a", "ftp://x/a", "relative/path", ""] {
        assert_eq!(resolve_location(from, bad), None, "{bad:?}");
    }
    assert_eq!(split_https("https://github.com/a/b?c=d#frag"), Some(("github.com", "/a/b?c=d")));
    assert_eq!(split_https("https://github.com"), Some(("github.com", "/")));
    for bad in ["http://github.com/a", "https://github.com:8443/a", "https://user@github.com/a", "https:///a", "github.com/a", "https://github.com?x"] {
        assert_eq!(split_https(bad), None, "{bad:?}");
    }
}

#[test]
fn the_checksum_file_is_read_by_exact_file_name() {
    let zip = [0xab_u8; 32];
    let other = [0x01_u8; 32];
    let text = format!("{}  qlite-0.2.0-win-x64.zip.sig\n{}  qlite-0.2.0-win-x64.zip\r\n{} *qlite-0.2.1-win-x64.zip\n", hex(other), hex(zip), hex(other));
    assert_eq!(digest_for(&text, "qlite-0.2.0-win-x64.zip"), Some(zip));
    assert_eq!(digest_for(&text, "qlite-0.2.1-win-x64.zip"), Some(other), "binary-mode marker");
    assert_eq!(digest_for(&text, "qlite-0.3.0-win-x64.zip"), None);
    assert_eq!(digest_for("abcd  qlite-0.2.0-win-x64.zip", "qlite-0.2.0-win-x64.zip"), None, "short digest");
    assert_eq!(digest_for(&format!("{}  qlite-0.2.0-win-x64.zip", "zz".repeat(32)), "qlite-0.2.0-win-x64.zip"), None, "not hex");
}

#[test]
fn zip_entry_names_that_leave_the_archive_are_unsafe() {
    for ok in ["qlite-0.2.0/qlite.exe", "qlite-0.2.0/", "a/b/c.txt"] {
        assert!(entry_is_safe(ok), "{ok:?}");
    }
    for bad in ["", "/qlite.exe", "../qlite.exe", "qlite-0.2.0/../../x", "a/./b", "a//b", "a\\b", "..\\x", "C:/x", "C:x", "qlite.exe:stream", "a\0b"] {
        assert!(!entry_is_safe(bad), "{bad:?}");
    }
}

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

const FULL: [&str; 7] = [
    "qlite-0.2.0/",
    "qlite-0.2.0/qlite.exe",
    "qlite-0.2.0/pdfium.dll",
    "qlite-0.2.0/THIRD-PARTY-NOTICES.txt",
    "qlite-0.2.0/LICENSE.txt",
    "qlite-0.2.0/settings.toml",
    "qlite-0.2.0/sub/qlite.exe",
];

#[test]
fn only_the_four_named_files_are_picked() {
    let picked = pick_entries(&names(&FULL), v(0, 2, 0)).unwrap();
    assert_eq!(picked, vec![(1, "qlite.exe"), (2, "pdfium.dll"), (3, "THIRD-PARTY-NOTICES.txt"), (4, "LICENSE.txt")]);
    // The notices may be missing; the programs may not.
    assert_eq!(pick_entries(&names(&["qlite-0.2.0/qlite.exe", "qlite-0.2.0/pdfium.dll"]), v(0, 2, 0)).unwrap().len(), 2);
    assert!(pick_entries(&names(&["qlite-0.2.0/qlite.exe"]), v(0, 2, 0)).is_err());
    assert!(pick_entries(&names(&["qlite-0.2.0/pdfium.dll"]), v(0, 2, 0)).is_err());
    // A zip for another version, or with the files at another depth, gives nothing to install.
    assert!(pick_entries(&names(&FULL), v(0, 3, 0)).is_err());
    assert!(pick_entries(&names(&["qlite.exe", "pdfium.dll"]), v(0, 2, 0)).is_err());
    assert!(pick_entries(&names(&["qlite-0.2.0/qlite.exe", "qlite-0.2.0/qlite.exe", "qlite-0.2.0/pdfium.dll"]), v(0, 2, 0)).is_err());
}

#[test]
fn one_path_traversal_entry_refuses_the_whole_archive() {
    let mut list = FULL.to_vec();
    list.push("qlite-0.2.0/../../Windows/evil.dll");
    let err = pick_entries(&names(&list), v(0, 2, 0)).unwrap_err();
    assert!(err.contains("unsafe"), "{err}");
    let mut list = FULL.to_vec();
    list.push("..\\evil.dll");
    assert!(pick_entries(&names(&list), v(0, 2, 0)).is_err());
}

fn release_zip(dir: &TempDir, entries: &[(&str, &[u8])]) -> Vec<u8> {
    let path = dir.join("release.zip");
    write_zip(&path, entries);
    std::fs::read(path).unwrap()
}

#[test]
fn the_release_zip_is_read_into_memory() {
    let dir = TempDir::new("update-zip");
    let bytes = release_zip(
        &dir,
        &[
            ("qlite-0.2.0/qlite.exe", b"MZ exe"),
            ("qlite-0.2.0/pdfium.dll", b"MZ dll"),
            ("qlite-0.2.0/THIRD-PARTY-NOTICES.txt", b"notices"),
            ("qlite-0.2.0/LICENSE.txt", b"licence"),
            ("qlite-0.2.0/settings.toml", b"never installed"),
        ],
    );
    let files = extract(&bytes, v(0, 2, 0)).unwrap();
    let names: Vec<&str> = files.iter().map(|(n, _)| *n).collect();
    assert_eq!(names, ["qlite.exe", "pdfium.dll", "THIRD-PARTY-NOTICES.txt", "LICENSE.txt"]);
    assert_eq!(files[0].1, b"MZ exe");

    assert!(extract(b"not a zip", v(0, 2, 0)).is_err());
    let not_a_program = release_zip(&dir, &[("qlite-0.2.0/qlite.exe", b"#!/bin/sh"), ("qlite-0.2.0/pdfium.dll", b"MZ")]);
    assert!(extract(&not_a_program, v(0, 2, 0)).unwrap_err().contains("isn't a Windows program"));
    let traversal = release_zip(&dir, &[("qlite-0.2.0/qlite.exe", b"MZ"), ("qlite-0.2.0/pdfium.dll", b"MZ"), ("qlite-0.2.0/../x", b"x")]);
    assert!(extract(&traversal, v(0, 2, 0)).is_err());
}

fn installed(dir: &TempDir) -> TempDir {
    for (name, body) in [("qlite.exe", "MZ old exe"), ("pdfium.dll", "MZ old dll"), ("LICENSE.txt", "GNU GENERAL PUBLIC LICENSE old"), ("settings.toml", "mine")] {
        std::fs::write(dir.join(name), body).unwrap();
    }
    TempDir::new("update-unused")
}

fn files() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("qlite.exe", b"MZ new exe".to_vec()),
        ("pdfium.dll", b"MZ new dll".to_vec()),
        ("THIRD-PARTY-NOTICES.txt", b"new notices".to_vec()),
        ("LICENSE.txt", b"new licence".to_vec()),
    ]
}

fn read(dir: &TempDir, name: &str) -> String {
    std::fs::read_to_string(dir.join(name)).unwrap_or_else(|e| format!("<{e}>"))
}

#[test]
fn an_install_swaps_the_four_files_and_touches_nothing_else() {
    let dir = TempDir::new("update-install");
    let _ = installed(&dir);
    install(dir.path(), &files()).unwrap();
    assert_eq!(read(&dir, "qlite.exe"), "MZ new exe");
    assert_eq!(read(&dir, "pdfium.dll"), "MZ new dll");
    assert_eq!(read(&dir, "THIRD-PARTY-NOTICES.txt"), "new notices");
    assert_eq!(read(&dir, "LICENSE.txt"), "new licence");
    assert_eq!(read(&dir, "qlite.exe.old"), "MZ old exe");
    assert_eq!(read(&dir, "pdfium.dll.old"), "MZ old dll");
    assert_eq!(read(&dir, "settings.toml"), "mine");
    let mut left: Vec<String> = std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    left.sort();
    assert_eq!(left, ["LICENSE.txt", "THIRD-PARTY-NOTICES.txt", "pdfium.dll", "pdfium.dll.old", "qlite-update.lock", "qlite.exe", "qlite.exe.old", "settings.toml"]);

    // An older .old is replaced by the next update.
    install(dir.path(), &[("qlite.exe", b"MZ newer exe".to_vec()), ("pdfium.dll", b"MZ newer dll".to_vec())]).unwrap();
    assert_eq!((read(&dir, "qlite.exe").as_str(), read(&dir, "qlite.exe.old").as_str()), ("MZ newer exe", "MZ new exe"));
}

#[test]
fn a_failed_swap_puts_the_old_program_files_back() {
    let dir = TempDir::new("update-rollback");
    let _ = installed(&dir);
    // pdfium.dll can't move aside (a folder stands in, which can't take a file's name), after
    // qlite.exe moved aside.
    std::fs::remove_file(dir.join("pdfium.dll")).unwrap();
    std::fs::create_dir(dir.join("pdfium.dll")).unwrap();
    std::fs::write(dir.join("pdfium.dll.old"), "MZ before").unwrap();
    let err = install(dir.path(), &files()).unwrap_err();
    assert!(matches!(err, InstallError::Failed(_)), "{err:?}");
    assert_eq!(read(&dir, "qlite.exe"), "MZ old exe");
    assert_eq!(read(&dir, "pdfium.dll.old"), "MZ before");
    // The documents are only put in place once the programs are: they are as they were.
    assert_eq!(read(&dir, "LICENSE.txt"), "GNU GENERAL PUBLIC LICENSE old");
    assert!(!dir.join("THIRD-PARTY-NOTICES.txt").exists());
    // No temp copy is left behind (each could be tens of MB).
    let temps: Vec<String> =
        std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).filter(|n| n.contains(".new-")).collect();
    assert!(temps.is_empty(), "{temps:?}");
}

#[test]
fn an_old_file_that_is_not_a_program_stops_the_install_before_anything_changes() {
    let dir = TempDir::new("update-old-junk");
    let _ = installed(&dir);
    std::fs::write(dir.join("pdfium.dll.old"), "my notes").unwrap();
    let err = install(dir.path(), &files()).unwrap_err();
    assert!(matches!(&err, InstallError::Failed(m) if m.contains("pdfium.dll.old") && m.contains("nothing was changed")), "{err:?}");
    assert_eq!(read(&dir, "pdfium.dll.old"), "my notes");
    assert_eq!((read(&dir, "qlite.exe").as_str(), read(&dir, "pdfium.dll").as_str()), ("MZ old exe", "MZ old dll"));
    assert!(!dir.join("qlite.exe.old").exists(), "nothing moved aside");
    assert!(std::fs::read_dir(dir.path()).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().contains(".new")), "nothing written");
    // A real old program is replaced.
    std::fs::write(dir.join("pdfium.dll.old"), "MZ older").unwrap();
    install(dir.path(), &files()).unwrap();
    assert_eq!(read(&dir, "pdfium.dll.old"), "MZ old dll");
}

#[test]
fn a_licence_or_notices_file_that_is_not_qlites_is_left_alone() {
    let dir = TempDir::new("update-texts");
    let _ = installed(&dir);
    std::fs::write(dir.join("LICENSE.txt"), "My own licence for something else").unwrap();
    std::fs::write(dir.join("THIRD-PARTY-NOTICES.txt"), "Acme thanks its suppliers").unwrap();
    let left = install(dir.path(), &files()).unwrap();
    assert_eq!(left.len(), 2, "{left:?}");
    assert_eq!(read(&dir, "LICENSE.txt"), "My own licence for something else");
    assert_eq!(read(&dir, "THIRD-PARTY-NOTICES.txt"), "Acme thanks its suppliers");
    assert_eq!(read(&dir, "qlite.exe"), "MZ new exe", "the programs are updated all the same");
    assert!(std::fs::read_dir(dir.path()).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().contains(".new")), "no stray temp files");
    // qlite's own are replaced (and a missing one is put in place).
    std::fs::write(dir.join("THIRD-PARTY-NOTICES.txt"), "Third-party notices for qlite").unwrap();
    std::fs::write(dir.join("LICENSE.txt"), "\n  GNU GENERAL PUBLIC LICENSE\n Version 3").unwrap();
    assert!(install(dir.path(), &files()).unwrap().is_empty());
    assert_eq!((read(&dir, "THIRD-PARTY-NOTICES.txt").as_str(), read(&dir, "LICENSE.txt").as_str()), ("new notices", "new licence"));
}

#[test]
fn the_temp_copy_is_a_new_file_per_process_and_an_existing_one_is_never_overwritten() {
    let dir = TempDir::new("update-new");
    let _ = installed(&dir);
    std::fs::write(dir.join("qlite.exe.new"), "someone's").unwrap();
    std::fs::write(dir.join("qlite.exe.new-1"), "left over").unwrap();
    install(dir.path(), &files()).unwrap();
    assert_eq!((read(&dir, "qlite.exe.new").as_str(), read(&dir, "qlite.exe.new-1").as_str()), ("someone's", "left over"));
    // The same name already there (a process id reused): refused, nothing replaced.
    let dir = TempDir::new("update-new-clash");
    let _ = installed(&dir);
    std::fs::write(dir.join(&format!("pdfium.dll.new-{}", std::process::id())), "clash").unwrap();
    assert!(matches!(install(dir.path(), &files()), Err(InstallError::Failed(_))));
    assert_eq!((read(&dir, "qlite.exe").as_str(), read(&dir, "pdfium.dll").as_str()), ("MZ old exe", "MZ old dll"));
    // The temp copy it had already written is gone again; the one in its way is left alone.
    assert!(!dir.join(&format!("qlite.exe.new-{}", std::process::id())).exists());
    assert_eq!(read(&dir, &format!("pdfium.dll.new-{}", std::process::id())), "clash");
}

#[test]
fn only_qlites_own_text_files_count_as_theirs_to_replace() {
    use qlite::update::text_file_is_qlites as ours;
    assert!(ours("LICENSE.txt", b"GNU GENERAL PUBLIC LICENSE\nVersion 3"));
    assert!(ours("LICENSE.txt", b"\xEF\xBB\xBF  \r\nGNU GENERAL PUBLIC LICENSE"));
    assert!(!ours("LICENSE.txt", b"MIT License"));
    assert!(!ours("LICENSE.txt", b""));
    assert!(ours("THIRD-PARTY-NOTICES.txt", b"qlite includes ..."));
    assert!(ours("THIRD-PARTY-NOTICES.txt", b"Notices for QLite"));
    assert!(!ours("THIRD-PARTY-NOTICES.txt", b"Acme notices"));
    assert!(!ours("settings.toml", b"qlite"));
}

#[test]
fn an_install_refuses_a_file_that_is_not_one_of_the_four() {
    let dir = TempDir::new("update-names");
    let err = install(dir.path(), &[("settings.toml", b"x".to_vec())]).unwrap_err();
    assert!(matches!(err, InstallError::Failed(_)));
    assert!(!dir.join("settings.toml").exists() && std::fs::read_dir(dir.path()).unwrap().count() == 0);
    assert!(install(dir.path(), &[("../x", b"x".to_vec())]).is_err());
}

// The administrator's update: a local zip, rolling back, and the log.

#[test]
fn the_version_comes_from_the_zips_one_top_folder() {
    assert_eq!(version_from_entries(&names(&FULL)), Ok(v(0, 2, 0)));
    assert_eq!(version_from_entries(&names(&["qlite-10.20.30/qlite.exe"])), Ok(v(10, 20, 30)));
    for bad in [
        names(&[]),
        names(&["qlite.exe", "pdfium.dll"]),
        names(&["qlite-0.2/qlite.exe"]),
        names(&["qlite-v0.2.0/qlite.exe"]),
        names(&["qlite-0.2.0/qlite.exe", "qlite-0.3.0/pdfium.dll"]),
        names(&["other-0.2.0/qlite.exe"]),
        names(&["qlite-0.2.0/qlite.exe", "../evil"]),
    ] {
        assert!(version_from_entries(&bad).is_err(), "{bad:?}");
    }
    let dir = TempDir::new("update-any");
    let bytes = release_zip(&dir, &[("qlite-0.4.1/qlite.exe", b"MZ a"), ("qlite-0.4.1/pdfium.dll", b"MZ b")]);
    let (version, files) = extract_any(&bytes).unwrap();
    assert_eq!((version, files.len()), (v(0, 4, 1), 2));
}

/// A release folder with `qlite-0.2.0-win-x64.zip` and the sums file `sums` says.
fn release_folder(tag: &str, sums: impl Fn(&[u8]) -> String) -> (TempDir, std::path::PathBuf) {
    let dir = TempDir::new(tag);
    let zip = dir.join("qlite-0.2.0-win-x64.zip");
    write_zip(&zip, &[("qlite-0.2.0/qlite.exe", b"MZ exe"), ("qlite-0.2.0/pdfium.dll", b"MZ dll"), ("qlite-0.2.0/LICENSE.txt", b"licence")]);
    let bytes = std::fs::read(&zip).unwrap();
    std::fs::write(dir.join("SHA256SUMS.txt"), sums(&bytes)).unwrap();
    (dir, zip)
}

#[test]
fn a_local_zip_is_installed_only_when_its_sums_line_matches() {
    let (_dir, zip) = release_folder("update-local", |b| format!("{}  qlite-0.2.0-win-x64.zip\n", hex(sha256(b))));
    let (version, files) = open_local(&zip).unwrap();
    assert_eq!(version, v(0, 2, 0));
    assert_eq!(files.iter().map(|(n, _)| *n).collect::<Vec<_>>(), ["qlite.exe", "pdfium.dll", "LICENSE.txt"]);

    // Wrong digest, another file's line, no line at all: refused.
    let (_d, bad) = release_folder("update-local-bad", |_| format!("{}  qlite-0.2.0-win-x64.zip\n", hex([7; 32])));
    assert!(open_local(&bad).unwrap_err().contains("doesn't match"), "wrong digest");
    let (_d, other) = release_folder("update-local-other", |b| format!("{}  qlite-0.9.9-win-x64.zip\n", hex(sha256(b))));
    assert!(open_local(&other).unwrap_err().contains("doesn't list"), "another file's line");
    let (_d, none) = release_folder("update-local-none", |_| String::new());
    assert!(open_local(&none).is_err());

    // No SHA256SUMS.txt beside the zip: refused, whatever the zip holds.
    let (dir, lone) = release_folder("update-local-lone", |b| format!("{}  qlite-0.2.0-win-x64.zip\n", hex(sha256(b))));
    std::fs::rename(dir.join("SHA256SUMS.txt"), dir.join("elsewhere.txt")).unwrap();
    let err = open_local(&lone).unwrap_err();
    assert!(err.contains("SHA256SUMS.txt"), "{err}");
    assert!(open_local(&dir.join("missing.zip")).is_err());
}

#[test]
fn a_zip_renamed_after_its_sums_line_is_refused() {
    let (dir, zip) = release_folder("update-renamed", |b| format!("{}  qlite-0.2.0-win-x64.zip\n", hex(sha256(b))));
    let renamed = dir.join("my copy.zip");
    std::fs::rename(&zip, &renamed).unwrap();
    assert!(open_local(&renamed).unwrap_err().contains("doesn't list my copy.zip"));
    // The same bytes checked by name: a flipped byte fails.
    let mut bytes = std::fs::read(&renamed).unwrap();
    let sums = format!("{}  a.zip\n", hex(sha256(&bytes)));
    assert!(verify(&bytes, "a.zip", &sums).is_ok());
    bytes[10] ^= 1;
    assert!(verify(&bytes, "a.zip", &sums).is_err());
}

fn programs(dir: &TempDir, cur: (&str, &str), old: (&str, &str)) {
    for (name, body) in [("qlite.exe", cur.0), ("pdfium.dll", cur.1)] {
        std::fs::write(dir.join(name), format!("MZ {body}")).unwrap();
    }
    for (name, body) in [("qlite.exe.old", old.0), ("pdfium.dll.old", old.1)] {
        std::fs::write(dir.join(name), format!("MZ {body}")).unwrap();
    }
}

#[test]
fn rolling_back_makes_current_the_old_one_so_twice_toggles() {
    let dir = TempDir::new("update-toggle");
    programs(&dir, ("v2 exe", "v2 dll"), ("v1 exe", "v1 dll"));
    std::fs::write(dir.join("settings.toml"), "mine").unwrap();
    rollback(dir.path()).unwrap();
    assert_eq!((read(&dir, "qlite.exe").as_str(), read(&dir, "pdfium.dll").as_str()), ("MZ v1 exe", "MZ v1 dll"));
    assert_eq!((read(&dir, "qlite.exe.old").as_str(), read(&dir, "pdfium.dll.old").as_str()), ("MZ v2 exe", "MZ v2 dll"));
    rollback(dir.path()).unwrap();
    assert_eq!(read(&dir, "qlite.exe"), "MZ v2 exe");
    assert_eq!(read(&dir, "qlite.exe.old"), "MZ v1 exe");
    // Nothing else appeared or went: no .swap left over, the settings file untouched.
    let mut left: Vec<String> = std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    left.sort();
    assert_eq!(left, ["pdfium.dll", "pdfium.dll.old", "qlite-update.lock", "qlite.exe", "qlite.exe.old", "settings.toml"]);
}

#[test]
fn a_swap_file_that_is_not_a_program_stops_a_rollback_before_anything_moves() {
    let dir = TempDir::new("update-swap-junk");
    programs(&dir, ("v2 exe", "v2 dll"), ("v1 exe", "v1 dll"));
    std::fs::write(dir.join("pdfium.dll.swap"), "mine").unwrap();
    assert!(matches!(rollback(dir.path()), Err(RollbackError::Failed(_))));
    assert_eq!((read(&dir, "qlite.exe").as_str(), read(&dir, "qlite.exe.old").as_str()), ("MZ v2 exe", "MZ v1 exe"));
    assert_eq!(read(&dir, "pdfium.dll.swap"), "mine");
}

#[test]
fn rolling_back_with_nothing_to_go_back_to_is_refused_and_changes_nothing() {
    let dir = TempDir::new("update-none");
    std::fs::write(dir.join("qlite.exe"), "MZ now").unwrap();
    std::fs::write(dir.join("pdfium.dll"), "MZ now").unwrap();
    assert!(matches!(rollback(dir.path()), Err(RollbackError::NoPrevious(_))));
    // Only one of the two .old files: refused too, before anything moves.
    std::fs::write(dir.join("qlite.exe.old"), "MZ before").unwrap();
    assert!(matches!(rollback(dir.path()), Err(RollbackError::NoPrevious(m)) if m.contains("pdfium.dll.old")));
    assert_eq!((read(&dir, "qlite.exe").as_str(), read(&dir, "qlite.exe.old").as_str()), ("MZ now", "MZ before"));
    // An .old that isn't a program is not put in place.
    std::fs::write(dir.join("pdfium.dll.old"), "junk").unwrap();
    assert!(matches!(rollback(dir.path()), Err(RollbackError::Failed(_))));
    assert_eq!(read(&dir, "qlite.exe"), "MZ now");
}

#[test]
fn a_rollback_that_fails_half_way_puts_the_first_file_back() {
    let dir = TempDir::new("update-half");
    programs(&dir, ("v2 exe", "v2 dll"), ("v1 exe", "v1 dll"));
    // pdfium.dll can't swap (a missing one stands in for a locked one) after qlite.exe did.
    std::fs::remove_file(dir.join("pdfium.dll")).unwrap();
    assert!(matches!(rollback(dir.path()), Err(RollbackError::Failed(_))));
    assert_eq!((read(&dir, "qlite.exe").as_str(), read(&dir, "qlite.exe.old").as_str()), ("MZ v2 exe", "MZ v1 exe"));
    assert_eq!(read(&dir, "pdfium.dll.old"), "MZ v1 dll");
}

#[test]
fn utc_timestamps_match_the_calendar() {
    assert_eq!(utc(0), "1970-01-01T00:00:00Z");
    assert_eq!(utc(951_782_400 + 86_399), "2000-02-29T23:59:59Z", "a leap day");
    assert_eq!(utc(1_709_251_199), "2024-02-29T23:59:59Z");
    assert_eq!(utc(1_709_251_200), "2024-03-01T00:00:00Z");
    assert_eq!(utc(1_767_225_599), "2025-12-31T23:59:59Z");
    assert_eq!(utc(4_102_444_800), "2100-01-01T00:00:00Z");
}

#[test]
fn each_update_adds_one_line_to_the_log_and_never_removes_one() {
    let dir = TempDir::new("update-log");
    let path = dir.join("update.log");
    let entry = |action, from, to, source, result| log_line(&LogEntry { time: 1_709_251_200, user: "alice", action, from, to, source, result });
    let first = entry("update", "0.1.3", "0.2.0", "\\\\srv\\share\\qlite-0.2.0-win-x64.zip", "ok");
    assert_eq!(first, "2024-03-01T00:00:00Z\talice\tupdate\t0.1.3 -> 0.2.0\t\\\\srv\\share\\qlite-0.2.0-win-x64.zip\tok");
    let open = || std::fs::OpenOptions::new().create(true).append(true).open(&path).unwrap();
    append_log(&mut open(), &first).unwrap();
    append_log(&mut open(), &entry("rollback", "0.2.0", "previous", "C:\\Program Files\\qlite", "ok")).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert_eq!(text.lines().count(), 2);
    assert!(text.starts_with(&first) && text.ends_with("ok\n"));
    // A user name or path with a tab or a line break can't make a second line.
    let sneaky = log_line(&LogEntry { time: 0, user: "a\nb\tc", action: "update", from: "1.0.0", to: "1.0.1", source: "x\r\ny", result: "ok" });
    assert_eq!(sneaky.lines().count(), 1);
    assert_eq!(sneaky.split('\t').count(), 6);
}

#[test]
fn the_log_goes_to_program_data_only_in_a_folder_an_administrator_made() {
    use qlite::update::{log_place, FolderState::*, LogPlace::*};
    assert_eq!(log_place(Trusted, false), ProgramData);
    assert_eq!(log_place(Trusted, true), ProgramData);
    assert_eq!(log_place(Missing, true), CreateProgramData);
    // A non-administrator never makes the folder, and never writes into one a user owns.
    assert_eq!(log_place(Missing, false), BesideExe);
    assert_eq!(log_place(Untrusted, true), BesideExe);
    assert_eq!(log_place(Untrusted, false), BesideExe);
}

#[test]
fn a_helper_tells_a_replaced_qlite_exe_from_the_one_it_started_from_by_identity() {
    let started = FileId { serial: 7, index: 100, size: 3_000_000, written: 5 };
    // The same file, even if its size or time were read differently.
    assert!(started.same_file(&FileId { size: 1, written: 9, ..started }));
    // Renamed aside and replaced: the path is the same, the file is not.
    assert!(!started.same_file(&FileId { index: 101, ..started }));
    assert!(!started.same_file(&FileId { serial: 8, ..started }), "another volume");
    // Same size and time but another file (an identical rebuild): still a different file.
    assert!(!started.same_file(&FileId { index: 555, ..started }));
    // A file system with no file index: by size and time.
    let flat = FileId { serial: 0, index: 0, size: 10, written: 20 };
    assert!(flat.same_file(&FileId { serial: 3, ..flat }));
    assert!(!flat.same_file(&FileId { size: 11, ..flat }));
    assert!(!flat.same_file(&FileId { written: 21, ..flat }));
}

#[test]
fn the_latest_github_release_is_never_a_downgrade() {
    use qlite::update::{latest_step, LatestStep::*};
    assert_eq!(latest_step(v(0, 2, 0), Some(v(0, 1, 3))), Install);
    assert_eq!(latest_step(v(0, 1, 3), Some(v(0, 1, 3))), UpToDate);
    assert_eq!(latest_step(v(0, 1, 2), Some(v(0, 1, 3))), Downgrade);
    assert_eq!(latest_step(v(0, 9, 9), Some(v(1, 0, 0))), Downgrade);
    assert_eq!(latest_step(v(0, 1, 0), None), Install);
    assert_eq!(qlite::update::exit::DOWNGRADE, 7);
}

#[test]
fn the_check_right_after_an_update_still_says_it_updated() {
    let from = Version(0, 0, 1, None);
    let newer = Version(999, 0, 0, None);
    let now = Version::current().unwrap();
    let updated = update::updated_text(from);
    assert_eq!(updated, format!("Updated from qlite 0.0.1 to {}.", update::CURRENT));
    // Up to date: one line, as before.
    assert_eq!(update::checked_text(&Ok(now), Some(from), false), (format!("{updated} You're up to date."), false));
    // An even newer release: the update is still reported, then the offer.
    assert_eq!(
        update::checked_text(&Ok(newer), Some(from), false),
        (format!("{updated} qlite 999.0.0 is available.\nRelease page: github.com/DavidMoffatt-web/qlite/releases/tag/v999.0.0"), false)
    );
    let (text, error) = update::checked_text(&Ok(newer), Some(from), true);
    assert!(text.starts_with(&format!("{updated} qlite 999.0.0 is available. Can't update here.")) && error, "{text}");
    // The check failed: the update first, the failure below it.
    assert_eq!(update::checked_text(&Err("offline".into()), Some(from), false), (format!("{updated}\nCouldn't check for updates: offline"), true));
}

#[test]
fn a_check_on_its_own_says_only_what_it_found() {
    let now = Version::current().unwrap();
    assert_eq!(update::checked_text(&Ok(now), None, false), ("You have the latest version.".to_string(), false));
    assert_eq!(update::checked_text(&Ok(Version(0, 0, 1, None)), None, false), ("You have the latest version.".to_string(), false));
    assert_eq!(
        update::checked_text(&Ok(Version(999, 0, 0, None)), None, false),
        ("qlite 999.0.0 is available.\nRelease page: github.com/DavidMoffatt-web/qlite/releases/tag/v999.0.0".to_string(), false)
    );
    assert_eq!(update::checked_text(&Err("offline".into()), None, false), ("Couldn't check for updates: offline".to_string(), true));
}

#[test]
fn qlite_exe_counts_as_replaced_when_it_is_another_file_or_gone() {
    let started = FileId { serial: 7, index: 42, size: 100, written: 1 };
    // The same file, even rewritten in place (an index is the identity).
    assert!(!started.replaced_by(Some(&FileId { size: 200, written: 2, ..started })));
    // Another file under the name, or none yet (renamed aside before the new one lands).
    assert!(started.replaced_by(Some(&FileId { index: 43, ..started })));
    assert!(started.replaced_by(None));
}

#[test]
fn a_release_is_offered_only_once_its_zip_and_checksums_are_attached() {
    assert_eq!(needed_assets(v(0, 1, 7)), ["qlite-0.1.7-win-x64.zip".to_string(), "SHA256SUMS.txt".to_string()]);
    // GitHub redirects a release file it has to its asset host, and answers 404 for one that
    // the publish job hasn't attached yet.
    assert_eq!(asset_present(302), Some(true));
    assert_eq!(asset_present(404), Some(false));
    assert_eq!(asset_present(200), None);
    assert_eq!(asset_present(503), None);
}

#[test]
fn running_text_counts_users_and_who_is_waiting() {
    use update::{running_text, Running};
    let r = |user: &str, on_old| Running { user: user.to_string(), on_old };
    assert_eq!(running_text(&[], false), "qlite isn't running for anyone right now.");
    assert_eq!(running_text(&[r("ann", false)], false), "qlite is running for 1 user: ann.");
    assert_eq!(running_text(&[r("ann", false), r("bob", false)], false), "qlite is running for 2 users: ann, bob.");
    assert_eq!(running_text(&[r("ann", false), r("bob", false)], true), "qlite is running for 2 users, all on the new version.");
    assert_eq!(
        running_text(&[r("ann", false), r("bob", true), r("cy", true)], true),
        "qlite is running for 3 users: 1 moved over, 2 waiting for their previews to close (bob, cy)."
    );
}

// Release channels: pre-release versions and the releases feed.

fn pre(a: u32, b: u32, c: u32, channel: Channel, n: u32) -> Version {
    Version(a, b, c, Some(Pre { channel, n }))
}

#[test]
fn pre_release_versions_read_and_print_as_their_tags_say() {
    assert_eq!(Version::parse("0.2.1-test.7"), Some(pre(0, 2, 1, Channel::Test, 7)));
    assert_eq!(Version::parse("0.2.1-beta.1"), Some(pre(0, 2, 1, Channel::Beta, 1)));
    assert_eq!(pre(0, 2, 1, Channel::Test, 7).to_string(), "0.2.1-test.7");
    assert_eq!(pre(0, 2, 1, Channel::Beta, 2).tag(), "v0.2.1-beta.2");
    assert_eq!(pre(0, 2, 1, Channel::Test, 7).zip_name(), "qlite-0.2.1-test.7-win-x64.zip");
    for bad in ["0.2.1-", "0.2.1-test", "0.2.1-test.", "0.2.1-stable.1", "0.2.1-rc.1", "0.2.1-Test.1", "0.2.1-test.1.2", "0.2.1-test.+1", "0.2-test.1"] {
        assert_eq!(Version::parse(bad), None, "{bad}");
    }
}

#[test]
fn a_pre_release_comes_before_its_release_and_after_the_builds_before_it() {
    let stable = Version(0, 2, 1, None);
    let beta = pre(0, 2, 1, Channel::Beta, 3);
    let test = pre(0, 2, 1, Channel::Test, 1);
    assert!(Version(0, 2, 0, None) < beta);
    assert!(test < beta && beta < pre(0, 2, 1, Channel::Test, 4));
    assert!(test < stable && beta < stable);
    assert!(pre(0, 2, 1, Channel::Test, 10) > pre(0, 2, 1, Channel::Test, 9));
    assert!(stable < pre(0, 2, 2, Channel::Test, 1));
}

#[test]
fn each_channel_takes_stable_and_only_the_builds_it_asks_for() {
    let beta = pre(0, 2, 1, Channel::Beta, 1);
    let test = pre(0, 2, 1, Channel::Test, 1);
    assert!(Channel::Stable.takes(Version(0, 2, 0, None)) && !Channel::Stable.takes(beta) && !Channel::Stable.takes(test));
    assert!(Channel::Beta.takes(Version(0, 2, 0, None)) && Channel::Beta.takes(beta) && !Channel::Beta.takes(test));
    assert!(Channel::Test.takes(beta) && Channel::Test.takes(test));
    assert_eq!(Channel::from_name("Beta"), Some(Channel::Beta));
    assert_eq!(Channel::from_name("nightly"), None);
}

/// The shape of GitHub's releases.atom, trimmed: one entry per release, newest first.
const FEED: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="http://www.w3.org/2005/Atom" xml:lang="en-US">
  <id>tag:github.com,2008:https://github.com/DavidMoffatt-web/qlite/releases</id>
  <link type="text/html" rel="alternate" href="https://github.com/DavidMoffatt-web/qlite/releases"/>
  <entry>
    <id>tag:github.com,2008:Repository/1/v0.2.1-test.12</id>
    <link rel="alternate" type="text/html" href="https://github.com/DavidMoffatt-web/qlite/releases/tag/v0.2.1-test.12"/>
    <title>qlite v0.2.1-test.12</title>
  </entry>
  <entry>
    <id>tag:github.com,2008:Repository/1/v0.2.1-beta.2</id>
    <link rel="alternate" type="text/html" href="https://github.com/DavidMoffatt-web/qlite/releases/tag/v0.2.1-beta.2"/>
    <content type="html">&lt;a href="https://github.com/DavidMoffatt-web/qlite/releases/tag/v9.9.9-nightly"&gt;</content>
  </entry>
  <entry>
    <id>tag:github.com,2008:Repository/1/v0.2.0</id>
    <link rel="alternate" type="text/html" href="https://github.com/DavidMoffatt-web/qlite/releases/tag/v0.2.0"/>
  </entry>
  <entry>
    <link rel="alternate" type="text/html" href="https://github.com/someone-else/qlite/releases/tag/v5.0.0"/>
  </entry>
</feed>"#;

#[test]
fn the_feed_gives_the_newest_release_each_channel_takes() {
    assert_eq!(newest_in_feed(FEED, Channel::Test), Some(pre(0, 2, 1, Channel::Test, 12)));
    assert_eq!(newest_in_feed(FEED, Channel::Beta), Some(pre(0, 2, 1, Channel::Beta, 2)));
    assert_eq!(newest_in_feed(FEED, Channel::Stable), Some(Version(0, 2, 0, None)));
    // A stable release made after the pre-releases wins for every channel.
    let released = FEED.replace("v0.2.0\"", "v0.2.1\"");
    assert_eq!(newest_in_feed(&released, Channel::Test), Some(Version(0, 2, 1, None)));
    assert_eq!(newest_in_feed("<feed></feed>", Channel::Test), None);
}

/// The builds as they were on 2026-12-29: test 201 was told it was the latest on Beta.
#[test]
fn moving_between_test_and_beta_offers_later_code_and_never_the_same_again() {
    let link = |tag: &str| format!("<link href=\"https://github.com/DavidMoffatt-web/qlite/releases/tag/{tag}\"/>");
    let feed: String = ["v0.3.2-test.215", "v0.3.2-beta.216", "v0.3.2-test.213", "v0.3.2-beta.214", "v0.3.1"].map(link).concat();
    let (test, beta) = (|n| pre(0, 3, 2, Channel::Test, n), |n| pre(0, 3, 2, Channel::Beta, n));
    let offered = |now: Version, channel| newest_in_feed(&feed, channel).filter(|v| *v > now);
    assert_eq!(offered(test(201), Channel::Beta), Some(beta(216)));
    assert_eq!(offered(beta(214), Channel::Test), Some(test(215)));
    // Beta 216 is test 215, promoted.
    assert_eq!(offered(test(215), Channel::Test), None);
    assert_eq!(offered(beta(216), Channel::Test), None);
}

#[test]
fn feedback_opens_a_new_issue_naming_this_build() {
    let url = feedback_url();
    assert!(url.starts_with("https://github.com/DavidMoffatt-web/qlite/issues/new?title=Feedback%20on%20qlite%20"), "{url}");
    assert!(url.contains(&update::CURRENT.replace('.', ".")), "{url}");
    assert!(!url.contains(' ') && !url.contains('\n'), "{url}");
}
