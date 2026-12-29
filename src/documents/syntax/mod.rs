//! Syntax colouring and pretty-printing for JSON and XML shown in the text view.
//!
//! Colouring works a line at a time on the lines being drawn, so it costs the same for a
//! 2 KB file and a 2 GB one. XML can carry state from line to line (a comment or a tag
//! spanning lines): the text view finds the state at its first visible line by lexing a short
//! stretch before it ([`LOOKBEHIND`]).
//!
//! Pretty-printing rewrites a minified file (one huge line) with a line per value or tag. It
//! needs the whole file, so it is done only for files up to [`PRETTY_MAX`].

use crate::cut::Cut;
use std::ops::Range;

use super::Color;

pub mod code;

/// Files larger than this are never reformatted (they are still coloured).
pub const PRETTY_MAX: usize = 8 << 20;
/// A reformatted file may grow to at most this; past it the original is shown.
pub const PRETTY_OUT_MAX: usize = 16 << 20;
/// Bytes lexed before the first visible line to find the XML state there.
pub const LOOKBEHIND: usize = 16 * 1024;

/// What a file is coloured as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Syntax {
    Plain,
    Json,
    /// JSON Lines: coloured like JSON, never reformatted.
    JsonLines,
    Xml,
    /// Source code or a config file: an index into [`code::LANGS`].
    Code(u8),
}

pub const JSON_EXTENSIONS: &[&str] = &["json", "jsonc", "geojson", "webmanifest"];
/// HTML is coloured as markup (tags, attributes, comments); it is never reformatted.
pub const HTML_EXTENSIONS: &[&str] = &["html", "htm", "xhtml", "vue", "svelte"];
pub const XML_EXTENSIONS: &[&str] =
    &["xml", "xsd", "xsl", "xslt", "svg", "xaml", "csproj", "vbproj", "fsproj", "vcxproj", "props", "targets", "resx", "config", "plist", "nuspec", "manifest"];

impl Syntax {
    pub fn for_extension(ext: &str) -> Syntax {
        if ext == "jsonl" || ext == "ndjson" {
            Syntax::JsonLines
        } else if JSON_EXTENSIONS.contains(&ext) {
            Syntax::Json
        } else if XML_EXTENSIONS.contains(&ext) || HTML_EXTENSIONS.contains(&ext) {
            Syntax::Xml
        } else {
            code::for_extension(ext).map_or(Syntax::Plain, Syntax::Code)
        }
    }

    /// True if a line's colours can depend on the lines before it (an XML comment, a C block
    /// comment, a Python triple-quoted string), so drawing from the middle of a file first
    /// lexes a stretch before it.
    pub fn carries_state(self) -> bool {
        match self {
            Syntax::Xml => true,
            Syntax::Code(i) => code::carries_state(&code::LANGS[i as usize]),
            _ => false,
        }
    }
}

// Colours on the white text background.
pub const KEY: Color = Color::hex(0x0451A5);
pub const STRING: Color = Color::hex(0xA31515);
pub const NUMBER: Color = Color::hex(0x098658);
pub const LITERAL: Color = Color::hex(0x0000FF);
pub const TAG: Color = Color::hex(0x800000);
pub const ATTR: Color = Color::hex(0xE50000);
pub const VALUE: Color = Color::hex(0x0000FF);
pub const COMMENT: Color = Color::hex(0x008000);
pub const MARKUP: Color = Color::hex(0x808080);
pub const ENTITY: Color = Color::hex(0xB000B0);

/// The same colours on the dark text background (VS Code's Dark+). None of them is a light
/// colour the theme's ink table would change again.
pub fn dark(syntax: Syntax, c: Color) -> Color {
    let dark = match c {
        KEY | ATTR => 0x9CDCFE,
        STRING => 0xCE9178,
        NUMBER => 0xB5CEA8,
        // Blue is a JSON literal (true, null) or an XML attribute value (a string in Dark+).
        LITERAL if syntax == Syntax::Xml => 0xCE9178,
        code::ADDED => 0x6A9955,
        code::REMOVED => 0xF14C4C,
        LITERAL | TAG => 0x569CD6,
        COMMENT => 0x6A9955,
        MARKUP => 0x808080,
        ENTITY => 0xC586C0,
        other => return other,
    };
    Color::hex(dark)
}

