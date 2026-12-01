//! Just enough HEIF to pull out the primary image's HEVC bitstreams (one item, or a grid's tiles).
use std::collections::HashMap;

fn u32b(b: &[u8], i: usize) -> u32 { u32::from_be_bytes(b[i..i + 4].try_into().unwrap()) }
fn u16b(b: &[u8], i: usize) -> u16 { u16::from_be_bytes(b[i..i + 2].try_into().unwrap()) }
fn ub(b: &[u8], i: usize, n: usize) -> u64 { (0..n).fold(0u64, |a, k| a << 8 | b[i + k] as u64) }

pub fn boxes(b: &[u8]) -> Vec<(String, &[u8], usize)> {
    let mut v = vec![]; let mut i = 0;
    while i + 8 <= b.len() {
        let mut size = u32b(b, i) as usize; let t = String::from_utf8_lossy(&b[i + 4..i + 8]).to_string();
        let mut hdr = 8;
        if size == 1 { size = u64::from_be_bytes(b[i + 8..i + 16].try_into().unwrap()) as usize; hdr = 16; }
        if size == 0 { size = b.len() - i; }
        if size < hdr || i + size > b.len() { break; }
        v.push((t, &b[i + hdr..i + size], i + hdr)); i += size;
    }
    v
}

pub struct Tile { pub annexb: Vec<u8>, pub w: u32, pub h: u32 }

