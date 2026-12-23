//! The Helper intake: what a sender nobody vouches for (a sandboxed Viewer, or anything else
//! at low integrity) can make the Helper do, tag by tag.

use std::path::PathBuf;

use qlite::handover::{
    allow_servers_text, copy_out_request, decoder_request, file_request, parse_allow_servers, parse_file_request, parse_servers_answer, servers_answer, FileKind, FileRequest, COPY_OUT, FILE_REQUEST, LOOK_UP_HASH, PINNED, PIN_REFUSED, RELOAD_SETTINGS, RETIRED, SAVE_SETTING,
    SPAWN_DECODER, UNPINNED,
};
use qlite::helper::intake::{preview_path, read, Request, Window};
use qlite::helper::Event;

fn helper(tag: usize, data: Option<&str>) -> Option<Request> {
    read(Window::Helper, tag, data)
}

#[test]
fn pin_reports_become_events() {
    assert!(matches!(helper(PINNED, None), Some(Request::Event(Event::PreviewPinned))));
    assert!(matches!(helper(PIN_REFUSED, None), Some(Request::Event(Event::PinRefused))));
    assert!(matches!(helper(RETIRED, None), Some(Request::Event(Event::ViewerGone))));
    assert!(matches!(helper(RELOAD_SETTINGS, None), Some(Request::ReloadSettings)));
}

#[test]
fn unpinned_takes_only_a_file_to_preview() {
    let Some(Request::Event(Event::PreviewUnpinned(p))) = helper(UNPINNED, Some(r"C:\Docs\a.pdf")) else { panic!() };
    assert_eq!(p, PathBuf::from(r"C:\Docs\a.pdf"));
    assert!(helper(UNPINNED, Some(r"\\server\share\a.pdf")).is_some());
    // B3: a "path" that would be read as a flag on the next Viewer's command line.
    for bad in ["--admin-window", "-x", r"relative\a.pdf", r"\\.\PhysicalDrive0", r"\\?\GLOBALROOT\Device\x", r"\\?\C:\a.pdf", ""] {
        assert!(helper(UNPINNED, Some(bad)).is_none(), "{bad}");
    }
    assert!(helper(UNPINNED, None).is_none());
}

#[test]
fn file_to_preview() {
    for good in [r"C:\a.pdf", r"d:\Folder with spaces\b.docx", r"\\nas\share\c.heic"] {
        assert_eq!(preview_path(good), Some(PathBuf::from(good)), "{good}");
    }
    for bad in ["--settings", "-", r"C:a.pdf", r"\a.pdf", r"\\.\pipe\x", r"\\?\UNC\nas\x", "C:\\a\0.pdf", r"\\", r"\\server"] {
        assert_eq!(preview_path(bad), None, "{bad}");
    }
}

#[test]
fn saves_and_lookups_are_checked() {
    assert!(matches!(helper(SAVE_SETTING, Some("window:1,2,800,600")), Some(Request::Event(Event::SaveSetting(_)))));
    assert!(helper(SAVE_SETTING, Some("sandbox:false")).is_none());
    let hash = "a".repeat(64);
    assert!(matches!(helper(LOOK_UP_HASH, Some(&hash)), Some(Request::LookUp(url)) if url.starts_with("https://www.virustotal.com/")));
    assert!(helper(LOOK_UP_HASH, Some("https://evil.example/")).is_none());
}

#[test]
fn copy_out_is_parsed_here() {
    let data = copy_out_request(0x1234, 2, std::path::Path::new(r"C:\Users\u\AppData\Local\qlite\tmp\qlite-archive-1-1\out-1"));
    let Some(Request::CopyOut(r)) = helper(COPY_OUT, Some(&data)) else { panic!() };
    assert_eq!((r.hwnd, r.items), (0x1234, 2));
    assert!(helper(COPY_OUT, Some("0|1|C:\\x")).is_none());
}

#[test]
fn copy_out_refuses_staging_paths_of_the_wrong_shape() {
    for bad in [
        r"\\server\share\qlite-archive-1-1\out-1",
        r"\\?\C:\t\qlite-archive-1-1\out-1",
        r"C:\t\..\qlite-archive-1-1\out-1",
        r"C:/t/qlite-archive-1-1/out-1",
        r"C:\t\qlite-archive-1-1\out-1\x",
        r"relative\qlite-archive-1-1\out-1",
    ] {
        assert!(helper(COPY_OUT, Some(&format!("5|1|{bad}"))).is_none(), "{bad}");
    }
}

#[test]
fn each_window_takes_only_its_own_tags() {
    let decoder = decoder_request(42, 4, 8, None);
    assert!(matches!(read(Window::DecoderBroker, SPAWN_DECODER, Some(&decoder)), Some(Request::SpawnDecoder(_))));
    // The decoder request is the broker's alone, and the broker takes nothing else.
    assert!(helper(SPAWN_DECODER, Some(&decoder)).is_none());
    for tag in [PINNED, UNPINNED, RETIRED, SAVE_SETTING, COPY_OUT, LOOK_UP_HASH, RELOAD_SETTINGS] {
        assert!(read(Window::DecoderBroker, tag, Some(r"C:\a.pdf")).is_none(), "{tag:#x}");
    }
    assert!(helper(0x1234_5678, Some("x")).is_none());
}

