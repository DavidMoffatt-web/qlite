//! "Show all" for a preview that stops short of the end of its file (a sheet at its row cap,
//! a calendar at its first events, a long Word document at its first million characters).
//!
//! Previews stay fast and small by default. A document that stopped at a cap says so through
//! [`Document::show_all`](super::Document::show_all), with what reading the rest would cost,
//! and the Preview shows a button at the bottom: "Show all, may use about 300 MB". Past
//! [`ASK_OVER`] a click asks first. "Show all" opens the file again with
//! [`OpenContext::show_all`](super::OpenContext::show_all) set, for that preview only: the
//! next file opens capped as before.
//!
//! The button is drawn into the frame like the Pin button: no child window, nothing to load.

use crate::{lang::t, tf};
use super::{Align, Color, Document, Frame, Measure, Rect, TextStyle, Viewport};

/// "Show all" asks first when it may use more than this.
pub const ASK_OVER: u64 = 200 << 20;

/// What "Show all" would cost in memory, on top of what the preview uses now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AllCost {
    /// About this many bytes, worked out from what was read and how much more there is.
    About(u64),
    /// At most this many bytes: how much more there is isn't known up front, and "Show all"
    /// stops at a ceiling.
    UpTo(u64),
}

impl AllCost {
    pub fn bytes(self) -> u64 {
        match self {
            AllCost::About(b) | AllCost::UpTo(b) => b,
        }
    }

    /// True if a click asks before reading the rest.
    pub fn asks(self) -> bool {
        self.bytes() > ASK_OVER
    }

    /// "about 300 MB" or "up to 1.5 GB".
    pub fn amount(self) -> String {
        let size = size_text(self.bytes());
        match self {
            AllCost::About(_) => tf!("about {size}", size),
            AllCost::UpTo(_) => tf!("up to {size}", size),
        }
    }

    /// The button's label: "Show all, may use about 300 MB".
    pub fn label(self) -> String {
        tf!("Show all, may use {amount}", amount = self.amount())
    }

    /// The question asked before reading the rest.
    pub fn question(self) -> String {
        tf!("Showing all of it may use {amount} of memory.", amount = self.amount())
    }
}

/// `bytes` as MB (rounded up, at least 1) or, from 1 GB, GB to one decimal.
pub fn size_text(bytes: u64) -> String {
    const MB: u64 = 1 << 20;
    if bytes < 1024 * MB {
        format!("{} MB", bytes.div_ceil(MB).max(1))
    } else {
        let tenths = (bytes * 10).div_ceil(1024 * MB);
        match tenths % 10 {
            0 => format!("{} GB", tenths / 10),
            t => format!("{}.{t} GB", tenths / 10),
        }
    }
}

/// `per_item` bytes for each of `items` more, as an [`AllCost::About`], or, when how many more
/// isn't known, `ceiling` items' worth as an [`AllCost::UpTo`]. Never more than `ceiling`
/// items: "Show all" stops there.
pub fn cost_of(items: Option<u64>, per_item: u64, ceiling: u64) -> AllCost {
    match items {
        Some(n) => AllCost::About(n.min(ceiling).saturating_mul(per_item)),
        None => AllCost::UpTo(ceiling.saturating_mul(per_item)),
    }
}

/// `doc` (a File card saying a file is too large to preview quickly), offering "Show all" at
/// `cost`.
pub fn offering(doc: Box<dyn Document>, cost: AllCost) -> Box<dyn Document> {
    Box::new(Offering { doc, cost })
}

struct Offering {
    doc: Box<dyn Document>,
    cost: AllCost,
}

impl Document for Offering {
    fn kind(&self) -> &'static str {
        self.doc.kind()
    }

    fn front(&self) -> Option<&dyn Document> {
        Some(self.doc.as_ref())
    }

    fn front_mut(&mut self) -> Option<&mut dyn Document> {
        Some(self.doc.as_mut())
    }

    fn view(&mut self, vp: &Viewport, m: &dyn Measure) -> Frame {
        self.doc.view(vp, m)
    }

    fn show_all(&self) -> Option<AllCost> {
        Some(self.cost)
    }
}

// Metrics at 96 dpi (the button does not zoom with the content).
const H: i32 = 24;
const INSET: i32 = 10;
const PAD: i32 = 10;
const GAP: i32 = 6;
const FONT: i32 = 12;

const EDGE: Color = Color::hex(0x5A5A5A);
const BACK: Color = Color::hex(0x2B2B2B);
const BACK_HOVER: Color = Color::hex(0x3F3F3F);
const ACCENT: Color = Color::hex(0x0067C0);
const ACCENT_HOVER: Color = Color::hex(0x1A7FD4);

/// What a click on the bar does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    /// The "Show all" button (ask first, or read the rest), or "Show all" under the question.
    ShowAll,
    /// "Cancel" under the question.
    Cancel,
    /// The bar around them: nothing, but the click goes no further.
    Bar,
}

