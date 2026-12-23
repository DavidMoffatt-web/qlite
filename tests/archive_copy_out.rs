//! "Copy to..." in an archive's listing: Ctrl/Shift+click picks rows, the bar's button
//! unpacks them into a staging folder and the platform copies them where the user says
//! (here a stand-in that copies into a test folder, as the Helper does on Windows).

mod support;

use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::Mutex,
};

use qlite::{
    copy_out,
    documents::{self, later, platform::{Platform, PORTABLE}, Document, FixedMeasure, Host, Item, OpenContext, Viewport},
    handover::{self, CopyOutcome},
};
use support::TempDir;

/// Where the stand-in copies to, per test (tests run on threads of one process).
static DEST: Mutex<Vec<(PathBuf, PathBuf)>> = Mutex::new(Vec::new());
/// Staging folders the stand-in was handed, to check they are gone afterwards.
static STAGED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

fn stand_in(staging: &Path, _items: usize, done: Box<dyn FnOnce(CopyOutcome) + Send>) {
    STAGED.lock().unwrap().push(staging.to_path_buf());
    // Each test's files have names of their own: its destination lists them.
    let dests = DEST.lock().unwrap().clone();
    let dest = dests.iter().map(|(_, d)| d).find(|d| d.join(".mine").exists() && marker_matches(staging, d));
    match dest {
        Some(d) => match copy_out::copy_into(staging, d, None, copy_out::open_portable, copy_out::Volume::UNKNOWN) {
            Ok(c) => done(CopyOutcome::Done(c.message(d))),
            Err(e) => done(CopyOutcome::Failed(e)),
        },
        None => done(CopyOutcome::Cancelled),
    }
}

/// The test's destination says which top-level names to expect in its staging folder.
fn marker_matches(staging: &Path, dest: &Path) -> bool {
    let want = std::fs::read_to_string(dest.join(".mine")).unwrap();
    std::fs::read_dir(staging).unwrap().flatten().any(|e| want.lines().any(|l| l == e.file_name().to_string_lossy()))
}

static PLATFORM: Platform = Platform { copy_out: stand_in, ..PORTABLE };

fn no_wake() {}

fn open(p: &Path) -> Box<dyn Document> {
    let host = Host { spawn: later::inline, wake: no_wake, platform: &PLATFORM, copies_out: true };
    documents::open(p, &OpenContext { host, ..OpenContext::default() })
}

fn vp() -> Viewport {
    Viewport::new(700, 2000)
}

fn texts(doc: &mut Box<dyn Document>) -> Vec<String> {
    doc.view(&vp(), &FixedMeasure).texts().into_iter().map(str::to_string).collect()
}

