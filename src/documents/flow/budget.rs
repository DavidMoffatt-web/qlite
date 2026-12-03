//! The character budget every flow format parses within, and the note under a document it
//! cut off.
//!
//! A parser asks the budget for each piece of text before it keeps it, and stops reading once
//! [`Budget::spent`] says so, so a huge file costs no more than its first million characters.
//! [`Budget::finish`] then adds the note and says the document is capped.

use std::cell::Cell;

use super::{Block, Inline, Para, RunStyle};
use crate::documents::theme::Palette;

/// Most characters a flow shows (about 400 pages), so the laid-out flow stays within the RAM
/// budget. Each email body has its own.
pub const MAX_CHARS: usize = 1_000_000;

/// Characters still to be shown. It counts through a shared reference (`Cell`), so a parser
/// walking a tree with `&self` can still charge it.
pub struct Budget {
    left: Cell<usize>,
    cut: Cell<bool>,
}

impl Default for Budget {
    fn default() -> Self {
        Budget::new(MAX_CHARS)
    }
}

impl Budget {
    pub fn new(limit: usize) -> Self {
        Budget { left: Cell::new(limit), cut: Cell::new(false) }
    }

    /// Charges one character. False if it doesn't fit: drop it, and stop reading.
    pub fn char(&self) -> bool {
        match self.left.get() {
            0 => {
                self.cut.set(true);
                false
            }
            n => {
                self.left.set(n - 1);
                true
            }
        }
    }

    /// Charges `s`, and returns the start of it that fits: all of it, part of it, or nothing
    /// once the budget is spent.
    pub fn text<'a>(&self, s: &'a str) -> &'a str {
        let left = self.left.get();
        // Never more characters than bytes: a string no longer than what is left fits whole.
        if s.len() <= left {
            self.left.set(left - s.chars().count());
            return s;
        }
        match s.char_indices().nth(left) {
            Some((end, _)) => {
                self.left.set(0);
                self.cut.set(true);
                &s[..end]
            }
            None => {
                self.left.set(left - s.chars().count());
                s
            }
        }
    }

    /// Marks the document cut off, for a format that knows its length up front and reads only
    /// [`MAX_CHARS`] of it (.doc).
    pub fn cut(&self) {
        self.cut.set(true);
    }

    /// True once text was dropped: the parser can stop reading.
    pub fn spent(&self) -> bool {
        self.cut.get()
    }

    /// The parsed blocks, with the note under them if text was dropped.
    pub fn finish(self, blocks: Vec<Block>) -> Flowed {
        self.finish_in(blocks, &Palette::LIGHT)
    }

    /// [`finish`](Self::finish) for plain content, the note in `pal`'s colours.
    pub fn finish_in(self, mut blocks: Vec<Block>, pal: &Palette) -> Flowed {
        let capped = self.cut.get();
        if capped {
            blocks.push(Block::Para(capped_note(pal)));
        }
        Flowed { blocks, capped }
    }
}

/// Parsed blocks ready to lay out, and whether the budget cut the document off.
pub struct Flowed {
    pub blocks: Vec<Block>,
    pub capped: bool,
}

/// The note under a document the budget cut off.
pub fn capped_note(pal: &Palette) -> Para {
    let style = RunStyle { italic: Some(true), color: Some(pal.soft), ..RunStyle::default() };
    Para { inlines: vec![Inline::Text("Only the first part of this document is shown".to_string(), style)], before: 240, ..Para::default() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_cut_at_a_character_boundary() {
        let b = Budget::new(5);
        assert_eq!(b.text("ab"), "ab");
        assert!(!b.spent());
        assert_eq!(b.text("céde"), "céd");
        assert!(b.spent());
        assert_eq!(b.text("more"), "");
        assert!(!b.char());
    }

    #[test]
    fn exactly_full_is_not_cut() {
        let b = Budget::new(3);
        assert_eq!(b.text("é€x"), "é€x");
        assert!(!b.spent());
        let f = b.finish(Vec::new());
        assert!(!f.capped && f.blocks.is_empty());
    }

    #[test]
    fn chars_count_one_each() {
        let b = Budget::new(2);
        assert!(b.char() && b.char());
        assert!(!b.char());
        assert!(b.spent());
    }

    #[test]
    fn a_cut_document_ends_with_the_note() {
        let b = Budget::new(1);
        b.text("too long");
        let f = b.finish(Vec::new());
        assert!(f.capped);
        let [Block::Para(p)] = f.blocks.as_slice() else { panic!("one note paragraph") };
        assert!(matches!(&p.inlines[0], Inline::Text(t, _) if t.starts_with("Only the first part")));
    }
}
