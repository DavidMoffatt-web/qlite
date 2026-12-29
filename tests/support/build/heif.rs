//! Builds HEIF files. Also used by the unit tests in `src/documents/codec/heif.rs`.
#![allow(dead_code)]

pub fn bx(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut v = ((body.len() + 8) as u32).to_be_bytes().to_vec();
    v.extend_from_slice(kind);
    v.extend_from_slice(body);
    v
}

pub fn full(kind: &[u8; 4], ver: u8, flags: u32, body: &[u8]) -> Vec<u8> {
    let mut b = vec![ver];
    b.extend_from_slice(&flags.to_be_bytes()[1..]);
    b.extend_from_slice(body);
    bx(kind, &b)
}

pub fn infe(id: u16, kind: &[u8; 4]) -> Vec<u8> {
    let mut b = id.to_be_bytes().to_vec();
    b.extend_from_slice(&[0, 0]);
    b.extend_from_slice(kind);
    b.push(0);
    full(b"infe", 2, 0, &b)
}

pub fn hvcc(bit_depth: u8) -> Vec<u8> {
    let mut b = vec![0u8; 23];
    b[16] = 0xFC | 1;
    b[17] = 0xF8 | (bit_depth - 8);
    b[21] = 3; // 4-byte NAL lengths
    b[22] = 1; // one array: a fake VPS
    b.extend_from_slice(&[0x20, 0, 1, 0, 2, 0x40, 0x01]);
    bx(b"hvcC", &b)
}

pub fn ispe(w: u32, h: u32) -> Vec<u8> {
    let mut b = w.to_be_bytes().to_vec();
    b.extend_from_slice(&h.to_be_bytes());
    full(b"ispe", 0, 0, &b)
}

/// A HEIF file with the given items (id, type), properties, associations and payloads (id,
/// bytes stored in mdat; construction 1 = in idat).
pub fn file(
    primary: u16,
    items: &[(u16, &[u8; 4])],
    props: &[Vec<u8>],
    assoc: &[(u16, &[u8])],
    iref: Option<(&[u8; 4], u16, &[u16])>,
    payloads: &[(u16, Vec<u8>, bool)],
) -> Vec<u8> {
    let ftyp = bx(b"ftyp", b"heic\0\0\0\0mif1heic");
    let pitm = full(b"pitm", 0, 0, &primary.to_be_bytes());
    let mut iinf = (items.len() as u16).to_be_bytes().to_vec();
    for (id, k) in items {
        iinf.extend(infe(*id, k));
    }
    let iinf = full(b"iinf", 0, 0, &iinf);
    let ipco = bx(b"ipco", &props.concat());
    let mut ipma = (assoc.len() as u32).to_be_bytes().to_vec();
    for (id, ps) in assoc {
        ipma.extend_from_slice(&id.to_be_bytes());
        ipma.push(ps.len() as u8);
        ipma.extend_from_slice(ps);
    }
    let iprp = bx(b"iprp", &[ipco, full(b"ipma", 0, 0, &ipma)].concat());
    let iref = iref.map(|(kind, from, to)| {
        let mut b = from.to_be_bytes().to_vec();
        b.extend_from_slice(&(to.len() as u16).to_be_bytes());
        for t in to {
            b.extend_from_slice(&t.to_be_bytes());
        }
        full(b"iref", 0, 0, &bx(kind, &b))
    });
    let idat_bytes: Vec<u8> = payloads.iter().filter(|p| p.2).flat_map(|p| p.1.clone()).collect();
    let idat = (!idat_bytes.is_empty()).then(|| bx(b"idat", &idat_bytes));
    // iloc v1, 4-byte offsets and lengths, no base offset; mdat offsets patched below.
    let iloc_len = 8 + 4 + payloads.len() * (2 + 2 + 2 + 2 + 8) + 4;
    let mut meta_body = vec![0u8; 4];
    for b in [&pitm, &iinf, &iprp] {
        meta_body.extend_from_slice(b);
    }
    if let Some(r) = &iref {
        meta_body.extend_from_slice(r);
    }
    if let Some(i) = &idat {
        meta_body.extend_from_slice(i);
    }
    let meta_len = 8 + meta_body.len() + iloc_len;
    let mut mdat_off = (ftyp.len() + meta_len + 8) as u32;
    let mut idat_off = 0u32;
    let mut iloc = vec![0x44, 0x00];
    iloc.extend_from_slice(&(payloads.len() as u16).to_be_bytes());
    for (id, bytes, in_idat) in payloads {
        iloc.extend_from_slice(&id.to_be_bytes());
        iloc.extend_from_slice(&(*in_idat as u16).to_be_bytes());
        iloc.extend_from_slice(&[0, 0, 0, 1]);
        let off = if *in_idat { idat_off } else { mdat_off };
        iloc.extend_from_slice(&off.to_be_bytes());
        iloc.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
        if *in_idat {
            idat_off += bytes.len() as u32;
        } else {
            mdat_off += bytes.len() as u32;
        }
    }
    meta_body.extend(full(b"iloc", 1, 0, &iloc));
    let meta = bx(b"meta", &meta_body);
    assert_eq!(meta.len(), meta_len);
    let mdat: Vec<u8> = payloads.iter().filter(|p| !p.2).flat_map(|p| p.1.clone()).collect();
    [ftyp, meta, bx(b"mdat", &mdat)].concat()
}