fn spot(doc: &mut Box<dyn Document>, name: &str) -> (i32, i32) {
    let f = doc.view(&vp(), &FixedMeasure);
    f.items
        .iter()
        .find_map(|i| match i {
            Item::Text { rect, text, .. } if text == name => Some((rect.x + 2, rect.y + rect.h / 2)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{name} not shown: {:?}", f.texts()))
}

fn click(doc: &mut Box<dyn Document>, name: &str, ctrl: bool, shift: bool) {
    let (x, y) = spot(doc, name);
    doc.click_with(&vp(), &FixedMeasure, x, y, ctrl, shift);
}

fn zip(p: &Path, files: &[(&str, &[u8])]) {
    let mut z = zip::ZipWriter::new(std::fs::File::create(p).unwrap());
    for (name, data) in files {
        z.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(data).unwrap();
    }
    z.finish().unwrap();
}

fn dest(dir: &TempDir, expect: &[&str]) -> PathBuf {
    let d = dir.join("out");
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join(".mine"), expect.join("\n")).unwrap();
    DEST.lock().unwrap().push((dir.join("."), d.clone()));
    d
}

#[test]
fn picked_files_are_copied_out_and_the_staging_folder_goes() {
    let dir = TempDir::new("copy-files");
    let p = dir.join("bundle.zip");
    zip(&p, &[("docs/cf-alpha.txt", b"alpha"), ("docs/cf-beta.txt", b"beta"), ("cf-gamma.txt", b"gamma")]);
    let out = dest(&dir, &["cf-alpha.txt", "cf-gamma.txt"]);
    let mut doc = open(&p);
    click(&mut doc, "cf-alpha.txt", true, false);
    click(&mut doc, "cf-gamma.txt", true, false);
    let t = texts(&mut doc);
    assert!(t.iter().any(|s| s == "2 selected"), "{t:?}");
    assert_eq!(doc.kind(), "zip", "a Ctrl+click picks, it doesn't open");
    click(&mut doc, "Copy to\u{2026}", false, false);
    assert_eq!(std::fs::read(out.join("cf-alpha.txt")).unwrap(), b"alpha");
    assert_eq!(std::fs::read(out.join("cf-gamma.txt")).unwrap(), b"gamma");
    assert!(!out.join("cf-beta.txt").exists());
    let t = texts(&mut doc);
    assert!(t.iter().any(|s| s.starts_with("Copied 2 files")), "{t:?}");
    assert!(!t.iter().any(|s| s == "2 selected"), "the picks are cleared: {t:?}");
    let staged = STAGED.lock().unwrap().clone();
    let mine: Vec<_> = staged.iter().filter(|s| !s.exists()).collect();
    assert!(!mine.is_empty() && staged.iter().all(|s| !s.join("cf-alpha.txt").exists()), "staging deleted: {staged:?}");
}

#[test]
fn a_picked_folder_copies_with_its_files_and_a_taken_name_gets_a_number() {
    let dir = TempDir::new("copy-folder");
    let p = dir.join("bundle.zip");
    zip(&p, &[("cfold/sub/one.txt", b"1"), ("cfold/two.txt", b"2"), ("other.txt", b"x")]);
    let out = dest(&dir, &["cfold"]);
    std::fs::create_dir(out.join("cfold")).unwrap();
    std::fs::write(out.join("cfold").join("keep.txt"), b"mine").unwrap();
    let mut doc = open(&p);
    click(&mut doc, "cfold", true, false);
    click(&mut doc, "Copy to\u{2026}", false, false);
    assert_eq!(std::fs::read(out.join("cfold (2)").join("sub").join("one.txt")).unwrap(), b"1");
    assert_eq!(std::fs::read(out.join("cfold (2)").join("two.txt")).unwrap(), b"2");
    assert_eq!(std::fs::read(out.join("cfold").join("keep.txt")).unwrap(), b"mine", "nothing replaced");
    assert!(!out.join("other.txt").exists());
}

/// Windows keeps these names for devices in every folder: a file unpacked under one would be
/// written to the console or a port instead. On Windows this test writes real files; elsewhere
/// it checks the names.
#[test]
fn device_names_in_an_archive_are_copied_as_plain_files() {
    let dir = TempDir::new("copy-devices");
    let p = dir.join("devices.zip");
    let names = ["CONIN$", "conout$.log", "COM\u{b9}", "LPT\u{b3}.txt", "con.txt", "NUL", "aux", "COM1.txt"];
    let files: Vec<(String, Vec<u8>)> = names.iter().map(|n| (format!("devnames/{n}"), n.as_bytes().to_vec())).collect();
    let refs: Vec<(&str, &[u8])> = files.iter().map(|(n, d)| (n.as_str(), d.as_slice())).collect();
    zip(&p, &refs);
    let out = dest(&dir, &["devnames"]);
    let mut doc = open(&p);
    click(&mut doc, "devnames", true, false);
    click(&mut doc, "Copy to\u{2026}", false, false);
    let t = texts(&mut doc);
    assert!(t.iter().any(|s| s.starts_with(&format!("Copied {} files", names.len()))), "{t:?}");
    for n in names {
        let file = out.join("devnames").join(format!("_{n}"));
        assert_eq!(std::fs::read(&file).unwrap_or_default(), n.as_bytes(), "{} holds what the archive had", file.display());
    }
}

#[test]
fn shift_click_picks_a_run_and_clear_drops_them() {
    let dir = TempDir::new("copy-range");
    let p = dir.join("bundle.zip");
    zip(&p, &[("r1.txt", b"1"), ("r2.txt", b"2"), ("r3.txt", b"3"), ("r4.txt", b"4")]);
    let mut doc = open(&p);
    click(&mut doc, "r1.txt", true, false);
    click(&mut doc, "r3.txt", false, true);
    assert!(texts(&mut doc).iter().any(|s| s == "3 selected"));
    click(&mut doc, "Clear", false, false);
    assert!(!texts(&mut doc).iter().any(|s| s.ends_with("selected")));
    click(&mut doc, "r2.txt", false, false);
    assert_eq!(doc.kind(), "text", "a plain click still opens the file");
}

#[test]
fn the_copy_never_replaces_and_numbers_before_the_extension() {
    assert_eq!(copy_out::numbered("a.txt", 1), "a.txt");
    assert_eq!(copy_out::numbered("a.txt", 2), "a (2).txt");
    assert_eq!(copy_out::numbered(".env", 3), ".env (3)");
    assert_eq!(copy_out::numbered("folder", 2), "folder (2)");
    let dir = TempDir::new("copy-into");
    let staging = dir.join("staging");
    std::fs::create_dir_all(staging.join("d")).unwrap();
    std::fs::write(staging.join("a.txt"), b"new").unwrap();
    std::fs::write(staging.join("d").join("b.txt"), b"b").unwrap();
    let out = dir.join("out");
    std::fs::create_dir(&out).unwrap();
    std::fs::write(out.join("a.txt"), b"old").unwrap();
    let c = copy_out::copy_into(&staging, &out, None, copy_out::open_portable, copy_out::Volume::UNKNOWN).unwrap();
    assert_eq!(c, copy_out::Copied { files: 2, bytes: 4, ..Default::default() });
    assert_eq!(std::fs::read(out.join("a.txt")).unwrap(), b"old");
    assert_eq!(std::fs::read(out.join("a (2).txt")).unwrap(), b"new");
    assert_eq!(std::fs::read(out.join("d").join("b.txt")).unwrap(), b"b");
}

#[cfg(unix)]
#[test]
fn links_in_the_staging_folder_are_never_followed() {
    let dir = TempDir::new("copy-link");
    let secret = dir.join("secret");
    std::fs::create_dir(&secret).unwrap();
    std::fs::write(secret.join("s.txt"), b"s").unwrap();
    let staging = dir.join("staging");
    std::fs::create_dir_all(staging.join("d")).unwrap();
    std::os::unix::fs::symlink(&secret, staging.join("d").join("link")).unwrap();
    std::os::unix::fs::symlink(secret.join("s.txt"), staging.join("top-link.txt")).unwrap();
    let out = dir.join("out");
    std::fs::create_dir(&out).unwrap();
    copy_out::copy_into(&staging, &out, None, copy_out::open_portable, copy_out::Volume::UNKNOWN).unwrap();
    assert!(!out.join("d").join("link").exists());
    assert!(!out.join("top-link.txt").exists());
}

#[test]
fn only_a_previews_staging_folder_is_accepted() {
    let dir = TempDir::new("copy-staging");
    let root = dir.join("tmp");
    let good = root.join("qlite-archive-12-3").join("out-1");
    std::fs::create_dir_all(&good).unwrap();
    let roots = vec![root.clone()];
    assert!(copy_out::is_staging(&good, &roots));
    let other = root.join("qlite-archive-12-3");
    assert!(!copy_out::is_staging(&other, &roots));
    let elsewhere = dir.join("x").join("qlite-archive-1-1").join("out-1");
    std::fs::create_dir_all(&elsewhere).unwrap();
    assert!(!copy_out::is_staging(&elsewhere, &roots));
    assert!(!copy_out::is_staging(&good.join(".."), &roots));
}

#[test]
fn copy_messages_round_trip() {
    let r = handover::parse_copy_out(&handover::copy_out_request(42, 3, Path::new("C:\\t\\qlite-archive-1-0\\out-1"))).unwrap();
    assert_eq!((r.hwnd, r.items, r.staging), (42, 3, PathBuf::from("C:\\t\\qlite-archive-1-0\\out-1")));
    assert!(handover::parse_copy_out("0|1|C:\\x").is_none());
    for o in [CopyOutcome::Done("Copied 1 file".into()), CopyOutcome::Failed("no".into()), CopyOutcome::Cancelled] {
        let (s, back) = handover::parse_copy_done(&handover::copy_done(Path::new("C:\\s"), &o)).unwrap();
        assert_eq!((s, back), (PathBuf::from("C:\\s"), o));
    }
}

const DOWNLOADED: &str = "[ZoneTransfer]\r\nZoneId=3\r\nReferrerUrl=https://example.com/\r\nHostUrl=https://example.com/a.zip\r\n";

#[test]
fn the_zone_is_read_from_the_zone_transfer_section() {
    assert_eq!(copy_out::zone_id(DOWNLOADED), Some(3));
    assert_eq!(copy_out::zone_id("[zonetransfer]\n zoneid = 4 \n"), Some(4));
    assert_eq!(copy_out::zone_id("[Other]\nZoneId=3\n[ZoneTransfer]\nLastWriterPackageFamilyName=x\n"), None);
    assert_eq!(copy_out::zone_id(""), None);
}

#[test]
fn copies_carry_an_internet_or_restricted_mark_and_nothing_weaker() {
    use copy_out::{mark_for, Origin::*};
    let plain = |z: u32| format!("[ZoneTransfer]\r\nZoneId={z}\r\n");
    // Made on this PC, or from the intranet or trusted sites: no mark, as Explorer does.
    assert_eq!(mark_for(&[Read(None)]), None);
    assert_eq!(mark_for(&[Read(Some(plain(1))), Read(Some(plain(2)))]), None);
    // A downloaded archive's mark is copied as it is, where it came from included.
    assert_eq!(mark_for(&[Read(Some(DOWNLOADED.into()))]).as_deref(), Some(DOWNLOADED));
    // Unknown, or nothing known at all: from the Internet.
    assert_eq!(mark_for(&[Unknown]), Some(plain(3)));
    assert_eq!(mark_for(&[]), Some(plain(3)));
    // The strongest of the file shown now and the one before; a real mark beats a made-up one.
    assert_eq!(mark_for(&[Read(None), Read(Some(DOWNLOADED.into()))]).as_deref(), Some(DOWNLOADED));
    assert_eq!(mark_for(&[Unknown, Read(Some(DOWNLOADED.into()))]).as_deref(), Some(DOWNLOADED));
    assert_eq!(mark_for(&[Read(Some(DOWNLOADED.into())), Read(Some(plain(4)))]), Some(plain(4)));
    // An oversized mark becomes a plain one of its zone.
    let big = format!("{DOWNLOADED}{}", "x".repeat(copy_out::MARK_CAP));
    assert_eq!(mark_for(&[Read(Some(big))]), Some(plain(3)));
}

/// On Windows `name:Zone.Identifier` is the file's alternate stream; elsewhere it is a file
/// beside it, which is enough to check what is read and written.
fn stream(p: &Path) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(copy_out::ZONE_STREAM);
    PathBuf::from(s)
}

#[test]
fn the_archives_mark_is_read_from_its_stream() {
    let dir = TempDir::new("copy-origin");
    let archive = dir.join("a.zip");
    std::fs::write(&archive, b"zip").unwrap();
    assert_eq!(copy_out::read_origin(&archive), copy_out::Origin::Read(None));
    std::fs::write(stream(&archive), DOWNLOADED).unwrap();
    assert_eq!(copy_out::read_origin(&archive), copy_out::Origin::Read(Some(DOWNLOADED.into())));
}

#[test]
fn every_copied_file_gets_the_mark_and_folders_do_not() {
    let dir = TempDir::new("copy-mark");
    let staging = dir.join("staging");
    std::fs::create_dir_all(staging.join("d").join("e")).unwrap();
    std::fs::write(staging.join("setup.exe"), b"MZ").unwrap();
    std::fs::write(staging.join("d").join("e").join("doc.docx"), b"PK").unwrap();
    let out = dir.join("out");
    std::fs::create_dir(&out).unwrap();
    let c = copy_out::copy_into(&staging, &out, Some(DOWNLOADED), copy_out::open_portable, copy_out::Volume::UNKNOWN).unwrap();
    assert_eq!(c, copy_out::Copied { files: 2, bytes: 4, ..Default::default() });
    assert_eq!(std::fs::read_to_string(stream(&out.join("setup.exe"))).unwrap(), DOWNLOADED);
    assert_eq!(std::fs::read_to_string(stream(&out.join("d").join("e").join("doc.docx"))).unwrap(), DOWNLOADED);
    assert!(!stream(&out.join("d")).exists());
    // No mark asked for, none written.
    let out2 = dir.join("out2");
    std::fs::create_dir(&out2).unwrap();
    copy_out::copy_into(&staging, &out2, None, copy_out::open_portable, copy_out::Volume::UNKNOWN).unwrap();
    assert!(!stream(&out2.join("setup.exe")).exists());
}

#[test]
fn a_staging_folder_names_the_preview_it_belongs_to() {
    let dir = TempDir::new("copy-pid");
    let root = dir.join("tmp");
    let good = root.join("qlite-archive-4321-7").join("out-2");
    std::fs::create_dir_all(&good).unwrap();
    let roots = vec![root.clone()];
    assert_eq!(copy_out::staging_pid(&good, &roots), Some(4321));
    let elsewhere = dir.join("x").join("qlite-archive-4321-7").join("out-2");
    std::fs::create_dir_all(&elsewhere).unwrap();
    assert_eq!(copy_out::staging_pid(&elsewhere, &roots), None);
    let unnamed = root.join("qlite-archive-x-7").join("out-2");
    std::fs::create_dir_all(&unnamed).unwrap();
    assert_eq!(copy_out::staging_pid(&unnamed, &roots), None);
}

/// Skips whatever is named "skip-me", as the Windows opener skips a link found on the open
/// handle.
fn skipping_open(p: &Path) -> std::io::Result<copy_out::Opened> {
    if p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("skip-me")) {
        return Ok(copy_out::Opened::Skip);
    }
    copy_out::open_portable(p)
}

