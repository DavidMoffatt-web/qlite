//! A small JSON reader for formats stored as JSON (Jupyter notebooks). Strings are kept as
//! ranges into the source and unescaped only when asked for, so a notebook's base64 pictures
//! cost nothing until they are drawn. Nesting deeper than [`MAX_DEPTH`], or more than
//! [`MAX_VALUES`] values, is refused.

use std::ops::Range;

const MAX_DEPTH: usize = 64;
/// Most values in a document: each costs 32 bytes of tree, so this holds it near 32 MB
/// whatever the file. A notebook has thousands; a picture is one string.
pub const MAX_VALUES: usize = 1_000_000;

#[derive(Clone, Debug)]
pub enum Value {
    Null,
    Bool(bool),
    Number(f64),
    /// The raw bytes between the quotes, escapes still in place.
    Str(Range<usize>),
    Array(Vec<Value>),
    Object(Vec<(Range<usize>, Value)>),
}

impl Value {
    /// Member `key` of an object.
    pub fn get(&self, src: &[u8], key: &str) -> Option<&Value> {
        match self {
            Value::Object(members) => members.iter().find(|(k, _)| unescape(src, k.clone()) == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn items(&self) -> &[Value] {
        match self {
            Value::Array(a) => a,
            _ => &[],
        }
    }

    /// Object members, keys unescaped.
    pub fn members<'a>(&'a self, src: &'a [u8]) -> impl Iterator<Item = (String, &'a Value)> + 'a {
        let m: &[(Range<usize>, Value)] = match self {
            Value::Object(m) => m,
            _ => &[],
        };
        m.iter().map(move |(k, v)| (unescape(src, k.clone()), v))
    }

    /// A string, or (as notebooks store text) an array of strings joined.
    pub fn text(&self, src: &[u8]) -> Option<String> {
        match self {
            Value::Str(r) => Some(unescape(src, r.clone())),
            Value::Array(a) => Some(a.iter().filter_map(|v| v.text(src)).collect()),
            _ => None,
        }
    }

    pub fn number(&self) -> Option<f64> {
        match self {
            Value::Number(n) => Some(*n),
            _ => None,
        }
    }
}

/// Parses `src`. `None` if it isn't JSON (or nests too deeply, or has too many values).
pub fn parse(src: &[u8]) -> Option<Value> {
    let mut p = Parser { b: src, i: 0, left: MAX_VALUES };
    let v = p.value(0)?;
    p.ws();
    (p.i == src.len()).then_some(v)
}

struct Parser<'a> {
    b: &'a [u8],
    i: usize,
    /// Values still allowed.
    left: usize,
}

impl Parser<'_> {
    fn ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\t' | b'\n' | b'\r') {
            self.i += 1;
        }
        // A byte order mark at the very start.
        if self.i == 0 && self.b.starts_with(b"\xEF\xBB\xBF") {
            self.i = 3;
            self.ws();
        }
    }

    fn value(&mut self, depth: usize) -> Option<Value> {
        if depth > MAX_DEPTH || self.left == 0 {
            return None;
        }
        self.left -= 1;
        self.ws();
        match *self.b.get(self.i)? {
            b'{' => {
                self.i += 1;
                let mut members = Vec::new();
                self.ws();
                if self.b.get(self.i) == Some(&b'}') {
                    self.i += 1;
                    return Some(Value::Object(members));
                }
                loop {
                    self.ws();
                    let Value::Str(k) = self.string()? else { return None };
                    self.ws();
                    (self.b.get(self.i) == Some(&b':')).then_some(())?;
                    self.i += 1;
                    members.push((k, self.value(depth + 1)?));
                    self.ws();
                    match self.b.get(self.i)? {
                        b',' => self.i += 1,
                        b'}' => {
                            self.i += 1;
                            return Some(Value::Object(members));
                        }
                        _ => return None,
                    }
                }
            }
            b'[' => {
                self.i += 1;
                let mut items = Vec::new();
                self.ws();
                if self.b.get(self.i) == Some(&b']') {
                    self.i += 1;
                    return Some(Value::Array(items));
                }
                loop {
                    items.push(self.value(depth + 1)?);
                    self.ws();
                    match self.b.get(self.i)? {
                        b',' => self.i += 1,
                        b']' => {
                            self.i += 1;
                            return Some(Value::Array(items));
                        }
                        _ => return None,
                    }
                }
            }
            b'"' => self.string(),
            b't' => self.word(b"true", Value::Bool(true)),
            b'f' => self.word(b"false", Value::Bool(false)),
            b'n' => self.word(b"null", Value::Null),
            _ => {
                let s = self.i;
                while self.i < self.b.len() && matches!(self.b[self.i], b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E') {
                    self.i += 1;
                }
                std::str::from_utf8(&self.b[s..self.i]).ok()?.parse().ok().map(Value::Number)
            }
        }
    }

    fn word(&mut self, w: &[u8], v: Value) -> Option<Value> {
        self.b[self.i..].starts_with(w).then(|| {
            self.i += w.len();
            v
        })
    }

    fn string(&mut self) -> Option<Value> {
        (self.b.get(self.i) == Some(&b'"')).then_some(())?;
        let start = self.i + 1;
        let mut i = start;
        loop {
            let p = memchr::memchr2(b'"', b'\\', self.b.get(i..)?)? + i;
            if self.b[p] == b'\\' {
                i = p + 2;
            } else {
                self.i = p + 1;
                return Some(Value::Str(start..p));
            }
        }
    }
}

/// The string at `r` in `src`, escapes resolved.
pub fn unescape(src: &[u8], r: Range<usize>) -> String {
    let b = src.get(r).unwrap_or(&[]);
    if memchr::memchr(b'\\', b).is_none() {
        return String::from_utf8_lossy(b).into_owned();
    }
    let mut out = String::with_capacity(b.len());
    let mut run = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'\\' {
            run.push(b[i]);
            i += 1;
            continue;
        }
        let c = b.get(i + 1).copied().unwrap_or(b'\\');
        i += 2;
        let ch = match c {
            b'n' => '\n',
            b't' => '\t',
            b'r' => '\r',
            b'b' => '\u{8}',
            b'f' => '\u{c}',
            b'u' => {
                let hex = |at: usize| b.get(at..at + 4).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u32::from_str_radix(h, 16).ok());
                let Some(hi) = hex(i) else { continue };
                i += 4;
                if (0xD800..0xDC00).contains(&hi) && b.get(i) == Some(&b'\\') && b.get(i + 1) == Some(&b'u') {
                    if let Some(lo) = hex(i + 2).filter(|lo| (0xDC00..0xE000).contains(lo)) {
                        i += 6;
                        char::from_u32(0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00)).unwrap_or('\u{FFFD}')
                    } else {
                        '\u{FFFD}'
                    }
                } else {
                    char::from_u32(hi).unwrap_or('\u{FFFD}')
                }
            }
            other => other as char,
        };
        out.push_str(&String::from_utf8_lossy(&run));
        run.clear();
        out.push(ch);
    }
    out.push_str(&String::from_utf8_lossy(&run));
    out
}
