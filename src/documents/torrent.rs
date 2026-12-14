//! Torrent files (.torrent): a card with the torrent's name, size, info hash and magnet link,
//! then its trackers, web seeds and files. BitTorrent v1, v2 and hybrid torrents are read.
//!
//! The bencoded file is read here, in place, without building a tree: a value is a slice of
//! the file, and lists and dictionaries are walked when they are read. The whole file is
//! checked once first (lengths in bounds, nesting no deeper than [`MAX_DEPTH`]), so the walks
//! after it can't run off the end or recurse without limit. Nothing is downloaded, and no
//! tracker is contacted.

use std::path::Path;

use super::{
    cards::{Cards, Source},
    cert::hash,
    file_card::{civil, date_text_civil, size_text},
    theme::{self, Palette},
    Document, Format, OpenContext,
};

pub const EXTENSIONS: &[&str] = &["torrent"];

pub const FORMAT: Format = Format { name: "torrent", extensions: EXTENSIONS, folders: false, open };

/// Largest file read. Real torrents are kilobytes to a few megabytes (the piece hashes of a
/// very large torrent); past this one is refused rather than mapped.
pub const MAX_FILE: u64 = 32 * 1024 * 1024;
/// Deepest nesting of lists and dictionaries. A v2 file tree nests a dictionary per folder
/// level, so this is also the deepest folder shown.
pub const MAX_DEPTH: usize = 64;
/// Files listed; the rest are counted.
pub const MAX_FILES: usize = 1000;
/// Trackers and web seeds listed, each.
pub const MAX_URLS: usize = 100;

const DAMAGED: &str = "This isn't a torrent file, or it is damaged";

fn open(path: &Path, ctx: &OpenContext) -> Result<Box<dyn Document>, String> {
    let len = crate::documents::file_access::metadata(path).map_err(|e| format!("This torrent file can't be read: {e}"))?.len();
    if len > MAX_FILE {
        return Err(format!("This torrent file is too large to preview ({})", size_text(len)));
    }
    let src = Source::open(path, "torrent file", ctx)?;
    let cards = parse(src.bytes(), &theme::palette())?;
    Ok(cards.plain_document("torrent", src, |s, pal, _| parse(s, pal), ctx.host))
}

/// One bencoded value, borrowed from the file.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Value<'a> {
    Int(i64),
    Bytes(&'a [u8]),
    /// The list's items, without the `l` and `e` around them.
    List(&'a [u8]),
    /// The dictionary's keys and values, without the `d` and `e` around them.
    Dict(&'a [u8]),
}

/// Where the string starting at `b[0]` (`<len>:<bytes>`) ends, and where its bytes start.
fn string_at(b: &[u8]) -> Option<(usize, usize)> {
    let colon = b.iter().take(20).position(|&c| c == b':')?;
    let digits = &b[..colon];
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let n: usize = std::str::from_utf8(digits).ok()?.parse().ok()?;
    let end = (colon + 1).checked_add(n)?;
    (end <= b.len()).then_some((colon + 1, end))
}

/// Where the integer starting at `b[0]` (`i<digits>e`) ends, and its value.
fn int_at(b: &[u8]) -> Option<(i64, usize)> {
    let e = b.iter().take(24).position(|&c| c == b'e')?;
    let n: i64 = std::str::from_utf8(b.get(1..e)?).ok()?.parse().ok()?;
    Some((n, e + 1))
}

/// The length of the value at the start of `b`, walked without recursion. `None` if it runs
/// past the end, is malformed, or nests deeper than [`MAX_DEPTH`].
pub fn value_len(b: &[u8]) -> Option<usize> {
    let mut i = 0;
    let mut depth = 0usize;
    loop {
        match *b.get(i)? {
            b'l' | b'd' => {
                depth += 1;
                if depth > MAX_DEPTH {
                    return None;
                }
                i += 1;
                continue;
            }
            b'e' if depth > 0 => {
                depth -= 1;
                i += 1;
            }
            b'i' => i += int_at(&b[i..])?.1,
            b'0'..=b'9' => i += string_at(&b[i..])?.1,
            _ => return None,
        }
        if depth == 0 {
            return Some(i);
        }
    }
}

/// The value at the start of `b` and its length.
fn value_at(b: &[u8]) -> Option<(Value<'_>, usize)> {
    let len = value_len(b)?;
    let v = match b[0] {
        b'i' => Value::Int(int_at(b)?.0),
        b'l' => Value::List(&b[1..len - 1]),
        b'd' => Value::Dict(&b[1..len - 1]),
        _ => {
            let (start, end) = string_at(b)?;
            Value::Bytes(&b[start..end])
        }
    };
    Some((v, len))
}

/// Parses a whole bencoded file: one value, which must be a dictionary.
pub fn decode(b: &[u8]) -> Option<Value<'_>> {
    let (v, _) = value_at(b)?;
    matches!(v, Value::Dict(_)).then_some(v)
}

impl<'a> Value<'a> {
    /// A list's items; nothing for anything else.
    pub fn items(self) -> impl Iterator<Item = Value<'a>> {
        let mut rest = match self {
            Value::List(b) => b,
            _ => &[],
        };
        std::iter::from_fn(move || {
            let (v, n) = value_at(rest)?;
            rest = &rest[n..];
            Some(v)
        })
    }

    /// A dictionary's keys and values; nothing for anything else.
    pub fn entries(self) -> impl Iterator<Item = (&'a [u8], Value<'a>)> {
        let mut rest = match self {
            Value::Dict(b) => b,
            _ => &[],
        };
        std::iter::from_fn(move || {
            let (start, end) = string_at(rest)?;
            let key = &rest[start..end];
            let (v, n) = value_at(&rest[end..])?;
            rest = &rest[end + n..];
            Some((key, v))
        })
    }

    /// A dictionary's value for `key`.
    pub fn get(self, key: &str) -> Option<Value<'a>> {
        self.entries().find(|(k, _)| *k == key.as_bytes()).map(|(_, v)| v)
    }

    pub fn int(self) -> Option<i64> {
        match self {
            Value::Int(n) => Some(n),
            _ => None,
        }
    }

    pub fn bytes(self) -> Option<&'a [u8]> {
        match self {
            Value::Bytes(b) => Some(b),
            _ => None,
        }
    }

    /// A string value as text (invalid UTF-8 replaced).
    pub fn text(self) -> Option<String> {
        self.bytes().map(|b| String::from_utf8_lossy(b).into_owned())
    }
}

