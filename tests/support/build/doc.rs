//! Builds Word 97-2003 files.
#![allow(dead_code)]

use crate::support::{write_compound, PNG_1X1};

pub const TEXT_FC: u32 = 1024;

pub const CHPX_PAGE: u32 = 4; // x 512 = 2048

pub const PAPX_PAGE: u32 = 5; // x 512 = 2560

pub fn put16(b: &mut [u8], i: usize, v: u16) {
    b[i..i + 2].copy_from_slice(&v.to_le_bytes());
}

pub fn put32(b: &mut [u8], i: usize, v: u32) {
    b[i..i + 4].copy_from_slice(&v.to_le_bytes());
}

/// A character or paragraph run: its length in characters and its grpprl (paragraph runs
/// start with the style index, which is 0 here).
pub struct Run<'a>(pub usize, pub &'a [u8]);

/// An FKP page for runs over the text starting at TEXT_FC. `papx` picks the paragraph layout
/// (13-byte BX entries, PAPX with istd) over the character one (1-byte offsets, CHPX).
pub fn fkp(runs: &[Run], papx: bool) -> Vec<u8> {
    let mut page = vec![0u8; 512];
    let crun = runs.len();
    let mut fc = TEXT_FC;
    put32(&mut page, 0, fc);
    for (i, r) in runs.iter().enumerate() {
        fc += r.0 as u32;
        put32(&mut page, (i + 1) * 4, fc);
    }
    let table = (crun + 1) * 4;
    let mut top = 510usize; // properties are written downwards from the end, word aligned
    for (i, r) in runs.iter().enumerate() {
        let body: Vec<u8> = if papx {
            let mut b = vec![0u8, 0u8]; // istd 0
            b.extend_from_slice(r.1);
            if b.len() % 2 == 1 {
                b.push(0);
            }
            let mut out = vec![0u8, (b.len() / 2) as u8];
            out.extend(b);
            out
        } else {
            let mut out = vec![r.1.len() as u8];
            out.extend_from_slice(r.1);
            out
        };
        if r.1.is_empty() && !papx {
            continue; // offset 0: no properties
        }
        top = (top - body.len()) & !1;
        page[top..top + body.len()].copy_from_slice(&body);
        let slot = if papx { table + i * 13 } else { table + i };
        page[slot] = (top / 2) as u8;
    }
    page[511] = crun as u8;
    page
}

/// Writes a .doc whose main text is `text` (Windows-1252), with the given runs, and a PNG
/// picture at offset 0 of the Data stream.
pub fn write_doc(path: &std::path::Path, text: &[u8], chars: &[Run], paras: &[Run]) {
    write_doc_with(path, text, chars, paras, |_, _| {})
}

/// [`write_doc`], with the text in three pieces, as a document edited and saved quickly has.
pub fn write_doc_in_pieces(path: &std::path::Path, text: &[u8], chars: &[Run], paras: &[Run]) {
    write_doc_with(path, text, chars, paras, |word, table| {
        let ends = [0, 4, 9, text.len() as u32];
        let mut plc: Vec<u8> = ends.iter().flat_map(|e| e.to_le_bytes()).collect();
        for start in &ends[..3] {
            plc.extend_from_slice(&[0, 0]);
            plc.extend_from_slice(&(((TEXT_FC + start) * 2) | 0x4000_0000).to_le_bytes());
            plc.extend_from_slice(&[0, 0]);
        }
        let at = table.len() as u32;
        table.push(2);
        table.extend_from_slice(&(plc.len() as u32).to_le_bytes());
        table.extend(plc);
        put32(word, 154 + 33 * 8, at);
        put32(word, 154 + 33 * 8 + 4, table.len() as u32 - at);
    })
}

/// [`write_doc`], with `tweak` applied to the WordDocument stream before it is written.
pub fn write_doc_with(path: &std::path::Path, text: &[u8], chars: &[Run], paras: &[Run], tweak: impl Fn(&mut Vec<u8>, &mut Vec<u8>)) {
    let mut word = vec![0u8; 3072];
    put16(&mut word, 0, 0xA5EC);
    put16(&mut word, 2, 0x00C1);
    put16(&mut word, 0x0A, 0x0200); // the 1Table stream
    put16(&mut word, 32, 14); // csw
    put16(&mut word, 62, 22); // cslw
    put32(&mut word, 64 + 12, text.len() as u32); // ccpText
    put16(&mut word, 152, 93); // cbRgFcLcb
    let pair = |word: &mut Vec<u8>, i: usize, fc: u32, lcb: u32| {
        put32(word, 154 + i * 8, fc);
        put32(word, 154 + i * 8 + 4, lcb);
    };
    word[TEXT_FC as usize..TEXT_FC as usize + text.len()].copy_from_slice(text);
    word[2048..2560].copy_from_slice(&fkp(chars, false));
    word[2560..3072].copy_from_slice(&fkp(paras, true));

    let mut table = Vec::new();
    // CLX at 0: one piece, compressed (8-bit) text.
    table.push(2u8);
    table.extend_from_slice(&16u32.to_le_bytes());
    table.extend_from_slice(&0u32.to_le_bytes());
    table.extend_from_slice(&(text.len() as u32).to_le_bytes());
    table.extend_from_slice(&[0, 0]);
    table.extend_from_slice(&((TEXT_FC * 2) | 0x4000_0000).to_le_bytes());
    table.extend_from_slice(&[0, 0]);
    let clx_len = table.len() as u32;
    // Bin tables: one page each.
    let bte = |page: u32| -> Vec<u8> {
        let mut v = Vec::new();
        v.extend_from_slice(&TEXT_FC.to_le_bytes());
        v.extend_from_slice(&(TEXT_FC + text.len() as u32).to_le_bytes());
        v.extend_from_slice(&page.to_le_bytes());
        v
    };
    let chpx_at = table.len() as u32;
    table.extend(bte(CHPX_PAGE));
    let papx_at = table.len() as u32;
    table.extend(bte(PAPX_PAGE));
    pair(&mut word, 33, 0, clx_len);
    pair(&mut word, 12, chpx_at, 12);
    pair(&mut word, 13, papx_at, 12);

    // Data: a PICF (100 x 50 px goal size), then a BSE holding a PNG BLIP.
    let mut blip = vec![0u8; 8];
    put16(&mut blip, 0, 0x6E0 << 4);
    put16(&mut blip, 2, 0xF01E);
    put32(&mut blip, 4, (17 + PNG_1X1.len()) as u32);
    blip.extend_from_slice(&[0u8; 17]);
    blip.extend_from_slice(PNG_1X1);
    let mut bse = vec![0u8; 8 + 36];
    put16(&mut bse, 0, (6 << 4) | 2);
    put16(&mut bse, 2, 0xF007);
    put32(&mut bse, 4, (36 + blip.len()) as u32);
    bse.extend(blip);
    let mut data = vec![0u8; 68];
    put32(&mut data, 0, (68 + bse.len()) as u32);
    put16(&mut data, 4, 68);
    put16(&mut data, 6, 0x64);
    put16(&mut data, 28, 1500);
    put16(&mut data, 30, 750);
    put16(&mut data, 32, 1000);
    put16(&mut data, 34, 1000);
    data.extend(bse);

    tweak(&mut word, &mut table);
    write_compound(path, &[("/WordDocument", &word), ("/1Table", &table), ("/Data", &data)]);
}
