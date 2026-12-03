//! One exe, two roles: Helper without a file (or with --helper), Viewer with a path.

use qlite::cli::{debug_flag, parse, Role};
use qlite::photo_pipe::PhotoInput;
use std::path::PathBuf;

fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

#[test]
fn no_arguments_runs_the_helper() {
    assert_eq!(parse(args(&[])), Role::Helper);
}

#[test]
fn helper_flag_runs_the_helper() {
    assert_eq!(parse(args(&["--helper"])), Role::Helper);
}

#[test]
fn a_path_runs_a_viewer() {
    match parse(args(&["C:\\a b\\x.pdf", "--bench", "--pdfium", "D:\\p.dll"])) {
        Role::Viewer(v) => {
            assert_eq!(v.file, PathBuf::from("C:\\a b\\x.pdf"));
            assert!(v.bench && v.trace, "--bench implies trace");
            assert_eq!(v.pdfium, Some(PathBuf::from("D:\\p.dll")));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn trace_without_bench() {
    match parse(args(&["--trace", "x.xlsx"])) {
        Role::Viewer(v) => assert!(v.trace && !v.bench),
        other => panic!("{other:?}"),
    }
}

#[test]
fn failed_flag_asks_for_a_couldnt_preview_card() {
    // The Helper restarts a Viewer this way after the last one died on the file.
    match parse(args(&["C:\\evil.pdf", "--failed"])) {
        Role::Viewer(v) => assert!(v.failed && v.file == PathBuf::from("C:\\evil.pdf")),
        other => panic!("{other:?}"),
    }
    match parse(args(&["C:\\ok.pdf"])) {
        Role::Viewer(v) => assert!(!v.failed),
        other => panic!("{other:?}"),
    }
}

#[test]
fn debug_flag_works_for_either_role_and_is_not_a_file() {
    assert_eq!(parse(args(&["--debug"])), Role::Helper);
    assert!(debug_flag(&args(&["--debug"])));
    match parse(args(&["--debug", "C:\\x.pdf"])) {
        Role::Viewer(v) => assert_eq!(v.file, PathBuf::from("C:\\x.pdf")),
        other => panic!("{other:?}"),
    }
    assert!(!debug_flag(&args(&["C:\\x.pdf"])));
}

#[test]
fn bench_scroll_implies_bench() {
    match parse(args(&["big.csv", "--bench-scroll"])) {
        Role::Viewer(v) => assert!(v.bench_scroll && v.bench && v.trace),
        other => panic!("{other:?}"),
    }
}

#[test]
fn decode_photo_is_its_own_role() {
    assert_eq!(parse(args(&["--decode-photo", "C:\\a b\\IMG_1.HEIC"])), Role::DecodePhoto(PhotoInput::File(PathBuf::from("C:\\a b\\IMG_1.HEIC"))));
    assert_eq!(parse(args(&["--decode-photo-stdin"])), Role::DecodePhoto(PhotoInput::Stdin));
    assert_eq!(parse(args(&["--decode-photo"])), Role::Helper, "no path: nothing to decode");
}

#[test]
fn toggle_is_for_other_file_managers() {
    match parse(args(&["--toggle", "C:\\x.pdf"])) {
        Role::Viewer(v) => assert!(v.toggle && !v.bench && v.file == PathBuf::from("C:\\x.pdf")),
        other => panic!("{other:?}"),
    }
    match parse(args(&["C:\\x.pdf"])) {
        Role::Viewer(v) => assert!(!v.toggle),
        other => panic!("{other:?}"),
    }
}

#[test]
fn settings_opens_the_settings_window() {
    assert_eq!(parse(args(&["--settings"])), Role::Settings);
    assert_eq!(parse(args(&["--settings", "--debug"])), Role::Settings);
}
