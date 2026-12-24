//! One exe, two roles: Helper without a file (or with --helper), Viewer with a path.

use qlite::cli::{debug_flag, parse, restart_flag, restart_pid, AdminUpdate, Remote, Role};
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
    assert_eq!(parse(args(&["--play-media"])), Role::PlayMedia);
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
fn switch_and_close_message_the_open_preview_and_never_open_one() {
    let x = || PathBuf::from("C:\\x.pdf");
    assert_eq!(parse(args(&["--switch", "C:\\x.pdf"])), Role::Remote(Remote::Switch(x(), None)));
    assert_eq!(parse(args(&["C:\\x.pdf", "--switch", "--debug"])), Role::Remote(Remote::Switch(x(), None)));
    assert_eq!(parse(args(&["--close"])), Role::Remote(Remote::Close));
    assert_eq!(parse(args(&["--close", "C:\\x.pdf"])), Role::Remote(Remote::Close), "a path doesn't make it a Viewer");
    // No path: nothing to show, and no second Helper either.
    assert_eq!(parse(args(&["--switch"])), Role::Remote(Remote::Nothing));
    assert_eq!(
        parse(args(&["--switch", "C:\\x.pdf", "--host", "theme=dark"])),
        Role::Remote(Remote::Switch(x(), Some("theme=dark".into())))
    );
}

#[test]
fn host_without_a_value_takes_no_flag() {
    match parse(args(&["C:\\x.pdf", "--host", "--toggle"])) {
        Role::Viewer(v) => assert!(v.toggle && v.host.is_none()),
        other => panic!("{other:?}"),
    }
    match parse(args(&["C:\\x.pdf", "--host"])) {
        Role::Viewer(v) => assert!(v.host.is_none()),
        other => panic!("{other:?}"),
    }
}

#[test]
fn host_spec_reaches_the_viewer_and_is_not_a_file() {
    match parse(args(&["--toggle", "C:\\x.pdf", "--host", "frame=1,2,3,4"])) {
        Role::Viewer(v) => assert!(v.toggle && v.file == PathBuf::from("C:\\x.pdf") && v.host.as_deref() == Some("frame=1,2,3,4")),
        other => panic!("{other:?}"),
    }
}

#[test]
fn settings_opens_the_settings_window() {
    assert_eq!(parse(args(&["--settings"])), Role::Settings { updated_from: None });
    assert_eq!(parse(args(&["--settings", "--debug"])), Role::Settings { updated_from: None });
}

#[test]
fn updated_from_reaches_the_settings_window_and_is_not_a_file() {
    let from = |v: &str| Role::Settings { updated_from: Some(v.to_string()) };
    assert_eq!(parse(args(&["--settings", "--updated-from", "1.2.3"])), from("1.2.3"));
    assert_eq!(parse(args(&["--settings", "--updated-from", "1.2.3", "--debug"])), from("1.2.3"));
    assert_eq!(parse(args(&["--updated-from", "1.2.3", "--settings"])), from("1.2.3"));
    // No value: nothing to carry, and nothing taken as a file.
    assert_eq!(parse(args(&["--settings", "--updated-from"])), Role::Settings { updated_from: None });
    // Without --settings the value is still consumed, not opened as a file.
    assert_eq!(parse(args(&["--updated-from", "1.2.3"])), Role::Helper);
}

#[test]
fn admin_update_takes_an_optional_zip_or_rollback() {
    let zip = |z: &str| Role::AdminUpdate(AdminUpdate { zip: Some(PathBuf::from(z)), rollback: false, test: false });
    assert_eq!(parse(args(&["--admin-update"])), Role::AdminUpdate(AdminUpdate { zip: None, rollback: false, test: false }));
    assert_eq!(parse(args(&["--admin-update", "\\\\srv\\share\\qlite-0.2.0-win-x64.zip"])), zip("\\\\srv\\share\\qlite-0.2.0-win-x64.zip"));
    assert_eq!(parse(args(&["C:\\a b\\q.zip", "--admin-update"])), zip("C:\\a b\\q.zip"), "order doesn't matter");
    assert_eq!(parse(args(&["--admin-update", "--rollback"])), Role::AdminUpdate(AdminUpdate { zip: None, rollback: true, test: false }));
    assert_eq!(parse(args(&["--rollback", "--admin-update"])), Role::AdminUpdate(AdminUpdate { zip: None, rollback: true, test: false }));
    // Both are kept, for the runner to refuse.
    assert_eq!(parse(args(&["--admin-update", "--rollback", "q.zip"])), Role::AdminUpdate(AdminUpdate { zip: Some(PathBuf::from("q.zip")), rollback: true, test: false }));
    // --debug beside it changes nothing; --rollback alone is not a file to preview.
    assert_eq!(parse(args(&["--admin-update", "--debug"])), Role::AdminUpdate(AdminUpdate { zip: None, rollback: false, test: false }));
    assert_eq!(parse(args(&["--admin-update", "--test-copy"])), Role::AdminUpdate(AdminUpdate { zip: None, rollback: false, test: true }));
    assert_eq!(parse(args(&["--rollback"])), Role::Helper);
}