/// Where an XML lexer is at the end of a line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State {
    #[default]
    Text,
    /// Inside a start or end tag, after its name.
    Tag,
    /// Inside a quoted attribute value.
    Value(u8),
    Comment,
    CData,
    /// `<?...?>` or `<!DOCTYPE ...>`.
    Decl,
    /// Code: inside a triple-quoted string opened by this quote.
    Triple(u8),
}

/// Coloured byte ranges of `line`, in order; bytes outside them take the default colour.
/// `state` is the XML state at the line's start, and is left at its end.
pub fn spans(syntax: Syntax, line: &str, state: &mut State) -> Vec<(Range<usize>, Color)> {
    match syntax {
        Syntax::Plain => Vec::new(),
        Syntax::Json | Syntax::JsonLines => json_spans(line),
        Syntax::Xml => xml_spans(line, state),
        Syntax::Code(i) => code::spans(&code::LANGS[i as usize], line, state),
    }
}

fn json_spans(line: &str) -> Vec<(Range<usize>, Color)> {
    let b = line.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'"' => {
                let start = i;
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                i = (i + 1).min(b.len());
                let mut j = i;
                while j < b.len() && (b[j] == b' ' || b[j] == b'\t') {
                    j += 1;
                }
                out.push((start..i, if b.get(j) == Some(&b':') { KEY } else { STRING }));
            }
            b'-' | b'0'..=b'9' => {
                let start = i;
                while i < b.len() && matches!(b[i], b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E') {
                    i += 1;
                }
                out.push((start..i, NUMBER));
            }
            b'/' if b.get(i + 1) == Some(&b'/') => {
                // JSONC comment.
                out.push((i..b.len(), COMMENT));
                i = b.len();
            }
            c if c.is_ascii_alphabetic() => {
                let start = i;
                while i < b.len() && b[i].is_ascii_alphanumeric() {
                    i += 1;
                }
                if matches!(line.cut(start..i), "true" | "false" | "null") {
                    out.push((start..i, LITERAL));
                }
            }
            _ => i += 1,
        }
    }
    out
}

fn find(b: &[u8], from: usize, pat: &[u8]) -> Option<usize> {
    memchr::memmem::find(&b[from.min(b.len())..], pat).map(|p| p + from)
}

