//! Plain text and code: memory-mapped, lines found as the user scrolls, only visible lines
//! decoded and drawn.
//!
//! The file is never read as a whole. The shared [`row_index`](super::row_index) keeps a
//! checkpoint every [`MARK_EVERY`] lines, built only as far as the user has scrolled, so
//! memory stays small and opening costs the same for a 2 KB note and a 2 GB log.

use std::path::Path;

use crate::documents::FileBytes;

use super::{
    row_index::{RowIndex, RowMark, Scan},
    syntax::{self, State, Syntax},
    theme, wrap::wrap_with, Color, Document, Family, Format, Frame, Measure, OpenContext, Rect, Size, Steps, TextStyle, Viewport, Wrapped};

/// Plain text, logs, config and source code. The settings defaults offer this list; csv/tsv
/// belong to the grid format, and Markdown and SVG to their own (which fall back to this view).
pub const EXTENSIONS: &[&str] = &[
    "txt", "log", "rst", "ini", "cfg", "conf", "config", "properties", "env", "json", "jsonl",
    "xml", "xsd", "xsl", "yaml", "yml", "toml", "html", "htm", "css", "scss", "js", "mjs", "ts", "tsx", "jsx",
    "rs", "c", "h", "cpp", "hpp", "cc", "cs", "java", "kt", "go", "py", "rb", "php", "pl", "lua", "sql", "sh",
    "bash", "ps1", "psm1", "psd1", "bat", "cmd", "vbs", "reg", "inf", "gitignore", "editorconfig", "diff",
    "patch", "srt", "nfo",
    // More source code, coloured by `syntax::code`.
    "cxx", "hxx", "hh", "ino", "cjs", "cts", "pyw", "pyi", "zsh", "less", "kts", "scala", "groovy", "gradle",
    "swift", "dart", "pm", "vba", "bas", "xhtml", "vue", "svelte", "gitconfig",
    // JSON and XML kinds beyond the above, coloured by `syntax`.
    "jsonc", "geojson", "webmanifest", "ndjson", "xslt", "xaml", "csproj", "vbproj", "fsproj", "vcxproj",
    "props", "targets", "resx", "plist", "nuspec", "manifest",
];

pub const FORMAT: Format = Format { name: "text", extensions: EXTENSIONS, folders: false, open };

const FONT: i32 = 13;
const MARGIN: i32 = 8;

/// Lines between index checkpoints: memory is `16 bytes * lines / MARK_EVERY`, and finding
/// a row walks at most this many lines from its checkpoint.
const MARK_EVERY: usize = 256;

/// No cap on rows: the view keeps the pixel height inside `i32` itself.
const MAX_ROWS: u64 = u64::MAX;

pub struct TextDocument {
    map: Option<FileBytes>,
    /// How lines are coloured (JSON, XML).
    syntax: Syntax,
    /// How far the file has been split into rows, at one wrap width.
    index: RowIndex<Lines>,
    /// Text cut short (decompressed out of a .gz up to a cap): what "Show all" would cost.
    offer: Option<super::show_all::AllCost>,
}

/// Splits text into lines, and lines into rows at one wrap width.
#[derive(Clone, Copy)]
struct Lines {
    encoding: Encoding,
    /// Where the text starts (after any BOM), for UTF-16 alignment.
    start: usize,
    wrap: Wrap,
}

impl Lines {
    fn line_at(&self, bytes: &[u8], at: usize) -> (usize, usize) {
        self.encoding.line_at(bytes, self.start, at)
    }

    /// Rows a line wraps into. Most lines are short enough to skip decoding: a line without
    /// tabs can't have more characters than code units.
    #[inline]
    fn rows_of(&self, line: &[u8]) -> u64 {
        let w = self.wrap;
        let max_chars = (line.len() / self.encoding.unit()) as i64;
        if max_chars * (w.advance as i64) <= w.width as i64 && memchr::memchr(b'\t', line).is_none() {
            return 1;
        }
        // An ASCII line is counted in place: no decoding, no row list. Most long lines in
        // logs are ASCII, and pressing End counts every line in the file.
        if self.encoding.unit() == 1 && line.is_ascii() {
            return w.ascii_rows(line);
        }
        w.rows(&self.encoding.decode(line)).len() as u64
    }
}

