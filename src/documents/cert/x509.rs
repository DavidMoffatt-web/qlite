//! X.509 certificates, and the PKCS#7 bundles that carry them (.p7b, .p7s and Authenticode
//! signatures in programs): who a certificate is for, who issued it, when it is valid, its key
//! and what it may be used for. Read only to show them: nothing here checks a signature or
//! decides that anything is trusted.

use super::{
    der::{self, children, read, Tlv},
    hash,
};
use crate::documents::{cards::Cards, platform::CivilTime};

/// Most certificates shown from one file.
pub const MAX_CERTS: usize = 200;

#[derive(Clone, Debug, Default)]
pub struct Cert {
    /// Attributes of the subject and issuer names, as (short label, value), in order.
    pub subject: Vec<(String, String)>,
    pub issuer: Vec<(String, String)>,
    pub serial: String,
    pub not_before: Option<CivilTime>,
    pub not_after: Option<CivilTime>,
    /// "RSA 2048-bit", "ECDSA P-256"...
    pub key: String,
    pub signature: String,
    pub alt_names: Vec<String>,
    pub key_usage: Vec<&'static str>,
    pub ext_key_usage: Vec<String>,
    /// From basic constraints: a CA certificate, and its path length limit.
    pub ca: bool,
    pub path_len: Option<u64>,
    pub sha1: String,
    pub sha256: String,
}

const UNTIL: &str = "Valid until";

/// A name attribute's short label.
fn attr_label(oid: &str) -> String {
    match oid {
        "2.5.4.3" => "CN",
        "2.5.4.10" => "O",
        "2.5.4.11" => "OU",
        "2.5.4.6" => "C",
        "2.5.4.7" => "L",
        "2.5.4.8" => "S",
        "2.5.4.9" => "STREET",
        "2.5.4.5" => "SERIALNUMBER",
        "2.5.4.4" => "SN",
        "2.5.4.42" => "G",
        "2.5.4.12" => "T",
        "2.5.4.17" => "PostalCode",
        "2.5.4.97" => "OrgID",
        "1.2.840.113549.1.9.1" => "E",
        "0.9.2342.19200300.100.1.25" => "DC",
        "0.9.2342.19200300.100.1.1" => "UID",
        "1.3.6.1.4.1.311.60.2.1.3" => "JurisdictionC",
        "2.5.4.15" => "BusinessCategory",
        o => return format!("OID.{o}"),
    }
    .to_string()
}

pub fn name(t: &Tlv) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for rdn in children(t.body).take(64) {
        for atv in children(rdn.body).take(16) {
            let (Some(oid), Some(v)) = (atv.at(0).and_then(|o| o.oid()), atv.at(1)) else { continue };
            out.push((attr_label(&oid), v.text().unwrap_or_else(|| der::hex_upper(v.body))));
        }
    }
    out
}

/// "CN=Example, O=Example Ltd, C=GB", most specific first as Windows shows it.
pub fn name_text(n: &[(String, String)]) -> String {
    n.iter().rev().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(", ")
}

/// What a name is called on a card: its common name, else its organisation, else all of it.
pub fn short_name(n: &[(String, String)]) -> String {
    let get = |k: &str| n.iter().rev().find(|a| a.0 == k).map(|a| a.1.clone());
    get("CN").or_else(|| get("O")).or_else(|| get("OU")).or_else(|| get("E")).unwrap_or_else(|| name_text(n))
}

fn sig_name(oid: &str) -> String {
    match oid {
        "1.2.840.113549.1.1.4" => "MD5 with RSA",
        "1.2.840.113549.1.1.5" => "SHA-1 with RSA",
        "1.2.840.113549.1.1.11" => "SHA-256 with RSA",
        "1.2.840.113549.1.1.12" => "SHA-384 with RSA",
        "1.2.840.113549.1.1.13" => "SHA-512 with RSA",
        "1.2.840.113549.1.1.10" => "RSA-PSS",
        "1.2.840.10045.4.1" => "ECDSA with SHA-1",
        "1.2.840.10045.4.3.2" => "ECDSA with SHA-256",
        "1.2.840.10045.4.3.3" => "ECDSA with SHA-384",
        "1.2.840.10045.4.3.4" => "ECDSA with SHA-512",
        "1.3.101.112" => "Ed25519",
        "1.3.101.113" => "Ed448",
        "1.2.840.10040.4.3" => "DSA with SHA-1",
        o => return o.to_string(),
    }
    .to_string()
}

