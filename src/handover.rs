//! The Viewer hand-over protocol: how the Helper and a second Viewer give a file to the
//! open Preview instead of starting another one, and how the Helper learns that a Viewer is
//! ready or gone. Both roles use these names; the Win32 plumbing is in `src/win/instance.rs`.
//!
//! The protocol, end to end:
//! - A Viewer claims [`VIEWER_MUTEX`] as it starts and holds it until it exits, so "the
//!   mutex is held" means a Preview is open or opening in this session.
//! - Once its window ([`VIEWER_WINDOW_CLASS`]) exists, the Viewer sets [`VIEWER_READY_EVENT`].
//!   The Helper waits on that event, never polls, when it has a file for a Viewer that is
//!   still starting.
//! - A file is handed over as a `WM_COPYDATA` tagged [`SHOW_PATH`], carrying the UTF-16 path.
//! - The Helper watches the Viewer's process and reads its exit code: see [`ViewerExit`].

use std::path::{Path, PathBuf};

use crate::documents::ViewMode;
use crate::pane::Host;
use crate::settings::{apply_edits, edits, Change, Settings, WindowRect, VIEWS};

/// Named objects under `Local\` live in the session's own namespace, so each user on a
/// Shared host gets their own Viewer and never blocks anyone else's.
pub const VIEWER_MUTEX: &str = "Local\\qlite-viewer";

/// Set (auto-reset) by a Viewer once its Preview window exists and can take a hand-over.
/// The Helper creates it; a Viewer started with no Helper running finds none and skips it.
pub const VIEWER_READY_EVENT: &str = "Local\\qlite-viewer-ready";

/// Window class of the Preview window. The Helper finds the Viewer by it, and a second
/// Viewer hands its path to the first through it.
pub const VIEWER_WINDOW_CLASS: &str = "qlite_window";

/// `COPYDATASTRUCT::dwData` tag for "show this path" (the bytes are the UTF-16 path).
pub const SHOW_PATH: usize = 0x716c_7368; // "qlsh"

/// `COPYDATASTRUCT::dwData` tag for "close if you show this path, else show it" (the bytes
/// are the UTF-16 path): `qlite.exe --toggle <path>`, which other file managers bind to a
/// key, so the same key opens and closes the Preview.
pub const TOGGLE_PATH: usize = 0x716c_7467; // "qltg"

/// `COPYDATASTRUCT::dwData` tag for "show this path if you are showing something" (the bytes
/// are the UTF-16 path): `qlite.exe --switch <path>`, sent as an app's selection changes. A
/// closed Preview whose Viewer still lingers stays closed. (`--close` sends WM_CLOSE, as the
/// Helper does.) A path for a host's frame travels in a [`GIVEN_PATH`] message instead.
pub const SWITCH_PATH: usize = 0x716c_7377; // "qlsw"

/// `COPYDATASTRUCT::dwData` tag for a request from the command line, to the Helper's
/// [`REQUEST_WINDOW_CLASS`] window (the data is [`crate::preview_request::PreviewRequest`]'s).
/// Answered 1 if taken.
pub const PREVIEW_REQUEST: usize = 0x716c_7271; // "qlrq"

/// Class of the Helper's message-only window that takes [`PREVIEW_REQUEST`]. Not the window
/// Viewers report to: this one stays closed to low integrity.
pub const REQUEST_WINDOW_CLASS: &str = "qlite_requests";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewerStart {
    /// Open a Preview window.
    OwnWindow,
    /// A Preview is already open in this session: give it the file and exit.
    HandOver,
}

/// What a starting Viewer does, given whether another Viewer already holds
/// [`VIEWER_MUTEX`]. A bench run measures its own window regardless.
pub fn viewer_start(another_running: bool, bench: bool) -> ViewerStart {
    if another_running && !bench {
        ViewerStart::HandOver
    } else {
        ViewerStart::OwnWindow
    }
}

/// How a Viewer process ended, from its exit code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewerExit {
    /// Exit code 0: the Preview was closed (Esc, the close box, or the Helper's Close), or
    /// the Viewer handed its file over and left.
    Closed,
    /// An NTSTATUS error code (0xC0000000 and up): an access violation, a stack overflow, or
    /// a Rust panic, which aborts with a fail-fast code. The file it was showing is to blame.
    Crashed,
    /// Any other code, or none could be read: ended from outside (Task Manager, logoff) or
    /// refused its arguments. Nothing to blame on the file.
    Killed,
}

