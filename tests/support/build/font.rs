//! Builds fonts.
#![allow(dead_code)]

use qlite::documents::font::sfnt;
use std::io::Write;

/// A name table with `names` as Windows English (UTF-16BE) records.
pub fn name_table(names: &[(u16, &str)]) -> Vec<u8> {
    let mut strings = Vec::new();
    let mut recs = Vec::new();
    for &(id, s) in names {
        let utf16: Vec<u8> = s.encode_utf16().flat_map(u16::to_be_bytes).collect();
        for v in [3u16, 1, 0x409, id, utf16.len() as u16, strings.len() as u16] {
            recs.extend_from_slice(&v.to_be_bytes());
        }
        strings.extend_from_slice(&utf16);
    }
    let mut t = Vec::new();
    for v in [0u16, names.len() as u16, (6 + recs.len()) as u16] {
        t.extend_from_slice(&v.to_be_bytes());
    }
    t.extend(recs);
    t.extend(strings);
    t
}

/// A format-4 cmap (Windows Unicode BMP) mapping the inclusive `ranges`.
pub fn cmap(ranges: &[(u16, u16)]) -> Vec<u8> {
    let mut segs: Vec<(u16, u16)> = ranges.to_vec();
    segs.push((0xFFFF, 0xFFFF));
    let n = segs.len() as u16;
    let mut sub = Vec::new();
    for v in [4u16, 0, 0, n * 2, 0, 0, 0] {
        sub.extend_from_slice(&v.to_be_bytes());
    }
    segs.iter().for_each(|s| sub.extend_from_slice(&s.1.to_be_bytes()));
    sub.extend_from_slice(&[0, 0]);
    segs.iter().for_each(|s| sub.extend_from_slice(&s.0.to_be_bytes()));
    segs.iter().for_each(|_| sub.extend_from_slice(&1u16.to_be_bytes())); // idDelta
    segs.iter().for_each(|_| sub.extend_from_slice(&0u16.to_be_bytes())); // idRangeOffset
    let len = sub.len() as u16;
    sub[2..4].copy_from_slice(&len.to_be_bytes());
    let mut t = Vec::new();
    for v in [0u16, 1, 3, 1] {
        t.extend_from_slice(&v.to_be_bytes());
    }
    t.extend_from_slice(&12u32.to_be_bytes());
    t.extend(sub);
    t
}

/// An sfnt with these tables (sorted by tag as the spec asks), padded to 4 bytes each.
pub fn sfnt_from(flavor: &[u8; 4], mut tables: Vec<([u8; 4], Vec<u8>)>, base: usize) -> Vec<u8> {
    tables.sort_by_key(|t| t.0);
    let n = tables.len();
    let mut out = Vec::new();
    out.extend_from_slice(flavor);
    for v in [n as u16, 0, 0, 0] {
        out.extend_from_slice(&v.to_be_bytes());
    }
    let mut data = Vec::new();
    let start = base + 12 + 16 * n;
    for (tag, t) in &tables {
        out.extend_from_slice(tag);
        out.extend_from_slice(&0u32.to_be_bytes());
        out.extend_from_slice(&((start + data.len()) as u32).to_be_bytes());
        out.extend_from_slice(&(t.len() as u32).to_be_bytes());
        data.extend_from_slice(t);
        while data.len() % 4 != 0 {
            data.push(0);
        }
    }
    out.extend(data);
    out
}

pub fn os2(weight: u16, sel: u16) -> Vec<u8> {
    let mut t = vec![0u8; 78];
    t[4..6].copy_from_slice(&weight.to_be_bytes());
    t[62..64].copy_from_slice(&sel.to_be_bytes());
    t
}

pub fn maxp(glyphs: u16) -> Vec<u8> {
    let mut t = vec![0u8; 6];
    t[0..4].copy_from_slice(&0x5000u32.to_be_bytes());
    t[4..6].copy_from_slice(&glyphs.to_be_bytes());
    t
}

pub fn tables(family: &str, style: &str, weight: u16, sel: u16, ranges: &[(u16, u16)]) -> Vec<([u8; 4], Vec<u8>)> {
    let full = format!("{family} {style}");
    vec![
        (*b"name", name_table(&[(0, "Copyright 2026 Example Foundry"), (1, family), (2, style), (4, &full), (5, "Version 2.001"), (9, "Ada Lane"), (13, "SIL Open Font License 1.1")])),
        (*b"OS/2", os2(weight, sel)),
        (*b"maxp", maxp(812)),
        (*b"cmap", cmap(ranges)),
    ]
}

pub const LATIN: &[(u16, u16)] = &[(0x20, 0x7E)];

pub fn latin_font() -> Vec<u8> {
    sfnt_from(&[0, 1, 0, 0], tables("Harbour Sans", "Bold", 700, 0x20, LATIN), 0)
}

/// A collection of two faces.
pub fn collection() -> Vec<u8> {
    let cff = |mut t: Vec<([u8; 4], Vec<u8>)>| {
        t.push((*b"CFF ", vec![1, 0, 4, 1]));
        t
    };
    let first = sfnt_from(b"OTTO", cff(tables("Harbour Serif", "Regular", 400, 0x40, LATIN)), 20);
    let second_at = 20 + first.len();
    let second = sfnt_from(b"OTTO", cff(tables("Harbour Serif", "Italic", 400, 0x01, LATIN)), second_at);
    let mut out = b"ttcf".to_vec();
    out.extend_from_slice(&0x0001_0000u32.to_be_bytes());
    out.extend_from_slice(&2u32.to_be_bytes());
    out.extend_from_slice(&20u32.to_be_bytes());
    out.extend_from_slice(&(second_at as u32).to_be_bytes());
    out.extend(first);
    out.extend(second);
    out
}

/// A WOFF 1.0 file holding `sfnt`, every table zlib-compressed.
pub fn to_woff(sfnt_bytes: &[u8]) -> Vec<u8> {
    let n = sfnt::u16_at(sfnt_bytes, 4).unwrap() as usize;
    let mut dir = Vec::new();
    let mut data = Vec::new();
    let start = 44 + 20 * n;
    for i in 0..n {
        let rec = 12 + 16 * i;
        let off = sfnt::u32_at(sfnt_bytes, rec + 8).unwrap() as usize;
        let len = sfnt::u32_at(sfnt_bytes, rec + 12).unwrap() as usize;
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(&sfnt_bytes[off..off + len]).unwrap();
        let comp = z.finish().unwrap();
        let (stored, comp_len) = if comp.len() < len { (comp, None) } else { (sfnt_bytes[off..off + len].to_vec(), Some(len)) };
        dir.extend_from_slice(&sfnt_bytes[rec..rec + 4]);
        dir.extend_from_slice(&((start + data.len()) as u32).to_be_bytes());
        dir.extend_from_slice(&(comp_len.unwrap_or(stored.len()) as u32).to_be_bytes());
        dir.extend_from_slice(&(len as u32).to_be_bytes());
        dir.extend_from_slice(&sfnt_bytes[rec + 4..rec + 8]);
        data.extend(stored);
        while data.len() % 4 != 0 {
            data.push(0);
        }
    }
    let mut out = b"wOFF".to_vec();
    out.extend_from_slice(&sfnt_bytes[0..4]);
    out.extend_from_slice(&((start + data.len()) as u32).to_be_bytes());
    out.extend_from_slice(&(n as u16).to_be_bytes());
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(&(sfnt_bytes.len() as u32).to_be_bytes());
    out.resize(44, 0);
    out.extend(dir);
    out.extend(data);
    out
}
