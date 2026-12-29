//! Builds tar and RAR archives.
#![allow(dead_code)]

pub fn tar_header(name: &str, size: u64, typ: u8, mtime: u64) -> [u8; 512] {
    let mut h = [0u8; 512];
    h[..name.len()].copy_from_slice(name.as_bytes());
    h[100..108].copy_from_slice(b"0000644\0");
    h[108..116].copy_from_slice(b"0000000\0");
    h[116..124].copy_from_slice(b"0000000\0");
    h[124..136].copy_from_slice(format!("{size:011o}\0").as_bytes());
    h[136..148].copy_from_slice(format!("{mtime:011o}\0").as_bytes());
    h[148..156].copy_from_slice(b"        ");
    h[156] = typ;
    h[257..263].copy_from_slice(b"ustar\0");
    h[263..265].copy_from_slice(b"00");
    let sum: u32 = h.iter().map(|&c| u32::from(c)).sum();
    h[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    h
}

pub fn tar_entry(out: &mut Vec<u8>, name: &str, data: &[u8], typ: u8) {
    out.extend_from_slice(&tar_header(name, data.len() as u64, typ, 1_600_000_000));
    out.extend_from_slice(data);
    out.resize(out.len().div_ceil(512) * 512, 0);
}

pub fn sample_tar() -> Vec<u8> {
    let mut t = Vec::new();
    tar_entry(&mut t, "proj/", b"", b'5');
    tar_entry(&mut t, "proj/readme.txt", &vec![b'r'; 2560], b'0');
    let long = format!("proj/{}/deep.rs", "d".repeat(120));
    tar_entry(&mut t, "././@LongLink", format!("{long}\0").as_bytes(), b'L');
    tar_entry(&mut t, "proj/ignored-short-name", b"fn main() {}", b'0');
    let pax = "29 path=proj/pax-name-\u{e9}.txt\n";
    assert_eq!(pax.len(), 29);
    tar_entry(&mut t, "PaxHeaders/x", pax.as_bytes(), b'x');
    tar_entry(&mut t, "proj/short", b"abc", b'0');
    t.extend_from_slice(&[0u8; 1024]);
    t
}

pub fn vint(mut n: u64) -> Vec<u8> {
    let mut v = Vec::new();
    loop {
        let c = (n & 0x7F) as u8;
        n >>= 7;
        if n == 0 {
            v.push(c);
            return v;
        }
        v.push(c | 0x80);
    }
}

/// A RAR5 block: CRC (not checked), size, then type, flags, extra and data sizes, `body`
/// and `extra`; then `data`.
pub fn rar5_block(out: &mut Vec<u8>, typ: u64, body: &[u8], extra: &[u8], data: &[u8]) {
    let mut flags = 0;
    if !extra.is_empty() {
        flags |= 1;
    }
    if !data.is_empty() {
        flags |= 2;
    }
    let mut h = vint(typ);
    h.extend(vint(flags));
    if !extra.is_empty() {
        h.extend(vint(extra.len() as u64));
    }
    if !data.is_empty() {
        h.extend(vint(data.len() as u64));
    }
    h.extend_from_slice(body);
    h.extend_from_slice(extra);
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend(vint(h.len() as u64));
    out.extend(h);
    out.extend_from_slice(data);
}

pub fn rar5_file(out: &mut Vec<u8>, name: &str, size: usize, dir: bool, mtime: Option<u32>, extra: &[u8]) {
    let mut flags = if dir { 1 } else { 0 };
    if mtime.is_some() {
        flags |= 2;
    }
    let mut b = vint(flags);
    b.extend(vint(size as u64));
    b.extend(vint(0x20));
    if let Some(t) = mtime {
        b.extend_from_slice(&t.to_le_bytes());
    }
    b.extend(vint(0)); // compression: stored
    b.extend(vint(0)); // Windows
    b.extend(vint(name.len() as u64));
    b.extend_from_slice(name.as_bytes());
    rar5_block(out, 2, &b, extra, &vec![b'z'; size]);
}

pub fn rar4_file(out: &mut Vec<u8>, name: &[u8], size: u32, flags: u16) {
    let head = 32 + name.len();
    out.extend_from_slice(&[0, 0, 0x74]);
    out.extend_from_slice(&(flags | 0x8000).to_le_bytes());
    out.extend_from_slice(&(head as u16).to_le_bytes());
    out.extend_from_slice(&size.to_le_bytes()); // packed
    out.extend_from_slice(&size.to_le_bytes()); // unpacked
    out.push(2); // Windows
    out.extend_from_slice(&[0; 4]); // CRC
    // 2021-03-04 12:30 as a DOS date and time.
    let date: u32 = ((2021 - 1980) << 9) | (3 << 5) | 4;
    let time: u32 = (12 << 11) | (30 << 5);
    out.extend_from_slice(&((date << 16) | time).to_le_bytes());
    out.extend_from_slice(&[29, 0x30]);
    out.extend_from_slice(&(name.len() as u16).to_le_bytes());
    out.extend_from_slice(&0x20u32.to_le_bytes());
    out.extend_from_slice(name);
    out.extend(std::iter::repeat_n(b'q', size as usize));
}
