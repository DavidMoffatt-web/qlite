//! What the document layer needs from the operating system: local time, the ANSI and other
//! code pages, an image decoder, a media player, and a way to wake the window from another thread. The Windows side installs the real ones at start
//! (`src/win/platform.rs`); until then (and off Windows, where only tests run) the stand-ins
//! below apply: UTC, Windows-1252 and no image decoder.
//!
//! Keeping these behind function pointers keeps every module in this directory but `pdf`
//! free of Windows code, so the whole document layer builds and is tested on Linux.

use std::{io, path::Path, sync::OnceLock};

use super::{image::Source, media::Engine, program::Trust, Bitmap, Color, Rect, Size};
use crate::photo_pipe::{Pipes, PhotoInput};

/// A wall-clock date and time to the minute.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CivilTime {
    pub year: i64,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
}

pub struct Platform {
    /// UTC to the user's local time.
    pub local_time: fn(CivilTime) -> CivilTime,
    /// Text in the system ANSI code page.
    pub ansi_decode: fn(&[u8]) -> String,
    /// Text in a Windows code page (1250, 932, 65001...), `None` if the OS has no such code page.
    pub codepage_decode: fn(u32, &[u8]) -> Option<String>,
    /// An image file, opened by Windows Imaging Component for decoding at any size in this
    /// process. Only pictures `picture_decoding` gives to WIC reach it.
    pub open_image: fn(&Path) -> Result<Box<dyn Source>, String>,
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
    /// Asks the window to paint again: called from a background thread when something it
    /// was waiting for is ready (a picture decoded off the paint path). Never blocks.
    pub wake: fn(),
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
    /// True if the file is on a network drive or share (a program's hash then waits to be
    /// asked for, rather than reading the whole file across the network).
    pub on_network: fn(&std::path::Path) -> bool,
}

const NO_DECODER: &str = "Images are decoded by Windows Imaging Component, which needs Windows";

/// The stand-ins.
pub const PORTABLE: Platform = Platform {
    local_time: |utc| utc,
    ansi_decode: |bytes| bytes.iter().map(|&b| cp1252(b)).collect(),
    codepage_decode: |_, _| None,
    open_image: |_| Err(NO_DECODER.to_string()),
    decode_image: |_, _, _| Err(NO_DECODER.to_string()),
    open_image_part: |_, _, _, _| Err(NO_DECODER.to_string()),
    draw_metafile: |_, _, _| Err(NO_DECODER.to_string()),
    spawn_photo_decoder: |_| Err(io::Error::new(io::ErrorKind::Unsupported, NO_DECODER)),
    photo_decoded: |_| {},
    wake: || {},
    open_media: |_| Err(NO_PLAYER.to_string()),
    load_font: |_| Err(NO_FONTS.to_string()),
    unpack_woff2: |_| Err(NO_FONTS.to_string()),
    check_signature: |_| Trust::Unchecked("signatures are checked by Windows, which this isn't".to_string()),
    pfx_certificates: |_| None,
    copy_text: |_| {},
    look_up_hash: |_| {},
    on_network: |_| false,
};

const NO_FONTS: &str = "Fonts are loaded by Windows, which this isn't";

const NO_PLAYER: &str = "Audio and video are played by Windows Media Foundation, which needs Windows";

static INSTALLED: OnceLock<Platform> = OnceLock::new();

/// Installs the real implementations, once, before the first document opens. Returns false
/// if some were already installed (the first stay).
pub fn install(p: Platform) -> bool {
    INSTALLED.set(p).is_ok()
}

pub(crate) fn get() -> &'static Platform {
    INSTALLED.get().unwrap_or(&PORTABLE)
}

/// Windows-1252: Latin-1 plus printable characters in 0x80-0x9F.
pub(crate) fn cp1252(b: u8) -> char {
    const HIGH: [u16; 32] = [
        0x20AC, 0xFFFD, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039, 0x0152,
        0xFFFD, 0x017D, 0xFFFD, 0xFFFD, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014, 0x02DC, 0x2122,
        0x0161, 0x203A, 0x0153, 0xFFFD, 0x017E, 0x0178,
    ];
    match b {
        0x80..=0x9F => char::from_u32(HIGH[(b - 0x80) as usize] as u32).unwrap_or(char::REPLACEMENT_CHARACTER),
        _ => b as char,
    }
}
