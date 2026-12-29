//! Internet messages (.eml, RFC 5322 + MIME). The file is memory-mapped; parsing finds the
//! header fields, the body part and where each attachment's encoded bytes lie, and decodes an
//! attachment only when it is written out.

use crate::cut::Cut;
use std::{io, ops::Range, path::Path, rc::Rc};


use super::{Attachment, Body, Content, Copier, Message, MAX_DEPTH};

/// Most multipart/* entities inside one another that are walked; deeper ones are skipped.
const MAX_MULTIPART_NESTING: usize = 32;
/// Most parts read from one email, those inside its parts too. A few KB of nothing but
/// boundaries can hold tens of thousands.
const MAX_PARTS: usize = 2000;
use crate::documents::{
    codec::{
        charset,
        transfer::{hex, quoted_printable, Base64},
    },
    locale::CivilTime,
};

/// The bytes a message is parsed from: a mapped file or a buffer.
pub type Buf = Rc<dyn AsRef<[u8]>>;

fn slice(buf: &Buf) -> &[u8] {
    let b: &dyn AsRef<[u8]> = &**buf;
    b.as_ref()
}

pub fn read(path: &Path, depth: usize, ctx: &crate::documents::OpenContext) -> Result<Message, String> {
    let file = crate::documents::file_access::open(path).map_err(|e| e.to_string())?;
    if file.metadata().map_err(|e| e.to_string())?.len() == 0 {
        return Err("The email file is empty".to_string());
    }
    let map = crate::documents::map_file(file.file(), ctx).map_err(|e| e.to_string())?;
    Ok(parse(Rc::new(map), depth))
}

/// Parses a whole message held in `buf`.
pub fn parse(buf: Buf, depth: usize) -> Message {
    let len = slice(&buf).len();
    message_at(&buf, 0..len, depth)
}

fn message_at(buf: &Buf, range: Range<usize>, depth: usize) -> Message {
    let data = &slice(buf)[range.clone()];
    let ent = Entity::parse(data, range.start);
    let mut m = Message {
        subject: ent.header("subject").map(decode_words).unwrap_or_default(),
        from: ent.header("from").map(decode_words).unwrap_or_default(),
        to: ent.header("to").map(decode_words).unwrap_or_default(),
        cc: ent.header("cc").map(decode_words).unwrap_or_default(),
        date: ent.header("date").and_then(parse_date),
        ..Message::default()
    };
    let mut walk = Walk { buf, depth, nesting: 0, parts: 0, html: None, text: None, attachments: Vec::new() };
    walk.entity(&ent);
    m.body = match (walk.html, walk.text) {
        (Some(h), _) => Body::Html(h),
        (None, Some(t)) => Body::Text(t),
        _ => Body::None,
    };
    m.attachments = walk.attachments;
    m
}

/// One MIME entity: its header fields and where its body lies in the buffer.
struct Entity {
    headers: Vec<(String, String)>,
    /// Absolute range of the body in the buffer.
    body: Range<usize>,
}

impl Entity {
    /// `data` is the entity's bytes, starting at absolute offset `base`.
    fn parse(data: &[u8], base: usize) -> Entity {
        // The header ends at the first empty line.
        let mut i = 0;
        let mut headers: Vec<(String, String)> = Vec::new();
        let body_start;
        loop {
            if i >= data.len() {
                body_start = data.len();
                break;
            }
            let end = memchr::memchr(b'\n', &data[i..]).map_or(data.len(), |p| i + p);
            let line = &data[i..end];
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            let next = (end + 1).min(data.len());
            if line.is_empty() {
                body_start = next;
                break;
            }
            if line[0] == b' ' || line[0] == b'\t' {
                if let Some((_, v)) = headers.last_mut() {
                    v.push(' ');
                    v.push_str(charset::decode(line, "utf-8").trim());
                }
            } else if let Some(colon) = memchr::memchr(b':', line) {
                let name = String::from_utf8_lossy(&line[..colon]).trim().to_ascii_lowercase();
                let value = charset::decode(&line[colon + 1..], "utf-8").trim().to_string();
                headers.push((name, value));
            }
            i = next;
        }
        Entity { headers, body: base + body_start..base + data.len() }
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }

    /// Content type, lower case ("text/plain" when absent), and its parameters.
    fn content_type(&self) -> (String, Params) {
        match self.header("content-type") {
            Some(v) => {
                let (t, p) = split_params(v);
                let t = t.to_ascii_lowercase();
                (if t.contains('/') { t } else { "text/plain".to_string() }, p)
            }
            None => ("text/plain".to_string(), Params::default()),
        }
    }

