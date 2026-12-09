//! Certificate files: .cer, .crt, .der and .pem (one certificate or a chain), .p7b/.p7c
//! bundles, .p7s signatures, .pfx/.p12 key stores and .csr requests. Each certificate gets a
//! card: who it is for and who issued it, when it is valid, its key, what it may be used for,
//! its other names and its thumbprints.
//!
//! Everything is read here from the file's bytes. Nothing is imported into a Windows
//! certificate store, nothing is checked against the network, and private keys are never
//! shown: a key store that needs its password says so, and qlite never asks for it.

pub mod der;
pub mod hash;
pub mod x509;

use std::path::Path;

use self::{
    der::{children, read, Tlv},
    x509::{short_name, Cert},
};
use super::{
    cards::{Cards, Source},
    file_card::civil,
    locale::CivilTime,
    platform::Platform,
    theme::{self, Palette},
    Document, Format, OpenContext,
};

pub const EXTENSIONS: &[&str] = &["cer", "crt", "der", "pem", "p7b", "p7c", "p7s", "pfx", "p12", "csr"];

pub const FORMAT: Format = Format { name: "certificate", extensions: EXTENSIONS, folders: false, open };

fn open(path: &Path, ctx: &OpenContext) -> Result<Box<dyn Document>, String> {
    let src = Source::open(path, "certificate file", ctx)?;
    let cards = parse(src.bytes(), &theme::palette(), ctx.host.platform)?;
    Ok(cards.plain_document("certificate", src, parse, ctx.host))
}

const DAMAGED: &str = "This isn't a certificate file, or it is damaged";

const DATA: &str = "1.2.840.113549.1.7.1";
const ENCRYPTED_DATA: &str = "1.2.840.113549.1.7.6";
const CERT_BAG: &str = "1.2.840.113549.1.12.10.1.3";
const KEY_BAG: &str = "1.2.840.113549.1.12.10.1.1";
const SHROUDED_KEY_BAG: &str = "1.2.840.113549.1.12.10.1.2";

fn now() -> CivilTime {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    civil(secs)
}

/// Builds the cards for a certificate file.
pub fn parse(src: &[u8], pal: &Palette, platform: &Platform) -> Result<Cards, String> {
    parse_at(src, pal, &now(), platform)
}

/// [`parse`], with `now` deciding which certificates have expired.
pub fn parse_at(src: &[u8], pal: &Palette, now: &CivilTime, platform: &Platform) -> Result<Cards, String> {
    let mut c = Cards::new(pal);
    let mut shown = 0usize;
    if memchr::memmem::find(&src[..src.len().min(64 * 1024)], b"-----BEGIN ").is_some() {
        for (label, der_bytes) in der::pem_blocks(src) {
            if shown >= x509::MAX_CERTS {
                c.footer(&format!("Only the first {} certificates are shown", x509::MAX_CERTS));
                break;
            }
            match label.as_str() {
                "CERTIFICATE" | "X509 CERTIFICATE" | "TRUSTED CERTIFICATE" => shown += der_item(&mut c, &der_bytes, now, platform),
                "PKCS7" | "CMS" => shown += der_item(&mut c, &der_bytes, now, platform),
                "CERTIFICATE REQUEST" | "NEW CERTIFICATE REQUEST" => shown += der_item(&mut c, &der_bytes, now, platform),
                l if l.ends_with("PRIVATE KEY") => {
                    c.start(Some("Private key"), "A private key (not shown)");
                    c.row("Kind", l);
                    shown += 1;
                }
                "PUBLIC KEY" => {
                    if let Some((t, _)) = read(&der_bytes) {
                        c.start(Some("Public key"), &x509::key_text(&t));
                        shown += 1;
                    }
                }
                other => {
                    c.start(Some("Other PEM block"), other);
                    shown += 1;
                }
            }
        }
    } else {
        shown += der_item(&mut c, src, now, platform);
    }
    if shown == 0 {
        return Err(DAMAGED.to_string());
    }
    Ok(c)
}