/// The bar as last drawn, for hit-testing. Empty when there is none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ShowAllBar {
    bar: Rect,
    yes: Rect,
    no: Rect,
}

fn inside(r: Rect, x: i32, y: i32) -> bool {
    r.w > 0 && x >= r.x && x < r.right() && y >= r.y && y < r.bottom()
}

impl ShowAllBar {
    /// What window point (`x`, `y`) is on, if anything.
    pub fn hit(&self, x: i32, y: i32) -> Option<Hit> {
        if inside(self.yes, x, y) {
            Some(Hit::ShowAll)
        } else if inside(self.no, x, y) {
            Some(Hit::Cancel)
        } else if inside(self.bar, x, y) {
            Some(Hit::Bar)
        } else {
            None
        }
    }

    pub fn is_empty(&self) -> bool {
        self.bar.w == 0
    }

    /// Draws the bar bottom centre in `vp`, its bottom edge at `bottom` (the top of a sheet's
    /// tab strip, or the window's bottom): the button, or with `asking` the question with
    /// "Show all" and "Cancel". `hover` lights what the mouse is on. Nothing is drawn in a
    /// window too small for it.
    pub fn draw(f: &mut Frame, vp: &Viewport, bottom: i32, cost: AllCost, asking: bool, hover: Option<Hit>, m: &dyn Measure) -> ShowAllBar {
        let ui = vp.zoomed(1.0);
        let (h, inset, pad, gap, b) = (ui.px(H), ui.px(INSET), ui.px(PAD), ui.px(GAP), ui.px(1));
        let style = TextStyle::sized(ui.px(FONT)).colored(Color::WHITE);
        let width = |s: &str| m.text_width(s, &style) + 2 * pad;
        let (question, yes_label, no_label) = if asking { (Some(cost.question()), t("Show all").to_string(), Some(t("Cancel"))) } else { (None, cost.label(), None) };
        let q_w = question.as_deref().map_or(0, |q| m.text_width(q, &style) + gap);
        let yes_w = width(&yes_label);
        let no_w = no_label.map_or(0, |n| width(n) + gap);
        let w = q_w + yes_w + no_w + 2 * gap;
        let top = bottom - inset - h - 2 * gap;
        if w + 2 * inset > vp.width || top < inset {
            return ShowAllBar::default();
        }
        let bar = Rect::new((vp.width - w) / 2, top, w, h + 2 * gap);
        f.fill(Rect::new(bar.x - b, bar.y - b, bar.w + 2 * b, bar.h + 2 * b), EDGE);
        f.fill(bar, BACK);
        let text_y = |r: Rect| Rect::new(r.x, r.y + (r.h - m.line_height(&style)) / 2, r.w, r.h);
        let mut x = bar.x + gap;
        if let Some(q) = &question {
            let r = Rect::new(x, bar.y + gap, q_w - gap, h);
            f.text(text_y(r), q.clone(), style);
            x += q_w;
        }
        let yes = Rect::new(x, bar.y + gap, yes_w, h);
        f.fill(yes, if hover == Some(Hit::ShowAll) { ACCENT_HOVER } else { ACCENT });
        f.text(text_y(yes), yes_label, TextStyle { align: Align::Center, ..style });
        let mut no = Rect::default();
        if let Some(n) = no_label {
            no = Rect::new(yes.right() + gap, bar.y + gap, no_w - gap, h);
            f.fill(no, if hover == Some(Hit::Cancel) { BACK_HOVER } else { BACK });
            f.fill(Rect::new(no.x, no.bottom() - b, no.w, b), EDGE);
            f.text(text_y(no), n, TextStyle { align: Align::Center, ..style });
        }
        ShowAllBar { bar, yes, no }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_as_mb_or_gb() {
        assert_eq!(size_text(1), "1 MB");
        assert_eq!(size_text(300 << 20), "300 MB");
        assert_eq!(size_text((300 << 20) + 1), "301 MB");
        assert_eq!(size_text(1 << 30), "1 GB");
        assert_eq!(size_text(3 << 29), "1.5 GB");
    }

    #[test]
    fn labels_say_the_cost() {
        assert_eq!(AllCost::About(300 << 20).label(), "Show all, may use about 300 MB");
        assert_eq!(AllCost::UpTo(1 << 30).label(), "Show all, may use up to 1 GB");
    }

    #[test]
    fn asks_only_past_200_mb() {
        assert!(!AllCost::About(200 << 20).asks());
        assert!(AllCost::About((200 << 20) + 1).asks());
        assert!(AllCost::UpTo(1 << 30).asks());
    }

    #[test]
    fn cost_stops_at_the_ceiling() {
        assert_eq!(cost_of(Some(10), 100, 1000), AllCost::About(1000));
        assert_eq!(cost_of(Some(10_000), 100, 1000), AllCost::About(100_000));
        assert_eq!(cost_of(None, 100, 1000), AllCost::UpTo(100_000));
    }
}
