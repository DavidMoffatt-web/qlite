//! Text in the character sets emails, vCards and RTF declare: UTF-8, UTF-16 and Latin-1/Windows-1252 here,
//! anything else through the Windows code page of the same name.

use crate::documents::platform;

/// `bytes` decoded from `charset` (a MIME charset name or a Windows code page number written
/// as text). Unknown charsets decode as UTF-8, falling back to Windows-1252.
pub fn decode(bytes: &[u8], charset: &str) -> String {
    let cs = charset.trim().trim_matches('"').to_ascii_lowercase();
    match cs.as_str() {
        "utf-8" | "utf8" => return String::from_utf8_lossy(bytes).into_owned(),
        "us-ascii" | "ascii" | "iso-8859-1" | "latin1" | "windows-1252" | "cp1252" | "" => return latin(bytes),
        "utf-16" | "utf-16le" | "unicode" => return utf16le(bytes),
        _ => {}
    }
    match codepage(&cs).and_then(|cp| (platform::get().codepage_decode)(cp, bytes)) {
        Some(s) => s,
        None => match std::str::from_utf8(bytes) {
            Ok(s) => s.to_string(),
            Err(_) => latin(bytes),
        },
    }
}

/// Windows-1252 (a superset of Latin-1 and ASCII as emails use them).
pub fn latin(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| platform::cp1252(b)).collect()
}

pub fn utf16le(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    String::from_utf16_lossy(&units)
}

/// A Windows code page by MIME charset name.
pub fn codepage(cs: &str) -> Option<u32> {
    if let Some(n) = cs.strip_prefix("windows-").or_else(|| cs.strip_prefix("cp")) {
        return n.parse().ok();
    }
    if let Some(n) = cs.strip_prefix("iso-8859-") {
        return n.parse::<u32>().ok().map(|n| 28590 + n);
    }
    if let Ok(n) = cs.parse::<u32>() {
        return Some(n);
    }
    Some(match cs {
        "koi8-r" => 20866,
        "koi8-u" => 21866,
        "shift_jis" | "shift-jis" | "sjis" | "x-sjis" => 932,
        "gb2312" | "gbk" | "x-gbk" => 936,
        "gb18030" => 54936,
        "big5" => 950,
        "euc-kr" | "ks_c_5601-1987" => 949,
        "euc-jp" => 51932,
        "iso-2022-jp" => 50220,
        "utf-7" => 65000,
        "us-ascii" => 20127,
        "macintosh" => 10000,
        _ => return None,
    })
}

/// Text in Windows code page `cp` (MAPI's PR_INTERNET_CPID / PR_MESSAGE_CODEPAGE).
pub fn decode_codepage(bytes: &[u8], cp: u32) -> String {
    match cp {
        65001 => String::from_utf8_lossy(bytes).into_owned(),
        1252 | 28591 | 20127 => latin(bytes),
        1200 => utf16le(bytes),
        0 => (platform::get().ansi_decode)(bytes),
        _ => (platform::get().codepage_decode)(cp, bytes).unwrap_or_else(|| latin(bytes)),
    }
}