fn xml_spans(line: &str, state: &mut State) -> Vec<(Range<usize>, Color)> {
    let b = line.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    // Runs to the end of something that may span lines: `end` closes it.
    let until = |i: &mut usize, end: &[u8], color: Color, state: &mut State, out: &mut Vec<(Range<usize>, Color)>, open: State| {
        let start = *i;
        match find(b, *i, end) {
            Some(p) => {
                *i = p + end.len();
                *state = State::Text;
            }
            None => {
                *i = b.len();
                *state = open;
            }
        }
        out.push((start..*i, color));
    };
    while i < b.len() {
        match *state {
            State::Comment => until(&mut i, b"-->", COMMENT, state, &mut out, State::Comment),
            State::CData => until(&mut i, b"]]>", MARKUP, state, &mut out, State::CData),
            State::Decl => until(&mut i, b">", MARKUP, state, &mut out, State::Decl),
            State::Triple(_) => *state = State::Text,
            State::Value(q) => {
                let start = i;
                match memchr::memchr(q, &b[i..]) {
                    Some(p) => {
                        i += p + 1;
                        *state = State::Tag;
                    }
                    None => i = b.len(),
                }
                out.push((start..i, VALUE));
            }
            State::Tag => match b[i] {
                b'>' => {
                    out.push((i..i + 1, TAG));
                    i += 1;
                    *state = State::Text;
                }
                b'/' | b'?' if b.get(i + 1) == Some(&b'>') => {
                    out.push((i..i + 2, TAG));
                    i += 2;
                    *state = State::Text;
                }
                q @ (b'"' | b'\'') => {
                    *state = State::Value(q);
                    out.push((i..i + 1, VALUE));
                    i += 1;
                }
                c if c.is_ascii_whitespace() || c == b'=' => i += 1,
                _ => {
                    let start = i;
                    while i < b.len() && !b[i].is_ascii_whitespace() && !matches!(b[i], b'=' | b'>' | b'/' | b'"' | b'\'') {
                        i += 1;
                    }
                    if i == start {
                        i += 1;
                    }
                    out.push((start..i, ATTR));
                }
            },
            State::Text => match b[i] {
                b'<' => {
                    let rest = &b[i..];
                    if rest.starts_with(b"<!--") {
                        *state = State::Comment;
                        let start = i;
                        i += 4;
                        until(&mut i, b"-->", COMMENT, state, &mut out, State::Comment);
                        out.last_mut().expect("pushed").0.start = start;
                    } else if rest.starts_with(b"<![CDATA[") {
                        let start = i;
                        i += 9;
                        until(&mut i, b"]]>", MARKUP, state, &mut out, State::CData);
                        out.last_mut().expect("pushed").0.start = start;
                    } else if rest.starts_with(b"<!") {
                        until(&mut i, b">", MARKUP, state, &mut out, State::Decl);
                    } else {
                        let start = i;
                        i += 1;
                        if matches!(b.get(i), Some(b'/' | b'?')) {
                            i += 1;
                        }
                        while i < b.len() && !b[i].is_ascii_whitespace() && !matches!(b[i], b'>' | b'/') {
                            i += 1;
                        }
                        out.push((start..i, TAG));
                        *state = State::Tag;
                    }
                }
                b'&' => {
                    let start = i;
                    match memchr::memchr(b';', &b[i..]).filter(|p| *p <= 12) {
                        Some(p) => {
                            i += p + 1;
                            out.push((start..i, ENTITY));
                        }
                        None => i += 1,
                    }
                }
                _ => {
                    i += memchr::memchr2(b'<', b'&', &b[i..]).unwrap_or(b.len() - i).max(1);
                }
            },
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Pretty-printing.

const INDENT: &[u8] = b"  ";
/// Deeper nesting than this is not indented further.
const MAX_INDENT: usize = 40;

/// True if `bytes` looks minified: its lines are long on average.
pub fn looks_minified(bytes: &[u8]) -> bool {
    let probe = &bytes[..bytes.len().min(256 * 1024)];
    let lines = memchr::memchr_iter(b'\n', probe).count() + 1;
    probe.len() / lines > 200
}

/// Where reformatted bytes go: a first pass only counts them, so the second can write into
/// memory of exactly the right size (no growing buffer, no copy).
pub trait Out {
    fn push(&mut self, b: u8);
    fn extend_from_slice(&mut self, s: &[u8]);
    fn len(&self) -> usize;
}

impl Out for Vec<u8> {
    fn push(&mut self, b: u8) {
        Vec::push(self, b)
    }
    fn extend_from_slice(&mut self, s: &[u8]) {
        Vec::extend_from_slice(self, s)
    }
    fn len(&self) -> usize {
        Vec::len(self)
    }
}

/// Counts bytes without keeping them.
#[derive(Default)]
pub struct Count(pub usize);

impl Out for Count {
    fn push(&mut self, _: u8) {
        self.0 += 1;
    }
    fn extend_from_slice(&mut self, s: &[u8]) {
        self.0 += s.len();
    }
    fn len(&self) -> usize {
        self.0
    }
}

/// Writes into a slice of the counted size.
pub struct Fill<'a> {
    pub buf: &'a mut [u8],
    pub at: usize,
}

impl Out for Fill<'_> {
    fn push(&mut self, b: u8) {
        if let Some(c) = self.buf.get_mut(self.at) {
            *c = b;
        }
        self.at += 1;
    }
    fn extend_from_slice(&mut self, s: &[u8]) {
        let end = (self.at + s.len()).min(self.buf.len());
        if self.at < end {
            self.buf[self.at..end].copy_from_slice(&s[..end - self.at]);
        }
        self.at += s.len();
    }
    fn len(&self) -> usize {
        self.at
    }
}

fn newline(out: &mut impl Out, depth: usize) {
    out.push(b'\n');
    for _ in 0..depth.min(MAX_INDENT) {
        out.extend_from_slice(INDENT);
    }
}


/// `src` (UTF-8 JSON, valid or not) with a line per value. `None` if the result would pass
/// [`PRETTY_OUT_MAX`].
pub fn pretty_json(src: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    json_into(src, &mut out).then_some(out)
}

/// Writes `src` reformatted to `out`; false if it would pass [`PRETTY_OUT_MAX`].
pub fn json_into(src: &[u8], out: &mut impl Out) -> bool {
    let mut depth = 0usize;
    let mut i = 0;
    while i < src.len() {
        if out.len() > PRETTY_OUT_MAX {
            return false;
        }
        let c = src[i];
        match c {
            b'"' => {
                let start = i;
                i += 1;
                while i < src.len() && src[i] != b'"' {
                    i += if src[i] == b'\\' { 2 } else { 1 };
                }
                i = (i + 1).min(src.len());
                out.extend_from_slice(&src[start..i]);
                continue;
            }
            b'{' | b'[' => {
                out.push(c);
                let mut j = i + 1;
                while j < src.len() && src[j].is_ascii_whitespace() {
                    j += 1;
                }
                if matches!(src.get(j), Some(b'}' | b']')) {
                    out.push(src[j]);
                    i = j + 1;
                    continue;
                }
                depth += 1;
                newline(out, depth);
            }
            b'}' | b']' => {
                depth = depth.saturating_sub(1);
                newline(out, depth);
                out.push(c);
            }
            b',' => {
                out.push(c);
                newline(out, depth);
            }
            b':' => out.extend_from_slice(b": "),
            c if c.is_ascii_whitespace() => {}
            _ => out.push(c),
        }
        i += 1;
    }
    out.len() <= PRETTY_OUT_MAX
}

/// `src` (UTF-8 XML) with a line per tag; an element holding only text stays on one line.
/// `None` if the result would pass [`PRETTY_OUT_MAX`].
pub fn pretty_xml(src: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    xml_into(src, &mut out).then_some(out)
}

/// Writes `src` reformatted to `out`; false if it would pass [`PRETTY_OUT_MAX`].
pub fn xml_into(src: &[u8], out: &mut impl Out) -> bool {
    #[derive(PartialEq)]
    enum Last {
        Start,
        Open,
        /// Text right after an open tag.
        Inline,
        Other,
    }
    let mut depth = 0usize;
    let mut last = Last::Start;
    let mut i = 0;
    while i < src.len() {
        if out.len() > PRETTY_OUT_MAX {
            return false;
        }
        if src[i] != b'<' {
            let end = memchr::memchr(b'<', &src[i..]).map_or(src.len(), |p| i + p);
            let text = src[i..end].trim_ascii();
            if !text.is_empty() {
                if last == Last::Open {
                    last = Last::Inline;
                } else {
                    if last != Last::Start {
                        newline(out, depth);
                    }
                    last = Last::Other;
                }
                out.extend_from_slice(text);
            }
            i = end;
            continue;
        }
        let rest = &src[i..];
        let end = if rest.starts_with(b"<!--") {
            find(src, i + 4, b"-->").map(|p| p + 3)
        } else if rest.starts_with(b"<![CDATA[") {
            find(src, i + 9, b"]]>").map(|p| p + 3)
        } else if rest.starts_with(b"<!") {
            // A DOCTYPE may hold an internal subset in brackets.
            let mut d = 0i32;
            src[i..].iter().position(|&c| {
                d += (c == b'[') as i32 - (c == b']') as i32;
                c == b'>' && d <= 0
            }).map(|p| i + p + 1)
        } else {
            let mut q = 0u8;
            src[i..].iter().position(|&c| {
                if q != 0 {
                    if c == q {
                        q = 0;
                    }
                    false
                } else if c == b'"' || c == b'\'' {
                    q = c;
                    false
                } else {
                    c == b'>'
                }
            }).map(|p| i + p + 1)
        }
        .unwrap_or(src.len());
        let tag = &src[i..end];
        let close = tag.starts_with(b"</");
        let open = !close && !tag.starts_with(b"<!") && !tag.starts_with(b"<?") && !tag.ends_with(b"/>");
        if close {
            depth = depth.saturating_sub(1);
            if !matches!(last, Last::Open | Last::Inline) {
                newline(out, depth);
            }
            last = Last::Other;
        } else {
            if last != Last::Start {
                newline(out, depth);
            }
            last = if open { Last::Open } else { Last::Other };
            if open {
                depth += 1;
            }
        }
        out.extend_from_slice(tag);
        i = end;
    }
    out.len() <= PRETTY_OUT_MAX
}