#[test]
fn restart_is_a_helper_flag_and_not_a_file() {
    assert_eq!(parse(args(&["--helper", "--restart", "--debug"])), Role::Helper);
    assert_eq!(parse(args(&["--restart"])), Role::Helper);
    assert!(restart_flag(&args(&["--helper", "--restart"])));
    assert!(!restart_flag(&args(&["--helper", "--debug"])));
}

#[test]
fn restart_takes_the_old_helpers_process_id_and_a_bare_one_still_works() {
    assert_eq!(parse(args(&["--helper", "--restart", "4242", "--debug"])), Role::Helper);
    assert_eq!(parse(args(&["--restart", "4242"])), Role::Helper, "the number is not a file");
    assert_eq!(parse(args(&["--restart", "4242", "--helper"])), Role::Helper);
    assert!(restart_flag(&args(&["--helper", "--restart", "4242"])));
    assert_eq!(restart_pid(&args(&["--helper", "--restart", "4242", "--debug"])), Some(4242));
    assert_eq!(restart_pid(&args(&["--restart", "7"])), Some(7));
    // Bare (an older Helper started this one): no pid, same Helper as before.
    assert_eq!(restart_pid(&args(&["--helper", "--restart"])), None);
    assert_eq!(restart_pid(&args(&["--helper", "--restart", "--debug"])), None);
    assert_eq!(parse(args(&["--helper", "--restart", "--debug"])), Role::Helper);
    assert_eq!(restart_pid(&args(&["--helper", "--restart", "x1"])), None);
    assert_eq!(restart_pid(&args(&["--helper", "--debug"])), None);
    // A path after a bare --restart is still a file for a Viewer.
    assert!(matches!(parse(args(&["--restart", "C:\\a.txt"])), Role::Viewer(_)));
}

#[test]
fn admin_window_is_its_own_role() {
    assert_eq!(parse(args(&["--admin-window"])), Role::AdminWindow);
    assert_eq!(parse(args(&["--admin-settings"])), Role::AdminSettings);
    assert_eq!(parse(args(&["--admin-settings", "--debug"])), Role::AdminSettings);
    assert_eq!(parse(args(&["--admin-window", "--debug"])), Role::AdminWindow);
    assert_eq!(parse(args(&["--admin-update", "--admin-window"])), Role::AdminWindow, "the window wins over the console update");
}

#[test]
fn unknown_flags_are_skipped_not_previewed() {
    assert_eq!(parse(args(&["--some-future-flag"])), Role::Helper);
    assert!(matches!(parse(args(&["C:\\a.txt", "--some-future-flag"])), Role::Viewer(v) if v.file == PathBuf::from("C:\\a.txt")));
}

#[test]
fn everything_after_double_dash_is_the_file() {
    for name in ["--admin-window", "--settings", "--helper", "-x"] {
        let role = parse(args(&["--failed", "--", name]));
        assert!(matches!(&role, Role::Viewer(v) if v.file == PathBuf::from(name) && v.failed), "{name}: {role:?}");
    }
    assert!(!debug_flag(&args(&["--", "--debug"])));
    assert!(!restart_flag(&args(&["--", "--restart"])));
}

#[test]
fn viewer_command_line_round_trips() {
    use qlite::cli::viewer_args;
    for (path, failed, debug) in [(r"C:\a.pdf", false, false), ("--admin-window", true, true)] {
        let line: Vec<String> = viewer_args(std::path::Path::new(path), failed, None, debug).iter().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(line.last().map(String::as_str), Some(path));
        assert_eq!(line[line.len() - 2], "--");
        assert!(matches!(parse(line.clone()), Role::Viewer(v) if v.file == PathBuf::from(path) && v.failed == failed));
        assert_eq!(debug_flag(&line), debug);
    }
}

#[test]
fn a_refused_viewer_carries_its_reason_and_never_mistakes_it_for_a_flag() {
    use qlite::cli::viewer_args_refused;
    let why = "apps in an AppContainer can't read qlite.exe in C:\\Program Files\\qlite-test";
    for reason in [why, "--helper", ""] {
        let line: Vec<String> =
            viewer_args_refused(std::path::Path::new(r"C:\a.pdf"), false, Some(reason), None, true).iter().map(|a| a.to_string_lossy().into_owned()).collect();
        let role = parse(line.clone());
        assert!(matches!(&role, Role::Viewer(v) if v.refused.as_deref() == Some(reason) && v.file == PathBuf::from(r"C:\a.pdf")), "{reason}: {role:?}");
        assert!(debug_flag(&line));
    }
    assert!(matches!(parse(args(&["--", "C:\\a.pdf"])), Role::Viewer(v) if v.refused.is_none()));
}