/// A public key's kind and size, from its SubjectPublicKeyInfo.
pub fn key_text(spki: &Tlv) -> String {
    let alg = spki.at(0);
    let oid = alg.and_then(|a| a.at(0)).and_then(|o| o.oid()).unwrap_or_default();
    let bits = spki.at(1).filter(|b| b.tag == der::BIT_STRING).map(|b| b.body.get(1..).unwrap_or_default());
    match oid.as_str() {
        "1.2.840.113549.1.1.1" | "1.2.840.113549.1.1.10" => {
            let modulus = bits.and_then(|b| read(b)).and_then(|(seq, _)| seq.at(0));
            match modulus {
                Some(m) => {
                    let b = match m.body {
                        [0, rest @ ..] => rest,
                        b => b,
                    };
                    let n = b.len() * 8 - b.first().map_or(0, |x| x.leading_zeros() as usize);
                    format!("RSA {n}-bit")
                }
                None => "RSA".to_string(),
            }
        }
        "1.2.840.10045.2.1" => {
            let curve = alg.and_then(|a| a.at(1)).and_then(|c| c.oid()).unwrap_or_default();
            let c = match curve.as_str() {
                "1.2.840.10045.3.1.7" => "P-256",
                "1.3.132.0.34" => "P-384",
                "1.3.132.0.35" => "P-521",
                "1.3.132.0.10" => "secp256k1",
                o => o,
            };
            format!("ECDSA {c}")
        }
        "1.3.101.112" => "Ed25519".to_string(),
        "1.3.101.113" => "Ed448".to_string(),
        "1.3.101.110" => "X25519".to_string(),
        "1.2.840.10040.4.1" => "DSA".to_string(),
        o => o.to_string(),
    }
}

fn eku_name(oid: &str) -> String {
    match oid {
        "1.3.6.1.5.5.7.3.1" => "Server authentication",
        "1.3.6.1.5.5.7.3.2" => "Client authentication",
        "1.3.6.1.5.5.7.3.3" => "Code signing",
        "1.3.6.1.5.5.7.3.4" => "Secure email",
        "1.3.6.1.5.5.7.3.8" => "Time stamping",
        "1.3.6.1.5.5.7.3.9" => "OCSP signing",
        "1.3.6.1.4.1.311.10.3.4" => "Encrypting file system",
        "1.3.6.1.4.1.311.20.2.2" => "Smart card logon",
        "1.3.6.1.4.1.311.10.3.12" => "Document signing",
        "1.3.6.1.4.1.311.61.1.1" => "Kernel mode code signing",
        "2.5.29.37.0" => "Any purpose",
        o => return o.to_string(),
    }
    .to_string()
}

const KEY_USAGE: [&str; 9] =
    ["Digital signature", "Non-repudiation", "Key encipherment", "Data encipherment", "Key agreement", "Certificate signing", "CRL signing", "Encipher only", "Decipher only"];

fn alt_name(g: &Tlv) -> Option<String> {
    let s = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    Some(match g.tag {
        0x82 => format!("DNS: {}", s(g.body)),
        0x81 => format!("Email: {}", s(g.body)),
        0x86 => format!("URL: {}", s(g.body)),
        0x87 if g.body.len() == 4 => format!("IP: {}.{}.{}.{}", g.body[0], g.body[1], g.body[2], g.body[3]),
        0x87 if g.body.len() == 16 => {
            let parts: Vec<String> = g.body.chunks(2).map(|c| format!("{:x}", u16::from_be_bytes([c[0], c[1]]))).collect();
            format!("IP: {}", parts.join(":"))
        }
        0xA4 => format!("Directory: {}", name_text(&name(&g.inner()?))),
        0xA0 => {
            // otherName: a Microsoft UPN is the one commonly seen.
            let oid = g.at(0)?.oid()?;
            let v = g.at(1)?.inner()?.text()?;
            if oid == "1.3.6.1.4.1.311.20.2.3" {
                format!("UPN: {v}")
            } else {
                format!("{oid}: {v}")
            }
        }
        _ => return None,
    })
}

/// Reads one certificate. `None` if `t` isn't one.
pub fn parse(t: &Tlv) -> Option<Cert> {
    if t.tag != der::SEQUENCE {
        return None;
    }
    let tbs = t.at(0).filter(|x| x.tag == der::SEQUENCE)?;
    let mut f: Vec<Tlv> = children(tbs.body).collect();
    // The version is an optional [0] in front.
    if f.first().is_some_and(|x| x.tag == 0xA0) {
        f.remove(0);
    }
    let [serial, _sig, issuer, validity, subject, spki, ..] = f.as_slice() else { return None };
    if serial.tag != der::INTEGER || validity.tag != der::SEQUENCE {
        return None;
    }
    let mut c = Cert {
        subject: name(subject),
        issuer: name(issuer),
        serial: serial.hex(),
        not_before: validity.at(0).and_then(|v| v.time()),
        not_after: validity.at(1).and_then(|v| v.time()),
        key: key_text(spki),
        signature: t.at(1).and_then(|a| a.at(0)).and_then(|o| o.oid()).map(|o| sig_name(&o)).unwrap_or_default(),
        sha1: der::hex_upper(&hash::sha1(t.raw)),
        sha256: der::hex_upper(&hash::sha256(t.raw)),
        ..Cert::default()
    };
    let exts = f.iter().find(|x| x.tag == 0xA3).and_then(|x| x.inner());
    for ext in exts.iter().flat_map(|e| children(e.body)).take(64) {
        let Some(oid) = ext.at(0).and_then(|o| o.oid()) else { continue };
        let Some(value) = children(ext.body).find(|x| x.tag == der::OCTET_STRING).and_then(|v| v.inner()) else { continue };
        match oid.as_str() {
            "2.5.29.17" => c.alt_names = children(value.body).take(500).filter_map(|g| alt_name(&g)).collect(),
            "2.5.29.15" if value.tag == der::BIT_STRING => {
                let bits = value.body.get(1..).unwrap_or_default();
                c.key_usage = KEY_USAGE.iter().enumerate().filter(|(i, _)| bits.get(i / 8).is_some_and(|b| b & (0x80 >> (i % 8)) != 0)).map(|(_, n)| *n).collect();
            }
            "2.5.29.37" => c.ext_key_usage = children(value.body).take(32).filter_map(|o| o.oid()).map(|o| eku_name(&o)).collect(),
            "2.5.29.19" => {
                c.ca = value.at(0).is_some_and(|b| b.tag == der::BOOLEAN && b.body.first().is_some_and(|x| *x != 0));
                c.path_len = children(value.body).find(|x| x.tag == der::INTEGER).and_then(|i| i.uint());
            }
            _ => {}
        }
    }
    Some(c)
}

