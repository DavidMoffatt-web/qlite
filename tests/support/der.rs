//! Builds DER for certificate tests: certificates, PKCS#7 SignedData and PKCS#12 stores, with
//! junk where signatures go (qlite reads these, it never verifies them).

pub fn tlv(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    let n = body.len();
    if n < 0x80 {
        out.push(n as u8);
    } else if n < 0x100 {
        out.extend_from_slice(&[0x81, n as u8]);
    } else {
        out.extend_from_slice(&[0x82, (n >> 8) as u8, n as u8]);
    }
    out.extend_from_slice(body);
    out
}

pub fn seq(parts: &[Vec<u8>]) -> Vec<u8> {
    tlv(0x30, &parts.concat())
}

pub fn set(parts: &[Vec<u8>]) -> Vec<u8> {
    tlv(0x31, &parts.concat())
}

pub fn oid(dotted: &str) -> Vec<u8> {
    let n: Vec<u64> = dotted.split('.').map(|x| x.parse().unwrap()).collect();
    let mut body = vec![(n[0] * 40 + n[1]) as u8];
    for &v in &n[2..] {
        let mut bytes = vec![(v & 0x7F) as u8];
        let mut v = v >> 7;
        while v > 0 {
            bytes.push((v & 0x7F) as u8 | 0x80);
            v >>= 7;
        }
        bytes.reverse();
        body.extend(bytes);
    }
    tlv(0x06, &body)
}

pub fn utf8(s: &str) -> Vec<u8> {
    tlv(0x0C, s.as_bytes())
}

pub fn int(v: &[u8]) -> Vec<u8> {
    tlv(0x02, v)
}

pub fn octets(b: &[u8]) -> Vec<u8> {
    tlv(0x04, b)
}

/// `[n]` constructed, wrapping `inner`.
pub fn explicit(n: u8, inner: &[u8]) -> Vec<u8> {
    tlv(0xA0 | n, inner)
}

/// A name from (OID, value) pairs, one RDN each.
pub fn name(attrs: &[(&str, &str)]) -> Vec<u8> {
    seq(&attrs.iter().map(|(o, v)| set(&[seq(&[oid(o), utf8(v)])])).collect::<Vec<_>>())
}

pub const CN: &str = "2.5.4.3";
pub const O: &str = "2.5.4.10";
pub const C: &str = "2.5.4.6";

pub struct CertSpec<'a> {
    pub subject: &'a [(&'a str, &'a str)],
    pub issuer: &'a [(&'a str, &'a str)],
    pub serial: &'a [u8],
    /// UTCTime strings, "YYMMDDHHMMSSZ".
    pub from: &'a str,
    pub until: &'a str,
    pub ca: bool,
    pub dns: &'a [&'a str],
    pub code_signing: bool,
}

/// An RSA-2048 certificate (the modulus is 256 bytes of 0xC5) signed "with SHA-256 with RSA".
pub fn cert(s: &CertSpec) -> Vec<u8> {
    let alg = seq(&[oid("1.2.840.113549.1.1.11"), vec![0x05, 0x00]]);
    let mut modulus = vec![0u8];
    modulus.extend(vec![0xC5; 256]);
    let rsa = seq(&[int(&modulus), int(&[1, 0, 1])]);
    let mut bits = vec![0u8];
    bits.extend(rsa);
    let spki = seq(&[seq(&[oid("1.2.840.113549.1.1.1"), vec![0x05, 0x00]]), tlv(0x03, &bits)]);
    let mut exts = Vec::new();
    if s.ca {
        exts.push(seq(&[oid("2.5.29.19"), tlv(0x01, &[0xFF]), octets(&seq(&[tlv(0x01, &[0xFF])]))]));
        exts.push(seq(&[oid("2.5.29.15"), octets(&tlv(0x03, &[1, 0x06]))]));
    }
    if !s.dns.is_empty() {
        let names: Vec<Vec<u8>> = s.dns.iter().map(|d| tlv(0x82, d.as_bytes())).collect();
        exts.push(seq(&[oid("2.5.29.17"), octets(&seq(&names))]));
    }
    if s.code_signing {
        exts.push(seq(&[oid("2.5.29.37"), octets(&seq(&[oid("1.3.6.1.5.5.7.3.3")]))]));
    }
    let mut tbs = vec![explicit(0, &int(&[2])), int(s.serial), alg.clone(), name(s.issuer), seq(&[tlv(0x17, s.from.as_bytes()), tlv(0x17, s.until.as_bytes())]), name(s.subject), spki];
    if !exts.is_empty() {
        tbs.push(explicit(3, &seq(&exts)));
    }
    seq(&[seq(&tbs), alg, tlv(0x03, &[0, 1, 2, 3])])
}

/// A PKCS#7 ContentInfo holding SignedData with `certs`, signed by the one issued by
/// `signer_issuer` with serial `signer_serial` (or no signer).
pub fn signed_data(certs: &[Vec<u8>], signer: Option<(&[(&str, &str)], &[u8])>) -> Vec<u8> {
    let sha256 = seq(&[oid("2.16.840.1.101.3.4.2.1")]);
    let infos: Vec<Vec<u8>> = signer
        .map(|(issuer, serial)| seq(&[int(&[1]), seq(&[name(issuer), int(serial)]), sha256.clone(), seq(&[oid("1.2.840.113549.1.1.1")]), octets(&[9; 8])]))
        .into_iter()
        .collect();
    let sd = seq(&[int(&[1]), set(&[sha256]), seq(&[oid("1.2.840.113549.1.7.1")]), explicit(0, &certs.concat()), set(&infos)]);
    seq(&[oid("1.2.840.113549.1.7.2"), explicit(0, &sd)])
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02X}")).collect()
}
