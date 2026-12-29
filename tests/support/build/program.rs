//! Builds Windows programs.
#![allow(dead_code)]

use crate::support::der::{self, CertSpec, C, CN, O};

pub fn utf16z(s: &str) -> Vec<u8> {
    s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

pub fn pad4(v: &mut Vec<u8>) {
    while v.len() % 4 != 0 {
        v.push(0);
    }
}

/// One VS_VERSIONINFO-style block.
pub fn vblock(key: &str, value: &[u8], value_len: u16, text: bool, children: &[u8]) -> Vec<u8> {
    let mut b = vec![0, 0];
    b.extend_from_slice(&value_len.to_le_bytes());
    b.extend_from_slice(&(text as u16).to_le_bytes());
    b.extend(utf16z(key));
    pad4(&mut b);
    b.extend_from_slice(value);
    pad4(&mut b);
    b.extend_from_slice(children);
    let len = b.len() as u16;
    b[0..2].copy_from_slice(&len.to_le_bytes());
    pad4(&mut b);
    b
}

pub fn version_info(strings: &[(&str, &str)]) -> Vec<u8> {
    let mut fixed = Vec::new();
    for v in [0xFEEF_04BDu32, 0x0001_0000, 0x0002_0005, 0x0007_0001, 0x0002_0005, 0x0007_0000] {
        fixed.extend_from_slice(&v.to_le_bytes());
    }
    fixed.resize(52, 0);
    let strs: Vec<u8> = strings.iter().flat_map(|(k, v)| vblock(k, &utf16z(v), v.encode_utf16().count() as u16 + 1, true, &[])).collect();
    let table = vblock("040904b0", &[], 0, true, &strs);
    let sfi = vblock("StringFileInfo", &[], 0, true, &table);
    vblock("VS_VERSION_INFO", &fixed, 52, false, &sfi)
}

/// A .rsrc section at RVA `va` holding one RT_VERSION resource.
pub fn rsrc(va: u32, version: &[u8]) -> Vec<u8> {
    let dir = |id: u32, target: u32| {
        let mut d = vec![0u8; 12];
        d.extend_from_slice(&0u16.to_le_bytes());
        d.extend_from_slice(&1u16.to_le_bytes());
        d.extend_from_slice(&id.to_le_bytes());
        d.extend_from_slice(&target.to_le_bytes());
        d
    };
    let mut r = Vec::new();
    r.extend(dir(16, 0x8000_0000 | 24));
    r.extend(dir(1, 0x8000_0000 | 48));
    r.extend(dir(0x409, 72));
    // The data entry, then the data.
    r.extend_from_slice(&(va + 88).to_le_bytes());
    r.extend_from_slice(&(version.len() as u32).to_le_bytes());
    r.extend_from_slice(&[0; 8]);
    r.extend_from_slice(version);
    r
}

/// A 64-bit Windows app (or DLL) with a version resource and, optionally, an Authenticode
/// signature block.
pub fn pe_file(dll: bool, strings: &[(&str, &str)], signature: Option<&[u8]>, stamp: u32) -> Vec<u8> {
    let res = rsrc(0x1000, &version_info(strings));
    let mut f = vec![0u8; 0x40];
    f[0..2].copy_from_slice(b"MZ");
    f[0x3C..0x40].copy_from_slice(&0x40u32.to_le_bytes());
    f.extend_from_slice(b"PE\0\0");
    let mut coff = Vec::new();
    coff.extend_from_slice(&0x8664u16.to_le_bytes());
    coff.extend_from_slice(&1u16.to_le_bytes());
    coff.extend_from_slice(&stamp.to_le_bytes());
    coff.extend_from_slice(&[0; 8]);
    coff.extend_from_slice(&240u16.to_le_bytes());
    coff.extend_from_slice(&(0x0022u16 | if dll { 0x2000 } else { 0 }).to_le_bytes());
    f.extend(coff);
    let mut opt = vec![0u8; 240];
    opt[0..2].copy_from_slice(&0x20Bu16.to_le_bytes());
    opt[68..70].copy_from_slice(&2u16.to_le_bytes());
    opt[108..112].copy_from_slice(&16u32.to_le_bytes());
    opt[112 + 16..112 + 20].copy_from_slice(&0x1000u32.to_le_bytes());
    opt[112 + 20..112 + 24].copy_from_slice(&(res.len() as u32).to_le_bytes());
    let raw = 0x400usize;
    let raw_len = (res.len() + 0x1FF) & !0x1FF;
    let cert_at = raw + raw_len;
    if let Some(sig) = signature {
        opt[112 + 32..112 + 36].copy_from_slice(&(cert_at as u32).to_le_bytes());
        opt[112 + 36..112 + 40].copy_from_slice(&((sig.len() + 8) as u32).to_le_bytes());
    }
    f.extend(opt);
    let mut sect = b".rsrc\0\0\0".to_vec();
    for v in [res.len() as u32, 0x1000, raw_len as u32, raw as u32] {
        sect.extend_from_slice(&v.to_le_bytes());
    }
    sect.resize(40, 0);
    f.extend(sect);
    f.resize(raw, 0);
    f.extend(res);
    f.resize(cert_at, 0);
    if let Some(sig) = signature {
        f.extend_from_slice(&((sig.len() + 8) as u32).to_le_bytes());
        f.extend_from_slice(&0x0200u16.to_le_bytes());
        f.extend_from_slice(&2u16.to_le_bytes());
        f.extend_from_slice(sig);
    }
    f
}

pub const PUBLISHER: &[(&str, &str)] = &[(C, "GB"), (O, "Harbour Software Ltd"), (CN, "Harbour Software Ltd")];

pub const CA: &[(&str, &str)] = &[(C, "GB"), (CN, "Harbour Code Signing CA")];

pub fn signature() -> Vec<u8> {
    let signer = der::cert(&CertSpec { subject: PUBLISHER, issuer: CA, serial: &[0x42], from: "250101000000Z", until: "280101000000Z", ca: false, dns: &[], code_signing: true });
    der::signed_data(&[signer], Some((CA, &[0x42])))
}

pub const STRINGS: &[(&str, &str)] = &[
    ("CompanyName", "Harbour Software Ltd"),
    ("FileDescription", "Harbour Tide Planner"),
    ("FileVersion", "2.5.7.1"),
    ("ProductName", "Tide Planner"),
    ("ProductVersion", "2.5"),
    ("LegalCopyright", "\u{a9} 2026 Harbour Software Ltd"),
    ("OriginalFilename", "tides.exe"),
];
