//! Programs and installers (.exe, .dll, .msi): a card from the file's headers, version
//! resource and signature, read as bytes. The file is never run, loaded or installed.

mod support;

use std::{
    path::Path,
    sync::{atomic::AtomicBool, Mutex},
};

use qlite::documents::{
    self,
    platform::{self, Platform, PORTABLE},
    program::{
        hash::{self, Check, Hash, Wait},
        msi, pe, Trust,
    },
    later, Background, Document, FixedMeasure, Item, OpenContext, Viewport,
};
use qlite::update::{sha256, Sha256};
use support::{
    der::{self, CertSpec, C, CN, O},
    TempDir,
};

/// What the card's links asked for: ("copy" or "look up", the hash).
static ASKED: Mutex<Vec<(&str, String)>> = Mutex::new(Vec::new());

/// Windows' answer, faked: files named `*signed*` are valid, `*catalog*` are vouched for
/// by a catalog, everything else unsigned. The clipboard and browser are recorded in ASKED.
fn install() {
    platform::install(Platform {
        copy_text: |t| ASKED.lock().unwrap().push(("copy", t.to_string())),
        look_up_hash: |h| ASKED.lock().unwrap().push(("look up", h.to_string())),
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


/// Opens with the hash and the VirusTotal link switched on (both are off by default).
fn open(dir: &TempDir, name: &str, bytes: &[u8]) -> Box<dyn Document> {
    open_with(dir, name, bytes, OpenContext { program_hash: true, virustotal: true, ..OpenContext::default() })
}

/// The signature check and the hash run there and then, so the first view shows their answers.
fn open_with(dir: &TempDir, name: &str, bytes: &[u8], ctx: OpenContext) -> Box<dyn Document> {
    open_as_is(dir, name, bytes, OpenContext { background: Background::INLINE, ..ctx })
}

fn open_as_is(dir: &TempDir, name: &str, bytes: &[u8], ctx: OpenContext) -> Box<dyn Document> {
    install();
    let p = dir.join(name);
    std::fs::write(&p, bytes).unwrap();
    documents::open(&p, &ctx)
}

#[test]
fn a_signed_program_shows_what_it_is_and_who_signed_it() {
    let dir = TempDir::new("exe");
    let mut doc = open(&dir, "signed-tides.exe", &pe_file(false, STRINGS, Some(&signature()), 1_764_000_000));
    assert_eq!(doc.kind(), "program");
    let t = view_text(&mut doc);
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
    let t = view_text(&mut doc);
    assert!(t.contains("Library (DLL) \u{2022} 64-bit (x64)") && t.contains("Not signed"), "{t}");
    assert!(!t.contains("Built"), "a hash in the date field is not shown as a date: {t}");
    let mut doc = open(&dir, "catalog.dll", &pe_file(true, &STRINGS[..2], None, 0));
    assert!(view_text(&mut doc).contains("Windows vouches for this file"));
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
    let mut doc = documents::open(&path, &OpenContext { background: Background::INLINE, ..OpenContext::default() });
    assert_eq!(doc.kind(), "program");
    let t = view_text(&mut doc);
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

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}


/// Where the link whose text starts with `word` was drawn: its centre.
fn link_at(doc: &mut Box<dyn Document>, word: &str) -> (i32, i32) {
    let f = doc.view(&Viewport::new(1200, 100_000), &FixedMeasure);
    f.items
        .iter()
        .find_map(|i| match i {
            Item::Text { rect, text, style } if style.underline && text.contains(word) => Some((rect.x + rect.w / 2, rect.y + rect.h / 2)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no {word:?} link in {:?}", f.texts()))
}

#[test]
fn the_card_shows_the_files_sha256_once_it_has_painted() {
    let dir = TempDir::new("exe-hash");
    let bytes = pe_file(false, STRINGS, None, 0);
    // Jobs are held until the test runs them, to see when the hash starts.
    static HELD: Mutex<Vec<(&str, later::Job)>> = Mutex::new(Vec::new());
    fn hold(name: &'static str, job: later::Job) -> std::io::Result<()> {
        HELD.lock().unwrap().push((name, job));
        Ok(())
    }
    let background = Background { spawn: hold, ..Background::INLINE };
    let mut doc = open_as_is(&dir, "tides.exe", &bytes, OpenContext { program_hash: true, virustotal: true, background, ..OpenContext::default() });
    let started = |name| HELD.lock().unwrap().iter().filter(|(n, _)| *n == name).count();
    assert_eq!(started("sha256"), 0, "not before the first paint");
    let first = view_text(&mut doc);
    assert!(first.contains("SHA-256 | Calculating\u{2026}"), "{first}");
    assert_eq!(started("sha256"), 1, "started once the card had painted");
    for (_, job) in HELD.lock().unwrap().drain(..) {
        job();
    }
    let t = view_text(&mut doc);
    let want = hex(&sha256(&bytes));
    // A narrow column may wrap the digits.
    assert!(t.replace(" | ", "").contains(&format!("SHA-256{want}")), "{t}");
    assert!(t.contains("Copy") && t.contains("VirusTotal"), "{t}");
    assert!(!t.contains("Checksum"), "no checksum file, no verdict: {t}");
}

#[test]
fn copy_and_virustotal_links_hand_the_hash_on_and_nothing_else() {
    let dir = TempDir::new("exe-links");
    let bytes = pe_file(true, STRINGS, None, 0);
    let mut doc = open(&dir, "links.dll", &bytes);
    view_text(&mut doc);
    let want = hex(&sha256(&bytes));
    let vp = Viewport::new(1200, 100_000);
    let (x, y) = link_at(&mut doc, "Copy");
    assert!(doc.click(&vp, &FixedMeasure, x, y).is_some());
    assert!(view_text(&mut doc).contains("Copied"));
    let (x, y) = link_at(&mut doc, "VirusTotal");
    assert!(doc.click(&vp, &FixedMeasure, x, y).is_some());
    let asked = ASKED.lock().unwrap().iter().filter(|(_, h)| *h == want).cloned().collect::<Vec<_>>();
    assert_eq!(asked, vec![("copy", want.clone()), ("look up", want)]);
    assert!(doc.click(&vp, &FixedMeasure, 1, 1).is_none(), "a click off the links does nothing");
}

#[test]
fn a_checksum_file_next_to_the_program_is_compared() {
    let dir = TempDir::new("exe-sums");
    let good = pe_file(false, STRINGS, None, 0);
    let bad = pe_file(false, STRINGS, None, 1);
    std::fs::write(
        dir.join("SHA256SUMS"),
        format!("{}  dist/Good.EXE\n{}  bad.exe\n", hex(&sha256(&good)), hex(&sha256(&good))),
    )
    .unwrap();
    let t = view_text(&mut open(&dir, "good.exe", &good));
    assert!(t.contains("Checksum | Matches SHA256SUMS"), "{t}");
    let t = view_text(&mut open(&dir, "bad.exe", &bad));
    assert!(t.contains("Checksum | Doesn't match SHA256SUMS"), "{t}");
    // Its own .sha256 file, only the digits, comes before SHA256SUMS.
    std::fs::write(dir.join("bad.exe.sha256"), format!("{}\r\n", hex(&sha256(&bad)).to_uppercase())).unwrap();
    let t = view_text(&mut open(&dir, "bad.exe", &bad));
    assert!(t.contains("Checksum | Matches bad.exe.sha256"), "{t}");
}

#[test]
fn checksum_files_in_the_usual_forms() {
    let d = "ab".repeat(32);
    let want = hash::digest_in(&d, "x.exe", true);
    assert!(want.is_some());
    assert_eq!(hash::digest_in(&format!("{d} *setup.msi"), "SETUP.msi", false), want);
    assert_eq!(hash::digest_in(&format!("SHA256 (out/setup.msi) = {d}"), "setup.msi", false), want);
    assert_eq!(hash::digest_in(&format!("{d}  other.msi"), "setup.msi", true), None, "another file's digest");
    assert_eq!(hash::digest_in(&d, "setup.msi", false), None, "a bare digest only counts in the program's own file");
    assert_eq!(hash::digest_in(&format!("{}  setup.msi", "ab".repeat(20)), "setup.msi", false), None, "SHA-1 is not SHA-256");
}

#[test]
fn hashing_streams_and_stops_when_cancelled() {
    let data: Vec<u8> = (0..300_000u32).map(|i| (i * 7 % 251) as u8).collect();
    let mut s = Sha256::new();
    for chunk in data.chunks(1000).flat_map(|c| [&c[..13], &c[13..]]) {
        s.update(chunk);
    }
    assert_eq!(s.finish(), sha256(&data));
    let dir = TempDir::new("exe-cancel");
    let p = dir.join("big.exe");
    std::fs::write(&p, &data).unwrap();
    assert_eq!(hash::hash_file(&p, &AtomicBool::new(false)).unwrap(), Some(sha256(&data)));
    assert_eq!(hash::hash_file(&p, &AtomicBool::new(true)).unwrap(), None);
    assert!(hash::hash_file(&dir.join("missing.exe"), &AtomicBool::new(false)).is_err());
}

#[test]
fn the_card_says_how_far_the_hash_got() {
    let p = pe_file(false, STRINGS, None, 0);
    let pal = documents::theme::palette();
    let text = |h: Hash| {
        let prog = documents::program::Program::read(&p, Path::new("a.exe")).unwrap().with_trust(Trust::NotSigned).with_hash(h, true);
        let mut doc = documents::flow::FlowDocument::boxed("t", prog.cards(&pal), documents::flow::NoPictures, documents::Background::INLINE);
        view_text(&mut doc)
    };
    assert!(text(Hash::Waiting(Wait::Big)).contains("Not worked out yet: the file is over 512 MB"));
    assert!(text(Hash::Waiting(Wait::Network)).contains("Not worked out yet: the file is on a network drive"));
    assert!(text(Hash::Failed("the file is only in the cloud".into())).contains("Not worked out: the file is only in the cloud"));
    let differs = text(Hash::Done { hex: "0".repeat(64), check: Some(Check::Differs("SHA256SUMS".into())) });
    assert!(differs.contains("Doesn't match SHA256SUMS"), "{differs}");
}

#[test]
fn virustotal_gets_only_a_well_formed_hash() {
    use qlite::handover::virustotal_url;
    let d = "AB".repeat(32);
    assert_eq!(virustotal_url(&d).as_deref(), Some(format!("https://www.virustotal.com/gui/file/{}", "ab".repeat(32)).as_str()));
    assert_eq!(virustotal_url("ab"), None);
    assert_eq!(virustotal_url(&format!("{}?x=1", &d[..60])), None);
    assert_eq!(virustotal_url(&"zz".repeat(32)), None);
}

#[test]
fn the_hash_and_the_virustotal_link_are_off_unless_switched_on() {
    let dir = TempDir::new("exe-switches");
    let bytes = pe_file(false, STRINGS, None, 0);
    let mut doc = open_with(&dir, "off.exe", &bytes, OpenContext::default());
    let t = view_text(&mut doc);
    assert!(!t.contains("SHA-256") && !t.contains("Calculating") && !t.contains("VirusTotal"), "{t}");
    let mut doc = open_with(&dir, "hash-only.exe", &bytes, OpenContext { program_hash: true, ..OpenContext::default() });
    let t = view_text(&mut doc);
    assert!(t.contains("Copy") && !t.contains("VirusTotal"), "{t}");
}