/// The primary image's coded pictures (one, or a grid's tiles in order) as Annex-B, plus the
/// primary size.
pub fn primary_tiles(data: &[u8]) -> Result<(u32, u32, Vec<Tile>), String> {
    let top = boxes(data);
    let (_, meta, meta_off) = top.iter().find(|(t, _, _)| t == "meta").ok_or("no meta")?;
    let meta_off = meta_off + 4;
    let meta = boxes(&meta[4..]);
    let mut types = HashMap::new();
    let mut primary = 0u32;
    let mut props: Vec<(String, &[u8])> = vec![];
    let mut assoc: HashMap<u32, Vec<u16>> = HashMap::new();
    let mut dimg: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut iloc: HashMap<u32, (u16, Vec<(u64, u64)>)> = HashMap::new();
    let mut idat: Option<&[u8]> = None;
    let _ = meta_off;
    for (t, b, _) in &meta {
        match t.as_str() {
            "pitm" => primary = if b[0] == 0 { u16b(b, 4) as u32 } else { u32b(b, 4) },
            "idat" => idat = Some(b),
            "iinf" => {
                let start = if b[0] == 0 { 6 } else { 8 };
                for (_, e, _) in boxes(&b[start..]) {
                    let (id, off) = if e[0] >= 3 { (u32b(e, 4), 8) } else { (u16b(e, 4) as u32, 6) };
                    types.insert(id, String::from_utf8_lossy(&e[off + 2..off + 6]).to_string());
                }
            }
            "iref" => {
                let ver = b[0];
                for (t, r, _) in boxes(&b[4..]) {
                    let (from, mut i) = if ver == 0 { (u16b(r, 0) as u32, 2) } else { (u32b(r, 0), 4) };
                    let n = u16b(r, i); i += 2;
                    let mut to = vec![];
                    for _ in 0..n { to.push(if ver == 0 { let x = u16b(r, i) as u32; i += 2; x } else { let x = u32b(r, i); i += 4; x }); }
                    if t == "dimg" { dimg.insert(from, to); }
                }
            }
            "iloc" => {
                let ver = b[0];
                let (os, ls, bs) = ((b[4] >> 4) as usize, (b[4] & 15) as usize, (b[5] >> 4) as usize);
                let is = if ver >= 1 { (b[5] & 15) as usize } else { 0 };
                let mut i = 6;
                let n = if ver < 2 { let x = u16b(b, i) as u32; i += 2; x } else { let x = u32b(b, i); i += 4; x };
                for _ in 0..n {
                    let id = if ver < 2 { let x = u16b(b, i) as u32; i += 2; x } else { let x = u32b(b, i); i += 4; x };
                    let cm = if ver >= 1 { let x = u16b(b, i) & 15; i += 2; x } else { 0 };
                    i += 2; // data_reference_index
                    let base = ub(b, i, bs); i += bs;
                    let ec = u16b(b, i); i += 2;
                    let mut ext = vec![];
                    for _ in 0..ec { i += is; let o = ub(b, i, os); i += os; let l = ub(b, i, ls); i += ls; ext.push((base + o, l)); }
                    iloc.insert(id, (cm, ext));
                }
            }
            "iprp" => for (t, b, _) in boxes(b) {
                if t == "ipco" { for (pt, p, _) in boxes(b) { props.push((pt, p)); } }
                else if t == "ipma" {
                    let (ver, flags) = (b[0], b[3] & 1);
                    let n = u32b(b, 4); let mut i = 8;
                    for _ in 0..n {
                        let id = if ver < 1 { let x = u16b(b, i) as u32; i += 2; x } else { let x = u32b(b, i); i += 4; x };
                        let c = b[i]; i += 1;
                        let mut v = vec![];
                        for _ in 0..c { v.push(if flags == 1 { let x = u16b(b, i) & 0x7fff; i += 2; x } else { let x = (b[i] & 0x7f) as u16; i += 1; x }); }
                        assoc.insert(id, v);
                    }
                }
            },
            _ => {}
        }
    }
    let prop = |id: u32, ty: &str| -> Option<&[u8]> {
        assoc.get(&id)?.iter().filter(|&&p| p > 0).map(|&p| props.get(p as usize - 1)).flatten().find(|(t, _)| t == ty).map(|(_, b)| *b)
    };
    let bytes = |id: u32| -> Result<Vec<u8>, String> {
        let (cm, ext) = iloc.get(&id).ok_or("no iloc")?;
        let src: &[u8] = if *cm == 1 { idat.ok_or("no idat")? } else { data };
        let mut v = vec![];
        for &(o, l) in ext { let l = if l == 0 { src.len() as u64 - o } else { l }; v.extend_from_slice(src.get(o as usize..(o + l) as usize).ok_or("bad extent")?); }
        Ok(v)
    };
    let ispe = |id: u32| prop(id, "ispe").map(|p| (u32b(p, 4), u32b(p, 8))).unwrap_or((0, 0));
    let tile = |id: u32| -> Result<Tile, String> {
        let hvcc = prop(id, "hvcC").ok_or("no hvcC")?;
        let nls = (hvcc[21] & 3) as usize + 1;
        let mut out = vec![];
        let narr = hvcc[22]; let mut i = 23;
        for _ in 0..narr { i += 1; let n = u16b(hvcc, i); i += 2; for _ in 0..n { let l = u16b(hvcc, i) as usize; i += 2; out.extend_from_slice(&[0, 0, 0, 1]); out.extend_from_slice(&hvcc[i..i + l]); i += l; } }
        let d = bytes(id)?; let mut i = 0;
        while i + nls <= d.len() { let l = ub(&d, i, nls) as usize; i += nls; out.extend_from_slice(&[0, 0, 0, 1]); out.extend_from_slice(&d[i..(i + l).min(d.len())]); i += l; }
        let (w, h) = ispe(id);
        Ok(Tile { annexb: out, w, h })
    };
    let (pw, ph) = ispe(primary);
    match types.get(&primary).map(String::as_str) {
        Some("hvc1") => Ok((pw, ph, vec![tile(primary)?])),
        Some("grid") => { let ids = dimg.get(&primary).ok_or("grid without dimg")?; Ok((pw, ph, ids.iter().map(|&i| tile(i)).collect::<Result<_, _>>()?)) }
        other => Err(format!("primary is {other:?}")),
    }
}