#[test]
fn what_the_opener_refuses_is_not_copied_and_what_it_opens_is_read_through_its_handle() {
    let dir = TempDir::new("copy-open");
    let staging = dir.join("staging");
    std::fs::create_dir_all(staging.join("d").join("skip-me-dir")).unwrap();
    std::fs::write(staging.join("keep.txt"), b"k").unwrap();
    std::fs::write(staging.join("skip-me.txt"), b"s").unwrap();
    std::fs::write(staging.join("d").join("skip-me.bin"), b"s").unwrap();
    std::fs::write(staging.join("d").join("skip-me-dir").join("in.txt"), b"s").unwrap();
    std::fs::write(staging.join("d").join("ok.txt"), b"ok").unwrap();
    let out = dir.join("out");
    std::fs::create_dir(&out).unwrap();
    let c = copy_out::copy_into(&staging, &out, None, skipping_open, copy_out::Volume::UNKNOWN).unwrap();
    assert_eq!(c, copy_out::Copied { files: 2, bytes: 3, ..Default::default() });
    assert!(out.join("keep.txt").exists() && out.join("d").join("ok.txt").exists());
    assert!(!out.join("skip-me.txt").exists());
    assert!(!out.join("d").join("skip-me.bin").exists());
    assert!(!out.join("d").join("skip-me-dir").exists());
}

