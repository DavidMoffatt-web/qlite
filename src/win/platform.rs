//! The real implementations of what the document layer asks of the OS: local time and code
//! pages (`qlite::documents::locale`, installed once), and the document hooks
//! (`qlite::documents::platform`, passed with each document's context): the raw picture
//! decoders (which picture goes to which is `qlite::documents::picture_decoding`'s job), the
//! media player, fonts, signatures, clipboard and browser.

use std::{
    path::Path,
    sync::atomic::{AtomicIsize, Ordering},
};

use qlite::documents::{
    image::Source,
    later,
    locale::{self, CivilTime, Locale},
    platform::{Host, Platform},
    Bitmap, Color, Size,
};
use windows::Win32::{
    Foundation::{HWND, SYSTEMTIME},
    Graphics::Gdi::InvalidateRect,
    Globalization::{MultiByteToWideChar, CP_ACP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS},
    System::Time::SystemTimeToTzSpecificLocalTime,
};

use super::wic;

/// Hands the document layer Windows' local time and code pages. Call before any document
/// opens.
pub fn install() {
    locale::install(Locale { local_time, ansi_decode, codepage_decode });
}

/// What documents get from Windows.
pub static WINDOWS: Platform = Platform {
    open_image,
    open_image_bytes,
    decode_image,
    open_image_part,
    draw_metafile: super::gdiplus::draw_metafile,
    spawn_photo_decoder: super::photo_child::spawn,
    photo_decoded: super::photo_child::decoded,
    open_media: super::media::open,
    load_font: super::fonts::load,
    unpack_woff2: super::fonts::unpack_woff2,
    check_signature: super::signature::check,
    pfx_certificates: super::signature::pfx_certificates,
    copy_text,
    look_up_hash,
    copy_out: super::copy_out::start,
    on_network: |p| super::on_network(p.as_os_str()),
    hold_beside_exe: super::trust::hold_beside_exe,
};

/// How the Viewer's documents reach outside themselves: threads, this window, Windows.
pub fn host(in_pane: bool) -> Host {
    Host { spawn: later::on_a_thread, wake, platform: &WINDOWS, copies_out: !in_pane }
}

fn local_time(utc: CivilTime) -> CivilTime {
    let u = SYSTEMTIME {
        wYear: utc.year as u16,
        wMonth: utc.month as u16,
        wDay: utc.day as u16,
        wHour: utc.hour as u16,
        wMinute: utc.minute as u16,
        ..Default::default()
    };
    let mut l = SYSTEMTIME::default();
    match unsafe { SystemTimeToTzSpecificLocalTime(None, &u, &mut l) } {
        Ok(()) => CivilTime {
            year: l.wYear as i64,
            month: l.wMonth as u32,
            day: l.wDay as u32,
            hour: l.wHour as u32,
            minute: l.wMinute as u32,
        },
        Err(_) => utc,
    }
}

fn ansi_decode(bytes: &[u8]) -> String {
    codepage_decode(CP_ACP, bytes).unwrap_or_default()
}

fn codepage_decode(cp: u32, bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return Some(String::new());
    }
    let flags = MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0);
    let n = unsafe { MultiByteToWideChar(cp, flags, bytes, None) };
    if n <= 0 {
        return None;
    }
    let mut wide = vec![0u16; n as usize];
    let n = unsafe { MultiByteToWideChar(cp, flags, bytes, Some(&mut wide)) };
    Some(String::from_utf16_lossy(&wide[..n.max(0) as usize]))
}

fn open_image(path: &Path) -> Result<Box<dyn Source>, String> {
    Ok(Box::new(wic::Image::from_file(path)?))
}

fn open_image_bytes(path: &Path, bytes: qlite::documents::FileBytes) -> Result<Box<dyn Source>, String> {
    Ok(Box::new(wic::Image::from_file_bytes(path, bytes)?))
}

fn open_image_part(path: &Path, offset: u64, len: u64, orientation: Option<u16>) -> Result<Box<dyn Source>, String> {
    Ok(Box::new(wic::Image::from_file_part(path, offset, len, orientation)?))
}

fn decode_image(bytes: &[u8], max: Size, bg: Color) -> Result<Bitmap, String> {
    wic::Image::from_bytes(bytes)?.decode(max, bg)
}

/// The Preview window, for [`wake`]; 0 until it exists.
static WINDOW: AtomicIsize = AtomicIsize::new(0);

/// The window that [`wake`] repaints (one Preview per Viewer process).
pub fn set_wake_window(hwnd: HWND) {
    WINDOW.store(hwnd.0 as isize, Ordering::Release);
}

/// The Preview window of this process (null before it exists).
pub fn wake_window() -> HWND {
    HWND(WINDOW.load(Ordering::Acquire) as *mut _)
}

/// Repaints the Preview window, from any thread: InvalidateRect only marks it for a WM_PAINT.
pub(crate) fn wake() {
    let h = WINDOW.load(Ordering::Acquire);
    if h != 0 {
        unsafe {
            let _ = InvalidateRect(HWND(h as *mut _), None, false);
        }
    }
}

fn copy_text(text: &str) {
    super::viewer::put_on_clipboard(HWND(WINDOW.load(Ordering::Acquire) as *mut _), text);
}

/// Through the Helper when there is one: it runs at the user's own integrity, where a
/// sandboxed Viewer may not be allowed to start a browser. It opens only VirusTotal's page.
fn look_up_hash(hex: &str) {
    let Some(url) = qlite::handover::virustotal_url(hex) else { return };
    if let Some(helper) = super::instance::helper_window() {
        if super::instance::send(helper, qlite::handover::LOOK_UP_HASH, Some(Path::new(hex))) {
            return;
        }
    }
    super::update::open_url(&url);
}
