//! Certificate files (.cer, .crt, .pem, .p7b, .p7s, .pfx, .csr): a card per certificate, read
//! from the bytes. Nothing is imported, verified or fetched.

mod support;

use qlite::documents::{
    self,
    cert::{self, hash},
    locale::CivilTime,
    platform::{Platform, PORTABLE},
    Host,
    theme::Palette,
    FixedMeasure, OpenContext, Viewport,
};
use support::{
    der::{self, cert as make_cert, CertSpec, C, CN, O},
    TempDir,
};

const ROOT: &[(&str, &str)] = &[(C, "GB"), (O, "Harbour Trust"), (CN, "Harbour Root CA")];
const LEAF: &[(&str, &str)] = &[(O, "Example Ltd"), (CN, "www.example.test")];

fn root() -> Vec<u8> {
    make_cert(&CertSpec { subject: ROOT, issuer: ROOT, serial: &[0x01], from: "200101000000Z", until: "450101000000Z", ca: true, dns: &[], code_signing: false })
}

fn leaf(until: &str) -> Vec<u8> {
    make_cert(&CertSpec {
        subject: LEAF,
        issuer: ROOT,
        serial: &[0x00, 0x9A, 0x51],
        from: "250101120000Z",
        until,
        ca: false,
        dns: &["www.example.test", "example.test"],
        code_signing: false,
    })
}

const NOW: CivilTime = CivilTime { year: 2026, month: 12, day: 6, hour: 12, minute: 0 };

