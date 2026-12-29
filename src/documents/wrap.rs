//! Word wrapping, shared by every format that flows text into the window width
//! (text files, docx paragraphs, pptx text boxes).

use crate::cut::Cut;
use std::ops::Range;

use super::{Measure, TextStyle};

/// Characters drawn about as wide as the text is high, roughly two columns of a monospaced
/// font. Consolas has none of them, so Windows draws each script from a font of its own, and
/// the width differs a little between them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wide {
    /// Chinese characters and full-width punctuation.
    Han,
    /// Japanese kana.
    Kana,
    /// Korean.
    Hangul,
    Emoji,
}

/// How many scripts [`Wide`] tells apart.
pub const WIDE_SCRIPTS: usize = 4;

/// Which wide script `c` is in, or `None` for a character of ordinary width.
#[inline]
pub fn wide(c: char) -> Option<Wide> {
    let c = c as u32;
    if c < 0x1100 {
        return None;
    }
    match c {
        0x3041..=0x30FF | 0x31F0..=0x31FF => Some(Wide::Kana),
        0x1100..=0x115F | 0x3130..=0x318F | 0xAC00..=0xD7A3 => Some(Wide::Hangul),
        0x1F300..=0x1F6FF | 0x1F900..=0x1FAFF => Some(Wide::Emoji),
        0x2E80..=0x303E | 0x3100..=0x4DBF | 0x4E00..=0xA4CF | 0xF900..=0xFAFF | 0xFE30..=0xFE6F | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6 | 0x20000..=0x3FFFD => Some(Wide::Han),
        _ => None,
    }
}

/// True if a row may end between `a` and `b` with no space there: beside a Chinese character or
/// kana (Korean puts spaces between words), but never before closing punctuation or after
/// opening punctuation.
#[inline]
fn breaks_between(a: char, b: char) -> bool {
    // Nearly every pair is one of these two: a long log has millions.
    let letter = |c| matches!(c, '\u{4E00}'..='\u{9FFF}' | '\u{3041}'..='\u{3096}' | '\u{30A1}'..='\u{30FA}');
    if a < '\u{1100}' && b < '\u{1100}' {
        return false;
    }
    if letter(a) && letter(b) {
        return true;
    }
    let cjk = |c| matches!(wide(c), Some(Wide::Han | Wide::Kana));
    (cjk(a) || cjk(b))
        && !"，。、．：；！？）］｝〕〉》」』】ー々”’…,.:;!?)]}%".contains(b)
        && !"（［｛〔〈《「『【“‘([{".contains(a)
}

/// Where the word at the start of `text` ends: at whitespace, or where a row may end without it.
#[inline]
fn word_len(text: &str) -> usize {
    let mut prev = None;
    for (i, c) in text.char_indices() {
        if c.is_whitespace() || prev.is_some_and(|p| breaks_between(p, c)) {
            return i;
        }
        prev = Some(c);
    }
    text.len()
}

/// Splits one line of `text` (no newlines) into rows no wider than `max_width` when drawn
/// in `style`. Returns byte ranges into `text`, at least one (an empty line is one empty row).
/// See [`wrap_with`] for where rows break.
pub fn wrap(text: &str, max_width: i32, style: &TextStyle, measure: &dyn Measure) -> Vec<Range<usize>> {
    wrap_with(text, max_width, |s| measure.text_width(s, style))
}

/// [`wrap`] with any width function, for callers with a cheaper one (a monospace advance).
///
/// Rows break after whitespace, and between Chinese or Japanese characters; a word wider than a whole row is broken between characters.
/// Whitespace at a break stays at the end of the row it follows (it is in that row's range)
/// but does not count towards the row's width, so it may hang past `max_width`.
///
/// `width` is called on single words, runs of whitespace and, for over-long words, single
/// characters, and the results are added up, so it must be roughly additive.
pub fn wrap_with(text: &str, max_width: i32, width: impl Fn(&str) -> i32) -> Vec<Range<usize>> {
    let mut rows = Vec::new();
    let mut row_start = 0;
    // Width of the current row so far, including whitespace after its last word.
    let mut row_w = 0;
    // Whether the current row holds a word yet (leading indentation alone is never a row).
    let mut has_word = false;
    let mut at = 0;
    while at < text.len() {
        let word_end = at + word_len(text.cut(at..));
        let tok_end = text.cut(word_end..).find(|c: char| !c.is_whitespace()).map_or(text.len(), |i| word_end + i);
        let word = text.cut(at..word_end);
        let space_w = if tok_end > word_end { width(text.cut(word_end..tok_end)) } else { 0 };
        let word_w = if word.is_empty() { 0 } else { width(word) };

        if row_w + word_w > max_width && has_word {
            rows.push(row_start..at);
            row_start = at;
            row_w = 0;
        }
        has_word |= !word.is_empty();
        if row_w + word_w <= max_width {
            row_w += word_w;
        } else {
            // Alone on its row and still too wide: break between characters.
            for (i, c) in word.char_indices() {
                let cw = width(word.cut(i..i + c.len_utf8()));
                if row_w + cw > max_width && row_w > 0 {
                    rows.push(row_start..at + i);
                    row_start = at + i;
                    row_w = 0;
                }
                row_w += cw;
            }
        }
        row_w += space_w;
        at = tok_end;
    }
    rows.push(row_start..text.len());
    rows
}
