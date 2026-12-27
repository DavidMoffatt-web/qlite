//! The shield in the window's top-right corner, left of the Pin button: whether this Preview
//! is protected by the AppContainer sandbox. A plain green shield when it is; a grey shield
//! crossed out in red when it isn't. While the mouse is over it, a hint below it says what
//! that means and, when it isn't protected, why.
//!
//! Drawn into the frame like the Pin button: fills only, no child window, no tooltip control,
//! no icon font, nothing to load.

use crate::{lang::t, tf};
use super::{Color, Frame, Measure, Rect, TextStyle, Viewport};

// Metrics at 96 dpi (the shield does not zoom with the content).
const W: i32 = 24;
const H: i32 = 20;
const INSET: i32 = 8;
/// Between the shield and the button to its right.
const GAP: i32 = 6;
/// The shield itself, inside the box.
const SHIELD_W: i32 = 12;
const SHIELD_H: i32 = 14;
const FONT: i32 = 12;
const HINT_PAD: i32 = 6;
/// The widest the hint grows, before it wraps.
const HINT_W: i32 = 340;

const BOX: [Color; 2] = [Color::hex(0x3A3A3A), Color::hex(0x262626)];
const BOX_HOVER: [Color; 2] = [Color::hex(0x6A6A6A), Color::hex(0x3A3A3A)];
const SAFE: Color = Color::hex(0x3FA45B);
const UNSAFE: Color = Color::hex(0x8A8A8A);
const CROSS: Color = Color::hex(0xE5484D);
const HINT: [Color; 2] = [Color::hex(0x202020), Color::hex(0xE8E8E8)];

/// How this Preview's process is protected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Protection {
    /// In the AppContainer: it reads only the file it was given.
    Contained,
    /// Locked down at low integrity but outside the AppContainer, for the reason given.
    LockedDown(String),
    /// Not locked down at all (`[security] sandbox = false`), for the reason given.
    Open(String),
}

impl Protection {
    pub fn protected(&self) -> bool {
        matches!(self, Protection::Contained)
    }

    /// What the hint says.
    pub fn hint(&self) -> String {
        let why = |why: &str| {
            let why = why.trim().trim_end_matches('.');
            if why.is_empty() { String::new() } else { tf!(" Why: {why}.", why) }
        };
        match self {
            Protection::Contained => t("Protected: this preview runs in the AppContainer sandbox. It can read only the file it shows, and can't reach your other files, the network or your programs.").to_string(),
            Protection::LockedDown(w) => tf!(
                "Not protected by the AppContainer sandbox. This preview can't change files, load add-ins or read the clipboard, but a harmful file could read your other files or use the network.{why}",
                why = why(w)
            ),
            Protection::Open(w) => tf!("Unprotected: this preview runs with your full rights, so a harmful file could do anything you can.{why}", why = why(w)),
        }
    }
}

/// Where the shield was drawn, for hit-testing. Empty when there is none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Shield {
    rect: Rect,
}

impl Shield {
    /// Where the shield goes in `vp`, its right edge at `right` (the Pin button's or toggle's
    /// left edge, or `None` for the window's right edge). Empty if the window is too small.
    pub fn place(vp: &Viewport, right: Option<i32>) -> Self {
        let ui = vp.zoomed(1.0);
        let (w, h, inset) = (ui.px(W), ui.px(H), ui.px(INSET));
        let right = match right {
            Some(x) => x - ui.px(GAP),
            None => vp.width - inset,
        };
        if right - w < inset + ui.px(80) || vp.height < h + 2 * inset {
            return Shield::default();
        }
        Shield { rect: Rect::new(right - w, inset, w, h) }
    }

    /// True if window point (`x`, `y`) is on the shield.
    pub fn hit(&self, x: i32, y: i32) -> bool {
        let r = &self.rect;
        r.w > 0 && x >= r.x && x < r.right() && y >= r.y && y < r.bottom()
    }

    pub fn is_empty(&self) -> bool {
        self.rect.w == 0
    }