#[test]
fn the_copy_out_process_takes_its_paths_after_the_marker() {
    use qlite::cli::{copy_out_args, CopyOutArgs};
    let a = CopyOutArgs {
        window: 4242,
        items: 3,
        staging: PathBuf::from("\\\\?\\C:\\t\\qlite-archive-9-1\\out-1"),
        reply: PathBuf::from("C:\\t\\qlite-archive-9-1\\out-1"),
        archives: vec![PathBuf::from("--helper"), PathBuf::from("C:\\d\\a.zip")],
    };
    let argv: Vec<String> = copy_out_args(&a).into_iter().map(|s| s.into_string().unwrap()).collect();
    assert_eq!(parse(argv), Role::CopyOut(a));
    // Malformed: never a Viewer or a Helper.
    assert_eq!(parse(args(&["--copy-out", "x", "1", "--", "C:\\s", "C:\\r"])), Role::Remote(Remote::Nothing));
    assert_eq!(parse(args(&["--copy-out", "5", "1", "--", "C:\\s"])), Role::Remote(Remote::Nothing));
    assert_eq!(parse(args(&["--copy-out", "5", "1"])), Role::Remote(Remote::Nothing));
}

#[test]
fn host_with_no_spec_leaves_the_file_a_file_and_never_starts_a_helper() {
    for path in [r"C:\x.pdf", r"\\server\share\x=1.pdf"] {
        match parse(args(&["--toggle", "--host", path])) {
            Role::Viewer(v) => assert!(v.toggle && v.host.is_none() && v.file == PathBuf::from(path)),
            other => panic!("{other:?}"),
        }
    }
    for nothing in [&["--toggle"][..], &["--host", "theme=dark"], &["--toggle", "--host", "theme=dark"]] {
        assert_eq!(parse(args(nothing)), Role::Remote(Remote::Nothing), "{nothing:?}");
    }
}

#[test]
fn the_helper_is_asked_for_everything_but_its_own_viewers_and_runs_with_a_job() {
    use qlite::cli::{request, viewer_args};
    use qlite::handover::How;
    use qlite::preview_request::PreviewRequest;
    let of = |a: &[&str]| request(&parse(args(a)), debug_flag(&args(a)));
    let file = |how, host: Option<&str>| Some(PreviewRequest::File { how, path: PathBuf::from(r"C:\x.pdf"), host: host.map(str::to_string) });
    assert_eq!(of(&[r"C:\x.pdf"]), file(How::Show, None));
    assert_eq!(of(&["--toggle", r"C:\x.pdf", "--host", "theme=dark"]), file(How::Toggle, Some("theme=dark")));
    assert_eq!(of(&["--switch", r"C:\x.pdf"]), file(How::Switch, None));
    assert_eq!(of(&["--close"]), Some(PreviewRequest::Close));
    for own in ["--bench", "--trace", "--debug", "--failed", "--from-helper"] {
        assert_eq!(of(&[r"C:\x.pdf", own]), None, "{own}");
    }
    assert_eq!(of(&["--helper"]), None);
    let line = viewer_args(std::path::Path::new(r"C:\x.pdf"), false, Some("theme=dark"), false);
    let role = parse(line.iter().map(|a| a.to_string_lossy().into_owned()).collect());
    assert_eq!(request(&role, false), None, "a Viewer the Helper starts never asks it back");
    assert!(matches!(role, Role::Viewer(v) if v.host.as_deref() == Some("theme=dark")));
}

#[test]
fn a_request_round_trips_and_names_only_files_to_preview() {
    use qlite::handover::How;
    use qlite::preview_request::PreviewRequest;
    let of = |path: &str, host: Option<&str>| PreviewRequest::File { how: How::Toggle, path: PathBuf::from(path), host: host.map(str::to_string) };
    for r in [of(r"C:\a|b \u{e9}.pdf", Some("theme=dark|x")), of(r"\\s\share\a.pdf", None), PreviewRequest::Close] {
        assert_eq!(PreviewRequest::decode(&r.encode().unwrap()), Some(r));
    }
    for bad in ["x.pdf", r"\\.\pipe\x", "--admin-window", r"\\?\C:\a.pdf"] {
        assert_eq!(of(bad, None).encode(), None, "{bad}");
        assert_eq!(PreviewRequest::decode(&format!("t|0|{bad}")), None, "{bad}");
    }
    for bad in ["", "t", "t|", "t|99|C:\\a.pdf", "q|0|C:\\a.pdf"] {
        assert_eq!(PreviewRequest::decode(bad), None, "{bad}");
    }
}

#[test]
fn a_previewer_left_registered_by_an_old_test_build_opens_nothing() {
    assert_eq!(parse(args(&["--preview-pane", ".pdf", "-Embedding"])), Role::Remote(Remote::Nothing));
}