impl Scan for Lines {
    type Mark = RowMark;
    const EVERY: usize = MARK_EVERY;

    #[inline]
    fn item(&self, bytes: &[u8], at: usize) -> (usize, u64) {
        let (end, next) = self.line_at(bytes, at);
        (next, self.rows_of(&bytes[at..end]))
    }
}

/// Text is drawn monospaced, so wrapping only needs the row width and one character's advance.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Wrap {
    width: i32,
    advance: i32,
}

impl Wrap {
    /// Splits a decoded line into rows.
    fn rows(&self, line: &str) -> Vec<std::ops::Range<usize>> {
        wrap_with(line, self.width, |s| s.chars().count() as i32 * self.advance)
    }

    /// How many rows [`rows`](Self::rows) gives for an ASCII line once decoded (tabs expanded),
    /// counted straight from the bytes. Follows `wrap_with` step for step: words and the
    /// whitespace after them, a word wider than a row broken between characters.
    fn ascii_rows(&self, line: &[u8]) -> u64 {
        let (max, adv) = (self.width as i64, self.advance as i64);
        let ws = |b: u8| b == b' ' || (b'\t'..=b'\r').contains(&b);
        // Without tabs every byte is one column, so a row holds `fit` of them, and only the
        // bytes around each row's end need looking at: jump there.
        let fit = if adv > 0 { (max / adv) as usize } else { 0 };
        if fit > 0 && !line.first().is_some_and(|&b| ws(b)) && memchr::memchr(b'\t', line).is_none() {
            return Self::ascii_rows_by_jumps(line, fit, ws);
        }
        let (mut rows, mut row_w, mut has_word) = (1u64, 0i64, false);
        // Column in the tab-expanded line, for tab stops.
        let mut col = 0usize;
        let mut at = 0;
        while at < line.len() {
            let word = line[at..].iter().position(|&b| ws(b)).unwrap_or(line.len() - at);
            at += word;
            col += word;
            let mut space = 0usize;
            while at < line.len() && ws(line[at]) {
                let n = if line[at] == b'\t' { TAB - (col + space) % TAB } else { 1 };
                space += n;
                at += 1;
            }
            col += space;
            let word_w = word as i64 * adv;
            if row_w + word_w > max && has_word {
                rows += 1;
                row_w = 0;
            }
            has_word |= word > 0;
            if row_w + word_w <= max {
                row_w += word_w;
            } else {
                for _ in 0..word {
                    if row_w + adv > max && row_w > 0 {
                        rows += 1;
                        row_w = 0;
                    }
                    row_w += adv;
                }
            }
            row_w += space as i64 * adv;
        }
        rows
    }

    /// [`ascii_rows`](Self::ascii_rows) for a line without tabs that starts with a word, where
    /// a row holds `fit` (at least 1) bytes. A row starting at `s` takes every word that ends
    /// by `s + fit` (whitespace after it may hang past the edge); the next row starts at the
    /// first word that doesn't, or `fit` bytes on inside a word too long for any row.
    fn ascii_rows_by_jumps(line: &[u8], fit: usize, ws: impl Fn(u8) -> bool) -> u64 {
        let (mut rows, mut s) = (1u64, 0usize);
        loop {
            let e = s + fit;
            if e >= line.len() {
                return rows;
            }
            s = if ws(line[e]) {
                // Every word up to here fits; the next one, if any, starts a row.
                match line[e..].iter().position(|&b| !ws(b)) {
                    Some(i) => e + i,
                    None => return rows,
                }
            } else {
                // The word under the row's end starts the next row, unless it starts this one.
                let a = line[s..e].iter().rposition(|&b| ws(b)).map_or(s, |i| s + i + 1);
                if a > s { a } else { e }
            };
            rows += 1;
        }
    }
}