impl ViewerExit {
    pub fn from_code(code: Option<u32>) -> Self {
        match code {
            Some(0) => ViewerExit::Closed,
            Some(c) if c >= 0xC000_0000 => ViewerExit::Crashed,
            _ => ViewerExit::Killed,
        }
    }
}

/// Most memory one Viewer may commit (not a photo decoder it starts). No real preview comes
/// near it; a file made to unpack without end stops here, the Viewer ends as a crash, and
/// the next Space shows a "couldn't be previewed" card. Files mapped for reading (big text
/// and CSV) don't count toward it.
pub const VIEWER_MEMORY_CAP: usize = 1 << 30;

/// The most memory a throwaway media player (`media_pipe`) may commit: what a Viewer may.
/// The Windows Media decoders it plays need a few tens of MB; the cap keeps a file built to
/// make one grow from taking a shared host's memory.
pub const PLAYER_MEMORY_CAP: usize = VIEWER_MEMORY_CAP;

// Pinned Previews.
//
// Pinning detaches the open Preview: its Viewer gives up [`VIEWER_MUTEX`], marks its window
// with [`PINNED_PROP`] and stops taking hand-overs, so the next Space starts a fresh Viewer.
// Pinned windows are found by enumerating [`VIEWER_WINDOW_CLASS`] windows and checking the
// property; the live Preview is the one window of that class without it.

/// Window property set on a pinned Preview's window.
pub const PINNED_PROP: &str = "qlite_pinned";

/// At most this many pinned windows per session: each is a whole Viewer (6-8 MB private,
/// more at peak), and on a Shared host that is per user.
pub const MAX_PINNED: usize = 3;

/// Class of the Helper's message-only window, where Viewers report pin changes.
pub const HELPER_WINDOW_CLASS: &str = "qlite_helper";

/// `COPYDATASTRUCT::dwData` tags. To the Helper's window:
/// - [`PINNED`]: the live Preview was pinned (no payload).
/// - [`UNPINNED`]: a pinned window became the live Preview again (payload: its UTF-16 path).
/// - [`PIN_REFUSED`]: a pin was refused, [`MAX_PINNED`] windows are already pinned.
///
/// To a pinned window, from the Helper:
/// - [`RAISE_IF_SHOWING`]: payload is a UTF-16 path; a pinned window showing that file comes
///   to the front and answers 1.
pub const PINNED: usize = 0x716c_7070; // "qlpp"
pub const UNPINNED: usize = 0x716c_7575; // "qluu"
pub const PIN_REFUSED: usize = 0x716c_7072; // "qlpr"
/// Viewer -> Helper: the live Preview closed itself but its process stays, hidden, for
/// [`LINGER_MS`] so the next Space reuses it (no payload).
pub const RETIRED: usize = 0x716c_7274; // "qlrt"
/// How long a closed live Preview's Viewer waits, hidden and empty, for the next file before
/// it exits. A hand-over into it skips the process start (about 12 ms).
pub const LINGER_MS: u32 = 5000;
pub const RAISE_IF_SHOWING: usize = 0x716c_7266; // "qlrf"
/// Helper -> every Preview: the settings changed (the settings window, the tray's theme, or F,
/// T or the volume in another Preview); the data is a [`settings_message`] with all of them.
/// A Preview takes this instead of reading the file again, which one in the AppContainer
/// couldn't. When each setting takes effect is [`crate::shown::ShownFile::apply_settings`]'s.
pub const SETTINGS: usize = 0x716c_7374; // "qlst"

/// Viewer -> Helper: make a [`Change`] in the settings file ([`save_message`]). The Helper
/// writes qlite's own changes: a sandboxed Viewer can't write the file. The settings window
/// writes the user's edits itself; both hold the settings lock while they save.
pub const SAVE_SETTING: usize = 0x716c_7373; // "qlss"

/// Viewer -> Helper: open VirusTotal's page for a file's SHA-256 in the user's browser (the
/// "Look up on VirusTotal" link on a program's card). The data is the 64 hex digits only: the
/// Helper builds the address itself ([`virustotal_url`]), so a Viewer can open that one page
/// and nothing else. A sandboxed Viewer may not be able to start a browser on its own.
pub const LOOK_UP_HASH: usize = 0x716c_7674; // "qlvt"

/// VirusTotal's page for a SHA-256 given as 64 hex digits, or `None` for anything else. Only
/// opens a page in the browser: qlite itself never sends VirusTotal (or anyone) anything.
pub fn virustotal_url(hex: &str) -> Option<String> {
    let hex = hex.trim();
    (hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| format!("https://www.virustotal.com/gui/file/{}", hex.to_ascii_lowercase()))
}

