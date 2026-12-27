//! The scrollbars at a Preview's right and bottom edges, for content bigger than the window:
//! slim lines that widen while the mouse is near, with a thumb to drag. Platform-free; they
//! are drawn over the content, so they take no room from it. Buttons and sheet tabs lie on top.

use crate::documents::{theme, Color, Frame, Rect, Size, Viewport};

// Metrics at 96 dpi (the bars do not zoom with the content).
/// How near the edge the mouse widens a bar, and how wide it then is.
const WIDE: i32 = 16;
const SLIM: i32 = 4;
/// Between a slim bar and the window's edge.
const EDGE: i32 = 2;
/// The shortest thumb, so that it stays easy to grab in a long file.
const MIN_THUMB: i32 = 48;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Axis {
    Down,
    Across,
}

/// One bar, along its axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Bar {
    /// The whole bar at its wide size: where the mouse is on it.
    zone: Rect,
    track: i32,
    thumb: i32,
    /// The furthest the content scrolls, and where it is.
    max: i32,
    scroll: i32,
}

impl Bar {
    fn new(zone: Rect, track: i32, view: i32, extent: i32, scroll: i32, min_thumb: i32) -> Option<Bar> {
        let max = extent.saturating_sub(view);
        if max <= 0 || track <= min_thumb {
            return None;
        }
        let share = i64::from(track) * i64::from(view) / i64::from(extent);
        let thumb = (share as i32).clamp(min_thumb, track - 1);
        Some(Bar { zone, track, thumb, max, scroll: scroll.clamp(0, max) })
    }

    /// Where the thumb starts, from the start of the track.
    fn thumb_at(&self) -> i32 {
        (i64::from(self.track - self.thumb) * i64::from(self.scroll) / i64::from(self.max)) as i32
    }

    /// The scroll position that puts the thumb's start at `at`.
    fn scroll_for(&self, at: i32) -> i32 {
        let room = self.track - self.thumb;
        (i64::from(at.clamp(0, room)) * i64::from(self.max) / i64::from(room)) as i32
    }
}

/// The bars' state between paints.
#[derive(Clone, Copy, Debug, Default)]
pub struct Scrollbars {
    down: Option<Bar>,
    across: Option<Bar>,
    /// The bar the mouse is near.
    near: Option<Axis>,
    /// The thumb being dragged, and how far into it the mouse took hold.
    held: Option<(Axis, i32)>,
}

impl Scrollbars {
    fn bar(&self, axis: Axis) -> Option<Bar> {
        match axis {
            Axis::Down => self.down,
            Axis::Across => self.across,
        }
    }

    fn at(&self, x: i32, y: i32) -> Option<Axis> {
        let on = |axis: &Axis| self.bar(*axis).is_some_and(|b| x >= b.zone.x && x < b.zone.right() && y >= b.zone.y && y < b.zone.bottom());
        [Axis::Down, Axis::Across].into_iter().find(on)
    }

    /// True if content point (`x`, `y`) is on a bar.
    pub fn over(&self, x: i32, y: i32) -> bool {
        self.at(x, y).is_some()
    }

    /// True while a thumb is dragged.
    pub fn held(&self) -> bool {
        self.held.is_some()
    }

    /// The mouse is at (`x`, `y`). True when a bar widens or slims (the window repaints).
    pub fn hover(&mut self, x: i32, y: i32) -> bool {
        let near = self.at(x, y);
        std::mem::replace(&mut self.near, near) != near
    }

    /// A press at (`x`, `y`): takes hold of the thumb there, or brings it to the mouse from
    /// elsewhere on the bar. Where `vp` scrolls to; `None` off the bars.
    pub fn press(&mut self, vp: &Viewport, x: i32, y: i32) -> Option<Viewport> {
        let axis = self.at(x, y)?;
        let bar = self.bar(axis)?;
        let into = along(axis, x, y) - bar.thumb_at();
        let on_thumb = (0..bar.thumb).contains(&into);
        self.near = Some(axis);
        self.held = Some((axis, if on_thumb { into } else { bar.thumb / 2 }));
        if on_thumb { Some(*vp) } else { self.drag(vp, x, y) }
    }

    /// The mouse at (`x`, `y`) with a thumb held: where `vp` scrolls to.
    pub fn drag(&mut self, vp: &Viewport, x: i32, y: i32) -> Option<Viewport> {
        let (axis, into) = self.held?;
        self.near = self.at(x, y);
        let to = self.bar(axis)?.scroll_for(along(axis, x, y) - into);
        Some(match axis {
            Axis::Down => vp.scrolled(vp.scroll_x, to),
            Axis::Across => vp.scrolled(to, vp.scroll_y),
        })
    }

    /// The button went up. True when a bar slims (the window repaints).
    pub fn release(&mut self) -> bool {
        self.held.take().is_some_and(|(axis, _)| self.near != Some(axis))
    }

    /// Lays the bars out for content of size `extent` seen through `vp`, above `bottom` (the
    /// top of the sheet tabs, or the window's end), and draws them.
    pub fn draw(&mut self, frame: &mut Frame, vp: &Viewport, extent: Size, bottom: i32) {
        let ui = vp.zoomed(1.0);
        let (wide, min) = (ui.px(WIDE), ui.px(MIN_THUMB));
        let across = Rect::new(0, bottom - wide, vp.width, wide);
        self.across = Bar::new(across, across.w, vp.width, extent.width, vp.scroll_x, min);
        // The corner belongs to the bar across.
        let end = if self.across.is_some() { across.y } else { bottom };
        let down = Rect::new(vp.width - wide, 0, wide, end);
        self.down = Bar::new(down, down.h, vp.height, extent.height, vp.scroll_y, min);

        let dark = theme::is_dark();
        let track = Color::hex(if dark { 0x2B2B2B } else { 0xEDEDED });
        for axis in [Axis::Down, Axis::Across] {
            let Some(bar) = self.bar(axis) else { continue };
            let held = self.held.is_some_and(|(a, _)| a == axis);
            let (inset, thick) = if held || self.near == Some(axis) {
                frame.fill(bar.zone, track);
                (ui.px(EDGE), wide - 2 * ui.px(EDGE))
            } else {
                (wide - ui.px(EDGE) - ui.px(SLIM), ui.px(SLIM))
            };
            let color = match (held, dark) {
                (false, _) => Color::hex(0x8A8A8A), // seen on white pages and dark text alike
                (true, true) => Color::hex(0xB8B8B8),
                (true, false) => Color::hex(0x606060),
            };
            let (at, z) = (bar.thumb_at(), bar.zone);
            let thumb = match axis {
                Axis::Down => Rect::new(z.x + inset, at, thick, bar.thumb),
                Axis::Across => Rect::new(at, z.y + inset, bar.thumb, thick),
            };
            frame.fill(thumb, color);
        }
    }

    /// Another document came up: nothing is held any more.
    pub fn let_go(&mut self) {
        self.held = None;
    }
}

fn along(axis: Axis, x: i32, y: i32) -> i32 {
    match axis {
        Axis::Down => y,
        Axis::Across => x,
    }
}
