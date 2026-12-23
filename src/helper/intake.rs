//! The Helper intake: every message a lower-trust process can send the Helper, turned into a
//! request or a refusal.
//!
//! Two Helper windows take WM_COPYDATA from low integrity: the one Viewers report pins,
//! saves and "Copy to..." to, and the broker (photo decoders, and files for Viewers in an
//! AppContainer). Windows doesn't say who sent a
//! WM_COPYDATA, so every message is read as if a stranger at low integrity wrote it: each
//! tag says what such a sender may cause, and anything else is refused. The Win32 window
//! procedures only hand the tag and bytes here and act on what comes back. QuickLook's pipe
//! and the command line keep their own parsers: neither can be reached from low integrity.

use std::path::{Path, PathBuf};

use super::Event;
use crate::handover::{
    parse_copy_out, parse_decoder_request, parse_file_request, COPY_TEXT, parse_save, virustotal_url, CopyOutRequest, DecoderRequest,
    FileRequest, COPY_OUT, FILE_REQUEST, LOOK_UP_HASH, PINNED, PIN_REFUSED, RELOAD_SETTINGS, RETIRED, SAVE_SETTING, SPAWN_DECODER, UNPINNED,
};

/// Which of the Helper's windows the message reached.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Window {
    /// The Helper's own message window (`handover::HELPER_WINDOW_CLASS`).
    Helper,
    /// The decoder broker (`handover::DECODER_BROKER_CLASS`).
    DecoderBroker,
}

/// What a message may make the Helper do.
#[derive(Debug)]
pub enum Request {
    /// For the Helper's decisions: a pin report, a settings save, a Viewer retiring.
    Event(Event),
    /// Read the settings file again. Anyone may ask: it reads only the user's own file.
    ReloadSettings,
    /// Open VirusTotal's page: the Helper built the URL from a hash, nothing else.
    LookUp(String),
    /// "Copy to..." from an archive's listing. Where it may copy from is still the copy-out
    /// module's check.
    CopyOut(CopyOutRequest),
    /// Open the file a Preview shows in its default app. Whether that Viewer was handed it is
    /// the Helper's check.
    OpenFile(crate::open_file::OpenRequest),
    /// Put text on the clipboard for a Viewer that may not (Copy text in an AppContainer).
    CopyText(String),
    /// Start a photo decoder. Which process the handles may come from is the broker's check.
    SpawnDecoder(DecoderRequest),
    /// Start a throwaway media player (`media_pipe`), checked as a decoder is.
    SpawnPlayer(DecoderRequest),
    /// Start a Viewer for another program's preview pane (`pane`) on the file the process
    /// `pid` has open in `file`. Which process and which file it may be is the broker's check.
    PaneViewer { pid: u32, file: isize, host: crate::pane::Host },
    /// Place, resize or pass a message to the window of a Viewer in a pane. Whose windows they
    /// are is the broker's check.
    PaneWindow(crate::pane::WindowRequest),
    /// Open a file for a Viewer in an AppContainer. What it may have is the broker's check.
    File(FileRequest),
}

/// The request in a message with `tag` and `data` that reached `window`, or None to refuse it.
pub fn read(window: Window, tag: usize, data: Option<&str>) -> Option<Request> {
    match window {
        Window::DecoderBroker => match tag {
            SPAWN_DECODER => parse_decoder_request(data?).map(Request::SpawnDecoder),
            crate::handover::SPAWN_PLAYER => crate::handover::parse_player_request(data?).map(Request::SpawnPlayer),
            crate::handover::SPAWN_PANE_VIEWER => crate::handover::parse_pane_request(data?).map(|(pid, file, host)| Request::PaneViewer { pid, file, host }),
            crate::handover::PANE_WINDOW => crate::pane::WindowRequest::decode(data?).map(Request::PaneWindow),
            FILE_REQUEST => parse_file_request(data?).map(Request::File),
            _ => None,
        },
        Window::Helper => match tag {
            PINNED => Some(Request::Event(Event::PreviewPinned)),
            UNPINNED => preview_path(data?).map(|p| Request::Event(Event::PreviewUnpinned(p))),
            PIN_REFUSED => Some(Request::Event(Event::PinRefused)),
            RETIRED => Some(Request::Event(Event::ViewerGone)),
            SAVE_SETTING => parse_save(data?).map(|c| Request::Event(Event::SaveSetting(c))),
            RELOAD_SETTINGS => Some(Request::ReloadSettings),
            LOOK_UP_HASH => virustotal_url(data?).map(Request::LookUp),
            COPY_OUT => parse_copy_out(data?).map(Request::CopyOut),
            crate::open_file::OPEN_FILE => crate::open_file::parse(data?).map(Request::OpenFile),
            COPY_TEXT => data.filter(|t| !t.is_empty() && t.len() <= crate::documents::select::COPY_CAP).map(|t| Request::CopyText(t.to_string())),
            _ => None,
        },
    }
}

/// `text` as a file to preview, or None: a full path on a drive (`C:\...`) or a share
/// (`\\server\share\...`). Refused: anything that could be read as a flag on a Viewer's
/// command line, relative paths, device and `\\?\` paths, and NULs. Shape only: nothing is
/// opened, so a path on a slow share never holds up the thread that asks.
pub fn preview_path(text: &str) -> Option<PathBuf> {
    let b = text.as_bytes();
    let drive = b.len() > 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\';
    let share = text.strip_prefix(r"\\").is_some_and(|rest| {
        let mut parts = rest.splitn(3, '\\');
        let (server, share) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
        // `\\.\` and `\\?\` are device and verbatim paths, not servers.
        !server.is_empty() && server != "." && server != "?" && !share.is_empty() && parts.next().is_some_and(|f| !f.is_empty())
    });
    ((drive || share) && !text.contains('\0')).then(|| PathBuf::from(text))
}

/// Whether `path` is one [`preview_path`] accepts.
pub fn is_preview_path(path: &Path) -> bool {
    path.to_str().is_some_and(|t| preview_path(t).is_some())
}
