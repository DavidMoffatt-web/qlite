//! Lines on QuickLook's pipe, as RustyFiles and Arke write them.

use std::path::PathBuf;

use qlite::handover::How;
use qlite::preview_request::PreviewRequest;
use qlite::quicklook_pipe::{parse, parse_all, pipe_name, MAX_BYTES};

fn file(how: How, path: &str) -> PreviewRequest {
    PreviewRequest::File { how, path: PathBuf::from(path), host: None }
}

#[test]
fn the_pipe_is_named_after_the_user_as_quicklook_names_it() {
    assert_eq!(pipe_name("S-1-5-21-1-2-3-1001"), r"\\.\pipe\QuickLook.App.Pipe.S-1-5-21-1-2-3-1001");
}

#[test]
fn rustyfiles_lines_have_an_empty_options_field() {
    assert_eq!(
        parse("QuickLook.App.PipeMessages.Toggle|C:\\A folder\\photo.jpg|\r\n"),
        Some(file(How::Toggle, r"C:\A folder\photo.jpg"))
    );
    assert_eq!(
        parse("QuickLook.App.PipeMessages.Switch|C:\\A folder\\b.pdf|\r\n"),
        Some(file(How::Switch, r"C:\A folder\b.pdf"))
    );
}

#[test]
fn arke_lines_have_no_options_field() {
    assert_eq!(
        parse("QuickLook.App.PipeMessages.Toggle|D:\\Work\\report.docx\r\n"),
        Some(file(How::Toggle, r"D:\Work\report.docx"))
    );
}

#[test]
fn options_after_the_path_are_ignored() {
    assert_eq!(
        parse("QuickLook.App.PipeMessages.Toggle|\\\\server\\share\\a.txt|Topmost,Foo"),
        Some(file(How::Toggle, r"\\server\share\a.txt"))
    );
}

#[test]
fn close_needs_no_path() {
    assert_eq!(parse("QuickLook.App.PipeMessages.Close|"), Some(PreviewRequest::Close));
    assert_eq!(parse("QuickLook.App.PipeMessages.Close"), Some(PreviewRequest::Close));
}

#[test]
fn other_messages_and_bad_lines_are_ignored() {
    for line in [
        "QuickLook.App.PipeMessages.Invoke|C:\\a.txt|",
        "QuickLook.App.PipeMessages.Quit|",
        "QuickLook.App.PipeMessages.Forget|",
        "QuickLook.App.PipeMessages.Fullscreen|C:\\a.txt",
        "QuickLook.App.PipeMessages.Toggle|relative\\a.txt|",
        "QuickLook.App.PipeMessages.Toggle|",
        "Toggle|C:\\a.txt|",
        "",
        "garbage",
    ] {
        assert_eq!(parse(line), None, "{line:?}");
    }
}

#[test]
fn one_connection_may_carry_several_lines_and_a_byte_order_mark() {
    let bytes = "\u{feff}QuickLook.App.PipeMessages.Toggle|C:\\a.txt|\r\nQuickLook.App.PipeMessages.Close|\r\n".as_bytes();
    assert_eq!(parse_all(bytes), vec![file(How::Toggle, r"C:\a.txt"), PreviewRequest::Close]);
}

#[test]
fn a_flood_is_cut_at_the_limit() {
    let mut bytes = b"QuickLook.App.PipeMessages.Close|\r\n".to_vec();
    bytes.extend(std::iter::repeat_n(b'x', MAX_BYTES * 2));
    assert_eq!(parse_all(&bytes), vec![PreviewRequest::Close]);
}

#[test]
fn a_line_cut_by_the_limit_is_not_acted_on() {
    let mut bytes = b"QuickLook.App.PipeMessages.Toggle|C:\\".to_vec();
    bytes.extend(std::iter::repeat_n(b'a', MAX_BYTES));
    assert_eq!(parse_all(&bytes), vec![]);
}
