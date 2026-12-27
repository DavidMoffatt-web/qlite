//! File names in zips and old RARs that don't say which code page they are in, read on a PC
//! whose OEM code page is Chinese (936, GBK).

mod support;

use std::path::Path;

use qlite::documents::{
    self,
    locale::{self, Locale, PORTABLE},
    Document, FixedMeasure, Item, OpenContext, Viewport,
};
use support::TempDir;

const UNIX: u8 = 3;
const WINDOWS: u8 = 0;

/// The GBK characters these tests use.
const GBK: &[([u8; 2], char)] = &[
    ([0xCD, 0xBC], '图'),
    ([0xC6, 0xAC], '片'),
    ([0xB1, 0xA8], '报'),
    ([0xB8, 0xE6], '告'),
    ([0xD5, 0x5C], '誠'),
];

fn gbk(s: &str) -> Vec<u8> {
    let pair = |c: char| GBK.iter().find(|(_, g)| *g == c).map(|(b, _)| b.to_vec());
    s.chars().flat_map(|c| pair(c).unwrap_or_else(|| vec![c as u8])).collect()
}

/// Windows' answer on a Chinese PC, for the characters above.
fn chinese_pc(cp: u32, bytes: &[u8]) -> Option<String> {
    if cp != 1 {
        return None;
    }
    let (mut out, mut i) = (String::new(), 0);
    while i < bytes.len() {
        if bytes[i].is_ascii() {
            out.push(bytes[i] as char);
            i += 1;
        } else {
            let c = GBK.iter().find(|(b, _)| bytes[i..].starts_with(b)).map(|(_, c)| *c);
            out.push(c.unwrap_or(char::REPLACEMENT_CHARACTER));
            i += 2;
        }
    }
    Some(out)
}

struct File<'a> {
    host: u8,
    flags: u16,
    name: &'a [u8],
    extra: &'a [u8],
}

/// A zip of `files`, each stored and holding "inside".
fn zip(p: &Path, files: &[File]) {
    let data = b"inside\n";
    let (mut out, mut central) = (Vec::new(), Vec::new());
    for f in files {
        let at = out.len() as u32;
        let mut crc = flate2::Crc::new();
        crc.update(data);
        let mut shared = Vec::new();
        shared.extend(20u16.to_le_bytes());
        shared.extend(f.flags.to_le_bytes());
        shared.extend([0; 6]); // stored, no time or date
        shared.extend(crc.sum().to_le_bytes());
        shared.extend((data.len() as u32).to_le_bytes());
        shared.extend((data.len() as u32).to_le_bytes());
        shared.extend((f.name.len() as u16).to_le_bytes());
        out.extend(b"PK\x03\x04");
        out.extend(&shared);
        out.extend(0u16.to_le_bytes());
        out.extend(f.name);
        out.extend(data);
        central.extend(b"PK\x01\x02");
        central.extend([20, f.host]);
        central.extend(&shared);
        central.extend((f.extra.len() as u16).to_le_bytes());
        central.extend([0; 10]); // no comment, first disk, no attributes
        central.extend(at.to_le_bytes());
        central.extend(f.name);
        central.extend(f.extra);
    }
    let at = out.len() as u32;
    out.extend(&central);
    out.extend(b"PK\x05\x06\0\0\0\0");
    out.extend((files.len() as u16).to_le_bytes());
    out.extend((files.len() as u16).to_le_bytes());
    out.extend((central.len() as u32).to_le_bytes());
    out.extend(at.to_le_bytes());
    out.extend([0, 0]);
    std::fs::write(p, out).unwrap();
}

/// The extra field holding a UTF-8 copy of a name, made when the name was `raw`.
fn unicode_path(raw: &[u8], name: &str) -> Vec<u8> {
    let mut crc = flate2::Crc::new();
    crc.update(raw);
    let mut f = 0x7075u16.to_le_bytes().to_vec();
    f.extend((5 + name.len() as u16).to_le_bytes());
    f.push(1);
    f.extend(crc.sum().to_le_bytes());
    f.extend(name.as_bytes());
    f
}

fn vp() -> Viewport {
    Viewport::new(600, 2000)
}

