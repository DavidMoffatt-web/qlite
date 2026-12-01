//! The line format shared by iCalendar (.ics, RFC 5545) and vCard (.vcf, RFC 6350 and the
//! older 2.1): `NAME;PARAM=VALUE:value` lines, folded by starting the next line with a space.
//!
//! [`Props`] walks a file's bytes one property at a time without copying it. A property keeps
//! its value as a byte range into the file, so a contact's photo (often most of a .vcf) is
//! never decoded unless it is drawn.

use std::ops::Range;

use super::codec::{charset, transfer};

/// One property: its name (upper case, any `group.` prefix dropped), parameters (keys upper
/// case) and the byte range of its value, still folded, in the source.
#[derive(Clone, Debug)]
pub struct Prop {
    pub name: String,
    pub params: Vec<(String, String)>,
    pub raw: Range<usize>,
}

impl Prop {
    /// The first value of parameter `key` (upper case).
    pub fn param(&self, key: &str) -> Option<&str> {
        self.params.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    /// True if any TYPE parameter (vCard) lists `t`, ignoring case.
    pub fn has_type(&self, t: &str) -> bool {
        self.params
            .iter()
            .filter(|(k, _)| k == "TYPE")
            .flat_map(|(_, v)| v.split(','))
            .any(|v| v.trim().eq_ignore_ascii_case(t))
    }

    fn quoted_printable(&self) -> bool {
        self.param("ENCODING").is_some_and(|e| e.eq_ignore_ascii_case("QUOTED-PRINTABLE"))
    }

    /// The value as text: unfolded, quoted-printable decoded (vCard 2.1), not unescaped.
    pub fn value(&self, src: &[u8]) -> String {
        let raw = src.get(self.raw.clone()).unwrap_or_default();
        let bytes = unfold(raw);
        if self.quoted_printable() {
            let bytes = transfer::quoted_printable(&bytes);
            return match self.param("CHARSET") {
                Some(cs) => charset::decode(&bytes, cs),
                None => String::from_utf8_lossy(&bytes).into_owned(),
            };
        }
        String::from_utf8_lossy(&bytes).into_owned()
    }

    /// The value as text with `\n`, `\,`, `\;` and `\\` turned back into what they stand for.
    pub fn text(&self, src: &[u8]) -> String {
        unescape(&self.value(src))
    }

    /// A structured value (vCard N, ADR, ORG): its `;`-separated fields, each unescaped.
    pub fn fields(&self, src: &[u8]) -> Vec<String> {
        split_unescaped(&self.value(src), ';').into_iter().map(|f| unescape(&f)).collect()
    }
}

/// `\n` `\N` `\,` `\;` `\\` and `\:` turned back into their characters.
pub fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n' | 'N') => out.push('\n'),
            Some(c) => out.push(c),
            None => {}
        }
    }
    out
}

/// `s` split at each `sep` not escaped by a backslash; the pieces keep their escapes.
fn split_unescaped(s: &str, sep: char) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut esc = false;
    for c in s.chars() {
        if !esc && c == sep {
            out.push(String::new());
            continue;
        }
        esc = !esc && c == '\\';
        out.last_mut().expect("never empty").push(c);
    }
    out
}

/// The value with line folds removed: a line break followed by a space or tab is dropped with
/// that space. Quoted-printable soft breaks (`=` then a line break) are left for its decoder.
fn unfold(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        let c = raw[i];
        if c == b'\r' || c == b'\n' {
            let mut j = i + 1;
            if c == b'\r' && raw.get(j) == Some(&b'\n') {
                j += 1;
            }
            if matches!(raw.get(j), Some(b' ' | b'\t')) {
                i = j + 1;
                continue;
            }
            out.extend_from_slice(&raw[i..j]);
            i = j;
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

/// The source as UTF-8: a UTF-16 file (some Outlook exports) is converted; anything else is
/// used as is, with a UTF-8 byte order mark skipped by [`Props`].
pub fn utf8_source(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.starts_with(&[0xFF, 0xFE]) {
        return Some(charset::utf16le(&bytes[2..]).into_bytes());
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let units: Vec<u16> = bytes[2..].chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
        return Some(String::from_utf16_lossy(&units).into_bytes());
    }
    None
}

/// The properties of a file, in order.
pub struct Props<'a> {
    src: &'a [u8],
    pos: usize,
}

impl<'a> Props<'a> {
    pub fn new(src: &'a [u8]) -> Self {
        let pos = if src.starts_with(&[0xEF, 0xBB, 0xBF]) { 3 } else { 0 };
        Props { src, pos }
    }

    /// The end of the line starting at `i` (before its line break) and the start of the next.
    fn line(&self, i: usize) -> (usize, usize) {
        match memchr::memchr(b'\n', &self.src[i..]) {
            Some(n) => {
                let end = i + n;
                let trimmed = if end > i && self.src[end - 1] == b'\r' { end - 1 } else { end };
                (trimmed, end + 1)
            }
            None => (self.src.len(), self.src.len()),
        }
    }
}

impl Iterator for Props<'_> {
    type Item = Prop;

    fn next(&mut self) -> Option<Prop> {
        loop {
            if self.pos >= self.src.len() {
                return None;
            }
            let start = self.pos;
            let (mut end, mut next) = self.line(start);
            // The name and parameters end at the first ':' outside quotes, on the first line.
            let head = &self.src[start..end];
            let mut quoted = false;
            let colon = head.iter().position(|&c| {
                if c == b'"' {
                    quoted = !quoted;
                }
                c == b':' && !quoted
            });
            let Some(colon) = colon else {
                self.pos = next;
                continue; // a blank or broken line
            };
            let (name, params) = parse_head(&head[..colon]);
            let qp = params.iter().any(|(k, v)| k == "ENCODING" && v.eq_ignore_ascii_case("QUOTED-PRINTABLE"));
            // Folded lines, and quoted-printable lines ending in a soft break, continue it.
            loop {
                let more = match self.src.get(next) {
                    Some(b' ' | b'\t') => true,
                    Some(_) => qp && end > start && self.src[end - 1] == b'=',
                    None => false,
                };
                if !more {
                    break;
                }
                (end, next) = self.line(next);
            }
            self.pos = next;
            if name.is_empty() {
                continue;
            }
            return Some(Prop { name, params, raw: start + colon + 1..end });
        }
    }
}