fn staged(dir: &TempDir, files: &[(&str, &[u8])]) -> (PathBuf, PathBuf) {
    let staging = dir.join("staging");
    std::fs::create_dir_all(&staging).unwrap();
    for (name, data) in files {
        let p = staging.join(name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, data).unwrap();
    }
    let out = dir.join("out");
    std::fs::create_dir(&out).unwrap();
    (staging, out)
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    v.sort();
    v
}

#[test]
fn staged_names_are_made_safe_at_every_level() {
    let dir = TempDir::new("copy-names");
    let (staging, out) = staged(
        &dir,
        &[("x.", b"1"), ("y ", b"2"), ("CON", b"3"), ("aux.txt", b"4"), ("a:b", b"5"), ("d:1/z.", b"6"), ("d:1/NUL.txt", b"7"), ("ok.txt", b"8")],
    );
    copy_out::copy_into(&staging, &out, None, copy_out::open_portable, copy_out::Volume::UNKNOWN).unwrap();
    assert_eq!(names(&out), ["_CON", "_aux.txt", "a_b", "d_1", "ok.txt", "x", "y"]);
    assert_eq!(names(&out.join("d_1")), ["_NUL.txt", "z"]);
}

#[test]
fn names_that_come_out_the_same_are_numbered_not_refused() {
    let dir = TempDir::new("copy-same");
    let (staging, out) = staged(&dir, &[("d/a:b", b"1"), ("d/a_b", b"22"), ("d/a?b", b"333")]);
    let c = copy_out::copy_into(&staging, &out, None, copy_out::open_portable, copy_out::Volume::UNKNOWN).unwrap();
    assert_eq!((c.files, c.bytes), (3, 6));
    assert_eq!(names(&out.join("d")), ["a_b", "a_b (2)", "a_b (3)"]);
}

