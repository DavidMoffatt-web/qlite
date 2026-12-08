//! QuickLook's named pipe, which qlite can answer in QuickLook's place.
//!
//! Some file managers hand the selected file to QuickLook (QL-Win) themselves instead of
//! waiting for QuickLook to read Explorer's selection: RustyFiles ("Space opens QuickLook") and
//! Arke (its external preview program, in the pipe form). They write one line to
//! `\\.\pipe\QuickLook.App.Pipe.<the user's SID>` per connection: `Message|path|options`, where
//! the message is `QuickLook.App.PipeMessages.Toggle` (open the file, or close the preview of
//! it) or `QuickLook.App.PipeMessages.Switch` (move an open preview to the file; nothing while
//! none is open). With `[apps] quicklook_apps` on, the Helper listens on that pipe while
//! QuickLook itself isn't, so those apps reach qlite with no change on their side.
//!
//! This file is the platform-free part: the pipe's name and what a line asks for. The pipe
//! itself is in `src/win/quicklook_pipe.rs`.

use std::path::PathBuf;

use crate::file_managers::window_text_path;
use crate::helper::Selection;

/// The pipe's name for the user with this SID (`S-1-5-21-...`), as QuickLook names it.
pub fn pipe_name(sid: &str) -> String {
    format!(r"\\.\pipe\QuickLook.App.Pipe.{sid}")
}

/// What one line on the pipe asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Message {
    /// Show this file, or close the Preview if it shows it already (Space).
    Toggle(PathBuf),
    /// The selection moved to this file: an open Preview follows it.
    Switch(PathBuf),
    /// Close the Preview.
    Close,
}

const PREFIX: &str = "QuickLook.App.PipeMessages.";

/// Most bytes read from one connection. A line is one path; anything longer is not a client
/// QuickLook's protocol knows.
pub const MAX_BYTES: usize = 64 * 1024;

/// The message in one line, or `None` for one qlite doesn't act on: QuickLook's other messages
/// (Invoke, Forget, Fullscreen, Reload, Quit, RunAndClose), anything malformed, and a path
/// that isn't a full one (a drive or a share).
pub fn parse(line: &str) -> Option<Message> {
    let line = line.trim_matches(|c: char| c == '\r' || c == '\n' || c == '\0');
    let (message, rest) = line.split_once('|').unwrap_or((line, ""));
    let name = message.trim().strip_prefix(PREFIX)?;
    // A path can't contain `|`, so the options (if any) start at the next one.
    let path = rest.split('|').next().unwrap_or_default();
    let file = || match window_text_path(path) {
        Selection::One(p) => Some(p),
        _ => None,
    };
    match name {
        "Toggle" => file().map(Message::Toggle),
        "Switch" => file().map(Message::Switch),
        "Close" => Some(Message::Close),
        _ => None,
    }
}

/// Every message in what one connection wrote (normally one line). Past [`MAX_BYTES`] only
/// whole lines before the limit count, so a path cut short is never acted on.
pub fn parse_all(bytes: &[u8]) -> Vec<Message> {
    let bytes = if bytes.len() > MAX_BYTES {
        let cut = &bytes[..MAX_BYTES];
        &cut[..cut.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1)]
    } else {
        bytes
    };
    let text = String::from_utf8_lossy(bytes);
    // A byte order mark from a client that writes one.
    let text = text.trim_start_matches('\u{feff}');
    text.lines().filter_map(parse).collect()
}