/// Viewer -> Helper: "Copy to..." in an archive's listing. The Viewer has unpacked the
/// picked files into a staging folder ([`crate::copy_out`]); the Helper asks the user for a
/// folder and copies them there, which a sandboxed Viewer can't. The data is
/// [`copy_out_request`]. Answered at once (1 if taken); the outcome comes back as
/// [`COPY_DONE`].
pub const COPY_OUT: usize = 0x716c_636f; // "qlco"

/// Helper -> the Viewer that sent [`COPY_OUT`]: how the copy went ([`copy_done`]). The Viewer
/// deletes its staging folder then.
pub const COPY_DONE: usize = 0x716c_6364; // "qlcd"

/// What a [`COPY_OUT`] message asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyOutRequest {
    /// The Viewer's window, to own the folder dialog and hear [`COPY_DONE`].
    pub hwnd: isize,
    /// How many files and folders were picked, for the dialog's title.
    pub items: usize,
    pub staging: PathBuf,
}

/// The data of a [`COPY_OUT`] message: `hwnd|items|staging`.
pub fn copy_out_request(hwnd: isize, items: usize, staging: &Path) -> String {
    format!("{hwnd}|{items}|{}", staging.display())
}

/// The request in a [`COPY_OUT`] message, or `None` if malformed or if the staging folder is
/// not spelled like one ([`crate::copy_out::staging_shape`]). Where it really is gets checked
/// separately ([`crate::copy_out::is_staging`]).
pub fn parse_copy_out(data: &str) -> Option<CopyOutRequest> {
    let mut parts = data.splitn(3, '|');
    let hwnd = parts.next()?.parse().ok().filter(|&h: &isize| h != 0)?;
    let items = parts.next()?.parse().ok()?;
    // Spelling only: nothing is opened until the Helper's worker takes the request.
    let staging = PathBuf::from(parts.next().filter(|p| crate::copy_out::staging_shape(p))?);
    Some(CopyOutRequest { hwnd, items, staging })
}

/// How a "Copy to..." ended.
#[derive(Debug, PartialEq, Eq, Clone)]
pub enum CopyOutcome {
    /// Copied: what to tell the user ("Copied 3 files (1.2 MB) to D:\Docs").
    Done(String),
    /// Went wrong: why.
    Failed(String),
    /// The user closed the folder dialog.
    Cancelled,
}

/// The data of a [`COPY_DONE`] message: `staging|done|text`, `staging|failed|text` or
/// `staging|cancelled|`. A path can't hold `|`.
pub fn copy_done(staging: &Path, outcome: &CopyOutcome) -> String {
    let (kind, text) = match outcome {
        CopyOutcome::Done(t) => ("done", t.as_str()),
        CopyOutcome::Failed(t) => ("failed", t.as_str()),
        CopyOutcome::Cancelled => ("cancelled", ""),
    };
    format!("{}|{kind}|{text}", staging.display())
}

pub fn parse_copy_done(data: &str) -> Option<(PathBuf, CopyOutcome)> {
    let mut parts = data.splitn(3, '|');
    let staging = PathBuf::from(parts.next()?);
    let kind = parts.next()?;
    let text = parts.next().unwrap_or("").chars().take(500).collect::<String>();
    let outcome = match kind {
        "done" => CopyOutcome::Done(text),
        "failed" => CopyOutcome::Failed(text),
        "cancelled" => CopyOutcome::Cancelled,
        _ => return None,
    };
    Some((staging, outcome))
}

/// Settings window -> Helper: the settings file was saved; read it again (the preview key,
/// file types, `[apps]` switches, theme and debug mode change at once). No payload: the
/// Helper only ever re-reads its own settings file, so any sender can do no more than that.
pub const RELOAD_SETTINGS: usize = 0x716c_726c; // "qlrl"

/// Class of the Helper's message-only window that starts photo decoders for sandboxed
/// Viewers, which may start no process themselves (`win::decoder_broker`).
pub const DECODER_BROKER_CLASS: &str = "qlite_decoder_broker";

/// Viewer -> the decoder broker: start a photo decoder on these pipe ends. The data is
/// [`decoder_request`]; the answer is the decoder's process handle in the Viewer, or 0.
pub const SPAWN_DECODER: usize = 0x716c_6463; // "qldc"

/// What a [`SPAWN_DECODER`] message asks for: the Viewer's process id, the handle values (in
/// the Viewer) of the pipe ends the decoder reads and writes, and the photo's path, or none
/// for a photo sent on the pipe.
#[derive(Debug, PartialEq, Eq)]
pub struct DecoderRequest {
    pub pid: u32,
    pub stdin: isize,
    pub stdout: isize,
    pub path: Option<PathBuf>,
}