/// Seconds-free comparison key for a civil time.
fn key(t: &CivilTime) -> (i64, u32, u32, u32, u32) {
    (t.year, t.month, t.day, t.hour, t.minute)
}

fn date(t: &CivilTime) -> String {
    format!("{:04}-{:02}-{:02} {:02}:{:02} UTC", t.year, t.month, t.day, t.hour, t.minute)
}

impl Cert {
    pub fn self_signed(&self) -> bool {
        !self.subject.is_empty() && self.subject == self.issuer
    }

    /// The certificate's kind, for a card's kicker.
    pub fn kind(&self) -> &'static str {
        match (self.ca, self.self_signed()) {
            (_, true) if self.ca => "Root certificate",
            (_, true) => "Self-signed certificate",
            (true, false) => "Intermediate certificate",
            _ => "Certificate",
        }
    }

    /// The card's rows, `now` deciding whether it has expired.
    pub fn rows(&self, c: &mut Cards, now: &CivilTime) {
        c.row("Issued to", &name_text(&self.subject).replace(", ", "\n"));
        c.row("Issued by", &if self.self_signed() { "Itself (self-signed)".to_string() } else { name_text(&self.issuer).replace(", ", "\n") });
        if let Some(t) = &self.not_before {
            let note = if key(t) > key(now) { "  (not valid yet)" } else { "" };
            c.row("Valid from", &format!("{}{note}", date(t)));
        }
        if let Some(t) = &self.not_after {
            let note = if key(t) < key(now) { "  (expired)" } else { "" };
            c.row(UNTIL, &format!("{}{note}", date(t)));
        }
        c.row("Key", &self.key);
        c.row("Signed with", &self.signature);
        if self.ca {
            let limit = self.path_len.map(|n| format!(", path length {n}")).unwrap_or_default();
            c.row("Can issue", &format!("Yes (certificate authority{limit})"));
        }
        c.row("Key usage", &self.key_usage.join(", "));
        c.row("Purposes", &self.ext_key_usage.join(", "));
        let shown: Vec<&str> = self.alt_names.iter().take(100).map(String::as_str).collect();
        let more = self.alt_names.len().saturating_sub(shown.len());
        let mut alt = shown.join("\n");
        if more > 0 {
            alt.push_str(&format!("\nand {more} more"));
        }
        c.row("Other names", &alt);
        c.row("Serial number", &self.serial);
        c.row("SHA-1 thumbprint", &self.sha1);
        c.row("SHA-256 thumbprint", &self.sha256);
    }
}

/// The certificates in a PKCS#7 SignedData (or a ContentInfo wrapping one), and its first
/// signer's issuer and serial number to find the signer's own certificate by.
pub struct SignedData<'a> {
    pub certs: Vec<Tlv<'a>>,
    pub signer: Option<(Vec<(String, String)>, String)>,
}

pub const SIGNED_DATA: &str = "1.2.840.113549.1.7.2";

pub fn signed_data<'a>(t: &Tlv<'a>) -> Option<SignedData<'a>> {
    // ContentInfo { contentType, [0] content }
    let sd = if t.at(0).and_then(|o| o.oid()).as_deref() == Some(SIGNED_DATA) { t.tagged(0)?.inner()? } else { *t };
    let certs: Vec<Tlv> = sd.tagged(0).map(|c| children(c.body).take(MAX_CERTS).collect()).unwrap_or_default();
    let signer = children(sd.body).filter(|x| x.tag == der::SET).last().and_then(|infos| {
        let si = infos.at(0)?;
        let ias = si.at(1).filter(|x| x.tag == der::SEQUENCE)?;
        Some((name(&ias.at(0)?), ias.at(1)?.hex()))
    });
    Some(SignedData { certs, signer })
}

impl SignedData<'_> {
    /// The signer's certificate, parsed.
    pub fn signer_cert(&self) -> Option<Cert> {
        let (issuer, serial) = self.signer.as_ref()?;
        self.certs.iter().filter_map(parse).find(|c| &c.issuer == issuer && &c.serial == serial)
    }
}