#[test]
fn a_copy_that_does_not_fit_copies_nothing() {
    let dir = TempDir::new("copy-space");
    let (staging, out) = staged(&dir, &[("a.bin", &[0u8; 1000]), ("d/b.bin", &[0u8; 1000])]);
    let tight = copy_out::Volume { streams: false, free: Some(1999) };
    let e = copy_out::copy_into(&staging, &out, None, copy_out::open_portable, tight).unwrap_err();
    assert!(e.starts_with("Not enough free space at the destination: needs "), "{e}");
    assert!(names(&out).is_empty());
    let enough = copy_out::Volume { streams: false, free: Some(2020) };
    assert_eq!(copy_out::copy_into(&staging, &out, None, copy_out::open_portable, enough).unwrap().files, 2);
}

#[test]
fn space_check_keeps_a_margin_of_one_percent_up_to_64_mb() {
    assert!(copy_out::fits(990, 1000));
    assert!(!copy_out::fits(991, 1000));
    assert!(copy_out::fits(0, 0));
    let big = 100u64 << 30;
    assert!(copy_out::fits(big - (64 << 20), big));
    assert!(!copy_out::fits(big - (64 << 20) + 1, big));
    assert!(!copy_out::fits(1, 0));
}

/// Opens every file named "sparse*" as a sparse one, as the Windows opener does.
fn sparse_open(p: &Path) -> std::io::Result<copy_out::Opened> {
    if p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("sparse")) {
        return Ok(copy_out::Opened::Sparse);
    }
    copy_out::open_portable(p)
}

