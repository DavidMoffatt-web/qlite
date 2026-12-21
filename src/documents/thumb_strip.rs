//! The strip of page thumbnails down the left of a paged Preview (PDF, slides, multi-page
//! TIFF): where each thumbnail goes, which are in view, which one a click is on, and how the
//! strip scrolls. Platform-free; the Preview draws it and the document draws each page small
//! ([`Document::draw_thumbnail`](super::Document::draw_thumbnail)).
//!
//! The strip lies just left of the content, at columns `-width..0` in the content's
//! coordinates (as the title bar lies above it), so the window moves the frame right by
//! `width` before painting. Only thumbnails in view are drawn, and the Preview draws them
//! after the pages, a few per paint (see `preview`), so they never hold up the page itself.

use super::{Rect, Viewport};

// Metrics at 96 dpi (the strip does not zoom with the content).
pub const WIDTH: i32 = 136;
const THUMB_W: i32 = 100;
const GAP: i32 = 14;
const TOP: i32 = 10;
/// The narrowest window that gets a strip: below this the page needs the room.
pub const MIN_WINDOW: i32 = 560;
/// A very tall page's thumbnail is cut at this many times its width.
const MAX_TALL: f32 = 2.0;
/// One wheel notch.
const WHEEL: i32 = 100;

/// The strip's state between paints.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Strip {
    /// 0 while there is no strip.
    width: i32,
    /// How far the strip is scrolled, in pixels.
    scroll: i32,
    /// The page last kept in view: when the content's page changes, the strip follows it.
    followed: Option<usize>,
    /// Thumbnails in view: page and where it goes, in content coordinates.
    slots: Vec<(usize, Rect)>,
    /// The whole strip's height and the window's, for the wheel's limits.
    total: i32,
    height: i32,
}

impl Strip {
    /// How wide the strip is in a window `width` wide with `pages` pages, or 0 for none.
    pub fn width_for(ui: &Viewport, width: i32, pages: Option<usize>) -> i32 {
        if pages.unwrap_or(0) < 2 || width < ui.px(MIN_WINDOW) {
            0
        } else {
            ui.px(WIDTH)
        }
    }

    /// No strip (a single page, a narrow window, thumbnails off, another document).
    pub fn clear(&mut self) {
        *self = Strip::default();
    }

    /// Lays out `pages` thumbnails (page shapes from `shape`) in a strip `width` wide beside a
    /// content area `height` high, following `current` (the page at the top of the content)
    /// when it changes. `ui` is the viewport at zoom 1, for the strip's metrics.
    pub fn layout(&mut self, ui: &Viewport, width: i32, height: i32, pages: usize, current: Option<usize>, shape: impl Fn(usize) -> Option<(f32, f32)>) {
        if width == 0 {
            return self.clear();
        }
        self.width = width;
        self.height = height;
        let (tw, gap, top) = (ui.px(THUMB_W), ui.px(GAP), ui.px(TOP));
        let x = -width + (width - tw) / 2;
        let heights: Vec<i32> = (0..pages)
            .map(|i| {
                let (w, h) = shape(i).unwrap_or((1.0, 1.0));
                let tall = (h / w.max(1e-3)).clamp(0.1, MAX_TALL);
                ((tw as f32 * tall).round() as i32).max(1)
            })
            .collect();
        self.total = top + heights.iter().map(|h| h + gap).sum::<i32>();
        // Follow the content's page when it moves on, so the current thumbnail stays in view.
        if current.is_some() && current != self.followed {
            self.followed = current;
            if let Some(c) = current {
                let at = top + heights[..c.min(pages)].iter().map(|h| h + gap).sum::<i32>();
                let h = heights.get(c).copied().unwrap_or(0);
                if at - gap < self.scroll {
                    self.scroll = at - top;
                } else if at + h + gap > self.scroll + height {
                    self.scroll = at + h + gap - height;
                }
            }
        }
        self.scroll = self.scroll.clamp(0, (self.total - height).max(0));
        self.slots.clear();
        let mut y = top - self.scroll;
        for (i, h) in heights.into_iter().enumerate() {
            if y >= height {
                break;
            }
            if y + h > 0 {
                self.slots.push((i, Rect::new(x, y, tw, h)));
            }
            y += h + gap;
        }
    }

