//! The character budget every flow format parses within, and the note under a document it
//! cut off.
//!
//! A parser asks the budget for each piece of text before it keeps it, and stops reading once
//! [`Budget::spent`] says so, so a huge file costs no more than its first million characters.
//! [`Budget::finish`] then adds the note and says the document is capped.

use std::cell::Cell;

use super::{Block, Inline, Para, RunStyle};
use crate::documents::show_all::{self, AllCost};
use crate::documents::theme::Palette;

/// Most characters a flow shows (about 400 pages), so the laid-out flow stays within the RAM
/// budget. Each email body has its own.
pub const MAX_CHARS: usize = 1_000_000;

/// Most characters a flow shows after "Show all" (about 6,000 pages).
pub const ALL_CHARS: usize = 16_000_000;

/// Memory a shown character of running text takes at its peak while parsed and laid out,
/// for what "Show all" may cost (measured at about 6 on a long RTF; Word's many runs cost more).
pub const CHAR_BYTES: u64 = 8;

/// The same for cards (calendars, contacts, slides), whose short lines each make a table
/// row: measured at about 35 on a calendar and 45 on an address book.
pub const CARD_CHAR_BYTES: u64 = 40;

/// The budget for a document opened with or without "Show all".
pub fn limit(show_all: bool) -> usize {
    if show_all {
        ALL_CHARS
    } else {
        MAX_CHARS
    }
}

/// What "Show all" may cost a flow that showed `shown` characters, with about `more` more
/// to come (`None`: not known), at `per_char` bytes a character.
pub fn cost(shown: usize, more: Option<u64>, per_char: u64) -> AllCost {
    show_all::cost_of(more.filter(|&n| n > 0), per_char, ALL_CHARS.saturating_sub(shown) as u64)
}

/// About how many more characters a source holds when `used` characters came from its first
/// `read` bytes of `total`.
pub fn more_by_share(used: usize, read: usize, total: usize) -> Option<u64> {
    if read == 0 || read >= total {
        return None;
    }
    Some((used as u128 * (total - read) as u128 / read as u128) as u64)
}

/// Characters still to be shown. It counts through a shared reference (`Cell`), so a parser
/// walking a tree with `&self` can still charge it.
pub struct Budget {
    limit: usize,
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
        Budget { limit, left: Cell::new(limit), cut: Cell::new(false) }
    }

    /// [`MAX_CHARS`], or with `show_all` [`ALL_CHARS`].
    pub fn for_all(show_all: bool) -> Self {
        Budget::new(limit(show_all))
    }

    /// Characters charged so far.
    pub fn used(&self) -> usize {
        self.limit - self.left.get()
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
        Flowed { blocks, capped, offer: None }
    }
}

/// Parsed blocks ready to lay out, and whether the budget cut the document off.
pub struct Flowed {
    pub blocks: Vec<Block>,
    pub capped: bool,
    /// For a document cut off: what "Show all" would cost (see [`cost`]). `None` when it
    /// isn't offered (inside an email, or already chosen).
    pub offer: Option<AllCost>,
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