fn open(path: &Path, ctx: &OpenContext) -> Result<Box<dyn Document>, String> {
    let doc = open_text(path, ctx)?;
    // A .ts file is TypeScript or an MPEG transport stream: only the bytes can say.
    if super::extension(path) == "ts" && doc.map.as_deref().is_some_and(super::media::is_transport_stream) {
        drop(doc);
        return super::hand_off(&super::media::VIDEO, path, ctx);
    }
    Ok(Box::new(doc))
}

/// Opens `path` as text, coloured and (if minified and small enough) reformatted by its
/// extension's [`Syntax`].
pub fn open_text(path: &Path, ctx: &OpenContext) -> Result<TextDocument, String> {
    let file = crate::documents::file_access::open(path).map_err(|e| e.to_string())?;
    let len = file.metadata().map_err(|e| e.to_string())?.len();
    // Mapping an empty file fails on some platforms; an empty file has nothing to map.
    let map = if len == 0 { None } else { Some(crate::documents::map_file(file.file(), ctx).map_err(|e| e.to_string())?) };
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    Ok(from_bytes(map, &ext))
}

/// Text already in memory (decompressed out of a .gz), coloured by the extension `ext`.
pub fn from_bytes(mut map: Option<FileBytes>, ext: &str) -> TextDocument {
    let syntax = Syntax::for_extension(ext);
    let (mut encoding, mut start) = Encoding::detect(map.as_deref().unwrap_or(&[]));
    // HTML is coloured like XML but never reformatted: its void tags aren't closed.
    let html = syntax::HTML_EXTENSIONS.contains(&ext);
    if let Some(pretty) = map.as_deref().filter(|_| !html).and_then(|m| pretty(syntax, encoding, &m[start..])) {
        map = Some(pretty);
        (encoding, start) = (Encoding::Utf8, 0);
    }
    let lines = Lines { encoding, start, wrap: Wrap { width: 0, advance: 1 } };
    let len = map.as_deref().map_or(0, <[u8]>::len);
    TextDocument { map, syntax, index: RowIndex::new(lines, start, len, MAX_ROWS), offer: None }
}

impl TextDocument {
    /// The text is cut short, and "Show all" would cost `cost`.
    pub fn offering(mut self, cost: super::show_all::AllCost) -> Self {
        self.offer = Some(cost);
        self
    }
}

/// A minified JSON or XML file, small enough, reformatted into memory of its own.
fn pretty(syntax: Syntax, encoding: Encoding, text: &[u8]) -> Option<FileBytes> {
    if encoding != Encoding::Utf8 || text.len() > syntax::PRETTY_MAX || !syntax::looks_minified(text) {
        return None;
    }
    // Count first, then write straight into memory of that size: no growing buffer, no copy.
    let mut count = syntax::Count::default();
    let fits = match syntax {
        Syntax::Json => syntax::json_into(text, &mut count),
        Syntax::Xml => syntax::xml_into(text, &mut count),
        _ => false,
    };
    if !fits || count.0 == 0 {
        return None;
    }
    let mut out = vec![0u8; count.0];
    let mut fill = syntax::Fill { buf: &mut out[..], at: 0 };
    match syntax {
        Syntax::Json => syntax::json_into(text, &mut fill),
        _ => syntax::xml_into(text, &mut fill),
    };
    Some(FileBytes::Owned(out.into_boxed_slice()))
}

/// How the file's bytes become characters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Encoding {
    Utf8,
    Utf16Le,
    Utf16Be,
    /// The system's ANSI codepage (Windows-1252 off Windows).
    Ansi,
}

/// How much of the file is checked for valid UTF-8 before choosing it. Checking a whole
/// multi-GB log would defeat lazy loading; invalid bytes further in decode as U+FFFD.
const UTF8_PROBE: usize = 1 << 20;

/// A line longer than this many bytes is split into pieces this long, each wrapped on its
/// own, so a huge line without breaks (minified JSON, a binary blob) is never decoded whole.
const MAX_LINE: usize = 64 * 1024;

/// Spaces per tab stop.
const TAB: usize = 4;