#[test]
fn sparse_files_are_skipped_and_counted() {
    let dir = TempDir::new("copy-sparse");
    let (staging, out) = staged(&dir, &[("sparse.bin", b"s"), ("d/sparse2", b"s"), ("ok.txt", b"ok")]);
    let c = copy_out::copy_into(&staging, &out, None, sparse_open, copy_out::Volume { streams: true, free: Some(1 << 30) }).unwrap();
    assert_eq!((c.files, c.sparse), (1, 2));
    assert!(out.join("ok.txt").exists() && !out.join("sparse.bin").exists() && !out.join("d").join("sparse2").exists());
    assert!(c.message(&out).ends_with("(2 sparse files were skipped)"));
}

#[test]
fn marks_that_could_not_be_written_are_counted_where_the_volume_holds_them() {
    let dir = TempDir::new("copy-unmarked");
    let (staging, out) = staged(&dir, &[("a.txt", b"a"), ("b.txt", b"b"), ("c.txt", b"c")]);
    // A stream already there for two of the names makes writing theirs fail.
    for n in ["a.txt", "b.txt"] {
        std::fs::write(out.join(format!("{n}{}", copy_out::ZONE_STREAM)), b"x").unwrap();
    }
    let ntfs = copy_out::Volume { streams: true, free: None };
    let c = copy_out::copy_into(&staging, &out, Some(DOWNLOADED), copy_out::open_portable, ntfs).unwrap();
    assert_eq!((c.files, c.unmarked), (3, 2));
    assert_eq!(std::fs::read(out.join("a.txt")).unwrap(), b"a", "the copy stays");
    assert!(c.message(&out).contains("(2 couldn't be marked as downloaded)"));
}

