//! Transfer encodings that emails, vCards and data URIs use: Base64 and quoted-printable.

/// The value of one hex digit.
pub fn hex(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

/// Quoted-printable text (RFC 2045) to bytes; `=` soft line breaks are dropped.
pub fn quoted_printable(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut i = 0;
    while i < data.len() {
        let c = data[i];
        if c == b'=' {
            // Soft line break.
            if data.get(i + 1) == Some(&b'\n') {
                i += 2;
                continue;
            }
            if data.get(i + 1) == Some(&b'\r') && data.get(i + 2) == Some(&b'\n') {
                i += 3;
                continue;
            }
            if let (Some(h), Some(l)) = (data.get(i + 1).and_then(|&c| hex(c)), data.get(i + 2).and_then(|&c| hex(c))) {
                out.push(h * 16 + l);
                i += 3;
                continue;
            }
        }
        out.push(c);
        i += 1;
    }
    out
}

/// A streaming base64 decoder that skips anything outside the alphabet (line breaks).
#[derive(Default)]
pub struct Base64 {
    acc: u32,
    bits: u32,
}

impl Base64 {
    pub fn feed(&mut self, data: &[u8], out: &mut Vec<u8>) {
        for &c in data {
            let v = match c {
                b'A'..=b'Z' => c - b'A',
                b'a'..=b'z' => c - b'a' + 26,
                b'0'..=b'9' => c - b'0' + 52,
                b'+' | b'-' => 62,
                b'/' | b'_' => 63,
                _ => continue,
            };
            self.acc = (self.acc << 6) | v as u32;
            self.bits += 6;
            if self.bits >= 8 {
                self.bits -= 8;
                out.push((self.acc >> self.bits) as u8);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoted_printable_soft_breaks() {
        assert_eq!(quoted_printable(b"a=3Db=\r\nc"), b"a=bc");
    }

    #[test]
    fn base64_skips_line_breaks() {
        let mut out = Vec::new();
        let mut b = Base64::default();
        b.feed(b"aGVs\r\nbG8=", &mut out);
        assert_eq!(out, b"hello");
    }
}
