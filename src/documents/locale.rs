//! Facts about the Windows locale that parsers need deep inside: the user's local time, the
//! system ANSI code page and the other code pages. The Windows side installs the real ones once
//! at start (`src/win/platform.rs`); until then (and off Windows, where only tests run) the
//! stand-ins apply: UTC and Windows-1252.
//!
//! These stay one set-once global, unlike the document hooks in `platform` that come with each
//! document's context: they are read by date and text helpers far from any document, and no
//! test needs another answer.

use std::sync::OnceLock;

/// A wall-clock date and time to the minute.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CivilTime {
    pub year: i64,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
}

pub struct Locale {
    /// UTC to the user's local time.
    pub local_time: fn(CivilTime) -> CivilTime,
    /// Text in the system ANSI code page.
    pub ansi_decode: fn(&[u8]) -> String,
    /// Text in a Windows code page (1250, 932, 65001..., or 1 for the PC's own OEM one), `None` if the OS has no such code page.
    pub codepage_decode: fn(u32, &[u8]) -> Option<String>,
}

/// The stand-ins: UTC, Windows-1252, no other code pages.
pub const PORTABLE: Locale = Locale {
    local_time: |utc| utc,
    ansi_decode: |bytes| bytes.iter().map(|&b| cp1252(b)).collect(),
    codepage_decode: |_, _| None,
};

static INSTALLED: OnceLock<Locale> = OnceLock::new();

/// Installs the real ones, once, before the first document opens. Returns false if some were
/// already installed (the first stay).
pub fn install(l: Locale) -> bool {
    INSTALLED.set(l).is_ok()
}

pub(crate) fn get() -> &'static Locale {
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

/// `n` with commas between thousands: "1,234,567".
pub fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}
