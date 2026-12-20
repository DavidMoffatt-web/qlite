// SPDX-License-Identifier: GPL-3.0-or-later
// qlite - minimal-RAM file previewer for Windows. Copyright (C) 2026 qlite contributors. See LICENSE.

//! Turns wheel deltas into whole notches. A mouse sends 120 per notch, but precision
//! touchpads and smooth-scrolling mice send smaller deltas (often 30 or less), so each
//! message alone would round to nothing. Windows' advice: add them up, act once per full
//! 120 and keep the rest for the next message.

/// One wheel notch, Windows' `WHEEL_DELTA`.
pub const NOTCH: i32 = 120;

/// What a wheel message does. Each keeps its own rest, so a part notch of scrolling
/// never turns into a zoom step when Ctrl goes down.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WheelUse {
    Scroll,
    Sideways,
    Zoom,
}

/// The part notch carried over between wheel messages.
#[derive(Default, Debug)]
pub struct WheelTally {
    last: Option<WheelUse>,
    rest: i32,
}

impl WheelTally {
    /// Adds `delta` for `what` and returns the whole notches it completes, keeping the rest.
    /// A change of use or of direction starts over, so a part notch the other way is not
    /// owed first.
    pub fn add(&mut self, what: WheelUse, delta: i32) -> i32 {
        if self.last != Some(what) || (self.rest != 0 && (self.rest < 0) != (delta < 0)) {
            self.rest = 0;
        }
        self.last = Some(what);
        let total = self.rest + delta;
        let notches = total / NOTCH;
        self.rest = total % NOTCH;
        notches
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mouse_notch_is_one() {
        let mut t = WheelTally::default();
        assert_eq!(t.add(WheelUse::Scroll, 120), 1);
        assert_eq!(t.add(WheelUse::Scroll, -240), -2);
    }

    #[test]
    fn small_deltas_add_up() {
        let mut t = WheelTally::default();
        let got: Vec<i32> = (0..8).map(|_| t.add(WheelUse::Scroll, 30)).collect();
        assert_eq!(got, [0, 0, 0, 1, 0, 0, 0, 1]);
        assert_eq!(t.add(WheelUse::Scroll, -50), 0);
        assert_eq!(t.add(WheelUse::Scroll, -70), -1);
    }

    #[test]
    fn the_rest_carries_over() {
        let mut t = WheelTally::default();
        assert_eq!(t.add(WheelUse::Scroll, 200), 1);
        assert_eq!(t.add(WheelUse::Scroll, 40), 1);
    }

    #[test]
    fn turning_back_starts_over() {
        let mut t = WheelTally::default();
        assert_eq!(t.add(WheelUse::Scroll, 90), 0);
        assert_eq!(t.add(WheelUse::Scroll, -60), 0);
        assert_eq!(t.add(WheelUse::Scroll, -60), -1);
    }

    #[test]
    fn each_use_keeps_apart() {
        let mut t = WheelTally::default();
        assert_eq!(t.add(WheelUse::Scroll, 90), 0);
        assert_eq!(t.add(WheelUse::Zoom, 60), 0);
        assert_eq!(t.add(WheelUse::Zoom, 60), 1);
        assert_eq!(t.add(WheelUse::Sideways, 100), 0);
        assert_eq!(t.add(WheelUse::Scroll, 30), 0);
    }
}