/// Windows' PKCS#12 import, faked: a store whose MAC salt reads BLANKPWD has an empty
/// password and holds the root certificate.
static FAKE: Platform = Platform {
    pfx_certificates: |pfx| {
        if pfx.windows(8).any(|w| w == b"COUNTED!") {
            COUNTED_IMPORTS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        pfx.windows(8).any(|w| w == b"BLANKPWD").then(|| vec![root()])
    },
    ..PORTABLE
};

/// Documents opened with the fakes above; jobs run there and then.
fn host() -> Host {
    Host { platform: &FAKE, ..Host::INLINE }
}

/// How often the fake import ran for a store whose salt contains COUNTED!.
static COUNTED_IMPORTS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn text(bytes: &[u8]) -> String {
    let cards = cert::parse_at(bytes, &Palette::default(), &NOW, &FAKE).unwrap();
    let mut doc = documents::flow::FlowDocument::boxed("certificate", cards.into_flowed(), documents::flow::NoPictures, documents::Host::INLINE);
    doc.view(&Viewport::new(1200, 100_000), &FixedMeasure).texts().join(" | ")
}

fn pem(label: &str, der_bytes: &[u8]) -> String {
    const B64: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::new();
    for chunk in der_bytes.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |a, (i, &b)| a | (b as u32) << (16 - 8 * i));
        for i in 0..4 {
            s.push(if i <= chunk.len() { B64[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    let lines: Vec<&str> = s.as_bytes().chunks(64).map(|c| std::str::from_utf8(c).unwrap()).collect();
    format!("-----BEGIN {label}-----\n{}\n-----END {label}-----\n", lines.join("\n"))
}

#[test]
fn a_der_certificate_shows_who_it_is_for_and_when_it_is_valid() {
    let c = leaf("271231235900Z");
    let t = text(&c);
    for want in [
        "Certificate",
        "www.example.test",
        "CN=www.example.test",
        "O=Example Ltd",
        "CN=Harbour Root CA",
        "2025-01-01 12:00 UTC",
        "2027-12-31 23:59 UTC",
        "RSA 2048-bit",
        "SHA-256 with RSA",
        "DNS: www.example.test",
        "DNS: example.test",
        "9A51",
        &der::hex(&hash::sha1(&c)),
        &der::hex(&hash::sha256(&c))[..40],
    ] {
        assert!(t.contains(want), "{want:?} missing from {t}");
    }
    assert!(!t.contains("expired"), "{t}");
}

#[test]
fn an_expired_certificate_says_so() {
    assert!(text(&leaf("260101000000Z")).contains("2026-01-01 00:00 UTC  (expired)"));
}

#[test]
fn a_pem_chain_shows_each_certificate_and_marks_the_root() {
    let file = format!("{}{}", pem("CERTIFICATE", &leaf("271231235900Z")), pem("CERTIFICATE", &root()));
    let t = text(file.as_bytes());
    for want in ["www.example.test", "Root certificate", "Harbour Root CA", "Itself (self-signed)", "Yes (certificate authority)", "Certificate signing, CRL signing"] {
        assert!(t.contains(want), "{want:?} missing from {t}");
    }
}

#[test]
fn a_private_key_in_a_pem_is_never_shown() {
    let key = pem("PRIVATE KEY", b"0123456789 this must never appear");
    let t = text(format!("{}{key}", pem("CERTIFICATE", &root())).as_bytes());
    assert!(t.contains("A private key (not shown)"), "{t}");
    assert!(!t.contains("MDEyMzQ1Njc4") && !t.contains("must never"), "{t}");
}

#[test]
fn a_p7b_bundle_and_a_p7s_signature() {
    let bundle = der::signed_data(&[leaf("271231235900Z"), root()], None);
    let t = text(&bundle);
    assert!(t.contains("Certificate \u{2022} 1 of 2") && t.contains("Root certificate \u{2022} 2 of 2"), "{t}");
    let sig = der::signed_data(&[leaf("271231235900Z"), root()], Some((ROOT, &[0x00, 0x9A, 0x51])));
    let t = text(&sig);
    assert!(t.contains("Signed by www.example.test"), "{t}");
}

fn pfx(salt: &[u8]) -> Vec<u8> {
    use der::{explicit, int, octets, oid, seq};
    let data = |inner: Vec<u8>| seq(&[oid("1.2.840.113549.1.7.1"), explicit(0, &octets(&inner))]);
    let cert_bag = seq(&[oid("1.2.840.113549.1.12.10.1.3"), explicit(0, &seq(&[oid("1.2.840.113549.1.9.22.1"), explicit(0, &octets(&root()))]))]);
    let key_bag = seq(&[oid("1.2.840.113549.1.12.10.1.2"), explicit(0, &seq(&[seq(&[oid("1.2.840.113549.1.5.13")]), octets(&[7; 32])]))]);
    let locked = seq(&[oid("1.2.840.113549.1.7.6"), explicit(0, &seq(&[int(&[0])]))]);
    let safe = seq(&[data(seq(&[cert_bag, key_bag])), locked]);
    let mac = seq(&[seq(&[seq(&[oid("2.16.840.1.101.3.4.2.1")]), octets(&[0; 32])]), octets(salt), int(&[0x08, 0x00])]);
    seq(&[int(&[3]), data(safe), mac])
}

#[test]
fn an_empty_password_pfx_is_opened_by_windows() {
    let t = text(&pfx(b"BLANKPWD"));
    assert!(t.contains("Key store with an empty password") && t.contains("Root certificate") && !t.contains("locked"), "{t}");
}

#[test]
fn a_password_protected_pfx_says_so_and_shows_what_it_can() {
    let t = text(&pfx(&[1; 8]));
    for want in ["Password-protected key store", "1 readable, more locked behind the password", "1 (never shown)", "SHA-256, 2048 rounds", "Harbour Root CA"] {
        assert!(t.contains(want), "{want:?} missing from {t}");
    }
}

#[test]
fn a_certificate_request() {
    use der::{int, name, seq};
    let spki = seq(&[seq(&[der::oid("1.2.840.10045.2.1"), der::oid("1.2.840.10045.3.1.7")]), der::tlv(0x03, &[0, 4, 1, 2])]);
    let csr = seq(&[seq(&[int(&[0]), name(LEAF), spki, der::explicit(0, &[])]), seq(&[der::oid("1.2.840.10045.4.3.2")]), der::tlv(0x03, &[0, 1])]);
    let t = text(pem("CERTIFICATE REQUEST", &csr).as_bytes());
    assert!(t.contains("Certificate request") && t.contains("www.example.test") && t.contains("ECDSA P-256"), "{t}");
}

#[test]
fn thumbprints_match_the_standard_test_vectors() {
    assert_eq!(der::hex(&hash::sha1(b"abc")), "A9993E364706816ABA3E25717850C26C9CD0D89D");
    assert_eq!(der::hex(&hash::sha256(b"abc")), "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD");
    let long = vec![b'a'; 1_000_000];
    assert_eq!(der::hex(&hash::sha256(&long)), "CDC76E5C9914FB9281A1C7E284D73E67F1809A48A497200E046D39CCC7112CD0");
}

#[test]
fn opening_a_file_uses_the_certificate_card_and_junk_gets_a_file_card() {
    let dir = TempDir::new("cert");
    let p = dir.join("site.crt");
    std::fs::write(&p, pem("CERTIFICATE", &root())).unwrap();
    let mut doc = documents::open(&p, &OpenContext { host: host(), ..OpenContext::default() });
    assert_eq!(doc.kind(), "certificate");
    let p = dir.join("junk.cer");
    std::fs::write(&p, b"\x30\x03\x02\x01").unwrap();
    let mut junk = documents::open(&p, &OpenContext { host: host(), ..OpenContext::default() });
    assert_eq!(junk.kind(), "file-card");
    let t = junk.view(&Viewport::new(800, 600), &FixedMeasure).texts().join(" ");
    assert!(t.contains("isn't a certificate file"), "{t}");
    let _ = doc.view(&Viewport::new(800, 600), &FixedMeasure);
}

#[test]
fn damaged_certificates_never_panic() {
    let good = der::signed_data(&[leaf("271231235900Z"), root()], Some((ROOT, &[0x00, 0x9A, 0x51])));
    for cut in 0..good.len() {
        let _ = cert::parse_at(&good[..cut], &Palette::default(), &NOW, &FAKE);
    }
    let mut flipped = good.clone();
    for i in (0..flipped.len()).step_by(3) {
        flipped[i] ^= 0x5A;
        let _ = cert::parse_at(&flipped, &Palette::default(), &NOW, &FAKE);
    }
}

#[test]
fn parsing_the_same_store_again_does_not_import_it_again() {
    // A theme change parses the file again: Windows' import (slow by design) runs once.
    let store = pfx(b"BLANKPWDCOUNTED!");
    let first = text(&store);
    let again = text(&store);
    assert_eq!(first, again);
    assert!(first.contains("Key store with an empty password"), "{first}");
    assert_eq!(COUNTED_IMPORTS.load(std::sync::atomic::Ordering::SeqCst), 1);
}
