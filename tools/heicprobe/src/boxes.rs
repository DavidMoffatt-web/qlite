//! Minimal HEIF box walk: prints items, their types, sizes (ispe), bit depth (hvcC), grid layout.
use std::collections::HashMap;

fn u32b(b: &[u8], i: usize) -> u32 { u32::from_be_bytes(b[i..i + 4].try_into().unwrap()) }
fn u16b(b: &[u8], i: usize) -> u16 { u16::from_be_bytes(b[i..i + 2].try_into().unwrap()) }

fn boxes(b: &[u8]) -> Vec<(String, &[u8])> {
    let mut v = vec![]; let mut i = 0;
    while i + 8 <= b.len() {
        let mut size = u32b(b, i) as usize; let t = String::from_utf8_lossy(&b[i + 4..i + 8]).to_string();
        let mut hdr = 8;
        if size == 1 { size = u64::from_be_bytes(b[i + 8..i + 16].try_into().unwrap()) as usize; hdr = 16; }
        if size == 0 { size = b.len() - i; }
        if size < hdr || i + size > b.len() { break; }
        v.push((t, &b[i + hdr..i + size])); i += size;
    }
    v
}

pub fn describe(data: &[u8]) -> String {
    let mut out = String::new();
    let top = boxes(data);
    let Some((_, meta)) = top.iter().find(|(t, _)| t == "meta") else { return "no meta".into() };
    let meta = boxes(&meta[4..]);
    let mut types: HashMap<u32, String> = HashMap::new();
    let mut primary = 0u32;
    let mut props: Vec<String> = vec![];
    let mut assoc: HashMap<u32, Vec<u16>> = HashMap::new();
    let mut refs = String::new();
    for (t, b) in &meta {
        match t.as_str() {
            "pitm" => primary = if b[0] == 0 { u16b(b, 4) as u32 } else { u32b(b, 4) },
            "iinf" => {
                let start = if b[0] == 0 { 6 } else { 8 };
                for (_, e) in boxes(&b[start..]) {
                    let ver = e[0];
                    let (id, off) = if ver >= 3 { (u32b(e, 4), 8) } else { (u16b(e, 4) as u32, 6) };
                    let ty = String::from_utf8_lossy(&e[off + 2..off + 6]).to_string();
                    types.insert(id, ty);
                }
            }
            "iref" => {
                let ver = b[0];
                for (t, r) in boxes(&b[4..]) {
                    let (from, mut i) = if ver == 0 { (u16b(r, 0) as u32, 2) } else { (u32b(r, 0), 4) };
                    let n = u16b(r, i); i += 2;
                    let mut to = vec![];
                    for _ in 0..n { to.push(if ver == 0 { let x = u16b(r, i) as u32; i += 2; x } else { let x = u32b(r, i); i += 4; x }); }
                    if to.len() > 4 { refs += &format!(" {t} {from}->[{} items]", to.len()); } else { refs += &format!(" {t} {from}->{to:?}"); }
                }
            }
            "iprp" => {
                for (t, b) in boxes(b) {
                    if t == "ipco" {
                        for (pt, p) in boxes(b) {
                            props.push(match pt.as_str() {
                                "ispe" => format!("ispe {}x{}", u32b(p, 4), u32b(p, 8)),
                                "hvcC" => format!("hvcC luma {}bit chroma_fmt {}", (p[17] & 7) + 8, p[16] & 3),
                                "pixi" => format!("pixi {:?}", &p[5..5 + p[4] as usize]),
                                "colr" => format!("colr {}", String::from_utf8_lossy(&p[0..4])),
                                "irot" => format!("irot {}", p[0] & 3),
                                other => other.to_string(),
                            });
                        }
                    } else if t == "ipma" {
                        let (ver, flags) = (b[0], b[3] & 1);
                        let n = u32b(b, 4); let mut i = 8;
                        for _ in 0..n {
                            let id = if ver < 1 { let x = u16b(b, i) as u32; i += 2; x } else { let x = u32b(b, i); i += 4; x };
                            let c = b[i]; i += 1;
                            let mut v = vec![];
                            for _ in 0..c { let p = if flags == 1 { let x = u16b(b, i) & 0x7fff; i += 2; x } else { let x = (b[i] & 0x7f) as u16; i += 1; x }; v.push(p); }
                            assoc.insert(id, v);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for t in types.values() { *counts.entry(t.as_str()).or_default() += 1; }
    out += &format!("items {counts:?} primary {primary} ({})\n", types.get(&primary).cloned().unwrap_or_default());
    let mut ids: Vec<_> = types.keys().copied().collect(); ids.sort();
    let mut shown_hvc1 = 0;
    for id in ids {
        let ty = &types[&id];
        if ty == "hvc1" { shown_hvc1 += 1; if shown_hvc1 > 2 && id != primary { continue; } }
        let ps: Vec<String> = assoc.get(&id).map(|v| v.iter().filter(|&&p| p > 0).map(|&p| props.get(p as usize - 1).cloned().unwrap_or_default()).filter(|s| !s.is_empty()).collect()).unwrap_or_default();
        out += &format!("  item {id} {ty}: {}\n", ps.join(", "));
    }
    out += &format!("  refs:{refs}\n");
    out
}