    fn disposition(&self) -> (String, Params) {
        match self.header("content-disposition") {
            Some(v) => {
                let (t, p) = split_params(v);
                (t.to_ascii_lowercase(), p)
            }
            None => (String::new(), Params::default()),
        }
    }

    fn encoding(&self) -> Encoding {
        match self.header("content-transfer-encoding").map(|v| v.trim().to_ascii_lowercase()).as_deref() {
            Some("base64") => Encoding::Base64,
            Some("quoted-printable") => Encoding::QuotedPrintable,
            _ => Encoding::Identity,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Encoding {
    Identity,
    Base64,
    QuotedPrintable,
}

struct Walk<'a> {
    buf: &'a Buf,
    depth: usize,
    /// multipart/* entities open around the one being walked.
    nesting: usize,
    /// Parts read so far.
    parts: usize,
    html: Option<String>,
    text: Option<String>,
    attachments: Vec<Attachment>,
}

impl Walk<'_> {
    fn bytes(&self, r: &Range<usize>) -> &[u8] {
        &slice(self.buf)[r.clone()]
    }

    /// A `multipart/<sub>` entity: the parts the walk shows (see [`Walk::entity`]).
    fn multipart(&mut self, ent: &Entity, sub: &str, boundary: &[u8]) {
        let parts = split_multipart(self.bytes(&ent.body), ent.body.start, boundary);
        let room = MAX_PARTS.saturating_sub(self.parts);
        self.parts += parts.len().min(room);
        let parts: Vec<Entity> =
            parts.into_iter().take(room).map(|r| Entity::parse(&slice(self.buf)[r.clone()], r.start)).collect();
        if sub == "alternative" {
            // The richest version the walk understands: HTML over plain text; a related
            // part (HTML with its pictures) counts as HTML.
            let best = parts.iter().rposition(|p| {
                let t = p.content_type().0;
                t == "text/html" || t.starts_with("multipart/")
            });
            match best {
                Some(i) => self.entity(&parts[i]),
                None => parts.iter().for_each(|p| self.entity(p)),
            }
            return;
        }
        for p in &parts {
            self.entity(p);
        }
    }

    fn entity(&mut self, ent: &Entity) {
        let (ctype, params) = ent.content_type();
        let (disp, dparams) = ent.disposition();
        let filename = dparams.get("filename").or_else(|| params.get("name")).map(|n| decode_words(&n));
        let attached = disp == "attachment" || (filename.is_some() && !ctype.starts_with("text/"));

        if let Some(sub) = ctype.strip_prefix("multipart/") {
            let Some(boundary) = params.get("boundary") else { return };
            // Real mail nests a handful of levels; a file nested thousands deep would run the
            // stack out (and rescan the same bytes at every level).
            if self.nesting >= MAX_MULTIPART_NESTING {
                return;
            }
            self.nesting += 1;
            self.multipart(ent, sub, boundary.as_bytes());
            self.nesting -= 1;
            return;
        }

        if !attached && (ctype == "text/html" || ctype == "text/plain") {
            let slot = if ctype == "text/html" { &self.html } else { &self.text };
            if slot.is_none() {
                let raw = decode_body(self.bytes(&ent.body), ent.encoding());
                let cs = params.get("charset").unwrap_or_default();
                let text = charset::decode(&raw, &cs);
                if ctype == "text/html" {
                    self.html = Some(text);
                } else {
                    self.text = Some(text);
                }
                return;
            }
        }

        if ctype == "message/rfc822" && self.depth < MAX_DEPTH {
            let nested = message_at(self.buf, ent.body.clone(), self.depth + 1);
            let name = filename.unwrap_or_else(|| attached_name(&nested.subject));
            let size = ent.body.len() as u64;
            self.attachments.push(Attachment {
                name,
                content_id: None,
                hidden: false,
                size,
                content: Content::Message(Box::new(nested)),
            });
            return;
        }

        let name = filename.unwrap_or_else(|| default_name(&ctype, self.attachments.len() + 1));
        let content_id = ent.header("content-id").map(clean_cid).filter(|c| !c.is_empty());
        let encoding = ent.encoding();
        let size = match encoding {
            // Base64 lines are 76 characters plus CRLF for 57 bytes.
            Encoding::Base64 => ent.body.len() as u64 * 57 / 78,
            _ => ent.body.len() as u64,
        };
        let content = if matches!(super::nested_ext(&name).as_str(), "eml" | "msg") && self.depth < MAX_DEPTH {
            let bytes = decode_body(self.bytes(&ent.body), encoding);
            match super::nested_from_bytes(&name, bytes, self.depth + 1) {
                Some(m) => Content::Message(Box::new(m)),
                None => Content::Data(copier(self.buf.clone(), ent.body.clone(), encoding)),
            }
        } else {
            Content::Data(copier(self.buf.clone(), ent.body.clone(), encoding))
        };
        self.attachments.push(Attachment { name, content_id, hidden: false, size, content });
    }
}

fn copier(buf: Buf, range: Range<usize>, encoding: Encoding) -> Copier {
    Rc::new(move |w: &mut dyn io::Write| {
        let data = &slice(&buf)[range.clone()];
        match encoding {
            Encoding::Base64 => {
                // Decode in slices so a large attachment never sits in memory twice.
                let mut b = Base64::default();
                let mut out = Vec::with_capacity(48 * 1024);
                for chunk in data.chunks(64 * 1024) {
                    b.feed(chunk, &mut out);
                    w.write_all(&out)?;
                    out.clear();
                }
                Ok(())
            }
            Encoding::QuotedPrintable => w.write_all(&quoted_printable(data)),
            Encoding::Identity => w.write_all(data),
        }
    })
}

/// The name an attached email gets when its part has none: its subject.
pub(crate) fn attached_name(subject: &str) -> String {
    let clean: String = subject.chars().map(|c| if "\\/:*?\"<>|".contains(c) { '_' } else { c }).collect();
    let clean = clean.trim();
    if clean.is_empty() {
        "Attached email.eml".to_string()
    } else {
        format!("{clean}.eml")
    }
}

fn default_name(ctype: &str, n: usize) -> String {
    let ext = match ctype {
        "image/png" => "png",
        "image/jpeg" | "image/jpg" | "image/pjpeg" => "jpg",
        "image/gif" => "gif",
        "image/bmp" => "bmp",
        "image/tiff" => "tif",
        "image/webp" => "webp",
        "image/heic" | "image/heif" => "heic",
        "application/pdf" => "pdf",
        "text/plain" => "txt",
        "text/html" => "html",
        "text/calendar" => "ics",
        "text/csv" => "csv",
        _ => "bin",
    };
    format!("attachment {n}.{ext}")
}

pub(crate) fn clean_cid(v: &str) -> String {
    v.trim().trim_start_matches('<').trim_end_matches('>').trim().to_ascii_lowercase()
}

/// The parts of a multipart body (absolute ranges), between `--boundary` lines.
fn split_multipart(data: &[u8], base: usize, boundary: &[u8]) -> Vec<Range<usize>> {
    let mut delim = b"--".to_vec();
    delim.extend_from_slice(boundary);
    let mut starts = Vec::new(); // (line start, content start, is_close)
    let mut pos = 0;
    let finder = memchr::memmem::Finder::new(&delim);
    while let Some(p) = finder.find(&data[pos..]) {
        let at = pos + p;
        let line_start = at == 0 || data[at - 1] == b'\n';
        let after = at + delim.len();
        // The boundary must end there: "--b1" is no delimiter line for boundary "b1" when the
        // line reads "--b10".
        let rest = &data[after..];
        let ends = rest.starts_with(b"--") || rest.iter().find(|&&b| b != b' ' && b != b'\t').map_or(true, |&b| b == b'\r' || b == b'\n');
        if line_start && ends {
            let close = data[after..].starts_with(b"--");
            let eol = memchr::memchr(b'\n', &data[after..]).map_or(data.len(), |e| after + e + 1);
            starts.push((at, eol, close));
            if close {
                break;
            }
            pos = eol;
        } else {
            pos = after;
        }
    }
    let mut parts = Vec::new();
    for w in starts.windows(2) {
        let (_, content, close) = w[0];
        if close {
            break;
        }
        let mut end = w[1].0;
        // The line break before the delimiter belongs to it.
        if end > content && data[end - 1] == b'\n' {
            end -= 1;
            if end > content && data[end - 1] == b'\r' {
                end -= 1;
            }
        }
        parts.push(base + content..base + end.max(content));
    }
    // A last part without a closing delimiter runs to the end.
    if let Some(&(_, content, false)) = starts.last() {
        parts.push(base + content..base + data.len());
    }
    parts
}

// ---------------------------------------------------------------------------------------------
// Parameters and encoded words.

#[derive(Default, Debug)]
pub(crate) struct Params(Vec<(String, String)>);

impl Params {
    /// A parameter's value, RFC 2231 continuations and charsets resolved.
    pub fn get(&self, name: &str) -> Option<String> {
        if let Some((_, v)) = self.0.iter().find(|(n, _)| n == name) {
            return Some(v.clone());
        }
        // name*=charset'lang'value, or name*0*=..., name*1*=...
        let mut parts: Vec<(usize, bool, &str)> = Vec::new();
        for (n, v) in &self.0 {
            let Some(rest) = n.strip_prefix(name).and_then(|r| r.strip_prefix('*')) else { continue };
            if rest.is_empty() {
                parts.push((0, true, v));
            } else {
                let (num, enc) = match rest.strip_suffix('*') {
                    Some(num) => (num, true),
                    None => (rest, false),
                };
                if let Ok(i) = num.parse() {
                    parts.push((i, enc, v));
                }
            }
        }
        if parts.is_empty() {
            return None;
        }
        parts.sort_by_key(|p| p.0);
        let mut cs = String::new();
        let mut bytes = Vec::new();
        for (i, (_, enc, v)) in parts.iter().enumerate() {
            let mut v: &str = v;
            if i == 0 && *enc {
                let mut it = v.splitn(3, '\'');
                if let (Some(c), Some(_), Some(rest)) = (it.next(), it.next(), it.next()) {
                    cs = c.to_string();
                    v = rest;
                }
            }
            if *enc {
                bytes.extend(percent_decode(v));
            } else {
                bytes.extend_from_slice(v.as_bytes());
            }
        }
        Some(charset::decode(&bytes, if cs.is_empty() { "utf-8" } else { &cs }))
    }
}

fn percent_decode(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push(h * 16 + l);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

/// "text/plain; charset=utf-8; name=\"a b.txt\"" into the value and its parameters.
pub(crate) fn split_params(v: &str) -> (String, Params) {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut escape = false;
    for c in v.chars() {
        if escape {
            cur.push(c);
            escape = false;
            continue;
        }
        match c {
            '\\' if quoted => escape = true,
            '"' => {
                quoted = !quoted;
                cur.push(c);
            }
            ';' if !quoted => parts.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    parts.push(cur);
    let mut it = parts.into_iter();
    let value = it.next().unwrap_or_default().trim().trim_matches('"').to_string();
    let params = it
        .filter_map(|p| {
            let (k, v) = p.split_once('=')?;
            let v = v.trim();
            let v = v.strip_prefix('"').and_then(|v| v.strip_suffix('"')).unwrap_or(v);
            Some((k.trim().to_ascii_lowercase(), v.to_string()))
        })
        .collect();
    (value, Params(params))
}

/// RFC 2047 encoded words ("=?utf-8?B?...?=") decoded; whitespace between two encoded words dropped.
pub fn decode_words(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    let mut last_encoded = false;
    while let Some(start) = rest.find("=?") {
        let (before, after) = rest.split_at(start);
        let word = after.cut(2..).splitn(3, '?').collect::<Vec<_>>();
        let decoded = if word.len() == 3 {
            let (cs, enc, tail) = (word[0], word[1], word[2]);
            tail.find("?=").map(|end| {
                let text = tail.cut(..end);
                let bytes = match enc.to_ascii_lowercase().as_str() {
                    "b" => {
                        let mut b = Base64::default();
                        let mut v = Vec::new();
                        b.feed(text.as_bytes(), &mut v);
                        v
                    }
                    _ => quoted_printable(text.replace('_', " ").as_bytes()),
                };
                let consumed = 2 + cs.len() + 1 + enc.len() + 1 + end + 2;
                // RFC 2231: "utf-8*en" is the charset plus a language.
                let cs = cs.split('*').next().unwrap_or(cs);
                (charset::decode(&bytes, cs), consumed)
            })
        } else {
            None
        };
        match decoded {
            Some((text, consumed)) => {
                if !(last_encoded && before.trim().is_empty()) {
                    out.push_str(before);
                }
                out.push_str(&text);
                rest = after.cut(consumed.min(after.len())..);
                last_encoded = true;
            }
            None => {
                out.push_str(before);
                out.push_str("=?");
                rest = after.cut(2..);
                last_encoded = false;
            }
        }
    }
    out.push_str(rest);
    out
}

// ---------------------------------------------------------------------------------------------
// Transfer encodings.

fn decode_body(data: &[u8], e: Encoding) -> Vec<u8> {
    match e {
        Encoding::Base64 => {
            let mut b = Base64::default();
            let mut v = Vec::with_capacity(data.len() * 3 / 4);
            b.feed(data, &mut v);
            v
        }
        Encoding::QuotedPrintable => quoted_printable(data),
        Encoding::Identity => data.to_vec(),
    }
}

// ---------------------------------------------------------------------------------------------
// Dates.

/// "Tue, 4 Mar 2025 09:15:00 +0100" (RFC 5322, obsolete zones too) as UTC.
pub fn parse_date(s: &str) -> Option<CivilTime> {
    let s = match s.find(',') {
        Some(i) => s.cut(i + 1..),
        None => s,
    };
    // Drop comments like "(CET)".
    let s: String = {
        let mut depth = 0;
        s.chars()
            .filter(|&c| {
                match c {
                    '(' => depth += 1,
                    ')' => {
                        depth -= 1;
                        return false;
                    }
                    _ => {}
                }
                depth == 0
            })
            .collect()
    };
    let mut it = s.split_whitespace();
    let within = |s: &str, most: i64| s.parse::<i64>().ok().filter(|n| (0..=most).contains(n));
    let day = within(it.next()?, 31)?;
    let mon = it.next()?.to_ascii_lowercase();
    const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
    let month = MONTHS.iter().position(|m| mon.starts_with(m))? as i64 + 1;
    let mut year = within(it.next()?, 9999)?;
    if year < 50 {
        year += 2000;
    } else if year < 1000 {
        year += 1900;
    }
    let time = it.next()?;
    let mut t = time.split(':').map(|p| within(p, 60));
    let hour = t.next()??;
    let minute = t.next()??;
    let second = t.next().flatten().unwrap_or(0);
    let zone = it.next().unwrap_or("+0000");
    let offset_min = match zone.as_bytes().first() {
        Some(b'+') | Some(b'-') if zone.len() >= 5 => {
            let sign = if zone.starts_with('-') { -1 } else { 1 };
            let h: i64 = zone.get(1..3)?.parse().ok()?;
            let m: i64 = zone.get(3..5)?.parse().ok()?;
            sign * (h * 60 + m)
        }
        _ => match zone.to_ascii_uppercase().as_str() {
            "EDT" => -4 * 60,
            "EST" | "CDT" => -5 * 60,
            "CST" | "MDT" => -6 * 60,
            "MST" | "PDT" => -7 * 60,
            "PST" => -8 * 60,
            _ => 0,
        },
    };
    let secs = days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second - offset_min * 60;
    Some(crate::documents::file_card::civil(secs))
}

/// Days since 1970-01-01 (Howard Hinnant's algorithm).
pub(crate) fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoded_words() {
        assert_eq!(decode_words("=?utf-8?B?SGVsbG8=?= =?utf-8?Q?_w=C3=B6rld?="), "Hello wörld");
        assert_eq!(decode_words("Re: =?iso-8859-1?q?caf=E9?= time"), "Re: café time");
        assert_eq!(decode_words("plain =? text"), "plain =? text");
        // RFC 2231 puts a language after the charset.
        assert_eq!(decode_words("=?utf-8*en?Q?Hello?= world"), "Hello world");
        assert_eq!(decode_words("=?utf-8*en-gb?Q?caf=C3=A9?=\u{e9}\u{e9}"), "caf\u{e9}\u{e9}\u{e9}");
    }

    #[test]
    fn rfc2231_parameters() {
        let (v, p) = split_params("attachment; filename*=utf-8''%E2%82%AC%20rates.pdf");
        assert_eq!(v, "attachment");
        assert_eq!(p.get("filename").as_deref(), Some("€ rates.pdf"));
        let (_, p) = split_params("attachment; filename*0=\"long \"; filename*1=\"name.txt\"");
        assert_eq!(p.get("filename").as_deref(), Some("long name.txt"));
    }

    #[test]
    fn dates_go_to_utc() {
        let d = parse_date("Tue, 4 Mar 2025 09:15:00 +0100").unwrap();
        assert_eq!((d.year, d.month, d.day, d.hour, d.minute), (2025, 3, 4, 8, 15));
        let d = parse_date("1 Jan 2024 00:30 -0230 (NST)").unwrap();
        assert_eq!((d.year, d.month, d.day, d.hour, d.minute), (2024, 1, 1, 3, 0));
    }

    #[test]
    fn a_time_zone_that_is_not_plain_digits_is_no_date_rather_than_a_crash() {
        // Two-byte letters where the digits belong: cutting the zone by bytes would split one.
        assert!(parse_date("Mon, 30 Nov 2026 10:00:00 +0\u{e9}00").is_none());
        assert!(parse_date("Mon, 30 Nov 2026 10:00:00 -\u{e9}\u{e9}\u{e9}").is_none());
    }

}
