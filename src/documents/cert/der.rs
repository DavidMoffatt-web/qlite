//! A small DER reader: just enough ASN.1 for certificates, PKCS#7 and PKCS#12. The bytes are
//! untrusted: every read is bounds-checked, nesting is limited by the caller's structure, and
//! BER's indefinite lengths are refused rather than guessed at.

use crate::cut::Cut;
use crate::documents::locale::CivilTime;

pub const SEQUENCE: u8 = 0x30;
pub const SET: u8 = 0x31;
pub const INTEGER: u8 = 0x02;
pub const BIT_STRING: u8 = 0x03;
pub const OCTET_STRING: u8 = 0x04;
pub const OID: u8 = 0x06;
pub const BOOLEAN: u8 = 0x01;

/// One element: its tag byte, its contents and its whole encoding.
#[derive(Clone, Copy, Debug)]
pub struct Tlv<'a> {
    pub tag: u8,
    pub body: &'a [u8],
    pub raw: &'a [u8],
}

/// The first element of `b`, and what follows it.
pub fn read(b: &[u8]) -> Option<(Tlv<'_>, &[u8])> {
    let tag = *b.first()?;
    if tag & 0x1F == 0x1F {
        return None; // multi-byte tags: never used by these formats
    }
    let first = *b.get(1)?;
    let (len, head) = if first < 0x80 {
        (first as usize, 2)
    } else {
        let n = (first & 0x7F) as usize;
        if n == 0 || n > 4 {
            return None;
        }
        let mut len = 0usize;
        for &x in b.get(2..2 + n)? {
            len = (len << 8) | x as usize;
        }
        (len, 2 + n)
    };
    let end = head.checked_add(len)?;
    Some((Tlv { tag, body: b.get(head..end)?, raw: &b[..end] }, &b[end..]))
}

/// The elements inside a constructed one, in order (stopping at the first damaged one).
pub fn children(body: &[u8]) -> impl Iterator<Item = Tlv<'_>> {
    let mut rest = body;
    std::iter::from_fn(move || {
        let (t, r) = read(rest)?;
        rest = r;
        Some(t)
    })
}

impl<'a> Tlv<'a> {
    /// The `i`th element inside this one.
    pub fn at(&self, i: usize) -> Option<Tlv<'a>> {
        children(self.body).nth(i)
    }

    /// The element inside this one with context tag `[n]` (constructed or not).
    pub fn tagged(&self, n: u8) -> Option<Tlv<'a>> {
        children(self.body).find(|t| t.tag & 0xDF == 0x80 | n)
    }

    /// The single element an explicit tag wraps.
    pub fn inner(&self) -> Option<Tlv<'a>> {
        read(self.body).map(|t| t.0)
    }

    pub fn oid(&self) -> Option<String> {
        (self.tag == OID).then(|| oid_text(self.body))
    }

    /// A text string of any ASN.1 string type.
    pub fn text(&self) -> Option<String> {
        let b = self.body;
        Some(match self.tag {
            0x0C | 0x13 | 0x16 | 0x12 | 0x1A => String::from_utf8_lossy(b).into_owned(),
            0x14 => b.iter().map(|&c| c as char).collect(), // T61, as Latin-1 in practice
            0x1E => String::from_utf16_lossy(&b.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect::<Vec<_>>()),
            0x1C => b.chunks_exact(4).filter_map(|c| char::from_u32(u32::from_be_bytes([c[0], c[1], c[2], c[3]]))).collect(),
            _ => return None,
        })
    }

    /// A UTCTime or GeneralizedTime, to the minute (UTC).
    pub fn time(&self) -> Option<CivilTime> {
        let s = std::str::from_utf8(self.body).ok()?;
        let digits = |r: std::ops::Range<usize>| s.get(r)?.parse::<u32>().ok();
        let (year, rest) = match self.tag {
            0x17 => {
                let yy = digits(0..2)? as i64;
                (if yy >= 50 { 1900 + yy } else { 2000 + yy }, 2)
            }
            0x18 => (digits(0..4)? as i64, 4),
            _ => return None,
        };
        Some(CivilTime { year, month: digits(rest..rest + 2)?, day: digits(rest + 2..rest + 4)?, hour: digits(rest + 4..rest + 6)?, minute: digits(rest + 6..rest + 8)? })
    }

    /// An INTEGER's bytes as hex, without the sign byte DER adds before a high bit.
    pub fn hex(&self) -> String {
        let b = match self.body {
            [0, rest @ ..] if !rest.is_empty() => rest,
            b => b,
        };
        hex_upper(b)
    }

    /// A small non-negative INTEGER.
    pub fn uint(&self) -> Option<u64> {
        if self.tag != INTEGER || self.body.len() > 8 || self.body.first().is_some_and(|b| b & 0x80 != 0) {
            return None;
        }
        Some(self.body.iter().fold(0u64, |a, &b| (a << 8) | b as u64))
    }
}

pub fn hex_upper(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02X}")).collect()
}

fn oid_text(b: &[u8]) -> String {
    let mut out = String::new();
    let mut v: u64 = 0;
    let mut first = true;
    for &x in b {
        v = (v << 7) | (x & 0x7F) as u64;
        if x & 0x80 != 0 {
            if v > u64::MAX >> 8 {
                return String::new();
            }
            continue;
        }
        if first {
            let (a, b) = if v < 80 { (v / 40, v % 40) } else { (2, v - 80) };
            out.push_str(&format!("{a}.{b}"));
            first = false;
        } else {
            out.push_str(&format!(".{v}"));
        }
        v = 0;
    }
    out
}

/// The DER inside a PEM block of `label` ("CERTIFICATE"), for each such block in `text`.
pub fn pem_blocks(text: &[u8]) -> Vec<(String, Vec<u8>)> {
    let s = String::from_utf8_lossy(text);
    let mut out = Vec::new();
    let mut rest: &str = &s;
    while let Some(start) = rest.find("-----BEGIN ") {
        let after = rest.cut(start + 11..);
        let Some(label_end) = after.find("-----") else { break };
        let label = after.cut(..label_end).trim().to_string();
        let body = after.cut(label_end + 5..);
        let end_marker = format!("-----END {label}-----");
        let Some(end) = body.find(&end_marker) else { break };
        // Skip RFC 1421 headers ("Proc-Type: ...") before the base64.
        let b64: String = body.cut(..end).lines().filter(|l| !l.contains(':')).collect::<Vec<_>>().concat();
        out.push((label, base64(&b64)));
        rest = body.cut(end + end_marker.len()..);
        if out.len() >= 1000 {
            break;
        }
    }
    out
}

fn base64(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => continue,
        };
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    out
}