impl Encoding {
    /// The encoding of `bytes` and where the text starts: the BOM, else UTF-8 if the start
    /// of the file is valid UTF-8, else the ANSI codepage.
    fn detect(bytes: &[u8]) -> (Encoding, usize) {
        match bytes {
            [0xEF, 0xBB, 0xBF, ..] => (Encoding::Utf8, 3),
            [0xFF, 0xFE, ..] => (Encoding::Utf16Le, 2),
            [0xFE, 0xFF, ..] => (Encoding::Utf16Be, 2),
            _ => {
                let probe = &bytes[..bytes.len().min(UTF8_PROBE)];
                match std::str::from_utf8(probe) {
                    Ok(_) => (Encoding::Utf8, 0),
                    // Cut mid-character by the probe's end: still UTF-8.
                    Err(e) if e.error_len().is_none() && probe.len() < bytes.len() => (Encoding::Utf8, 0),
                    Err(_) => (Encoding::Ansi, 0),
                }
            }
        }
    }

    /// Bytes per code unit.
    fn unit(self) -> usize {
        match self {
            Encoding::Utf16Le | Encoding::Utf16Be => 2,
            _ => 1,
        }
    }

    /// The line starting at `at` (`start` is where the text starts, for UTF-16 alignment):
    /// (end of its text without the line break, start of the next line).
    fn line_at(self, bytes: &[u8], start: usize, at: usize) -> (usize, usize) {
        let len = bytes.len();
        let limit = (at + MAX_LINE).min(len);
        let mut from = at;
        while let Some(i) = memchr::memchr(b'\n', &bytes[from..limit]) {
            let p = from + i;
            // The newline's code unit, if this 0x0A byte is one.
            let unit = match self {
                Encoding::Utf8 | Encoding::Ansi => Some(p),
                Encoding::Utf16Le => ((p - start).is_multiple_of(2) && bytes.get(p + 1) == Some(&0)).then_some(p),
                Encoding::Utf16Be => ((p - start) % 2 == 1 && bytes[p - 1] == 0).then(|| p - 1),
            };
            if let Some(nl) = unit {
                let u = self.unit();
                let cr = nl >= at + u && self.decode_unit(&bytes[nl - u..nl]) == Some(b'\r');
                return (if cr { nl - u } else { nl }, nl + u);
            }
            from = p + 1;
        }
        if limit == len {
            return (len, len);
        }
        let cut = self.piece_end(bytes, at, limit);
        (cut, cut)
    }

    /// Where to cut a line that runs past `limit` without a break: at `limit`, moved back so
    /// no character is split.
    fn piece_end(self, bytes: &[u8], at: usize, limit: usize) -> usize {
        let mut cut = limit;
        match self {
            Encoding::Utf8 => {
                while cut > at + 1 && (bytes[cut] & 0xC0) == 0x80 {
                    cut -= 1;
                }
            }
            Encoding::Utf16Le | Encoding::Utf16Be => {
                cut -= (cut - at) % 2;
                // Never end on a high surrogate: its pair is in the next piece.
                if cut >= at + 4 {
                    let hi = if self == Encoding::Utf16Le { bytes[cut - 1] } else { bytes[cut - 2] };
                    if (0xD8..0xDC).contains(&hi) {
                        cut -= 2;
                    }
                }
            }
            Encoding::Ansi => {}
        }
        cut
    }

    /// The ASCII byte a single code unit stands for, if it is ASCII.
    fn decode_unit(self, unit: &[u8]) -> Option<u8> {
        let v = match self {
            Encoding::Utf16Le => u16::from_le_bytes([unit[0], unit[1]]),
            Encoding::Utf16Be => u16::from_be_bytes([unit[0], unit[1]]),
            _ => unit[0] as u16,
        };
        (v < 0x80).then_some(v as u8)
    }

