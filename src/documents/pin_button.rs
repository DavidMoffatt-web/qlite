//! The Pin button in the window's top-right corner (left of the Fill / Fit toggle when there
//! is one), so a Preview can be pinned without knowing the P key. It reads "Pin", dim until the
//! mouse is over it, and "Pinned", lit, while the window is pinned. While the mouse is over it,
//! a one-line hint below it names what a click does and the key.
//!
//! Drawn into the frame like the toggle: no child window, no tooltip control, nothing to load.

use crate::{lang::t, phrase};
use super::{Align, Color, Frame, Measure, Rect, TextStyle, Viewport};

// Metrics at 96 dpi (the button does not zoom with the content).
const W: i32 = 52;
const H: i32 = 20;
const INSET: i32 = 8;
/// Between the button and the Fill / Fit toggle.
const GAP: i32 = 6;
const FONT: i32 = 12;
const HINT_PAD: i32 = 6;

/// (edge, background, text) unpinned dim, unpinned hovered, pinned, pinned hovered.
const DIM: [Color; 3] = [Color::hex(0x3A3A3A), Color::hex(0x262626), Color::hex(0xC8C8C8)];
const HOVER: [Color; 3] = [Color::hex(0x6A6A6A), Color::hex(0x3A3A3A), Color::WHITE];
const ON: [Color; 3] = [Color::hex(0x3A3A3A), Color::hex(0x0067C0), Color::WHITE];
const ON_HOVER: [Color; 3] = [Color::hex(0x6A6A6A), Color::hex(0x1A7FD4), Color::WHITE];
const HINT: [Color; 2] = [Color::hex(0x202020), Color::hex(0xE8E8E8)];

/// What the hint says, unpinned and pinned.
pub const PIN_HINT: &str = phrase!("Keep this preview open (P)");
pub const UNPIN_HINT: &str = phrase!("Unpin (P)");

/// Where the button was drawn, for hit-testing. Empty when there is none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PinButton {
    rect: Rect,
}

impl PinButton {
    /// Where the button goes in `vp`, its right edge at `right` (the toggle's left edge, or
    /// `None` for the window's right edge). Empty if the window is too small for it.
    pub fn place(vp: &Viewport, right: Option<i32>) -> Self {
        let ui = vp.zoomed(1.0);
        let (w, h, inset) = (ui.px(W), ui.px(H), ui.px(INSET));
        let right = match right {
            Some(x) => x - ui.px(GAP),
            None => vp.width - inset,
        };
        if right - w < inset + ui.px(80) || vp.height < h + 2 * inset {
            return PinButton::default();
        }
        PinButton { rect: Rect::new(right - w, inset, w, h) }
    }

    /// True if window point (`x`, `y`) is on the button.
    pub fn hit(&self, x: i32, y: i32) -> bool {
        let r = &self.rect;
        r.w > 0 && x >= r.x && x < r.right() && y >= r.y && y < r.bottom()
    }

    pub fn is_empty(&self) -> bool {
        self.rect.w == 0
    }

    /// The button's left edge, or `None` when there is no button.
    pub fn left(&self) -> Option<i32> {
        (!self.is_empty()).then_some(self.rect.x)
    }

    /// Draws the button on top of `f`: "Pinned" and lit while `pinned`, brighter while `hover`,
    /// with the hint below it while `hover`.
    pub fn draw(&self, f: &mut Frame, vp: &Viewport, pinned: bool, hover: bool, measure: &dyn Measure) {
        if self.is_empty() {
            return;
        }
        let [edge, bg, ink] = match (pinned, hover) {
            (false, false) => DIM,
            (false, true) => HOVER,
            (true, false) => ON,
            (true, true) => ON_HOVER,
        };
        let ui = vp.zoomed(1.0);
        let b = ui.px(1);
        let r = self.rect;
        f.fill(Rect::new(r.x - b, r.y - b, r.w + 2 * b, r.h + 2 * b), edge);
        f.fill(r, bg);
        let style = TextStyle { align: Align::Center, ..TextStyle::sized(ui.px(FONT)) };
        let pad = ((r.h - ui.px(FONT)) / 2 - b).max(0);
        let label = if pinned { t("Pinned") } else { t("Pin") };
        f.text(Rect::new(r.x, r.y + pad, r.w, r.h - pad), label, style.colored(ink));
        if hover {
            let hint = t(if pinned { UNPIN_HINT } else { PIN_HINT });
            let style = TextStyle::sized(ui.px(FONT)).colored(HINT[1]);
            let pad = ui.px(HINT_PAD);
            let w = measure.text_width(hint, &style) + 2 * pad;
            let h = measure.line_height(&style) + pad;
            // Right-aligned under the button, kept inside the window.
            let x = (r.right() - w).max(ui.px(INSET));
            let y = r.bottom() + ui.px(4);
            f.fill(Rect::new(x - b, y - b, w + 2 * b, h + 2 * b), edge);
            f.fill(Rect::new(x, y, w, h), HINT[0]);
            f.text(Rect::new(x + pad, y + pad / 2, w - 2 * pad, h - pad / 2), hint, style);
        }
    }
}