/// The data of a [`SPAWN_DECODER`] message: `pid|stdin|stdout|path`. A Windows path can't
/// hold `|`.
pub fn decoder_request(pid: u32, stdin: isize, stdout: isize, path: Option<&Path>) -> String {
    let path = path.map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    format!("{pid}|{stdin}|{stdout}|{path}")
}

/// Viewer -> the decoder broker: start a throwaway media player (`qlite.exe --play-media`, see
/// `media_pipe`) on these pipe ends. The data is [`player_request`]; the answer is the
/// player's process handle in the Viewer, or 0. The player is given no path: it reads the
/// file through the pipe.
pub const SPAWN_PLAYER: usize = 0x716c_6d70; // "qlmp"

/// The data of a [`SPAWN_PLAYER`] message: `pid|stdin|stdout`.
pub fn player_request(pid: u32, stdin: isize, stdout: isize) -> String {
    format!("{pid}|{stdin}|{stdout}")
}

/// The request in a [`SPAWN_PLAYER`] message, checked as [`parse_decoder_request`] checks
/// its handles. Its `path` is always none.
pub fn parse_player_request(data: &str) -> Option<DecoderRequest> {
    let mut parts = data.split('|');
    let pid = parts.next()?.parse().ok()?;
    let stdin = parts.next()?.parse().ok()?;
    let stdout = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    let real = |h: isize| h > 0 && h % 4 == 0;
    (pid != 0 && real(stdin) && real(stdout)).then_some(DecoderRequest { pid, stdin, stdout, path: None })
}

/// The preview handler (`pane`) -> the decoder broker: start a Viewer in the AppContainer for
/// the file open in this handle. Windows runs the handler at low integrity, from where no
/// AppContainer can be started. The data is [`pane_request`]; the answer is the Viewer's
/// process handle in the handler, or 0.
pub const SPAWN_PANE_VIEWER: usize = 0x716c_7076; // "qlpv"

/// The preview handler -> the decoder broker: do with the window of a Viewer started for it what
/// Windows refused the handler itself. The data is a [`crate::pane::WindowRequest`]; the answer
/// is 1 if it was done.
pub const PANE_WINDOW: usize = 0x716c_7077; // "qlpw"

/// The data of a [`SPAWN_PANE_VIEWER`] message: `pid|file|host`.
pub fn pane_request(pid: u32, file: isize, host: Host) -> String {
    format!("{pid}|{file}|{}", host.name())
}

/// The handler's process id, its handle to the file and whose pane it is in, from a [`SPAWN_PANE_VIEWER`] message, or
/// None. Whose handle it is and which file it opened are the broker's checks.
pub fn parse_pane_request(data: &str) -> Option<(u32, isize, Host)> {
    let mut parts = data.splitn(3, '|');
    let (pid, file) = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
    let host = Host::from_name(parts.next()?)?;
    (pid != 0 && file > 0 && file % 4 == 0).then_some((pid, file, host))
}

/// The request in a [`SPAWN_DECODER`] message. A sandboxed Viewer sends it, so anything
/// malformed is refused: a path must be absolute and the handles real ones. Who may be named
/// is the broker's check: it copies handles only out of a low-integrity process.
pub fn parse_decoder_request(data: &str) -> Option<DecoderRequest> {
    let mut parts = data.splitn(4, '|');
    let pid = parts.next()?.parse().ok()?;
    let stdin = parts.next()?.parse().ok()?;
    let stdout = parts.next()?.parse().ok()?;
    let path = parts.next()?;
    let path = if path.is_empty() {
        None
    } else {
        // A file to preview: a drive or share path, never a device or `\\?\` path.
        Some(crate::helper::intake::preview_path(path)?)
    };
    // A handle value names an entry in the Viewer's table: positive, a multiple of 4. The
    // negative pseudo-handles (-1 "this process", -2 "this thread") would be read in whichever
    // process the broker opens, so they are refused here as well as by the broker's own checks.
    let real = |h: isize| h > 0 && h % 4 == 0;
    (pid != 0 && real(stdin) && real(stdout)).then_some(DecoderRequest { pid, stdin, stdout, path })
}