    /// One line's text, tabs expanded to spaces.
    fn decode(self, line: &[u8]) -> String {
        let text = match self {
            Encoding::Utf8 => String::from_utf8_lossy(line).into_owned(),
            Encoding::Utf16Le | Encoding::Utf16Be => {
                let units = line.chunks_exact(2).map(|c| match self {
                    Encoding::Utf16Le => u16::from_le_bytes([c[0], c[1]]),
                    _ => u16::from_be_bytes([c[0], c[1]]),
                });
                char::decode_utf16(units).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)).collect()
            }
            Encoding::Ansi => (super::locale::get().ansi_decode)(line),
        };
        expand_tabs(text)
    }
}

fn expand_tabs(text: String) -> String {
    if !text.contains('\t') {
        return text;
    }
    let mut out = String::with_capacity(text.len() + 16);
    let mut col = 0;
    for c in text.chars() {
        if c == '\t' {
            let n = TAB - col % TAB;
            out.extend(std::iter::repeat_n(' ', n));
            col += n;
        } else {
            out.push(c);
            col += 1;
        }
    }
    out
}

impl TextDocument {
    fn bytes(&self) -> &[u8] {
        self.map.as_deref().unwrap_or(&[])
    }

    fn lines(&self) -> Lines {
        *self.index.scan()
    }

    /// The line holding row `target`, and how many of its rows are above `target`.
    /// `None` past the end of the text.
    fn locate(&mut self, target: u64) -> Option<(usize, u64)> {
        let TextDocument { map, index, .. } = self;
        index.locate(map.as_deref().unwrap_or(&[]), target)
    }

    /// The XML lexer's state at byte `at`, found by lexing the stretch just before it.
    fn state_before(&self, at: usize) -> State {
        let lines = self.lines();
        let unit = lines.encoding.unit();
        let mut from = at.saturating_sub(syntax::LOOKBEHIND).max(lines.start);
        from -= (from - lines.start) % unit;
        let mut state = State::Text;
        if from < at {
            syntax::spans(self.syntax, &lines.encoding.decode(&self.bytes()[from..at]), &mut state);
        }
        state
    }
}

impl Document for TextDocument {
    fn kind(&self) -> &'static str {
        "text"
    }

    fn show_all(&self) -> Option<super::show_all::AllCost> {
        self.offer
    }

    fn view(&mut self, vp: &Viewport, m: &dyn Measure) -> Frame {
        let pal = theme::palette();
        let style = TextStyle { family: Family::Mono, ..TextStyle::sized(vp.px(FONT)).colored(pal.text) };
        let lh = m.line_height(&style).max(1);
        let margin = vp.px(MARGIN);
        let text_w = (vp.width - 2 * margin).max(1);
        let wrap = Wrap { width: text_w, advance: m.text_width("M", &style).max(1) };
        let lines = self.lines();
        if lines.wrap != wrap {
            self.index = RowIndex::new(Lines { wrap, ..lines }, lines.start, self.bytes().len(), MAX_ROWS);
        }
        let lines = self.lines();

        // Rows overlapping the window, counted from the top of the text.
        let top = (vp.scroll_y - margin).max(0) as u64 / lh as u64;
        let last = vp.scroll_y.saturating_add(vp.height - margin).max(0) as u64 / lh as u64;

        let mut items = Vec::new();
        if let Some((mut at, mut skip)) = self.locate(top) {
            let mut state = if self.syntax.carries_state() { self.state_before(at) } else { State::Text };
            let mut row = top;
            let len = self.bytes().len();
            while row <= last && at < len {
                let (end, next) = lines.line_at(self.bytes(), at);
                let line = lines.encoding.decode(&self.bytes()[at..end]);
                let spans = syntax::spans(self.syntax, &line, &mut state);
                for (i, piece) in wrap.rows(&line).into_iter().enumerate().skip(skip as usize) {
                    if row > last {
                        break;
                    }
                    let y = margin + (row as i64 * lh as i64 - vp.scroll_y as i64) as i32;
                    let segments = segments(&spans, piece.clone(), style.color);
                    // Rows after a line's first are the rest of it, wrapped to fit.
                    items.push((Rect::new(margin, y, text_w, lh), line[piece.clone()].to_string(), segments, piece.start, i > 0));
                    row += 1;
                }
                skip = 0;
                at = next;
            }
        }

        let rows = self.index.rows_estimate(self.bytes().len());
        let height = (rows as i64 * lh as i64 + 2 * margin as i64).min(i32::MAX as i64) as i32;
        let steps = Steps { line_x: lh, line_y: lh, page_y: (vp.height - lh).max(lh), wheel_y: 3 * lh };
        let mut f = Frame::new(pal.paper, Size { width: vp.width, height }, steps);
        // Syntax colours have their own dark set (VS Code's Dark+).
        let dark = pal.dark;
        for (rect, text, segments, base, wrapped) in items {
            let style = if wrapped { TextStyle { wrapped: Wrapped::Join, ..style } } else { style };
            if segments.is_empty() {
                f.text(rect, text, style);
                continue;
            }
            // Monospaced: a segment's x is its column times the advance.
            for (range, color) in segments {
                let color = if dark && color != style.color { syntax::dark(self.syntax, color) } else { color };
                let (from, to) = (range.start - base, range.end - base);
                let col = text[..from].chars().count() as i32;
                let s = &text[from..to];
                let w = (s.chars().count() as i32 + 1) * wrap.advance;
                f.text(Rect::new(rect.x + col * wrap.advance, rect.y, w, rect.h), s, style.colored(color));
            }
        }
        f
    }
}

