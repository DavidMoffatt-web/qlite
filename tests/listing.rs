//! The listing behind folders and archives: its phases (reading, counting, done) and the
//! footer each one shows.

use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use qlite::documents::{
    later,
    listing::{self, Cost, End, Entry},
    Background, Document, FixedMeasure, OpenContext, Viewport,
};

fn inline() -> OpenContext {
    OpenContext { background: Background::INLINE, ..OpenContext::default() }
}

fn texts(doc: &mut Box<dyn Document>) -> Vec<String> {
    doc.view(&Viewport::new(600, 1_000_000), &FixedMeasure).texts().into_iter().map(str::to_string).collect()
}

fn entry(i: usize) -> Entry {
    Entry { name: format!("f{i:04}"), is_dir: false, size: None, modified: None, local: None }
}

/// `n` entries, then an end of the given kind.
struct Ending {
    left: std::ops::Range<usize>,
    end: End,
}

impl Iterator for Ending {
    type Item = Entry;
    fn next(&mut self) -> Option<Entry> {
        self.left.next().map(entry)
    }
}

impl listing::Entries for Ending {
    fn end(&self) -> End {
        self.end
    }
}

fn ending(n: usize, end: End, cost: Cost) -> Box<dyn Document> {
    listing::new(Ending { left: 0..n, end }, cost, "tar", "This archive is empty", &inline())
}

#[test]
fn every_phase_runs_inline_for_both_costs() {
    for cost in [Cost::Cheap, Cost::Slow] {
        let mut doc = ending(1203, End::Complete, cost);
        let t = texts(&mut doc);
        assert_eq!(t.len(), 501, "{cost:?}");
        assert_eq!(t.last().map(String::as_str), Some("and 703 more"), "{cost:?}");
        assert_eq!(doc.repaint_after(), None, "{cost:?}");
    }
}

#[test]
fn a_source_that_breaks_off_says_the_rest_is_damaged() {
    for cost in [Cost::Cheap, Cost::Slow] {
        let t = texts(&mut ending(3, End::Damaged, cost));
        assert_eq!(t, vec!["f0000", "f0001", "f0002", "The rest of this archive is damaged"], "{cost:?}");
        let t = texts(&mut ending(600, End::Damaged, cost));
        assert_eq!(t.last().map(String::as_str), Some("and 100 more. The rest of this archive is damaged"), "{cost:?}");
        let t = texts(&mut ending(0, End::Damaged, cost));
        assert_eq!(t, vec!["This archive is damaged"], "{cost:?}");
    }
}

#[test]
fn encrypted_names_partway_say_so() {
    let t = texts(&mut ending(2, End::Encrypted, Cost::Cheap));
    assert_eq!(t.last().map(String::as_str), Some("The rest of this archive's file names are encrypted"), "{t:?}");
}

#[test]
fn an_empty_source_shows_its_note() {
    assert_eq!(texts(&mut ending(0, End::Complete, Cost::Slow)), vec!["This archive is empty"]);
}

/// 500 entries at once, then one more only when the test says.
struct Gated {
    i: usize,
    asked: mpsc::Sender<()>,
    go: mpsc::Receiver<()>,
}

impl Iterator for Gated {
    type Item = Entry;
    fn next(&mut self) -> Option<Entry> {
        if self.i == listing::CAP {
            let _ = self.asked.send(());
            self.go.recv().ok()?;
        }
        if self.i > listing::CAP {
            return None;
        }
        self.i += 1;
        Some(entry(self.i - 1))
    }
}

impl listing::Entries for Gated {}

#[test]
fn a_slow_source_keeps_repainting_while_the_entry_after_the_cap_is_slow() {
    // A .tgz whose 501st file sits behind a big one: the first 500 are shown, and the listing
    // must keep repainting until it knows whether there are more.
    let (asked_tx, asked) = mpsc::channel();
    let (go, go_rx) = mpsc::channel();
    let mut doc = listing::new(Gated { i: 0, asked: asked_tx, go: go_rx }, Cost::Slow, "tar", "", &counted());
    asked.recv().unwrap();
    let t = texts(&mut doc);
    assert_eq!(t.iter().filter(|s| s.starts_with('f')).count(), 500, "{t:?}");
    assert_eq!(t.last().map(String::as_str), Some("Reading\u{2026}"), "{t:?}");
    assert!(WAKES.load(Ordering::SeqCst) > 0, "the window was woken as the first entries came in");
    let before = WAKES.load(Ordering::SeqCst);
    drop(go);
    // The source ends: the thread wakes the window to show the footer, with no timer.
    let start = Instant::now();
    while WAKES.load(Ordering::SeqCst) == before {
        assert!(start.elapsed() < Duration::from_secs(5), "the window was never woken when it ended");
        std::thread::sleep(Duration::from_millis(1));
    }
    let t = texts(&mut doc);
    assert_ne!(t.last().map(String::as_str), Some("Reading\u{2026}"), "{t:?}");
    assert_eq!(doc.repaint_after(), None, "no repaint timer");
}

static WAKES: AtomicUsize = AtomicUsize::new(0);

/// Threads, as in the Viewer, with a window that counts its wakes.
fn counted() -> OpenContext {
    let wake = || {
        WAKES.fetch_add(1, Ordering::SeqCst);
    };
    OpenContext { background: Background { spawn: later::on_a_thread, wake }, ..OpenContext::default() }
}