/// Anyone -> a Viewer: a path message (said by [`How`]) with what goes with the path, all in
/// one message so neither half can arrive alone ([`Given`]):
/// - The file, already open, for a Viewer in an AppContainer. Such a Viewer can't open the
///   user's files by name, so whoever hands it a file opens it and copies the handle in. Proof
///   of nothing: the sender could already read the file, and the Viewer only reads through it.
/// - A `--host` spec, and for a Viewer in an AppContainer the host's events, which it can't
///   open by name either.
///
/// The Viewer makes its own copies of the handles and never closes the ones named: the sender
/// closes those once the message is answered, so a message naming one of the Viewer's own
/// handles can't make it close one. The answer is the path message's, or [`FILE_REFUSED`].
pub const GIVEN_PATH: usize = 0x716c_6770; // "qlgp"

/// The answer to [`GIVEN_PATH`] when the Viewer refused the handle (not a file on a disk, or
/// not the file named), as opposed to 0, which says no to the path itself (pinned, or going
/// away).
pub const FILE_REFUSED: usize = 2;

/// Which path message a [`GIVEN_PATH`] carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    Show,
    Toggle,
    Switch,
}

impl How {
    /// The plain path message's tag, for a Viewer that opens files itself.
    pub fn tag(self) -> usize {
        match self {
            How::Show => SHOW_PATH,
            How::Toggle => TOGGLE_PATH,
            How::Switch => SWITCH_PATH,
        }
    }

    /// The path message with this tag, or None for any other message.
    pub fn from_tag(tag: usize) -> Option<How> {
        [How::Show, How::Toggle, How::Switch].into_iter().find(|h| h.tag() == tag)
    }

    pub(crate) fn letter(self) -> char {
        match self {
            How::Show => 's',
            How::Toggle => 't',
            How::Switch => 'w',
        }
    }

    pub(crate) fn from_letter(letter: &str) -> Option<How> {
        [How::Show, How::Toggle, How::Switch].into_iter().find(|h| letter.chars().eq([h.letter()]))
    }
}

/// What a [`GIVEN_PATH`] message carries. Handles are their values in the Viewer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Given {
    pub how: How,
    pub path: PathBuf,
    /// The open file, for a Viewer in an AppContainer.
    pub file: Option<isize>,
    pub host: Option<GivenHost>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GivenHost {
    /// The `--host` spec, as given ([`crate::host_frame`]).
    pub spec: String,
    /// The host's `ready` and `closed` events, for a Viewer in an AppContainer.
    pub ready: Option<isize>,
    pub closed: Option<isize>,
}

impl Given {
    /// `how|file|ready|closed|spec length|spec` and the path straight after; 0 for a handle
    /// or a spec that isn't there.
    pub fn encode(&self) -> String {
        let h = |h: Option<isize>| h.unwrap_or(0);
        let (spec, ready, closed) = self.host.as_ref().map_or(("", 0, 0), |g| (g.spec.as_str(), h(g.ready), h(g.closed)));
        format!("{}|{}|{ready}|{closed}|{}|{spec}{}", self.how.letter(), h(self.file), spec.len(), self.path.to_string_lossy())
    }

    /// None unless every handle looks like a real one (positive, a multiple of 4) or is 0, and
    /// the path like a file to preview.
    pub fn decode(data: &str) -> Option<Given> {
        let handle = |text: &str| -> Option<Option<isize>> {
            match text.parse().ok()? {
                0 => Some(None),
                v if v > 0 && v % 4 == 0 => Some(Some(v)),
                _ => None,
            }
        };
        let mut parts = data.splitn(5, '|');
        let how = How::from_letter(parts.next()?)?;
        let (file, ready, closed) = (handle(parts.next()?)?, handle(parts.next()?)?, handle(parts.next()?)?);
        let (spec, path) = crate::preview_request::split_host(parts.next()?)?;
        let host = spec.map(|spec| GivenHost { spec: spec.to_string(), ready, closed });
        Some(Given { how, path: crate::helper::intake::preview_path(path)?, file, host })
    }
}

/// A Viewer in an AppContainer -> the broker (the decoder broker's window): open a file for
/// me. Such a Viewer can't open the user's files by name, so the Helper opens what it may and
/// copies the handle in. The data is [`file_request`]; the answer is the handle's value in
/// the Viewer, or 0 (refused, or not there). For [`FileKind::AllowServers`] the answer is 1
/// if the user said yes before, 0 for no, or [`ASKING`]: the user is being asked, and the
/// answer follows in a [`SERVERS_ANSWERED`] message.
pub const FILE_REQUEST: usize = 0x716c_6672; // "qlfr"

/// The answer to a [`FileKind::AllowServers`] request while the Helper asks the user. The
/// Viewer doesn't wait for the user: it would stop answering, and the Helper would end it.
pub const ASKING: usize = 2;

