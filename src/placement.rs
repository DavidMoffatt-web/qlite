//! Where the Preview window opens, as plain logic. The Viewer gathers the facts (the saved
//! placement, Explorer's window, the monitors) and moves its window to the answer.
//!
//! All rectangles are outer window rectangles in physical screen pixels, as a
//! per-monitor-DPI-aware process sees them.

use crate::settings::WindowRect;

/// The Preview's first-run size at 100% scaling; multiplied by the monitor's scale.
pub const DEFAULT_SIZE: (i32, i32) = (1100, 800);

/// How much of a saved window's title bar must be on some monitor for the window to be
/// reopened there (so a window can always be grabbed and moved).
const GRAB_WIDTH: i32 = 100;
const GRAB_HEIGHT: i32 = 30;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Monitor {
    /// The whole monitor.
    pub area: WindowRect,
    /// The monitor without the taskbar and docked bars.
    pub work: WindowRect,
    /// Monitor DPI / 96.
    pub scale: f32,
}

/// Where the Preview opens.
///
/// - `saved`: where the last Preview was left. Used as is while it is still on a monitor.
/// - Otherwise (first run, or that monitor is gone) it opens on the monitor that holds most
///   of `explorer` (the Explorer window the user pressed Space in), to the right of Explorer
///   if there is room, else to its left, else centred on that monitor.
/// - With no Explorer window (the desktop) it is centred on the primary monitor.
///
/// `monitors` lists the primary monitor first, and is never empty in practice; with none, a
/// default-sized window at the origin is returned.
pub fn place(saved: Option<WindowRect>, explorer: Option<WindowRect>, monitors: &[Monitor]) -> WindowRect {
    if let Some(saved) = saved {
        if monitors.iter().any(|m| grabbable(saved, m.work)) {
            return saved;
        }
    }
    let Some(primary) = monitors.first() else {
        return WindowRect { x: 0, y: 0, width: DEFAULT_SIZE.0, height: DEFAULT_SIZE.1 };
    };
    let monitor = explorer
        .and_then(|e| {
            monitors
                .iter()
                .map(|m| (overlap(e, m.area), m))
                .filter(|(a, _)| *a > 0)
                .max_by_key(|(a, _)| *a)
                .map(|(_, m)| m)
        })
        .unwrap_or(primary);
    let work = monitor.work;
    let width = ((DEFAULT_SIZE.0 as f32 * monitor.scale).round() as i32).min(work.width);
    let height = ((DEFAULT_SIZE.1 as f32 * monitor.scale).round() as i32).min(work.height);

    let centred = WindowRect {
        x: work.x + (work.width - width) / 2,
        y: work.y + (work.height - height) / 2,
        width,
        height,
    };
    let Some(e) = explorer else { return centred };
    let y = e.y.clamp(work.y, work.y + work.height - height);
    let right_room = work.x + work.width - (e.x + e.width);
    let left_room = e.x - work.x;
    if right_room >= width {
        WindowRect { x: e.x + e.width, y, width, height }
    } else if left_room >= width {
        WindowRect { x: e.x - width, y, width, height }
    } else {
        centred
    }
}

/// How far a new Preview steps down and right off a pinned window, at 100% scaling.
pub const CASCADE_STEP: i32 = 30;

/// Moves a new Preview's rectangle `at` off any pinned window sitting on the same spot, so
/// it doesn't cover it completely: `step` pixels down and right, as many times as it takes.
/// "The same spot" is a top-left corner within half a step, which covers a pinned window
/// nudged by a pixel or two.
pub fn cascade(mut at: WindowRect, pinned: &[WindowRect], step: i32) -> WindowRect {
    let near = (step / 2).max(1);
    // Each step can only clear one pinned window, so this always ends.
    for _ in 0..=pinned.len() {
        if !pinned.iter().any(|p| (p.x - at.x).abs() < near && (p.y - at.y).abs() < near) {
            break;
        }
        at.x += step;
        at.y += step;
    }
    at
}

/// Whether enough of `w`'s title bar lies inside `work` to grab it.
fn grabbable(w: WindowRect, work: WindowRect) -> bool {
    let (x0, x1) = (w.x.max(work.x), (w.x + w.width).min(work.x + work.width));
    let bar_bottom = w.y + GRAB_HEIGHT.min(w.height);
    let (y0, y1) = (w.y.max(work.y), bar_bottom.min(work.y + work.height));
    x1 - x0 >= GRAB_WIDTH && y1 - y0 >= GRAB_HEIGHT.min(w.height)
}

/// Area shared by two rectangles, 0 if they don't meet.
fn overlap(a: WindowRect, b: WindowRect) -> i64 {
    let w = (a.x + a.width).min(b.x + b.width) - a.x.max(b.x);
    let h = (a.y + a.height).min(b.y + b.height) - a.y.max(b.y);
    if w > 0 && h > 0 {
        w as i64 * h as i64
    } else {
        0
    }
}