fn parse_head(head: &[u8]) -> (String, Vec<(String, String)>) {
    let head = String::from_utf8_lossy(head);
    let mut parts = split_quoted(&head, ';').into_iter();
    let name = parts.next().unwrap_or_default();
    let name = name.rsplit('.').next().unwrap_or_default().trim().to_ascii_uppercase();
    let params = parts
        .map(|p| match p.split_once('=') {
            Some((k, v)) => (k.trim().to_ascii_uppercase(), v.trim().trim_matches('"').to_string()),
            // vCard 2.1: a bare parameter is a type ("TEL;CELL:").
            None => ("TYPE".to_string(), p.trim().to_string()),
        })
        .collect();
    (name, params)
}

fn split_quoted(s: &str, sep: char) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut quoted = false;
    for c in s.chars() {
        if c == '"' {
            quoted = !quoted;
        }
        if c == sep && !quoted {
            out.push(String::new());
        } else {
            out.last_mut().expect("never empty").push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn props(s: &str) -> Vec<(String, String)> {
        Props::new(s.as_bytes()).map(|p| (p.name.clone(), p.text(s.as_bytes()))).collect()
    }

    #[test]
    fn folded_lines_are_joined_and_escapes_undone() {
        let s = "BEGIN:VEVENT\r\nSUMMARY:Budget\r\n  review\\, Q3\r\nDESCRIPTION:a\\nb\\;c\r\nEND:VEVENT\r\n";
        assert_eq!(
            props(s),
            vec![
                ("BEGIN".into(), "VEVENT".into()),
                ("SUMMARY".into(), "Budget review, Q3".into()),
                ("DESCRIPTION".into(), "a\nb;c".into()),
                ("END".into(), "VEVENT".into()),
            ]
        );
    }

    #[test]
    fn params_groups_and_quoted_colons() {
        let s = "item1.EMAIL;type=INTERNET;type=WORK:a@b.c\nORGANIZER;CN=\"Smith: Jo\":mailto:jo@x.y\nTEL;CELL;VOICE:123\n";
        let ps: Vec<Prop> = Props::new(s.as_bytes()).collect();
        assert_eq!(ps[0].name, "EMAIL");
        assert!(ps[0].has_type("work"));
        assert_eq!(ps[1].param("CN"), Some("Smith: Jo"));
        assert_eq!(ps[1].text(s.as_bytes()), "mailto:jo@x.y");
        assert!(ps[2].has_type("CELL"));
    }

    #[test]
    fn vcard_21_quoted_printable_with_soft_breaks() {
        let s = "NOTE;ENCODING=QUOTED-PRINTABLE;CHARSET=UTF-8:caf=C3=A9 =\r\nau lait\r\nFN:Jo\r\n";
        assert_eq!(props(s), vec![("NOTE".into(), "café au lait".into()), ("FN".into(), "Jo".into())]);
    }

    #[test]
    fn structured_fields_split_on_unescaped_semicolons() {
        let s = "ADR;TYPE=work:;;1 Main St\\; Unit 2;Springfield;IL;62701;USA\n";
        let p = Props::new(s.as_bytes()).next().unwrap();
        assert_eq!(p.fields(s.as_bytes()), vec!["", "", "1 Main St; Unit 2", "Springfield", "IL", "62701", "USA"]);
    }
}