/// The Helper -> a Viewer in an AppContainer: the user answered the question of an
/// [`FileKind::AllowServers`] request (see [`servers_answer`]). Only a nudge to ask again:
/// a yes is recorded in the Helper, so a forged one loads nothing.
pub const SERVERS_ANSWERED: usize = 0x716c_7361; // "qlsa"

/// The text of a [`FileKind::AllowServers`] request: the Viewer's number for this question
/// and the computers, `ask:\\a;\\b`.
pub fn allow_servers_text(ask: u32, servers: &[String]) -> String {
    format!("{ask}:{}", servers.join(";"))
}

/// The question's number and the computers in [`allow_servers_text`], or None. Each must look
/// like `\\name`.
pub fn parse_allow_servers(text: &str) -> Option<(u32, Vec<String>)> {
    let (ask, servers) = text.split_once(':')?;
    let ask: u32 = ask.parse().ok()?;
    let server = |s: &str| {
        s.strip_prefix(r"\\").is_some_and(|h| !h.is_empty() && h.len() <= 255 && h.chars().all(|c| c.is_alphanumeric() || "-._@".contains(c)))
    };
    (!servers.is_empty() && servers.split(';').all(server)).then(|| (ask, servers.split(';').map(str::to_string).collect()))
}

/// The data of a [`SERVERS_ANSWERED`] message: `ask|y` or `ask|n`.
pub fn servers_answer(ask: u32, yes: bool) -> String {
    format!("{ask}|{}", if yes { 'y' } else { 'n' })
}

/// The question's number and the answer in a [`SERVERS_ANSWERED`] message, or None.
pub fn parse_servers_answer(data: &str) -> Option<(u32, bool)> {
    match data.split_once('|')? {
        (ask, "y") => Some((ask.parse().ok()?, true)),
        (ask, "n") => Some((ask.parse().ok()?, false)),
        _ => None,
    }
}

/// What a [`FILE_REQUEST`] asks for. Each is judged against the *anchor*: a file the Viewer
/// was given, named by its handle there (the Helper reads where it really is from the handle,
/// so the Viewer can't lie about it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    /// A file beside the anchor: the anchor itself again (a pinned window's file, saved),
    /// its Mark of the Web, or a checksum file for it (by name). Or a file the Helper gave.
    File,
    /// The folder the anchor is in (to watch it), or the anchor itself if it is a folder.
    Folder,
    /// Whichever of [`FileKind::File`] and [`FileKind::Folder`] the path is, in one question
    /// (for its metadata, or whether it is there at all).
    Any,
    /// A picture the anchor (Markdown, SVG, a notebook) links to, judged by the link rules.
    Picture,
    /// Ask the user whether the anchor may load pictures from these computers.
    AllowServers,
}

impl FileKind {
    fn letter(self) -> char {
        match self {
            FileKind::File => 'f',
            FileKind::Folder => 'd',
            FileKind::Any => 'e',
            FileKind::Picture => 'p',
            FileKind::AllowServers => 'a',
        }
    }
}

/// What a [`FILE_REQUEST`] message asks for: the Viewer's process id, what kind, the anchor's
/// handle value in the Viewer (0 for none), and the path, or for
/// [`FileKind::AllowServers`] the question's number and the computers ([`allow_servers_text`]).
#[derive(Debug, PartialEq, Eq)]
pub struct FileRequest {
    pub pid: u32,
    pub kind: FileKind,
    pub anchor: isize,
    pub text: String,
}

/// The data of a [`FILE_REQUEST`] message: `pid|kind|anchor|text`.
pub fn file_request(pid: u32, kind: FileKind, anchor: isize, text: &str) -> String {
    format!("{pid}|{}|{anchor}|{text}", kind.letter())
}

/// The request in a [`FILE_REQUEST`] message, or None. Shape only: a path must look like a file
/// to preview (a drive or share path, nothing that reads as a device), servers like `\\name`.
/// Whether the Viewer may have it is the broker's check.
pub fn parse_file_request(data: &str) -> Option<FileRequest> {
    let mut parts = data.splitn(4, '|');
    let pid: u32 = parts.next()?.parse().ok()?;
    let kind = match parts.next()? {
        "f" => FileKind::File,
        "d" => FileKind::Folder,
        "e" => FileKind::Any,
        "p" => FileKind::Picture,
        "a" => FileKind::AllowServers,
        _ => return None,
    };
    let anchor: isize = parts.next()?.parse().ok()?;
    let text = parts.next()?;
    let shaped = match kind {
        FileKind::AllowServers => parse_allow_servers(text).is_some(),
        _ => crate::helper::intake::preview_path(text).is_some(),
    };
    (pid != 0 && anchor >= 0 && anchor % 4 == 0 && shaped).then(|| FileRequest { pid, kind, anchor, text: text.to_string() })
}

