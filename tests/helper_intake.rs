//! The Helper intake: what a sender nobody vouches for (a sandboxed Viewer, or anything else
//! at low integrity) can make the Helper do, tag by tag.

use std::path::PathBuf;

use qlite::handover::{
    copy_out_request, decoder_request, COPY_OUT, LOOK_UP_HASH, PINNED, PIN_REFUSED, RELOAD_SETTINGS, RETIRED, SAVE_SETTING,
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
fn decoder_requests_refuse_pseudo_handles() {
    assert!(read(Window::DecoderBroker, SPAWN_DECODER, Some("42|-1|-1|")).is_none());
}