#[test]
fn player_requests_go_to_the_broker_only() {
    let player = qlite::handover::player_request(42, 4, 8);
    assert!(matches!(read(Window::DecoderBroker, qlite::handover::SPAWN_PLAYER, Some(&player)), Some(Request::SpawnPlayer(_))));
    assert!(helper(qlite::handover::SPAWN_PLAYER, Some(&player)).is_none());
    let pane = qlite::handover::SPAWN_PANE_VIEWER;
    let good = qlite::handover::pane_request(12, 64, qlite::pane::Host::Outlook);
    assert!(matches!(read(Window::DecoderBroker, pane, Some(&good)), Some(Request::PaneViewer { pid: 12, file: 64, host: qlite::pane::Host::Outlook })));
    assert!(helper(pane, Some(&good)).is_none());
    for bad in ["", "12", "12|64", "0|64|outlook", "12|0|outlook", "12|-4|outlook", "12|63|outlook", "12|64|1", "12|64|outlook|1", "x|64|outlook"] {
        assert!(read(Window::DecoderBroker, pane, Some(bad)).is_none(), "{bad}");
    }
    let place = qlite::pane::WindowRequest { window: 12, frame: 34, act: qlite::pane::WindowAct::Place(400, 300) };
    assert!(matches!(read(Window::DecoderBroker, qlite::handover::PANE_WINDOW, Some(&place.encode())), Some(Request::PaneWindow(r)) if r == place));
    assert!(helper(qlite::handover::PANE_WINDOW, Some(&place.encode())).is_none());
}

#[test]
fn decoder_requests_refuse_pseudo_handles() {
    assert!(read(Window::DecoderBroker, SPAWN_DECODER, Some("42|-1|-1|")).is_none());
}

#[test]
fn decoder_requests_take_only_a_file_to_preview() {
    assert!(read(Window::DecoderBroker, SPAWN_DECODER, Some(&decoder_request(42, 4, 8, Some(std::path::Path::new(r"C:\a.heic"))))).is_some());
    for bad in [r"\\?\C:\a.heic", r"\\.\pipe\x", r"relative\a.heic", r"-x"] {
        assert!(read(Window::DecoderBroker, SPAWN_DECODER, Some(&format!("42|4|8|{bad}"))).is_none(), "{bad}");
    }
}

#[test]
fn file_requests_go_to_the_broker_only() {
    let data = file_request(42, FileKind::File, 8, r"C:\Downloads\SHA256SUMS");
    let Some(Request::File(r)) = read(Window::DecoderBroker, FILE_REQUEST, Some(&data)) else { panic!() };
    assert_eq!(r, FileRequest { pid: 42, kind: FileKind::File, anchor: 8, text: r"C:\Downloads\SHA256SUMS".into() });
    assert!(helper(FILE_REQUEST, Some(&data)).is_none());
}

#[test]
fn file_requests_are_shaped_like_files_or_servers() {
    let parse = |d: &str| parse_file_request(d);
    assert!(parse(&file_request(42, FileKind::Picture, 0, r"\\fs01\share\a.png")).is_some());
    assert!(parse(&file_request(42, FileKind::Folder, 12, r"C:\Docs")).is_some());
    assert_eq!(parse(&file_request(42, FileKind::Any, 12, r"C:\Docs\gone.txt")).map(|r| r.kind), Some(FileKind::Any));
    assert_eq!(parse(&file_request(42, FileKind::AllowServers, 4, r"7:\\fs01;\\files.corp.local")).map(|r| r.kind), Some(FileKind::AllowServers));
    for bad in [
        file_request(0, FileKind::File, 4, r"C:\a"),
        file_request(42, FileKind::File, -4, r"C:\a"),
        file_request(42, FileKind::File, 6, r"C:\a"),
        file_request(42, FileKind::File, 4, r"\\?\C:\a"),
        file_request(42, FileKind::File, 4, r"\\.\pipe\x"),
        file_request(42, FileKind::File, 4, "a.txt"),
        file_request(42, FileKind::AllowServers, 4, r"7:fs01"),
        file_request(42, FileKind::AllowServers, 4, r"7:\\fs01\share"),
        file_request(42, FileKind::AllowServers, 4, r"\\fs01"),
        file_request(42, FileKind::AllowServers, 4, r"x:\\fs01"),
        file_request(42, FileKind::AllowServers, 4, "7:"),
        file_request(42, FileKind::AllowServers, 4, ""),
        "42|x|4|C:\\a".to_string(),
    ] {
        assert!(parse(&bad).is_none(), "{bad}");
    }
}

#[test]
fn server_questions_round_trip() {
    let servers = vec![r"\\fs01".to_string(), r"\\files.corp.local".to_string()];
    assert_eq!(parse_allow_servers(&allow_servers_text(7, &servers)), Some((7, servers)));
    assert_eq!(parse_servers_answer(&servers_answer(7, true)), Some((7, true)));
    assert_eq!(parse_servers_answer(&servers_answer(8, false)), Some((8, false)));
    for bad in ["7|", "7|yes", "|y", "x|y", "7"] {
        assert_eq!(parse_servers_answer(bad), None, "{bad}");
    }
}