    /// Draws the shield on top of `f` for `p`, brighter with the hint below while `hover`.
    pub fn draw(&self, f: &mut Frame, vp: &Viewport, p: &Protection, hover: bool, measure: &dyn Measure) {
        if self.is_empty() {
            return;
        }
        let ui = vp.zoomed(1.0);
        let b = ui.px(1);
        let r = self.rect;
        let [edge, bg] = if hover { BOX_HOVER } else { BOX };
        f.fill(Rect::new(r.x - b, r.y - b, r.w + 2 * b, r.h + 2 * b), edge);
        f.fill(r, bg);
        let (sw, sh) = (ui.px(SHIELD_W), ui.px(SHIELD_H));
        let (sx, sy) = (r.x + (r.w - sw) / 2, r.y + (r.h - sh) / 2);
        let color = if p.protected() { SAFE } else { UNSAFE };
        for (dy, inset) in shield_rows(sw, sh) {
            f.fill(Rect::new(sx + inset, sy + dy, sw - 2 * inset, 1), color);
        }
        if !p.protected() {
            let t = b.max(2);
            for (x, y) in cross_points(sw, sh) {
                f.fill(Rect::new(sx + x - t / 2, sy + y - t / 2, t, t), CROSS);
            }
        }
        if hover {
            draw_hint(f, &ui, r, &p.hint(), edge, measure);
        }
    }
}

/// The hint box under `r`, right-aligned, kept inside the window, wrapped to [`HINT_W`].
fn draw_hint(f: &mut Frame, ui: &Viewport, r: Rect, text: &str, edge: Color, measure: &dyn Measure) {
    let b = ui.px(1);
    let style = TextStyle::sized(ui.px(FONT)).colored(HINT[1]);
    let pad = ui.px(HINT_PAD);
    let max = ui.px(HINT_W).min(r.right() - ui.px(INSET) - 2 * pad).max(ui.px(80));
    let lines = wrap(text, max, &style, measure);
    let line_h = measure.line_height(&style);
    let w = lines.iter().map(|l| measure.text_width(l, &style)).max().unwrap_or(0) + 2 * pad;
    let h = line_h * lines.len() as i32 + pad;
    let x = (r.right() - w).max(ui.px(INSET));
    let y = r.bottom() + ui.px(4);
    f.fill(Rect::new(x - b, y - b, w + 2 * b, h + 2 * b), edge);
    f.fill(Rect::new(x, y, w, h), HINT[0]);
    for (i, line) in lines.into_iter().enumerate() {
        f.text(Rect::new(x + pad, y + pad / 2 + i as i32 * line_h, w - 2 * pad, line_h), line, style);
    }
}

/// `text` broken at spaces into lines no wider than `max` (a single longer word stays whole).
pub fn wrap(text: &str, max: i32, style: &TextStyle, measure: &dyn Measure) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let tried = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
        if !line.is_empty() && measure.text_width(&tried, style) > max {
            lines.push(std::mem::replace(&mut line, word.to_string()));
        } else {
            line = tried;
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

/// The shield's outline as one row per pixel: (row, inset from each side). Square-shouldered
/// for the top half, then narrowing to a point.
pub fn shield_rows(w: i32, h: i32) -> Vec<(i32, i32)> {
    let shoulder = h * 5 / 10;
    (0..h)
        .map(|y| {
            let inset = if y < shoulder { 0 } else { ((y - shoulder + 1) * (w / 2)) / (h - shoulder + 1) };
            (y, inset.min(w / 2 - 1).max(0))
        })
        .collect()
}

/// The points of the red X over an unprotected shield, from corner to corner of its box.
pub fn cross_points(w: i32, h: i32) -> Vec<(i32, i32)> {
    let n = h.max(w);
    (0..=n)
        .flat_map(|i| {
            let x = i * (w - 1) / n;
            let y = i * (h - 1) / n;
            [(x, y), (w - 1 - x, y)]
        })
        .collect()
}
