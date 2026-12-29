//! The character budget every flow format parses within, the note under a document it cut off,
//! and what "Show all" would cost there.
//!
//! A parser asks the budget for each piece of text before it keeps it, says where each line
//! ends ([`Budget::line`]), and stops reading once [`Budget::spent`] says so, so a huge file
//! costs no more than its first million characters. A line costs at least [`LINE_CHARS`]
//! characters, because a blank paragraph takes as much memory as a short one.
//! [`Budget::finish`] then adds the note and says the document is capped;
//! [`Budget::finish_offering`] also works out the "Show all" offer.

use crate::cut::Cut;
use std::cell::Cell;

use super::{Block, Inline, Para, RunStyle};
use crate::documents::show_all::{self, AllCost};
use crate::documents::theme::Palette;

/// Most characters a flow shows (about 400 pages), so the laid-out flow stays within the RAM
/// budget. Each email body has its own.
pub const MAX_CHARS: usize = 1_000_000;

/// Most characters a flow shows after "Show all" (about 6,000 pages).
pub const ALL_CHARS: usize = 16_000_000;

/// The least a line costs, in characters: a paragraph, a line break, a rule or an empty table
/// cell is a block of memory however little it says.
pub const LINE_CHARS: usize = 16;

/// Memory a shown character of running text takes at its peak while parsed and laid out,
/// for what "Show all" may cost (measured at about 6 on a long RTF; Word's many runs cost more).
pub const CHAR_BYTES: u64 = 8;

/// The same for cards (calendars, contacts, slides), whose short lines each make a table
/// row: measured at about 35 on a calendar and 45 on an address book.
pub const CARD_CHAR_BYTES: u64 = 40;

/// Memory a character's worth of a short line takes: what [`LINE_CHARS`] adds to it stands
/// for its paragraph (measured at about 430 bytes for a one-letter line).
const SHORT_CHAR_BYTES: u64 = 27;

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

/// Characters still to be shown, and where the current line stands. It counts through a shared reference (`Cell`), so a parser
/// walking a tree with `&self` can still charge it.
pub struct Budget {
    limit: usize,
    left: Cell<usize>,
    cut: Cell<bool>,
    /// Characters of text kept, without what short lines were charged on top.
    chars: Cell<usize>,
    /// `chars` where the current line began.
    line_from: Cell<usize>,
    /// Opened with "Show all": there is no more to offer.
    all: bool,
}

impl Default for Budget {
    fn default() -> Self {
        Budget::new(MAX_CHARS)
    }
}

impl Budget {
    pub fn new(limit: usize) -> Self {
        Budget { limit, left: Cell::new(limit), cut: Cell::new(false), chars: Cell::new(0), line_from: Cell::new(0), all: false }
    }

    /// [`MAX_CHARS`], or with `show_all` [`ALL_CHARS`].
    pub fn for_all(show_all: bool) -> Self {
        Budget { all: show_all, ..Budget::new(if show_all { ALL_CHARS } else { MAX_CHARS }) }
    }

    /// Characters charged so far, short lines at [`LINE_CHARS`].
    pub fn used(&self) -> usize {
        self.limit - self.left.get()
    }

    /// Characters of text kept so far.
    pub fn chars(&self) -> usize {
        self.chars.get()
    }

    /// Takes `n` characters of text, which fit.
    fn take(&self, n: usize) {
        self.left.set(self.left.get() - n);
        self.chars.set(self.chars.get() + n);
    }

    /// Charges one character. False if it doesn't fit: drop it, and stop reading.
    pub fn char(&self) -> bool {
        match self.left.get() {
            0 => {
                self.cut.set(true);
                false
            }
            _ => {
                self.take(1);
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
            self.take(s.chars().count());
            return s;
        }
        match s.char_indices().nth(left) {
            Some((end, _)) => {
                self.take(left);
                self.cut.set(true);
                s.cut(..end)
            }
            None => {
                self.take(s.chars().count());
                s
            }
        }
    }

    /// Ends a line: a paragraph, a line break, a rule, or a table cell or row with nothing in
    /// it. One shorter than [`LINE_CHARS`] is charged up to that. The line itself is kept even
    /// when it spends the budget: the parser stops at the next.
    pub fn line(&self) {
        let short = LINE_CHARS.saturating_sub(self.chars.get() - self.line_from.get());
        self.line_from.set(self.chars.get());
        let left = self.left.get();
        if short > left {
            self.cut.set(true);
        }
        self.left.set(left.saturating_sub(short));
    }

    /// [`text`](Self::text) for text of many lines, each charged as one.
    pub fn lines<'a>(&self, s: &'a str) -> &'a str {
        let mut end = 0;
        for line in s.split_inclusive('\n') {
            if self.spent() {
                break;
            }
            end += self.text(line).len();
            self.line();
        }
        s.cut(..end)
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

