//! What documents need from outside themselves, passed in with each document's context
//! ([`OpenContext::host`](super::OpenContext)): Windows' picture decoders, media player,
//! fonts, signature checks, clipboard and browser ([`Platform`]), and how to run work off the
//! UI thread and wake the window ([`Host`]). The Viewer passes the Windows ones
//! (`src/win/platform.rs`); off Windows, where only tests run, [`PORTABLE`] stands in, and a
//! test passes its own fakes in the same way. (Local time and code pages are in `locale`.)
//!
//! Keeping these behind function pointers keeps every module in this directory but `pdf`
//! free of Windows code, so the whole document layer builds and is tested on Linux.

use std::{fmt, io, path::Path};

use super::{image::Source, later, media::Engine, Bitmap, Color, Rect, Size};
use crate::handover::CopyOutcome;
use crate::photo_pipe::{Pipes, PhotoInput};

/// What Windows says about a file's signature.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trust {
    /// Signed, and the signature checks out to a root this PC trusts.
    Valid,
    /// No signature in the file, but Windows vouches for it through a catalog (system files).
    Catalog,
    NotSigned,
    /// Signed, but the signature fails: why, in words.
    Bad(String),
    /// Windows couldn't be asked, or couldn't answer.
    Unchecked(String),
}

/// The operating system's side of a document.
pub struct Platform {
    /// An image file, opened by Windows Imaging Component for decoding at any size in this
    /// process. Only pictures `picture_decoding` gives to WIC reach it.
    pub open_image: fn(&Path) -> Result<Box<dyn Source>, String>,
    /// The same picture file, from its bytes (mapped or copied, see `super::map_file`):
    /// where WIC can't be handed the path (`super::file_access::by_name`).
    pub open_image_bytes: OpenImageBytes,
    /// An encoded image in memory, decoded by WIC to fit `max` (see
    /// `picture_decoding::decode_bytes`, which picks the reader first).
    pub decode_image: fn(&[u8], Size, Color) -> Result<Bitmap, String>,
    /// An image stored inside another file (a camera RAW's JPEG preview): `len` bytes from
    /// `offset`, read from the file as decoding needs them. `orientation` (EXIF 1-8), when
    /// given, replaces whatever the picture itself says.
    pub open_image_part: fn(&Path, u64, u64, Option<u16>) -> Result<Box<dyn Source>, String>,
    /// The part `src` of a WMF or EMF picture drawn at `full` size: premultiplied BGRA,
    /// see-through where it draws nothing.
    pub draw_metafile: fn(&[u8], Size, Rect) -> Result<Bitmap, String>,
    /// Starts a photo decoder process (`qlite.exe --decode-photo...`).
    pub spawn_photo_decoder: fn(&PhotoInput) -> io::Result<Pipes>,
    /// A decoder's peak working set in MB, once it has decoded (for the trace).
    pub photo_decoded: fn(u32),
    /// Opens an audio or video file for playing (it starts when the preview says so).
    pub open_media: fn(&Path) -> Result<Box<dyn Engine>, String>,
    /// Loads a font file (sfnt or collection) for this process only, by GDI, so text in
    /// [`Family::Loaded`](super::Family::Loaded) faces can be drawn; it is unloaded when the
    /// returned value is dropped. Never installed, never visible to other programs.
    pub load_font: fn(&[u8]) -> Result<Box<dyn std::any::Any>, String>,
    /// Unpacks a WOFF2 web font to the sfnt inside it (Windows' DirectWrite does this).
    pub unpack_woff2: fn(&[u8]) -> Result<Vec<u8>, String>,
    /// Whether Windows trusts a program's or installer's signature, checked offline (no
    /// revocation lookups). Called on a background thread; may take a while on a big file.
    pub check_signature: fn(&Path) -> Trust,
    /// The certificates (DER) in a PKCS#12 store whose password is empty, opened by Windows in
    /// memory, certificates only (no keys, nothing persisted). `None` if it needs a password.
    pub pfx_certificates: fn(&[u8]) -> Option<Vec<Vec<u8>>>,
    /// Puts text on the clipboard (a program card's "Copy" link next to its SHA-256).
    pub copy_text: fn(&str),
    /// Opens VirusTotal's page for a SHA-256 (64 hex digits) in the user's browser. Nothing
    /// is uploaded or sent from qlite: the browser asks VirusTotal for the page.
    pub look_up_hash: fn(&str),
    /// "Copy to...": asks the user for a folder and copies everything in `staging` (a folder
    /// of unpacked files, see [`crate::copy_out`]) into it, never replacing a file. `items`
    /// is how many files and folders were picked, for the dialog. Returns at once; `done`
    /// is called (from any thread) when it is over, and the staging folder may go then.
    pub copy_out: fn(staging: &Path, items: usize, done: Box<dyn FnOnce(CopyOutcome) + Send>),
    /// True if the file is on a network drive or share (a program's hash then waits to be
    /// asked for, rather than reading the whole file across the network).
    pub on_network: fn(&std::path::Path) -> bool,
    /// Opens a library beside qlite.exe (pdfium.dll) if it may be loaded: see
    /// [`crate::settings::beside_exe_usable`]. What it returns holds the file so nobody can change
    /// or swap it until it is dropped; load the library by its path before that.
    pub hold_beside_exe: fn(&Path) -> Result<Box<dyn std::any::Any>, String>,
}