/// Cards for one DER object: a certificate, a PKCS#7 bundle or signature, a PKCS#12 store or a
/// certificate request. Returns how many cards it added.
fn der_item(c: &mut Cards, b: &[u8], now: &CivilTime, platform: &Platform) -> usize {
    let Some((t, _)) = read(b) else { return 0 };
    if t.tag != der::SEQUENCE {
        return 0;
    }
    if let Some(cert) = x509::parse(&t) {
        cert_card(c, &cert, None, now);
        return 1;
    }
    if t.at(0).and_then(|o| o.oid()).as_deref() == Some(x509::SIGNED_DATA) {
        return signed(c, &t, now);
    }
    if t.at(0).and_then(|v| v.uint()) == Some(3) && t.at(1).and_then(|ci| ci.at(0)).and_then(|o| o.oid()).as_deref() == Some(DATA) {
        return pfx(c, &t, now, platform);
    }
    if let Some(n) = request(c, &t) {
        return n;
    }
    0
}

fn cert_card(c: &mut Cards, cert: &Cert, position: Option<(usize, usize)>, now: &CivilTime) {
    let kicker = match position {
        Some((i, n)) if n > 1 => format!("{} \u{2022} {} of {n}", cert.kind(), i + 1),
        _ => cert.kind().to_string(),
    };
    c.start(Some(&kicker), &short_name(&cert.subject));
    cert.rows(c, now);
}

/// A .p7b bundle or a .p7s signature: who signed (if anyone), then each certificate.
fn signed(c: &mut Cards, t: &Tlv, now: &CivilTime) -> usize {
    let Some(sd) = x509::signed_data(t) else { return 0 };
    let certs: Vec<Cert> = sd.certs.iter().filter_map(x509::parse).collect();
    let mut n = 0;
    if sd.signer.is_some() {
        let who = sd.signer_cert().map(|s| short_name(&s.subject)).unwrap_or_else(|| "an unknown signer".to_string());
        c.start(Some("Signature"), &format!("Signed by {who}"));
        c.row("Certificates", &certs.len().to_string());
        n += 1;
    }
    for (i, cert) in certs.iter().enumerate() {
        cert_card(c, cert, Some((i, certs.len())), now);
        n += 1;
    }
    if n == 0 {
        c.start(Some("Certificate bundle"), "No certificates inside");
        n = 1;
    }
    n
}