pub fn slice(tag: u8) -> Vec<u8> {
    vec![0, 0, 0, 3, 0x26, 0x01, tag]
}

/// A 2 x 2 grid of 16 x 8 tiles (tags 1-4), shown at `w` x `h`, with `extra` grid properties.
pub fn grid_file(w: u16, h: u16, extra: Option<Vec<u8>>) -> Vec<u8> {
    let mut grid = vec![0, 0, 1, 1];
    grid.extend_from_slice(&w.to_be_bytes());
    grid.extend_from_slice(&h.to_be_bytes());
    let grid_props: &[u8] = if extra.is_some() { &[3, 4] } else { &[3] };
    let mut props = vec![hvcc(8), ispe(16, 8), ispe(w as u32, h as u32)];
    props.extend(extra);
    file(
        10,
        &[(10, b"grid"), (1, b"hvc1"), (2, b"hvc1"), (3, b"hvc1"), (4, b"hvc1")],
        &props,
        &[(10, grid_props), (1, &[1, 2]), (2, &[1, 2]), (3, &[1, 2]), (4, &[1, 2])],
        Some((b"dimg", 10, &[1, 2, 3, 4])),
        &[(10, grid, true), (1, slice(1), false), (2, slice(2), false), (3, slice(3), false), (4, slice(4), false)],
    )
}

/// [`grid_file`] with its items placed as "from the start of the file to its end": no offset or
/// length stored (`iloc` sizes of 0), which the format allows.
pub fn whole_file_items() -> Vec<u8> {
    let mut out = grid_file(30, 14, None);
    let named = |out: &[u8], kind: &[u8]| out.windows(4).position(|w| w == kind).unwrap() - 4;
    let (meta, iloc) = (named(&out, b"meta"), named(&out, b"iloc"));
    let len = |out: &[u8], at: usize| u32::from_be_bytes(out[at..at + 4].try_into().unwrap()) as usize;
    let end = iloc + len(&out, iloc);
    let mut entries = out[iloc + 16..end].to_vec();
    entries = entries.chunks(16).flat_map(|e| e[..8].to_vec()).collect();
    let mut body = vec![0, 0];
    body.extend_from_slice(&out[iloc + 14..iloc + 16]);
    body.extend(entries);
    let new = full(b"iloc", 1, 0, &body);
    let meta_len = (len(&out, meta) - (end - iloc) + new.len()) as u32;
    out[meta..meta + 4].copy_from_slice(&meta_len.to_be_bytes());
    out.splice(iloc..end, new);
    out.extend(bx(b"free", &[0; 4096]));
    out
}