/// A Viewer in an AppContainer -> the Helper: put this text on the clipboard (the Viewer's
/// Copy text; such a Viewer may not write the clipboard itself). At most
/// [`crate::documents::select::COPY_CAP`] bytes, as a copy is capped anyway. A sandboxed Viewer
/// could write the clipboard before, so this lets it do nothing new.
pub const COPY_TEXT: usize = 0x716c_6374; // "qlct"

/// The data of a [`SAVE_SETTING`] message, or `None` for a change a Viewer never asks for
/// (the theme is the tray's).
pub fn save_message(change: &Change) -> Option<String> {
    match *change {
        Change::Window(r) => Some(format!("window:{},{},{},{}", r.x, r.y, r.width, r.height)),
        Change::View(key, mode) => Some(format!("view:{key}={}", mode.name())),
        Change::Volume(v) => Some(format!("volume:{v}")),
        Change::Thumbnails(on) => Some(format!("thumbnails:{on}")),
        Change::PaneView(host, key, mode) => Some(format!("view-{}:{key}={}", host.name(), mode.name())),
        Change::PaneThumbnails(host, on) => Some(format!("thumbnails-{}:{on}", host.name())),
        Change::Theme(_) => None,
    }
}

/// The change a [`SAVE_SETTING`] message asks for. The sender is a process that reads files
/// nobody vouches for, so anything but a sensible placement, a known Fill/Fit choice, a
/// volume from 0 to 100 or thumbnails on or off is refused.
pub fn parse_save(data: &str) -> Option<Change> {
    let (what, value) = data.split_once(':')?;
    if let Some((what, host)) = what.split_once('-') {
        let host = Host::from_name(host)?;
        return match (what, value) {
            ("view", view) => parse_view(view).map(|(key, mode)| Change::PaneView(host, key, mode)),
            ("thumbnails", "true") => Some(Change::PaneThumbnails(host, true)),
            ("thumbnails", "false") => Some(Change::PaneThumbnails(host, false)),
            _ => None,
        };
    }
    match (what, value) {
        ("window", rect) => parse_window(rect).map(Change::Window),
        ("view", view) => parse_view(view).map(|(key, mode)| Change::View(key, mode)),
        ("volume", v) => crate::settings::parse_volume(v).map(Change::Volume),
        ("thumbnails", "true") => Some(Change::Thumbnails(true)),
        ("thumbnails", "false") => Some(Change::Thumbnails(false)),
        _ => None,
    }
}

/// First line of a [`SETTINGS`] message, so data that isn't one never reads as "all defaults".
const SETTINGS_HEAD: &str = "# qlite settings\n";

/// The data of a [`SETTINGS`] message: what a Preview goes by ([`Settings::for_previews`]), as
/// the settings file would hold it, with only the values that aren't the default.
pub fn settings_message(settings: &Settings) -> String {
    apply_edits(SETTINGS_HEAD, &edits(&Settings::default(), &settings.for_previews()))
}

/// The settings in a [`SETTINGS`] message, read as the settings file is; `None` for anything
/// else. Only a Preview takes these: a Viewer asks for a change with [`SAVE_SETTING`], which
/// allows far less (see [`parse_save`]).
pub fn parse_settings(data: &str) -> Option<Settings> {
    data.starts_with(SETTINGS_HEAD).then(|| Settings::parse(data).settings.for_previews())
}

/// Farthest from the origin, and largest, a saved placement may be: far beyond any desktop.
const MAX_PLACE: i32 = 1_000_000;

fn parse_window(data: &str) -> Option<WindowRect> {
    let mut n = data.split(',').map(|v| v.parse::<i32>().ok());
    let (x, y, width, height) = (n.next()??, n.next()??, n.next()??, n.next()??);
    let ok = n.next().is_none()
        && (-MAX_PLACE..=MAX_PLACE).contains(&x)
        && (-MAX_PLACE..=MAX_PLACE).contains(&y)
        && (1..=MAX_PLACE).contains(&width)
        && (1..=MAX_PLACE).contains(&height);
    ok.then_some(WindowRect { x, y, width, height })
}

fn parse_view(data: &str) -> Option<(&'static str, ViewMode)> {
    let (key, mode) = data.split_once('=')?;
    let &(key, _) = VIEWS.iter().find(|(k, _)| *k == key)?;
    Some((key, ViewMode::from_name(mode)?))
}

