//! Word wrapping, shared by every format that flows text into the window width
//! (text files, docx paragraphs, pptx text boxes).

use std::ops::Range;

use super::{Measure, TextStyle};

/// Splits one line of `text` (no newlines) into rows no wider than `max_width` when drawn
/// in `style`. Returns byte ranges into `text`, at least one (an empty line is one empty row).
/// See [`wrap_with`] for where rows break.
pub fn wrap(text: &str, max_width: i32, style: &TextStyle, measure: &dyn Measure) -> Vec<Range<usize>> {
    wrap_with(text, max_width, |s| measure.text_width(s, style))
}

/// [`wrap`] with any width function, for callers with a cheaper one (a monospace advance).
///
/// Rows break after whitespace; a word wider than a whole row is broken between characters.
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
        let word_end = text[at..].find(char::is_whitespace).map_or(text.len(), |i| at + i);
        let tok_end = text[word_end..].find(|c: char| !c.is_whitespace()).map_or(text.len(), |i| word_end + i);
        let word = &text[at..word_end];
        let space_w = if tok_end > word_end { width(&text[word_end..tok_end]) } else { 0 };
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
                let cw = width(&word[i..i + c.len_utf8()]);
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