#[test]
fn a_volume_without_streams_does_not_count_unmarked_copies() {
    let dir = TempDir::new("copy-fat");
    let (staging, out) = staged(&dir, &[("a.txt", b"a")]);
    std::fs::write(out.join(format!("a.txt{}", copy_out::ZONE_STREAM)), b"x").unwrap();
    let fat = copy_out::Volume { streams: false, free: None };
    let c = copy_out::copy_into(&staging, &out, Some(DOWNLOADED), copy_out::open_portable, fat).unwrap();
    assert_eq!((c.files, c.unmarked), (1, 0));
    assert!(!c.message(&out).contains("couldn't"));
}

#[test]
fn result_text_names_what_was_not_marked() {
    let one = copy_out::Copied { files: 1, bytes: 0, unmarked: 1, sparse: 0 };
    assert!(one.message(Path::new("D:\\x")).ends_with("to D:\\x (1 couldn't be marked as downloaded)"));
    let both = copy_out::Copied { files: 5, bytes: 0, unmarked: 2, sparse: 1 };
    assert!(both.message(Path::new("D:\\x")).starts_with("Copied 5 files ("));
    assert!(both.message(Path::new("D:\\x")).ends_with("(2 couldn't be marked as downloaded, 1 sparse file was skipped)"));
}

#[test]
fn a_zip_with_a_header_in_front_copies_its_files_out() {
    let dir = TempDir::new("copy-crx");
    let z = dir.join("inner.zip");
    zip(&z, &[("cx-manifest.json", b"{}"), ("cx-page.txt", b"page")]);
    let mut crx = b"Cr24".to_vec();
    crx.extend_from_slice(&3u32.to_le_bytes());
    crx.extend_from_slice(&40u32.to_le_bytes());
    crx.extend_from_slice(&[7u8; 40]);
    crx.extend_from_slice(&std::fs::read(&z).unwrap());
    let p = dir.join("ext.crx");
    std::fs::write(&p, crx).unwrap();
    let out = dest(&dir, &["cx-page.txt"]);
    let mut doc = open(&p);
    click(&mut doc, "cx-page.txt", true, false);
    click(&mut doc, "Copy to\u{2026}", false, false);
    assert_eq!(std::fs::read(out.join("cx-page.txt")).unwrap(), b"page");
}

#[test]
fn a_preview_pane_offers_no_copy_to() {
    let dir = TempDir::new("copy-pane");
    let p = dir.join("bundle.zip");
    zip(&p, &[("cp-one.txt", b"1"), ("cp-two.txt", b"2")]);
    let host = Host { spawn: later::inline, wake: no_wake, platform: &PLATFORM, copies_out: false };
    let mut doc = documents::open(&p, &OpenContext { host, ..OpenContext::default() });
    click(&mut doc, "cp-one.txt", true, false);
    assert!(!texts(&mut doc).iter().any(|s| s == "Copy to\u{2026}"));
}