    /// [`finish`](Self::finish) for a document that offers "Show all" when it was cut off (and
    /// wasn't opened with it). What that costs goes by the share of the source read: `read` of
    /// `total`, in whatever the format counts (bytes, or characters).
    pub fn finish_offering(self, blocks: Vec<Block>, read: usize, total: usize) -> Flowed {
        let offer = (self.spent() && !self.all).then(|| {
            let used = self.used();
            cost(used, more_by_share(used, read, total), self.char_bytes())
        });
        Flowed { offer, ..self.finish(blocks) }
    }

    /// Memory a charged character took in this document: more the shorter its lines are.
    fn char_bytes(&self) -> u64 {
        let (used, chars) = (self.used().max(1) as u64, self.chars() as u64);
        (chars * CHAR_BYTES + (used - chars.min(used)) * SHORT_CHAR_BYTES).div_ceil(used)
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
    fn a_line_costs_at_least_sixteen_characters() {
        let b = Budget::new(100);
        b.line();
        assert_eq!((b.used(), b.chars()), (16, 0), "a blank line");
        b.text("four");
        b.line();
        assert_eq!((b.used(), b.chars()), (32, 4), "a short line");
        b.text("a line of twenty-one!");
        b.line();
        assert_eq!((b.used(), b.chars()), (53, 25), "a longer one costs its text");
    }

    #[test]
    fn blank_lines_spend_the_budget() {
        let b = Budget::new(40);
        b.line();
        b.line();
        assert!(!b.spent());
        b.line();
        assert!(b.spent());
        assert_eq!(b.used(), 40);
        // Exactly full is not cut.
        let b = Budget::new(32);
        b.line();
        b.line();
        assert!(!b.spent());
    }

    #[test]
    fn text_of_many_lines_is_charged_by_line() {
        let b = Budget::new(40);
        assert_eq!(b.lines("a\nb\nc\nd\n"), "a\nb\nc\n");
        assert!(b.spent());
        let b = Budget::new(48);
        assert_eq!(b.lines("a\n\nlast"), "a\n\nlast");
        assert!(!b.spent());
    }

    #[test]
    fn a_cut_document_offers_the_rest_by_the_share_read() {
        let full = |show_all| {
            let b = Budget::for_all(show_all);
            b.text(&"x".repeat(ALL_CHARS + 1));
            b
        };
        let f = full(false).finish_offering(Vec::new(), 1_000, 3_000);
        assert_eq!(f.offer, Some(AllCost::About(2 * MAX_CHARS as u64 * CHAR_BYTES)));
        // How much more there is isn't known: up to the ceiling.
        let f = full(false).finish_offering(Vec::new(), 0, 0);
        assert_eq!(f.offer, Some(AllCost::UpTo((ALL_CHARS - MAX_CHARS) as u64 * CHAR_BYTES)));
        // Already chosen, or nothing cut: no offer.
        assert_eq!(full(true).finish_offering(Vec::new(), 1_000, 3_000).offer, None);
        assert_eq!(Budget::default().finish_offering(Vec::new(), 1, 1).offer, None);
    }

    #[test]
    fn short_lines_cost_more_a_character() {
        let b = Budget::default();
        while !b.spent() {
            b.char();
            b.line();
        }
        let f = b.finish_offering(Vec::new(), 1, 2);
        let Some(AllCost::About(bytes)) = f.offer else { panic!("an offer") };
        assert!(bytes > 20 * MAX_CHARS as u64, "{bytes}");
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