fn open(p: &Path) -> Box<dyn Document> {
    locale::install(Locale { codepage_decode: chinese_pc, ..PORTABLE });
    documents::open(p, &OpenContext { host: documents::Host::INLINE, ..OpenContext::default() })
}

fn texts(doc: &mut Box<dyn Document>) -> Vec<String> {
    doc.view(&vp(), &FixedMeasure).texts().into_iter().map(str::to_string).collect()
}

/// What a zip of one file lists.
fn listed(tag: &str, file: File) -> Vec<String> {
    let dir = TempDir::new(tag);
    let p = dir.join("names.zip");
    zip(&p, &[file]);
    texts(&mut open(&p))
}

fn has(t: &[String], name: &str) {
    assert!(t.iter().any(|s| s == name), "{name} missing: {t:?}");
}

#[test]
fn a_windows_zip_name_is_in_the_pcs_code_page_and_the_file_opens() {
    let dir = TempDir::new("names-gbk");
    let p = dir.join("names.zip");
    zip(&p, &[File { host: WINDOWS, flags: 0, name: &gbk("图片/报告.txt"), extra: &[] }]);
    let mut doc = open(&p);
    let t = texts(&mut doc);
    has(&t, "图片");
    has(&t, "报告.txt");
    let f = doc.view(&vp(), &FixedMeasure);
    let (x, y) = f
        .items
        .iter()
        .find_map(|i| match i {
            Item::Text { rect, text, .. } if text == "报告.txt" => Some((rect.x + 2, rect.y + rect.h / 2)),
            _ => None,
        })
        .unwrap();
    assert!(doc.click(&vp(), &FixedMeasure, x, y).is_some());
    let t = texts(&mut doc);
    assert!(t.iter().any(|s| s.contains("inside")), "{t:?}");
}

/// These two characters' GBK bytes are also valid UTF-8, for something else.
#[test]
fn a_short_gbk_name_is_not_taken_for_utf8() {
    assert!(std::str::from_utf8(&gbk("图片.jpg")).is_ok());
    has(&listed("names-short", File { host: WINDOWS, flags: 0, name: &gbk("图片.jpg"), extra: &[] }), "图片.jpg");
}

#[test]
fn utf8_names_are_read_with_or_without_the_flag() {
    for (tag, host, flags) in [("names-flag", WINDOWS, 0x0800), ("names-mac", UNIX, 0), ("names-bare", WINDOWS, 0)] {
        has(&listed(tag, File { host, flags, name: "报告.txt".as_bytes(), extra: &[] }), "报告.txt");
    }
    has(&listed("names-cafe", File { host: UNIX, flags: 0, name: "café.txt".as_bytes(), extra: &[] }), "café.txt");
}

#[test]
fn the_unicode_copy_of_a_name_wins_unless_the_name_changed_since() {
    let raw = b"\x82\xA0.txt"; // Japanese, which this PC's code page doesn't have
    has(&listed("names-copy", File { host: WINDOWS, flags: 0, name: raw, extra: &unicode_path(raw, "あ.txt") }), "あ.txt");
    let raw = gbk("报告.txt");
    has(&listed("names-stale", File { host: WINDOWS, flags: 0, name: &raw, extra: &unicode_path(b"old.txt", "old.txt") }), "报告.txt");
}

/// A name the code page can't read keeps a character for every byte, so two stay apart.
#[test]
fn names_the_code_page_cannot_read_stay_different() {
    let dir = TempDir::new("names-unreadable");
    let p = dir.join("names.zip");
    let file = |name| File { host: WINDOWS, flags: 0, name, extra: &[] };
    zip(&p, &[file(b"\x82\xA0.txt"), file(b"\x82\xA2.txt")]);
    let t = texts(&mut open(&p));
    has(&t, "\u{82}\u{A0}.txt");
    has(&t, "\u{82}\u{A2}.txt");
}

/// The second byte of 誠 is a backslash's, which ends a folder's name in some zips.
#[test]
fn a_name_whose_last_byte_is_a_backslash_is_still_a_file() {
    has(&listed("names-slash", File { host: WINDOWS, flags: 0, name: &gbk("誠"), extra: &[] }), "誠");
}
