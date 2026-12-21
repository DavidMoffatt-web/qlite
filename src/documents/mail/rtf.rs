//! Outlook's RTF bodies: decompressing PR_RTF_COMPRESSED ([MS-OXRTFCP]) and reading the
//! result as the HTML it encapsulates ([MS-OXRTFEX], `\fromhtml1`) or as plain text. Native RTF
//! bodies are laid out by [`documents::rtf`](crate::documents::rtf).

use crate::documents::{
    codec::charset,
    rtf::{Lexer, Tok},
};

/// The dictionary's initial contents.
const PREBUF: &[u8] = b"{\\rtf1\\ansi\\mac\\deff0\\deftab720{\\fonttbl;}{\\f0\\fnil \\froman \\fswiss \\fmodern \\fscript \\fdecor MS Sans SerifSymbolArialTimes New RomanCourier{\\colortbl\\red0\\green0\\blue0\r\n\\par \\pard\\plain\\f0\\fs20\\b\\i\\u\\tab\\tx";

const LZFU: u32 = 0x7546_5A4C;
const MELA: u32 = 0x414C_454D;

/// The RTF inside a compressed RTF property.
pub fn decompress(data: &[u8]) -> Result<Vec<u8>, String> {
    if data.len() < 16 {
        return Err("RTF body too short".to_string());
    }
    let word = |i: usize| u32::from_le_bytes([data[i], data[i + 1], data[i + 2], data[i + 3]]);
    let comp_size = word(0) as usize;
    let raw_size = word(4) as usize;
    let kind = word(8);
    let end = (comp_size + 4).min(data.len());
    let input = &data[16..end.max(16)];
    match kind {
        MELA => return Ok(input[..raw_size.min(input.len())].to_vec()),
        LZFU => {}
        _ => return Err("Unknown RTF compression".to_string()),
    }
    let mut dict = [0u8; 4096];
    dict[..PREBUF.len()].copy_from_slice(PREBUF);
    let mut wpos = PREBUF.len();
    let mut out = Vec::with_capacity(raw_size.min(16 * 1024 * 1024));
    let mut i = 0;
    'outer: while i < input.len() {
        let control = input[i];
        i += 1;
        for bit in 0..8 {
            if i >= input.len() {
                break 'outer;
            }
            if control & (1 << bit) == 0 {
                let c = input[i];
                i += 1;
                out.push(c);
                dict[wpos] = c;
                wpos = (wpos + 1) % 4096;
            } else {
                if i + 1 >= input.len() {
                    break 'outer;
                }
                let r = u16::from_be_bytes([input[i], input[i + 1]]);
                i += 2;
                let offset = (r >> 4) as usize;
                let len = (r & 0xF) as usize + 2;
                if offset == wpos {
                    break 'outer;
                }
                for k in 0..len {
                    let c = dict[(offset + k) % 4096];
                    out.push(c);
                    dict[wpos] = c;
                    wpos = (wpos + 1) % 4096;
                }
            }
        }
    }
    Ok(out)
}

/// Group state.
#[derive(Clone, Copy)]
struct State {
    /// Inside a destination that is not shown (font table, pictures, `\*\...`).
    skip: bool,
    /// Inside `\htmlrtf`: RTF-only text that is not part of the HTML.
    htmlrtf: bool,
    /// Inside `{\*\htmltag}`: HTML source.
    htmltag: bool,
    /// Characters to skip after `\uN`.
    uc: i32,
}

/// Collects output, decoding `\'hh` bytes in the document's code page.
struct Out {
    text: String,
    bytes: Vec<u8>,
    codepage: u32,
}

impl Out {
    fn flush(&mut self) {
        if !self.bytes.is_empty() {
            let s = charset::decode_codepage(&self.bytes, self.codepage);
            self.text.push_str(&s);
            self.bytes.clear();
        }
    }
    fn push_str(&mut self, s: &str) {
        self.flush();
        self.text.push_str(s);
    }
    fn push_byte(&mut self, b: u8) {
        self.bytes.push(b);
    }
    fn push_char(&mut self, c: char) {
        self.flush();
        self.text.push(c);
    }
}

const SKIPPED: &[&str] = &[
    "fonttbl", "colortbl", "stylesheet", "info", "pict", "object", "header", "footer", "headerl", "headerr",
    "footerl", "footerr", "listtable", "listoverridetable", "rsidtbl", "generator", "xmlnstbl", "themedata",
    "colorschememapping", "datastore", "latentstyles", "fldinst", "filetbl", "revtbl", "pgdsctbl", "mmathPr",
];

/// The encapsulated HTML of a `\fromhtml1` RTF body; `None` if the RTF did not come from HTML.
pub fn html(rtf: &[u8]) -> Option<String> {
    let head = &rtf[..rtf.len().min(1024)];
    memchr::memmem::find(head, b"\\fromhtml")?;
    Some(walk(rtf, true))
}

/// Whether the RTF was made from a plain-text body (`\fromtext`), so it adds nothing to the
/// plain text Outlook stores beside it.
pub fn from_text(rtf: &[u8]) -> bool {
    memchr::memmem::find(&rtf[..rtf.len().min(1024)], b"\\fromtext").is_some()
}

/// The RTF's text without formatting.
pub fn text(rtf: &[u8]) -> String {
    walk(rtf, false)
}