/// A dictionary's text under `key`, preferring the `key.utf-8` spelling some clients add.
fn text_of(d: Value<'_>, key: &str) -> Option<String> {
    d.get(&format!("{key}.utf-8")).and_then(Value::text).or_else(|| d.get(key).and_then(Value::text)).filter(|s| !s.trim().is_empty())
}

/// What the parse found, before it is laid out.
#[derive(Default)]
struct Summary {
    files: Vec<(String, u64)>,
    count: u64,
    total: u64,
}

impl Summary {
    fn add(&mut self, path: String, len: u64) {
        self.count += 1;
        self.total = self.total.saturating_add(len);
        if self.files.len() < MAX_FILES {
            self.files.push((path, len));
        }
    }
}

fn length(d: Value<'_>) -> u64 {
    d.get("length").and_then(Value::int).map_or(0, |n| n.max(0) as u64)
}

/// v1 file list: `files` is a list of `{length, path: [parts], attr}`. BEP 47 padding files
/// (`attr` holding `p`) are left out.
fn v1_files(files: Value<'_>, root: &str, s: &mut Summary) {
    for f in files.items() {
        if f.get("attr").and_then(Value::bytes).is_some_and(|a| a.contains(&b'p')) {
            continue;
        }
        let parts = f.get("path.utf-8").filter(|p| p.items().next().is_some()).or_else(|| f.get("path"));
        let mut path = root.to_string();
        for part in parts.into_iter().flat_map(Value::items).filter_map(Value::text) {
            path.push('\\');
            path.push_str(&part);
        }
        s.add(path, length(f));
    }
}

/// v2 file tree: a dictionary per folder, a file being a dictionary whose only key is empty
/// and holds `{length, pieces root}`. Nesting is bounded by the check in [`decode`].
fn v2_files(tree: Value<'_>, path: &mut String, s: &mut Summary) {
    for (name, node) in tree.entries() {
        if name.is_empty() {
            s.add(path.clone(), length(node));
            continue;
        }
        let keep = path.len();
        path.push('\\');
        path.push_str(&String::from_utf8_lossy(name));
        v2_files(node, path, s);
        path.truncate(keep);
    }
}

/// "1,234,567".
fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// `s` with everything but unreserved characters percent-encoded, for a magnet link.
fn percent(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &c in s.as_bytes() {
        if c.is_ascii_alphanumeric() || b"-._~".contains(&c) {
            out.push(c as char);
        } else {
            out.push_str(&format!("%{c:02X}"));
        }
    }
    out
}

/// The raw bytes of the top-level `info` dictionary, `d...e` included: what the info hash is
/// taken over.
fn info_raw(file: &[u8]) -> Option<&[u8]> {
    let mut rest = file.get(1..)?;
    loop {
        let (start, end) = string_at(rest)?;
        let n = value_len(&rest[end..])?;
        if &rest[start..end] == b"info" {
            return Some(&rest[end..end + n]);
        }
        rest = &rest[end + n..];
    }
}