    pub fn width(&self) -> i32 {
        self.width
    }

    /// Thumbnails in view, top to bottom.
    pub fn slots(&self) -> &[(usize, Rect)] {
        &self.slots
    }

    /// True if content point (`x`, `y`) is on the strip.
    pub fn on_strip(&self, x: i32, y: i32) -> bool {
        self.width > 0 && x < 0 && x >= -self.width && y >= 0
    }

    /// The page whose thumbnail is under content point (`x`, `y`).
    pub fn hit(&self, x: i32, y: i32) -> Option<usize> {
        if !self.on_strip(x, y) {
            return None;
        }
        self.slots.iter().find(|(_, r)| x >= r.x && x < r.right() && y >= r.y && y < r.bottom()).map(|(p, _)| *p)
    }

    /// A wheel turn over the strip: scrolls it (the content stays). True when it moved.
    pub fn wheel(&mut self, notches: i32, ui: &Viewport) -> bool {
        let before = self.scroll;
        self.scroll = (self.scroll - notches * ui.px(WHEEL)).clamp(0, (self.total - self.height).max(0));
        self.scroll != before
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ui() -> Viewport {
        Viewport::new(800, 600)
    }

    fn letter(_: usize) -> Option<(f32, f32)> {
        Some((612.0, 792.0))
    }

    #[test]
    fn only_paged_files_in_wide_windows_get_a_strip() {
        assert_eq!(Strip::width_for(&ui(), 800, Some(12)), WIDTH);
        assert_eq!(Strip::width_for(&ui(), 800, Some(1)), 0);
        assert_eq!(Strip::width_for(&ui(), 800, None), 0);
        assert_eq!(Strip::width_for(&ui(), 500, Some(12)), 0);
    }

    #[test]
    fn thumbnails_in_view_are_laid_out_and_hit() {
        let mut s = Strip::default();
        s.layout(&ui(), WIDTH, 600, 100, Some(0), letter);
        // 100 px wide letter pages are 129 px tall: four and a bit fit in 600 px.
        assert_eq!(s.slots().len(), 5);
        let (p, r) = s.slots()[1];
        assert_eq!(p, 1);
        assert!(r.x < 0 && r.right() <= 0, "left of the content");
        assert_eq!(s.hit(r.x + 5, r.y + 5), Some(1));
        assert_eq!(s.hit(r.x + 5, r.y - 2), None, "the gap between thumbnails");
        assert_eq!(s.hit(10, r.y + 5), None, "the content is not the strip");
    }

    #[test]
    fn the_strip_follows_the_page_and_the_wheel_moves_it_alone() {
        let mut s = Strip::default();
        s.layout(&ui(), WIDTH, 600, 100, Some(40), letter);
        assert!(s.slots().iter().any(|(p, _)| *p == 40), "page 41 is in view");
        // The wheel scrolls the strip; the same page doesn't pull it back.
        assert!(s.wheel(-10, &ui()));
        s.layout(&ui(), WIDTH, 600, 100, Some(40), letter);
        assert!(!s.slots().iter().any(|(p, _)| *p == 40));
        // A new page does.
        s.layout(&ui(), WIDTH, 600, 100, Some(41), letter);
        assert!(s.slots().iter().any(|(p, _)| *p == 41));
        // Never past either end.
        s.layout(&ui(), WIDTH, 600, 100, Some(0), letter);
        assert!(!s.wheel(5, &ui()));
        assert_eq!(s.slots()[0].0, 0);
    }
}