/// `piece` of a line split into runs of one colour, from the line's coloured `spans`; empty
/// if nothing in it is coloured. Ranges are into the line; uncoloured runs are `plain`.
fn segments(spans: &[(std::ops::Range<usize>, Color)], piece: std::ops::Range<usize>, plain: Color) -> Vec<(std::ops::Range<usize>, Color)> {
    let mut out: Vec<(std::ops::Range<usize>, Color)> = Vec::new();
    let mut push = |r: std::ops::Range<usize>, c: Color| {
        if r.is_empty() {
            return;
        }
        match out.last_mut() {
            Some((last, lc)) if *lc == c && last.end == r.start => last.end = r.end,
            _ => out.push((r, c)),
        }
    };
    let mut at = piece.start;
    let mut any = false;
    for (r, c) in spans {
        if r.end <= piece.start || r.start >= piece.end {
            continue;
        }
        any = true;
        let (s, e) = (r.start.max(piece.start), r.end.min(piece.end));
        push(at..s, plain);
        push(s..e, *c);
        at = e;
    }
    if !any {
        return Vec::new();
    }
    push(at..piece.end, plain);
    out
}

#[cfg(test)]
mod tests {
    use super::Wrap;

    /// The in-place count matches the decoded wrap on every kind of ASCII line.
    #[test]
    fn ascii_rows_match_decoded_wrap() {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let pieces: [&[u8]; 10] = [b"a", b"word", b" ", b"  ", b"\t", b"\r", b"\x0b", b"\x0c", b"averyveryverylongwordindeed", b"\x01"];
        for _ in 0..20_000 {
            let mut line = Vec::new();
            for _ in 0..next() % 40 {
                line.extend_from_slice(pieces[(next() % pieces.len() as u64) as usize]);
            }
            let w = Wrap { width: (next() % 30) as i32 * 7 + 1, advance: (next() % 9) as i32 + 1 };
            let text = super::expand_tabs(String::from_utf8(line.clone()).unwrap());
            assert_eq!(w.ascii_rows(&line), w.rows(&text).len() as u64, "{:?} {} {}", text, w.width, w.advance);
        }
        // Lines without tabs that start with a word take the jumping count.
        for _ in 0..20_000 {
            let mut line = b"w".to_vec();
            for _ in 0..next() % 40 {
                line.extend_from_slice(pieces[(next() % pieces.len() as u64) as usize]);
            }
            line.retain(|&b| b != b'\t');
            let w = Wrap { width: (next() % 30) as i32 * 7 + 1, advance: (next() % 9) as i32 + 1 };
            let text = String::from_utf8(line.clone()).unwrap();
            assert_eq!(w.ascii_rows(&line), w.rows(&text).len() as u64, "{:?} {} {}", text, w.width, w.advance);
        }
    }
}
