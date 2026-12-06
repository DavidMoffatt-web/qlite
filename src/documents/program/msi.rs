//! Windows Installer packages (.msi, .msp): the product they install, its version and maker,
//! from the package's Property table and summary information, and the signature stream.
//! Read from the compound file as bytes; nothing is installed or run.

use std::io::{Cursor, Read};

use cfb::CompoundFile;

use crate::documents::platform;

/// Largest stream read (the string pool of a big package is a few MB).
const MAX_STREAM: u64 = 16 * 1024 * 1024;

#[derive(Clone, Debug, Default)]
pub struct Msi {
    /// Property table rows wanted for the card (ProductName, ProductVersion...).
    pub properties: Vec<(String, String)>,
    /// Summary information: title, subject, author, comments, platform;languages.
    pub title: String,
    pub subject: String,
    pub author: String,
    pub comments: String,
    pub template: String,
    /// The PKCS#7 signature from the DigitalSignature stream.
    pub signature: Option<Vec<u8>>,
    pub patch: bool,
}

impl Msi {
    pub fn property(&self, key: &str) -> &str {
        self.properties.iter().find(|p| p.0 == key).map_or("", |p| p.1.trim())
    }
}

const WANTED: [&str; 7] = ["ProductName", "ProductVersion", "Manufacturer", "ProductCode", "UpgradeCode", "ALLUSERS", "ARPHELPLINK"];

/// A table or stream name as Windows Installer stores it in the compound file.
pub fn stream_name(name: &str, table: bool) -> String {
    fn code(c: char) -> Option<u32> {
        Some(match c {
            '0'..='9' => c as u32 - '0' as u32,
            'A'..='Z' => c as u32 - 'A' as u32 + 10,
            'a'..='z' => c as u32 - 'a' as u32 + 36,
            '.' => 62,
            '_' => 63,
            _ => return None,
        })
    }
    let mut out = String::new();
    if table {
        out.push('\u{4840}');
    }
    let chars: Vec<char> = name.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        match code(chars[i]) {
            Some(a) => match chars.get(i + 1).and_then(|&c| code(c)) {
                Some(b) => {
                    out.push(char::from_u32(0x3800 + a + (b << 6)).unwrap_or('?'));
                    i += 2;
                }
                None => {
                    out.push(char::from_u32(0x4800 + a).unwrap_or('?'));
                    i += 1;
                }
            },
            None => {
                out.push(chars[i]);
                i += 1;
            }
        }
    }
    out
}

fn read_stream<F: Read + std::io::Seek>(cf: &mut CompoundFile<F>, name: &str) -> Option<Vec<u8>> {
    let mut s = cf.open_stream(format!("/{name}")).ok()?;
    let mut v = Vec::new();
    (&mut s).take(MAX_STREAM).read_to_end(&mut v).ok()?;
    Some(v)
}

fn u16_at(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?))
}

/// The package's string table: index 1 is the first string. Also whether string references
/// in tables take 3 bytes rather than 2.
fn strings(pool: &[u8], data: &[u8]) -> (Vec<String>, bool) {
    let cp = u32_at(pool, 0).unwrap_or(0);
    let long_refs = cp & 0x8000_0000 != 0;
    let cp = cp & 0x7FFF_FFFF;
    let decode = |b: &[u8]| -> String {
        if cp == 65001 || cp == 0 {
            return String::from_utf8_lossy(b).into_owned();
        }
        (platform::get().codepage_decode)(cp, b).unwrap_or_else(|| String::from_utf8_lossy(b).into_owned())
    };
    let words = pool.len() / 4;
    let mut out = vec![String::new()];
    let (mut i, mut offset) = (1usize, 0usize);
    while i < words && out.len() < 1_000_000 {
        let (len, refs) = (u16_at(pool, 4 * i).unwrap_or(0) as usize, u16_at(pool, 4 * i + 2).unwrap_or(0));
        if len == 0 && refs == 0 {
            out.push(String::new());
            i += 1;
            continue;
        }
        let len = if len == 0 {
            // Over 64 KB: the high word sits in this entry's count, the low in the next.
            let l = ((refs as usize) << 16) | u16_at(pool, 4 * i + 4).unwrap_or(0) as usize;
            i += 2;
            l
        } else {
            i += 1;
            len
        };
        let s = data.get(offset..offset.saturating_add(len)).map(decode).unwrap_or_default();
        offset = offset.saturating_add(len);
        out.push(s);
    }
    (out, long_refs)
}

/// Reads an MSI or MSP package. `None` if it isn't one.
pub fn parse(bytes: &[u8]) -> Option<Msi> {
    let mut cf = CompoundFile::open(Cursor::new(bytes)).ok()?;
    let mut out = Msi::default();
    let pool = read_stream(&mut cf, &stream_name("_StringPool", true));
    let data = read_stream(&mut cf, &stream_name("_StringData", true));
    if let (Some(pool), Some(data)) = (&pool, &data) {
        let (table, long_refs) = strings(pool, data);
        if let Some(props) = read_stream(&mut cf, &stream_name("Property", true)) {
            let width = if long_refs { 3 } else { 2 };
            let rows = props.len() / (2 * width);
            let at = |col: usize, row: usize| -> Option<&str> {
                let o = (col * rows + row) * width;
                let b = props.get(o..o + width)?;
                let id = b[0] as usize | (b[1] as usize) << 8 | if width == 3 { (b[2] as usize) << 16 } else { 0 };
                table.get(id).map(String::as_str)
            };
            for row in 0..rows.min(100_000) {
                if let (Some(k), Some(v)) = (at(0, row), at(1, row)) {
                    if WANTED.contains(&k) {
                        out.properties.push((k.to_string(), v.to_string()));
                    }
                }
            }
        }
    }
    if let Some(si) = read_stream(&mut cf, "\u{5}SummaryInformation") {
        summary(&si, &mut out);
    }
    out.signature = read_stream(&mut cf, "\u{5}DigitalSignature");
    out.patch = read_stream(&mut cf, &stream_name("MsiPatchMetadata", true)).is_some() || cf.is_stream(format!("/{}", stream_name("MsiPatchSequence", true)));
    if pool.is_none() && out.title.is_empty() && out.signature.is_none() {
        return None;
    }
    Some(out)
}

/// The summary information property set: the strings the card uses.
fn summary(b: &[u8], out: &mut Msi) {
    let Some(section) = u32_at(b, 44).map(|o| o as usize) else { return };
    let count = u32_at(b, section + 4).unwrap_or(0) as usize;
    for i in 0..count.min(64) {
        let (Some(id), Some(off)) = (u32_at(b, section + 8 + 8 * i), u32_at(b, section + 12 + 8 * i)) else { break };
        let p = section + off as usize;
        if u32_at(b, p) != Some(30) {
            continue; // only VT_LPSTR
        }
        let len = u32_at(b, p + 4).unwrap_or(0) as usize;
        let Some(raw) = b.get(p + 8..p + 8 + len.min(64 * 1024)) else { continue };
        let raw = raw.split(|&c| c == 0).next().unwrap_or_default();
        let s = (platform::get().ansi_decode)(raw);
        match id {
            2 => out.title = s,
            3 => out.subject = s,
            4 => out.author = s,
            6 => out.comments = s,
            7 => out.template = s,
            _ => {}
        }
    }
}