const NO_DECODER: &str = "Images are decoded by Windows Imaging Component, which needs Windows";

/// [`Platform::open_image_bytes`].
pub type OpenImageBytes = fn(&Path, super::FileBytes) -> Result<Box<dyn Source>, String>;

/// The stand-ins.
pub const PORTABLE: Platform = Platform {
    open_image: |_| Err(NO_DECODER.to_string()),
    open_image_bytes: |_, _| Err(NO_DECODER.to_string()),
    decode_image: |_, _, _| Err(NO_DECODER.to_string()),
    open_image_part: |_, _, _, _| Err(NO_DECODER.to_string()),
    draw_metafile: |_, _, _| Err(NO_DECODER.to_string()),
    spawn_photo_decoder: |_| Err(io::Error::new(io::ErrorKind::Unsupported, NO_DECODER)),
    photo_decoded: |_| {},
    open_media: |_| Err(NO_PLAYER.to_string()),
    load_font: |_| Err(NO_FONTS.to_string()),
    unpack_woff2: |_| Err(NO_FONTS.to_string()),
    check_signature: |_| Trust::Unchecked("signatures are checked by Windows, which this isn't".to_string()),
    pfx_certificates: |_| None,
    copy_text: |_| {},
    look_up_hash: |_| {},
    copy_out: |_, _, done| done(CopyOutcome::Failed("Copying files out needs Windows".to_string())),
    on_network: |_| false,
    hold_beside_exe: |_| Ok(Box::new(())),
};

const NO_FONTS: &str = "Fonts are loaded by Windows, which this isn't";

const NO_PLAYER: &str = "Audio and video are played by Windows Media Foundation, which needs Windows";

impl fmt::Debug for Platform {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Platform")
    }
}

/// How documents reach outside themselves: start work off the UI thread (see [`later`]), ask
/// the window to paint again, and call the operating system.
#[derive(Clone, Copy, Debug)]
pub struct Host {
    /// Starts `job` (named for the debugger): on a thread of its own, or there and then.
    pub spawn: fn(&'static str, later::Job) -> io::Result<()>,
    /// Asks the window to paint again. Called from any thread; never blocks.
    pub wake: fn(),
    /// A document's pictures decode on a thread of its own ([`super::pictures`]). Off, each
    /// decodes in the paint that wants it: for a test that compares whole frames.
    pub picture_thread: bool,
    pub platform: &'static Platform,
}

fn no_window() {}

impl Host {
    /// Threads, no window to wake, the stand-ins (the Viewer passes its own).
    pub const THREADS: Host = Host { spawn: later::on_a_thread, wake: no_window, picture_thread: true, platform: &PORTABLE };
    /// Runs every job before `start` returns; nothing to wake; the stand-ins.
    pub const INLINE: Host = Host { spawn: later::inline, wake: no_window, picture_thread: true, platform: &PORTABLE };

    /// The same, but running jobs there and then (inside an email nothing repaints a
    /// document that fills in later).
    pub fn inline(self) -> Host {
        Host { spawn: later::inline, ..self }
    }
}
