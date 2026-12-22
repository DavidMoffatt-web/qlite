//! When page thumbnails are drawn: a few per paint, never in a file's first, and for costly
//! ones (a TIFF decodes the whole page for each) not until the Preview has been open a while.
//! It gives one answer to "paint again when?" ([`Pacing::repaint`]).
//!
//! Every time is passed in, so tests run the clock.

use std::time::{Duration, Instant};

/// Time a paint may spend drawing page thumbnails (at least one is drawn): the rest are left
/// blank and drawn in the paints that follow.
pub const BUDGET: Duration = Duration::from_millis(12);
/// How long a preview of costly thumbnails (TIFF) stays open before they are drawn: browsing
/// past it with Space or the arrows then decodes no other page.
pub const COSTLY_WAIT: Duration = Duration::from_millis(1000);

/// When the window should paint again without being asked to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Repaint {
    /// Not until something changes.
    #[default]
    No,
    /// Once waiting input is handled: there is more to draw.
    Now,
    /// After this many milliseconds.
    In(u32),
}

impl Repaint {
    /// The sooner of two answers.
    pub fn sooner(self, other: Repaint) -> Repaint {
        match (self, other) {
            (Repaint::Now, _) | (_, Repaint::Now) => Repaint::Now,
            (Repaint::In(a), Repaint::In(b)) => Repaint::In(a.min(b)),
            (Repaint::No, r) | (r, Repaint::No) => r,
        }
    }
}

/// The pace of one file's thumbnails, from paint to paint.
#[derive(Debug, Default)]
pub struct Pacing {
    /// When the shown file was first painted.
    opened: Option<Instant>,
    /// When this paint began drawing thumbnails, and whether it has drawn one.
    began: Option<Instant>,
    drew: bool,
    /// This paint draws none: it is the file's first.
    first: bool,
    /// How much longer costly thumbnails wait, if they do.
    wait: Option<Duration>,
    /// A thumbnail was left blank.
    blank: bool,
}

impl Pacing {
    /// Starts a paint at `now`, before any thumbnail: the `first` of a file (nothing but the
    /// page then), of a document whose thumbnails are `costly` or not.
    pub fn begin(&mut self, now: Instant, first: bool, costly: bool) {
        if first {
            self.opened = Some(now);
        }
        let open = now.saturating_duration_since(*self.opened.get_or_insert(now));
        self.began = Some(now);
        self.drew = false;
        self.first = first;
        self.wait = COSTLY_WAIT.checked_sub(open).filter(|w| costly && !w.is_zero());
        self.blank = false;
    }

    /// Whether the next thumbnail is drawn in this paint (now) or left blank. One already
    /// cached draws in no time, so a paint gets past those to a costly one that isn't.
    pub fn draw(&mut self, now: Instant) -> bool {
        let late = self.drew && self.began.is_some_and(|b| now.saturating_duration_since(b) >= BUDGET);
        let draw = !self.first && self.wait.is_none() && !late;
        self.drew |= draw;
        self.blank |= !draw;
        draw
    }

    /// When to paint again for the thumbnails this paint left blank.
    pub fn repaint(&self) -> Repaint {
        match self.wait {
            _ if !self.blank => Repaint::No,
            // Rounded up: a paint a moment early would only wait again.
            Some(wait) => Repaint::In(wait.as_micros().div_ceil(1000) as u32),
            None => Repaint::Now,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    /// Paints `n` thumbnails, each taking `each` to draw unless it is in `cached`. What to do next.
    fn paint(p: &mut Pacing, now: &mut Instant, first: bool, costly: bool, each: Duration, cached: &mut [bool]) -> Repaint {
        p.begin(*now, first, costly);
        for c in cached.iter_mut() {
            if p.draw(*now) && !*c {
                *now += each;
                *c = true;
            }
        }
        p.repaint()
    }

    #[test]
    fn a_first_paint_draws_none_and_asks_for_another() {
        let (mut p, mut now) = (Pacing::default(), Instant::now());
        let mut cached = [false; 5];
        assert_eq!(paint(&mut p, &mut now, true, false, MS, &mut cached), Repaint::Now);
        assert_eq!(cached, [false; 5]);
        assert_eq!(paint(&mut p, &mut now, false, false, MS, &mut cached), Repaint::No, "five fit in one paint");
        assert_eq!(cached, [true; 5]);
    }

    #[test]
    fn costly_ones_wait_then_come_one_a_paint_then_stop() {
        let (mut p, mut now) = (Pacing::default(), Instant::now());
        let mut cached = [false; 5];
        assert_eq!(paint(&mut p, &mut now, true, true, 75 * MS, &mut cached), Repaint::In(1000));
        now += 400 * MS;
        assert_eq!(paint(&mut p, &mut now, false, true, 75 * MS, &mut cached), Repaint::In(600), "a scroll meanwhile");
        now += 600 * MS;
        for drawn in 1..=4 {
            assert_eq!(paint(&mut p, &mut now, false, true, 75 * MS, &mut cached), Repaint::Now);
            assert_eq!(cached.iter().filter(|c| **c).count(), drawn);
        }
        paint(&mut p, &mut now, false, true, 75 * MS, &mut cached);
        assert_eq!(paint(&mut p, &mut now, false, true, 75 * MS, &mut cached), Repaint::No, "all drawn: the strip goes quiet");
        assert_eq!(cached, [true; 5]);
    }

    #[test]
    fn a_new_file_waits_again_and_no_strip_asks_for_nothing() {
        let (mut p, mut now) = (Pacing::default(), Instant::now());
        paint(&mut p, &mut now, true, true, MS, &mut [false]);
        now += 5000 * MS;
        assert_eq!(paint(&mut p, &mut now, true, true, MS, &mut [false]), Repaint::In(1000));
        assert_eq!(paint(&mut p, &mut now, false, true, MS, &mut []), Repaint::No);
    }

    #[test]
    fn the_sooner_answer_wins() {
        assert_eq!(Repaint::No.sooner(Repaint::In(5)), Repaint::In(5));
        assert_eq!(Repaint::In(9).sooner(Repaint::In(5)), Repaint::In(5));
        assert_eq!(Repaint::In(9).sooner(Repaint::Now), Repaint::Now);
        assert_eq!(Repaint::No.sooner(Repaint::No), Repaint::No);
    }
}