/// Whether a Preview may be pinned, given how many other windows are pinned already.
pub fn pin_allowed(others_pinned: usize) -> bool {
    others_pinned < MAX_PINNED
}

/// What unpinning a window does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unpin {
    /// A live Preview is open (or opening): the unpinned window closes, so only one window
    /// follows the selection.
    Close,
    /// No live Preview: the window becomes it, keeping its file until the next Space or arrow.
    BecomeLive,
}

/// Unpinning, given whether a live Preview is open or opening. Other pinned windows don't count.
pub fn unpin(live_open: bool) -> Unpin {
    if live_open {
        Unpin::Close
    } else {
        Unpin::BecomeLive
    }
}

/// Whether two file paths name the same file, as Windows compares them (case-insensitive).
pub fn same_file(a: &std::path::Path, b: &std::path::Path) -> bool {
    a == b || a.as_os_str().to_string_lossy().to_lowercase() == b.as_os_str().to_string_lossy().to_lowercase()
}

#[cfg(test)]
mod decoder_request_tests {
    use super::*;

    #[test]
    fn round_trips() {
        let path = Path::new(r"C:\Photos\IMG 1.heic");
        let data = decoder_request(42, 0x1a4, 0x1b0, Some(path));
        assert_eq!(
            parse_decoder_request(&data),
            Some(DecoderRequest { pid: 42, stdin: 0x1a4, stdout: 0x1b0, path: Some(path.to_path_buf()) })
        );
        assert_eq!(parse_decoder_request(&decoder_request(7, 4, 8, None)).unwrap().path, None);
    }

    #[test]
    fn refuses_nonsense() {
        for bad in ["", "1|2", "x|2|3|", "0|2|3|", "1|0|3|", "1|2|3|relative\\file.heic", "1|2|3|C:\\a|b"] {
            assert_eq!(parse_decoder_request(bad), None, "{bad}");
        }
    }

    #[test]
    fn player_requests_round_trip_and_carry_no_path() {
        assert_eq!(parse_player_request(&player_request(42, 0x1a4, 0x1b0)), Some(DecoderRequest { pid: 42, stdin: 0x1a4, stdout: 0x1b0, path: None }));
        for bad in ["", "1|2", "1|4|8|C:\\a.wmv", "0|4|8", "1|-1|8", "1|4|10", "x|4|8"] {
            assert_eq!(parse_player_request(bad), None, "{bad}");
        }
    }

    #[test]
    fn refuses_pseudo_and_odd_handles() {
        // -1 is "this process" and -2 "this thread" in whichever process the broker reads it
        // from; real handle values are positive multiples of 4.
        for bad in ["1|-1|8|", "1|4|-1|", "1|-2|8|", "1|4|-6|", "1|5|8|", "1|4|10|"] {
            assert_eq!(parse_decoder_request(bad), None, "{bad}");
        }
    }
}

#[cfg(test)]
mod given_path_tests {
    use super::*;

    fn given(how: How, path: &str, file: Option<isize>, host: Option<GivenHost>) -> Given {
        Given { how, path: PathBuf::from(path), file, host }
    }

    #[test]
    fn round_trips() {
        let events = GivenHost { spec: r"frame=1,2,3,4;closed=Local\x|y".into(), ready: None, closed: Some(0x1a8) };
        for g in [
            given(How::Show, r"C:\a b.txt", Some(0x1a4), None),
            given(How::Toggle, r"C:\a|b.txt", Some(8), Some(events.clone())),
            given(How::Switch, r"\\server\share\a.txt", None, Some(events)),
            given(How::Show, r"C:\a.txt", None, None),
        ] {
            assert_eq!(Given::decode(&g.encode()), Some(g));
        }
    }

    #[test]
    fn refuses_what_is_no_handle_or_no_file_to_preview() {
        for bad in [
            r"s|6|0|0|0|C:\a.txt",
            r"s|-4|0|0|0|C:\a.txt",
            r"s|8|6|0|0|C:\a.txt",
            r"s|8|0|x|0|C:\a.txt",
            r"s|8|0|0|0|relative.txt",
            r"s|8|0|0|0|\\.\pipe\x",
            r"s|8|0|0|99|C:\a.txt",
            r"x|8|0|0|0|C:\a.txt",
            r"|8|0|0|0|C:\a.txt",
            "s|8|0|0",
            "",
        ] {
            assert_eq!(Given::decode(bad), None, "{bad}");
        }
    }
}
