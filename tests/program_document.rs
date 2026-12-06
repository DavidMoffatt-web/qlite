//! Programs and installers (.exe, .dll, .msi): a card from the file's headers, version
//! resource and signature, read as bytes. The file is never run, loaded or installed.

mod support;

use std::path::Path;

use qlite::documents::{
    self,
    platform::{self, Platform, PORTABLE},
    program::{msi, pe, Trust},
    Document, FixedMeasure, OpenContext, Viewport,
};
use support::{
    der::{self, CertSpec, C, CN, O},
    TempDir,
};

/// Windows' answer, faked: files named `*signed*` are valid, `*catalog*` are vouched for
/// by a catalog, everything else unsigned.
fn install() {
    platform::install(Platform {
        check_signature: |p: &Path| {
            let n = p.file_name().unwrap().to_string_lossy().into_owned();
            if n.contains("signed") {
                Trust::Valid
            } else if n.contains("catalog") {
                Trust::Catalog
            } else {
                Trust::NotSigned
            }
        },
        ..PORTABLE
    });
}

fn utf16z(s: &str) -> Vec<u8> {
    s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

fn pad4(v: &mut Vec<u8>) {
    while v.len() % 4 != 0 {
        v.push(0);
    }
}

/// One VS_VERSIONINFO-style block.
fn vblock(key: &str, value: &[u8], value_len: u16, text: bool, children: &[u8]) -> Vec<u8> {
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

fn version_info(strings: &[(&str, &str)]) -> Vec<u8> {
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
fn rsrc(va: u32, version: &[u8]) -> Vec<u8> {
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
fn pe_file(dll: bool, strings: &[(&str, &str)], signature: Option<&[u8]>, stamp: u32) -> Vec<u8> {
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

const PUBLISHER: &[(&str, &str)] = &[(C, "GB"), (O, "Harbour Software Ltd"), (CN, "Harbour Software Ltd")];
const CA: &[(&str, &str)] = &[(C, "GB"), (CN, "Harbour Code Signing CA")];

fn signature() -> Vec<u8> {
    let signer = der::cert(&CertSpec { subject: PUBLISHER, issuer: CA, serial: &[0x42], from: "250101000000Z", until: "280101000000Z", ca: false, dns: &[], code_signing: true });
    der::signed_data(&[signer], Some((CA, &[0x42])))
}

const STRINGS: &[(&str, &str)] = &[
    ("CompanyName", "Harbour Software Ltd"),
    ("FileDescription", "Harbour Tide Planner"),
    ("FileVersion", "2.5.7.1"),
    ("ProductName", "Tide Planner"),
    ("ProductVersion", "2.5"),
    ("LegalCopyright", "\u{a9} 2026 Harbour Software Ltd"),
    ("OriginalFilename", "tides.exe"),
];

fn view_text(doc: &mut Box<dyn Document>) -> String {
    doc.view(&Viewport::new(1200, 100_000), &FixedMeasure).texts().join(" | ")
}

/// Views until the signature check has answered (it runs on a background thread).
fn settled(doc: &mut Box<dyn Document>) -> String {
    for _ in 0..200 {
        let t = view_text(doc);
        if !t.contains("Checking") {
            return t;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("the signature check never answered: {}", view_text(doc));
}

fn open(dir: &TempDir, name: &str, bytes: &[u8]) -> Box<dyn Document> {
    install();
    let p = dir.join(name);
    std::fs::write(&p, bytes).unwrap();
    documents::open(&p, &OpenContext::default())
}

#[test]
fn a_signed_program_shows_what_it_is_and_who_signed_it() {
    let dir = TempDir::new("exe");
    let mut doc = open(&dir, "signed-tides.exe", &pe_file(false, STRINGS, Some(&signature()), 1_764_000_000));
    assert_eq!(doc.kind(), "program");
    let t = settled(&mut doc);
    for want in [
        "Windows app \u{2022} 64-bit (x64)",
        "Harbour Tide Planner",
        "Harbour Software Ltd",
        "Tide Planner",
        "2.5.7.1",
        "\u{a9} 2026 Harbour Software Ltd",
        "tides.exe",
        "2025-11-24",
        "Valid: Windows trusts this signature",
        "Signed by | Harbour Software Ltd",
        "Harbour Code Signing CA",
        "2028-01-01",
    ] {
        assert!(t.contains(want), "{want:?} missing from {t}");
    }
}

#[test]
fn an_unsigned_dll_and_a_catalog_signed_one() {
    let dir = TempDir::new("dll");
    let mut doc = open(&dir, "helper.dll", &pe_file(true, &STRINGS[..2], None, 0xFFFF_FFF0));
    let t = settled(&mut doc);
    assert!(t.contains("Library (DLL) \u{2022} 64-bit (x64)") && t.contains("Not signed"), "{t}");
    assert!(!t.contains("Built"), "a hash in the date field is not shown as a date: {t}");
    let mut doc = open(&dir, "catalog.dll", &pe_file(true, &STRINGS[..2], None, 0));
    assert!(settled(&mut doc).contains("Windows vouches for this file"));
}

#[test]
fn the_version_resource_is_read_without_the_loader() {
    let f = pe_file(false, STRINGS, None, 0);
    let p = pe::parse(&f).unwrap();
    assert_eq!(p.file_version, "2.5.7.1");
    assert_eq!(p.product_version, "2.5.7.0");
    assert_eq!(p.string("ProductName"), "Tide Planner");
    assert!(!p.dll && !p.dotnet && p.signature.is_none());
}

#[test]
fn an_installer_shows_its_product_version_and_maker() {
    let dir = TempDir::new("msi");
    // The string pool: codepage 65001, then (length, refcount) per string.
    let strings = ["ProductName", "Tide Planner", "ProductVersion", "2.5.7", "Manufacturer", "Harbour Software Ltd", "ALLUSERS", "1", "Other", "x"];
    let mut pool = 65001u32.to_le_bytes().to_vec();
    let mut data = Vec::new();
    for s in strings {
        pool.extend_from_slice(&(s.len() as u16).to_le_bytes());
        pool.extend_from_slice(&1u16.to_le_bytes());
        data.extend_from_slice(s.as_bytes());
    }
    // Property table, column by column: keys 1,3,5,7,9 then values 2,4,6,8,10.
    let mut props = Vec::new();
    for id in [1u16, 3, 5, 7, 9, 2, 4, 6, 8, 10] {
        props.extend_from_slice(&id.to_le_bytes());
    }
    // Summary information with Template (7) "x64;1033" and Subject (3).
    let mut si = vec![0xFE, 0xFF, 0, 0];
    si.resize(24, 0);
    si.extend_from_slice(&1u32.to_le_bytes());
    si.extend_from_slice(&[0; 16]);
    si.extend_from_slice(&48u32.to_le_bytes());
    let mut section = Vec::new();
    let props_si = [(3u32, "Tide Planner installer"), (7, "x64;1033")];
    let mut values = Vec::new();
    let head = 8 + 8 * props_si.len();
    let mut ids = Vec::new();
    for (id, s) in props_si {
        ids.extend_from_slice(&id.to_le_bytes());
        ids.extend_from_slice(&((head + values.len()) as u32).to_le_bytes());
        values.extend_from_slice(&30u32.to_le_bytes());
        values.extend_from_slice(&((s.len() + 1) as u32).to_le_bytes());
        values.extend_from_slice(s.as_bytes());
        values.push(0);
        pad4(&mut values);
    }
    section.extend_from_slice(&((head + values.len()) as u32).to_le_bytes());
    section.extend_from_slice(&(props_si.len() as u32).to_le_bytes());
    section.extend(ids);
    section.extend(values);
    si.extend(section);
    let path = dir.join("signed-tides.msi");
    let names = [msi::stream_name("_StringPool", true), msi::stream_name("_StringData", true), msi::stream_name("Property", true)];
    let sig = signature();
    support::write_compound(
        &path,
        &[(&names[0], &pool), (&names[1], &data), (&names[2], &props), ("\u{5}SummaryInformation", &si), ("\u{5}DigitalSignature", &sig)],
    );
    install();
    let mut doc = documents::open(&path, &OpenContext::default());
    assert_eq!(doc.kind(), "program");
    let t = settled(&mut doc);
    for want in ["Windows Installer package", "Tide Planner", "Harbour Software Ltd", "2.5.7", "64-bit (x64)", "1033", "All users", "Valid: Windows trusts", "Harbour Code Signing CA"] {
        assert!(t.contains(want), "{want:?} missing from {t}");
    }
}

#[test]
fn msi_stream_names_are_encoded_as_windows_installer_does() {
    // _Tables, as every MSI has it.
    let n = msi::stream_name("_Tables", true);
    let units: Vec<u32> = n.chars().map(|c| c as u32).collect();
    assert_eq!(units, vec![0x4840, 0x3F7F, 0x4164, 0x422F, 0x4836]);
}

#[test]
fn damaged_programs_never_panic_and_never_run() {
    let good = pe_file(false, STRINGS, Some(&signature()), 0);
    for cut in (0..good.len()).step_by(5) {
        let _ = pe::parse(&good[..cut]);
    }
    let mut flipped = good.clone();
    for i in (0..flipped.len()).step_by(7) {
        flipped[i] ^= 0xA5;
        let _ = pe::parse(&flipped);
    }
    let dir = TempDir::new("exe-bad");
    let mut doc = open(&dir, "junk.exe", b"MZ but nothing else");
    assert_eq!(doc.kind(), "file-card");
    assert!(view_text(&mut doc).contains("DOS or 16-bit"));
}
