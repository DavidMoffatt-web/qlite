//! One request for the Preview, whoever sends it: QuickLook's pipe
//! ([`crate::quicklook_pipe`]) or the command line (`qlite.exe <path>`, `--toggle`, `--switch`,
//! `--close`, with `--host` or not).
//!
//! The Helper decides what each does, so it always knows what is showing and handles a Viewer
//! that is still starting. The command line sends its request to a window of the Helper's own
//! ([`crate::handover::REQUEST_WINDOW_CLASS`]) and talks to the Preview itself only when no
//! Helper takes it.
//!
//! That window is not the one Viewers report to (`helper::intake`): a request names any file,
//! and the Helper hands a Viewer in the AppContainer the file it is to show, opened. A Viewer
//! taken over by a file must not be able to ask, so Windows drops what low integrity sends here.

use crate::cut::Cut;
use std::path::PathBuf;

use crate::handover::How;
use crate::helper::intake::preview_path;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreviewRequest {
    File {
        how: How,
        path: PathBuf,
        /// The `--host` spec, as given: show it in that program's frame ([`crate::host_frame`]).
        host: Option<String>,
    },
    Close,
}

/// Who asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asker {
    /// An app on QuickLook's pipe: like Space in Explorer, so the file type switches count.
    Pipe,
    /// `qlite.exe` run with a file or a flag: shown whatever those say.
    CommandLine,
}

impl PreviewRequest {
    /// The data of a [`crate::handover::PREVIEW_REQUEST`] message: `how|spec length|spec` and
    /// the path straight after (length 0: no spec), or `c` for Close. None for a path the
    /// Helper wouldn't take.
    pub fn encode(&self) -> Option<String> {
        match self {
            PreviewRequest::Close => Some("c".into()),
            PreviewRequest::File { how, path, host } => {
                let path = path.to_str().filter(|p| preview_path(p).is_some())?;
                let host = host.as_deref().unwrap_or_default();
                Some(format!("{}|{}|{host}{path}", how.letter(), host.len()))
            }
        }
    }

    pub fn decode(data: &str) -> Option<PreviewRequest> {
        if data == "c" {
            return Some(PreviewRequest::Close);
        }
        let (how, rest) = data.split_once('|')?;
        let (how, (host, path)) = (How::from_letter(how)?, split_host(rest)?);
        Some(PreviewRequest::File { how, path: preview_path(path)?, host: host.map(str::to_string) })
    }
}

/// The spec (None when empty) and the rest of `length|spec...`.
pub(crate) fn split_host(text: &str) -> Option<(Option<&str>, &str)> {
    let (len, rest) = text.split_once('|')?;
    let len: usize = len.parse().ok()?;
    let host = rest.get(..len)?;
    Some(((!host.is_empty()).then_some(host), rest.cut(len..)))
}