fn walk(rtf: &[u8], html: bool) -> String {
    let mut out = Out { text: String::new(), bytes: Vec::new(), codepage: 1252 };
    let mut stack: Vec<State> = Vec::new();
    let mut st = State { skip: false, htmlrtf: false, htmltag: false, uc: 1 };
    let mut skip_chars = 0;
    let mut high: Option<u32> = None;
    let mut group_start = false;
    for tok in Lexer::new(rtf) {
        let first = std::mem::replace(&mut group_start, false);
        let shown = |st: &State| !st.skip && (if html { st.htmltag || !st.htmlrtf } else { true });
        match tok {
            Tok::Open => {
                stack.push(st);
                group_start = true;
                st.htmltag = false;
            }
            Tok::Close => {
                st = stack.pop().unwrap_or(st);
                skip_chars = 0;
            }
            Tok::Symbol(b'*') => {
                // An ignorable destination: skip unless it is the HTML we want.
                if first || stack.last().is_some() {
                    st.skip = true;
                }
            }
            Tok::Word(w, p) => {
                match w {
                    "htmltag" if html => {
                        st.skip = false;
                        st.htmltag = true;
                    }
                    "mhtmltag" if html => st.skip = true,
                    "htmlrtf" => st.htmlrtf = p != Some(0),
                    "ansicpg" => {
                        out.flush();
                        out.codepage = p.unwrap_or(1252).max(0) as u32;
                    }
                    "uc" => st.uc = p.unwrap_or(1).max(0),
                    "u" => {
                        if shown(&st) {
                            let v = p.unwrap_or(0);
                            let v = if v < 0 { v + 65536 } else { v } as u32;
                            if let Some(c) = crate::documents::rtf::utf16_unit(&mut high, v) {
                                out.push_char(c);
                            }
                        }
                        skip_chars = st.uc;
                        continue;
                    }
                    "par" | "line" if shown(&st) => out.push_str(if html && !st.htmltag { "\r\n" } else { "\n" }),
                    "par" | "line" if html && st.htmltag => out.push_str("\r\n"),
                    "tab" if shown(&st) => out.push_char('\t'),
                    "lquote" if shown(&st) => out.push_char('\u{2018}'),
                    "rquote" if shown(&st) => out.push_char('\u{2019}'),
                    "ldblquote" if shown(&st) => out.push_char('\u{201C}'),
                    "rdblquote" if shown(&st) => out.push_char('\u{201D}'),
                    "bullet" if shown(&st) => out.push_char('\u{2022}'),
                    "endash" if shown(&st) => out.push_char('\u{2013}'),
                    "emdash" if shown(&st) => out.push_char('\u{2014}'),
                    _ if first && SKIPPED.contains(&w) => st.skip = true,
                    _ => {}
                }
                skip_chars = 0;
            }
            Tok::Hex(b) => {
                if skip_chars > 0 {
                    skip_chars -= 1;
                } else if shown(&st) {
                    out.push_byte(b);
                }
            }
            Tok::Symbol(c) => {
                if shown(&st) {
                    match c {
                        b'~' => out.push_char('\u{A0}'),
                        b'_' => out.push_char('-'),
                        b'\n' | b'\r' => out.push_str(if html && !st.htmltag { "\r\n" } else { "\n" }),
                        b'{' | b'}' | b'\\' => out.push_char(c as char),
                        _ => {}
                    }
                }
            }
            Tok::Text(t) => {
                let mut t = t;
                while skip_chars > 0 && !t.is_empty() {
                    t = &t[1..];
                    skip_chars -= 1;
                }
                if shown(&st) {
                    for &b in t {
                        out.push_byte(b);
                    }
                }
            }
        }
    }
    out.flush();
    out.text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prebuffer_is_207_bytes() {
        assert_eq!(PREBUF.len(), 207);
    }

    #[test]
    fn decompresses_the_spec_example() {
        // [MS-OXRTFCP] 3.1.1: "{\rtf1\ansi\ansicpg1252\pard hello world}\r\n".
        let data: [u8; 61] = [
            0x2d, 0x00, 0x00, 0x00, 0x2b, 0x00, 0x00, 0x00, 0x4c, 0x5a, 0x46, 0x75, 0xf1, 0xc5, 0xc7, 0xa7, 0x03, 0x00,
            0x0a, 0x00, 0x72, 0x63, 0x70, 0x67, 0x31, 0x32, 0x35, 0x42, 0x32, 0x0a, 0xf3, 0x20, 0x68, 0x65, 0x6c, 0x09,
            0x00, 0x20, 0x62, 0x77, 0x05, 0xb0, 0x6c, 0x64, 0x7d, 0x0a, 0x80, 0x0f, 0xa0, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        ];
        let out = decompress(&data).unwrap();
        assert_eq!(String::from_utf8_lossy(&out), "{\\rtf1\\ansi\\ansicpg1252\\pard hello world}\r\n");
    }

    #[test]
    fn encapsulated_html_comes_back() {
        let rtf = br"{\rtf1\ansi\ansicpg1252\fromhtml1 \deff0{\fonttbl{\f0\fswiss Arial;}}{\*\htmltag19 <html>}{\*\htmltag34 <body>}\htmlrtf {\htmlrtf0 caf\'e9 {\*\htmltag84 <b>}bold{\*\htmltag92 </b>}\htmlrtf\par}\htmlrtf0 {\*\htmltag58 </body>}}";
        let h = html(rtf).unwrap();
        assert!(h.contains("<html><body>"), "{h}");
        assert!(h.contains("café <b>bold</b>"), "{h}");
        assert!(!h.contains("Arial"), "{h}");
    }

    #[test]
    fn plain_text_drops_control_words() {
        let rtf = br"{\rtf1\ansi{\fonttbl{\f0 Arial;}}\pard Hello\par W\u246?rld\tab!}";
        assert_eq!(text(rtf), "Hello\nW\u{f6}rld\t!");
    }
}
