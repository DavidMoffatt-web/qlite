//! The Fill / Fit toggle in the window's top-right corner, for documents with a
//! [`view_key`](super::Document::view_key). Two small segments, the active one lit. It is
//! dim until the mouse is over it, so it stays out of the way of the page under it.
//!
//! Plain text has the [`WrapButton`] in the same place: one segment, lit while lines wrap.

use crate::lang::t;

use super::{Align, Color, Frame, Rect, TextStyle, ViewMode, Viewport};

// Metrics at 96 dpi (the toggle does not zoom with the content).
const SEG_W: i32 = 34;
const SEG_H: i32 = 20;
const INSET: i32 = 8;
const FONT: i32 = 12;

/// (frame, unlit segment, lit segment, unlit text, lit text), dim and hovered.
const DIM: [Color; 5] = [Color::hex(0x3A3A3A), Color::hex(0x262626), Color::hex(0x4A4A4A), Color::hex(0x8A8A8A), Color::hex(0xC8C8C8)];
const LIT: [Color; 5] = [Color::hex(0x6A6A6A), Color::hex(0x2C2C2C), Color::hex(0x0067C0), Color::hex(0xD0D0D0), Color::WHITE];

/// Where the toggle was drawn, for hit-testing. Empty when there is none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ViewToggle {
    fill: Rect,
    fit: Rect,
}

impl ViewToggle {
    /// Where the toggle goes in `vp` (empty if the window is too small for it).
    pub fn place(vp: &Viewport) -> Self {
        let ui = vp.zoomed(1.0);
        let (w, h, inset) = (ui.px(SEG_W), ui.px(SEG_H), ui.px(INSET));
        if vp.width < 2 * w + 2 * inset + ui.px(80) || vp.height < h + 2 * inset {
            return ViewToggle::default();
        }
        let y = inset;
        let x = vp.width - inset - 2 * w;
        ViewToggle { fill: Rect::new(x, y, w, h), fit: Rect::new(x + w, y, w, h) }
    }

    /// The mode whose segment is under window point (`x`, `y`), if any.
    pub fn hit(&self, x: i32, y: i32) -> Option<ViewMode> {
        let inside = |r: &Rect| r.w > 0 && x >= r.x && x < r.right() && y >= r.y && y < r.bottom();
        if inside(&self.fill) {
            Some(ViewMode::Fill)
        } else if inside(&self.fit) {
            Some(ViewMode::Fit)
        } else {
            None
        }
    }

    pub fn is_empty(&self) -> bool {
        self.fill.w == 0
    }

    /// The toggle's left edge, or `None` when there is no toggle.
    pub fn left(&self) -> Option<i32> {
        (!self.is_empty()).then_some(self.fill.x)
    }

    /// Draws the toggle on top of `f`, `mode` lit, brighter while `hover`.
    pub fn draw(&self, f: &mut Frame, vp: &Viewport, mode: ViewMode, hover: bool) {
        if self.is_empty() {
            return;
        }
        let [edge, off_bg, on_bg, off_text, on_text] = if hover { LIT } else { DIM };
        let ui = vp.zoomed(1.0);
        let b = ui.px(1);
        let whole = Rect::new(self.fill.x, self.fill.y, self.fill.w + self.fit.w, self.fill.h);
        f.fill(Rect::new(whole.x - b, whole.y - b, whole.w + 2 * b, whole.h + 2 * b), edge);
        let style = TextStyle { align: Align::Center, ..TextStyle::sized(ui.px(FONT)) };
        let pad = (self.fill.h - ui.px(FONT)) / 2 - b;
        for (rect, which, label) in [(self.fill, ViewMode::Fill, t("Fill")), (self.fit, ViewMode::Fit, t("Fit"))] {
            let on = which == mode;
            f.fill(rect, if on { on_bg } else { off_bg });
            let text = Rect::new(rect.x, rect.y + pad.max(0), rect.w, rect.h - pad.max(0));
            f.text(text, label, style.colored(if on { on_text } else { off_text }));
        }
    }
}

const WRAP_W: i32 = 44;

/// Where the wrap button was drawn, for hit-testing. Empty when there is none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WrapButton {
    rect: Rect,
}

impl WrapButton {
    /// Where the button goes in `vp` (empty if the window is too small for it).
    pub fn place(vp: &Viewport) -> Self {
        let ui = vp.zoomed(1.0);
        let (w, h, inset) = (ui.px(WRAP_W), ui.px(SEG_H), ui.px(INSET));
        if vp.width < w + 2 * inset + ui.px(80) || vp.height < h + 2 * inset {
            return WrapButton::default();
        }
        WrapButton { rect: Rect::new(vp.width - inset - w, inset, w, h) }
    }

    /// True if window point (`x`, `y`) is on the button.
    pub fn hit(&self, x: i32, y: i32) -> bool {
        let r = &self.rect;
        r.w > 0 && x >= r.x && x < r.right() && y >= r.y && y < r.bottom()
    }

    /// The button's left edge, or `None` when there is no button.
    pub fn left(&self) -> Option<i32> {
        (self.rect.w > 0).then_some(self.rect.x)
    }

    /// Draws the button on top of `f`, lit while lines wrap (`on`), brighter while `hover`.
    pub fn draw(&self, f: &mut Frame, vp: &Viewport, on: bool, hover: bool) {
        let r = self.rect;
        if r.w == 0 {
            return;
        }
        let [edge, off_bg, on_bg, off_text, on_text] = if hover { LIT } else { DIM };
        let ui = vp.zoomed(1.0);
        let b = ui.px(1);
        f.fill(Rect::new(r.x - b, r.y - b, r.w + 2 * b, r.h + 2 * b), edge);
        f.fill(r, if on { on_bg } else { off_bg });
        let style = TextStyle { align: Align::Center, ..TextStyle::sized(ui.px(FONT)) };
        let pad = ((r.h - ui.px(FONT)) / 2 - b).max(0);
        f.text(Rect::new(r.x, r.y + pad, r.w, r.h - pad), t("Wrap"), style.colored(if on { on_text } else { off_text }));
    }
}