/// Builds the cards for a torrent file.
pub fn parse(src: &[u8], pal: &Palette) -> Result<Cards, String> {
    let root = decode(src).ok_or(DAMAGED)?;
    let info = root.get("info").filter(|i| matches!(i, Value::Dict(_))).ok_or(DAMAGED)?;
    let raw = info_raw(src).ok_or(DAMAGED)?;
    let name = text_of(info, "name").unwrap_or_else(|| "(no name)".to_string());
    let pieces = info.get("pieces").and_then(Value::bytes);
    let v2 = info.get("meta version").and_then(Value::int) == Some(2);
    if pieces.is_none() && !v2 {
        return Err(DAMAGED.to_string());
    }

    let mut s = Summary::default();
    match (info.get("files"), info.get("file tree")) {
        (Some(files @ Value::List(_)), _) => v1_files(files, &name, &mut s),
        (_, Some(tree @ Value::Dict(_))) if pieces.is_none() => v2_files(tree, &mut name.clone(), &mut s),
        _ => s.add(name.clone(), length(info)),
    }

    let mut c = Cards::new(pal);
    let private = info.get("private").and_then(Value::int) == Some(1);
    c.start(Some(if private { "Private torrent" } else { "Torrent" }), &name);
    c.row("Size", &format!("{} ({} bytes)", size_text(s.total), thousands(s.total)));
    if s.count != 1 {
        c.row("Files", &thousands(s.count));
    }
    if let Some(len) = info.get("piece length").and_then(Value::int).filter(|&n| n > 0) {
        // A v2 torrent hashes each file's pieces apart, so only v1 has one count to give.
        let text = match pieces {
            Some(p) => format!("{} of {}", thousands(p.len() as u64 / 20), size_text(len as u64)),
            None => format!("{} each", size_text(len as u64)),
        };
        c.row("Pieces", &text);
    }
    let v1_hash = pieces.map(|_| hex(&hash::sha1(raw)));
    let v2_hash = v2.then(|| hex(&hash::sha256(raw)));
    match (&v1_hash, &v2_hash) {
        (Some(h1), Some(h2)) => {
            c.row("Info hash v1", h1);
            c.row("Info hash v2", h2);
        }
        (Some(h), None) | (None, Some(h)) => c.row("Info hash", h),
        (None, None) => {}
    }
    if private {
        c.row("Private", "Yes: peers come only from its trackers");
    }
    // Seconds since 1970; some tools write milliseconds. Past year 9999 it's left out.
    let when = root.get("creation date").and_then(Value::int).map(|n| if n >= 100_000_000_000 { n / 1000 } else { n });
    if let Some(when) = when.filter(|&n| n > 0 && n < 253_402_300_800) {
        c.row("Created", &date_text_civil(civil(when)));
    }
    c.row("Created by", &text_of(root, "created by").unwrap_or_default());
    c.row("Comment", &text_of(root, "comment").unwrap_or_default());
    c.row("Source", &text_of(info, "source").unwrap_or_default());
    let mut magnet = String::from("magnet:?");
    if let Some(h) = &v1_hash {
        magnet.push_str(&format!("xt=urn:btih:{h}&"));
    }
    if let Some(h) = &v2_hash {
        magnet.push_str(&format!("xt=urn:btmh:1220{h}&"));
    }
    magnet.push_str(&format!("dn={}", percent(&name)));
    c.row("Magnet link", &magnet);

    trackers(&mut c, root);
    let seeds: Vec<String> = match root.get("url-list") {
        Some(Value::Bytes(b)) => vec![String::from_utf8_lossy(b).into_owned()],
        Some(list) => list.items().filter_map(Value::text).take(MAX_URLS + 1).collect(),
        None => Vec::new(),
    };
    let seeds: Vec<String> = seeds.into_iter().filter(|u| !u.trim().is_empty()).collect();
    if !seeds.is_empty() {
        c.start(None, "Web seeds");
        for u in seeds.iter().take(MAX_URLS) {
            c.row("", u);
        }
        if seeds.len() > MAX_URLS {
            c.row("", &format!("Only the first {MAX_URLS} are shown"));
        }
    }

    if s.count > 1 {
        c.start(None, "Files");
        for (path, len) in &s.files {
            if c.spent() {
                break;
            }
            c.row(&size_text(*len), path);
        }
        let shown = s.files.len() as u64;
        if s.count > shown {
            c.footer(&format!("and {} more files", thousands(s.count - shown)));
        }
    }
    Ok(c)
}

/// The tracker tiers (`announce-list`), or the one `announce` URL when there is no list.
fn trackers(c: &mut Cards, root: Value<'_>) {
    let mut tiers: Vec<Vec<String>> = Vec::new();
    let mut listed = 0;
    for tier in root.get("announce-list").into_iter().flat_map(Value::items) {
        let urls: Vec<String> = tier.items().filter_map(Value::text).filter(|u| !u.trim().is_empty()).take(MAX_URLS - listed).collect();
        listed += urls.len();
        if !urls.is_empty() {
            tiers.push(urls);
        }
        if listed >= MAX_URLS {
            break;
        }
    }
    if tiers.is_empty() {
        if let Some(u) = text_of(root, "announce") {
            tiers.push(vec![u]);
        }
    }
    if tiers.is_empty() {
        return;
    }
    c.start(None, if tiers.iter().map(Vec::len).sum::<usize>() == 1 { "Tracker" } else { "Trackers" });
    let several = tiers.len() > 1;
    for (t, urls) in tiers.iter().enumerate() {
        for (i, u) in urls.iter().enumerate() {
            let label = if several && i == 0 { format!("Tier {}", t + 1) } else { String::new() };
            c.row(&label, u);
        }
    }
    if listed >= MAX_URLS {
        c.row("", &format!("Only the first {MAX_URLS} are shown"));
    }
}