/// A PKCS#12 key store: what can be read without its password, and what can't.
fn pfx(c: &mut Cards, t: &Tlv, now: &CivilTime, platform: &Platform) -> usize {
    let auth = t.at(1).and_then(|ci| ci.tagged(0)).and_then(|w| w.inner()).filter(|o| o.tag == der::OCTET_STRING).and_then(|o| read(o.body)).map(|x| x.0);
    let Some(auth) = auth else {
        c.start(Some("Key store (PFX)"), "Its contents can't be read");
        return 1;
    };
    let (mut locked, mut keys, mut names) = (0usize, 0usize, Vec::new());
    let mut certs = Vec::new();
    for ci in children(auth.body).take(64) {
        match ci.at(0).and_then(|o| o.oid()).as_deref() {
            Some(ENCRYPTED_DATA) => locked += 1,
            Some(DATA) => {
                let Some(contents) = ci.tagged(0).and_then(|w| w.inner()).and_then(|o| read(o.body)).map(|x| x.0) else { continue };
                for bag in children(contents.body).take(x509::MAX_CERTS) {
                    let value = bag.tagged(0).and_then(|w| w.inner());
                    if let Some(friendly) = bag_name(&bag).filter(|n| !names.contains(n)) {
                        names.push(friendly);
                    }
                    match bag.at(0).and_then(|o| o.oid()).as_deref() {
                        Some(CERT_BAG) => {
                            let der_cert = value.and_then(|v| v.tagged(0)).and_then(|w| w.inner()).filter(|o| o.tag == der::OCTET_STRING);
                            if let Some(cert) = der_cert.and_then(|o| read(o.body)).and_then(|(x, _)| x509::parse(&x)) {
                                certs.push(cert);
                            }
                        }
                        Some(KEY_BAG | SHROUDED_KEY_BAG) => keys += 1,
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    // Many stores are "protected" by an empty password: Windows opens those, certificates only.
    let mut open_blank = false;
    if locked > 0 {
        if let Some(ders) = blank_password_certificates(t.raw, platform) {
            certs = ders.iter().filter_map(|d| read(d)).filter_map(|(x, _)| x509::parse(&x)).take(x509::MAX_CERTS).collect();
            (locked, open_blank) = (0, true);
        }
    }
    let title = match (locked > 0, open_blank) {
        (true, _) => "Password-protected key store",
        (false, true) => "Key store with an empty password",
        _ => "Key store",
    };
    c.start(Some("Personal information exchange (PFX)"), title);
    c.row("Certificates", &match (certs.len(), locked) {
        (0, 0) => "None".to_string(),
        (n, 0) => n.to_string(),
        (0, _) => "Locked: they need the password, which qlite never asks for".to_string(),
        (n, _) => format!("{n} readable, more locked behind the password"),
    });
    c.row("Private keys", &match keys {
        0 if locked > 0 => "Locked with the password (never shown)".to_string(),
        0 => "None".to_string(),
        n => format!("{n} (never shown)"),
    });
    c.row("Names", &names.join("\n"));
    if let Some(mac) = t.at(2) {
        let alg = mac.at(0).and_then(|d| d.at(0)).and_then(|a| a.at(0)).and_then(|o| o.oid()).unwrap_or_default();
        let alg = match alg.as_str() {
            "1.3.14.3.2.26" => "SHA-1",
            "2.16.840.1.101.3.4.2.1" => "SHA-256",
            "2.16.840.1.101.3.4.2.2" => "SHA-384",
            "2.16.840.1.101.3.4.2.3" => "SHA-512",
            o => o,
        };
        let rounds = mac.at(2).and_then(|i| i.uint()).unwrap_or(1);
        c.row("Integrity check", &format!("{alg}, {rounds} rounds"));
    }
    let n = certs.len();
    for (i, cert) in certs.iter().enumerate() {
        cert_card(c, cert, Some((i, n)), now);
    }
    1 + n
}

/// The certificates Windows opens from a store with an empty password, remembered for the
/// last few stores asked about: a theme change parses the file again on the UI thread, and
/// the import (password stretching included) needn't run twice for the same bytes.
fn blank_password_certificates(pfx: &[u8], platform: &Platform) -> Option<Vec<Vec<u8>>> {
    use std::hash::{Hash, Hasher};
    type Remembered = Vec<((u64, usize), Option<Vec<Vec<u8>>>)>;
    static LAST: std::sync::Mutex<Remembered> = std::sync::Mutex::new(Vec::new());
    const KEEP: usize = 4;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    pfx.hash(&mut h);
    let key = (h.finish(), pfx.len());
    if let Some((_, ders)) = LAST.lock().ok().and_then(|last| last.iter().find(|(k, _)| *k == key).cloned()) {
        return ders;
    }
    let ders = (platform.pfx_certificates)(pfx);
    if let Ok(mut last) = LAST.lock() {
        if last.len() == KEEP {
            last.remove(0);
        }
        last.push((key, ders.clone()));
    }
    ders
}

/// A safe bag's friendly name attribute.
fn bag_name(bag: &Tlv) -> Option<String> {
    let attrs = children(bag.body).find(|x| x.tag == der::SET)?;
    children(attrs.body).find(|a| a.at(0).and_then(|o| o.oid()).as_deref() == Some("1.2.840.113549.1.9.20"))?.at(1)?.at(0)?.text()
}

/// A PKCS#10 certificate request: who it asks a certificate for, and the key.
fn request(c: &mut Cards, t: &Tlv) -> Option<usize> {
    let info = t.at(0).filter(|x| x.tag == der::SEQUENCE)?;
    if info.at(0)?.uint()? != 0 {
        return None;
    }
    let subject = x509::name(&info.at(1).filter(|x| x.tag == der::SEQUENCE)?);
    let spki = info.at(2).filter(|x| x.tag == der::SEQUENCE)?;
    c.start(Some("Certificate request"), &short_name(&subject));
    c.row("For", &x509::name_text(&subject).replace(", ", "\n"));
    c.row("Key", &x509::key_text(&spki));
    Some(1)
}
