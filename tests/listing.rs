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
    listing::{self, Cost, End, Entry, Whole},
    Host, Document, Item, FixedMeasure, OpenContext, Viewport,
};

fn inline() -> OpenContext {
    OpenContext { host: Host::INLINE, ..OpenContext::default() }
}

/// The texts below the summary line and the column names.
fn texts(doc: &mut Box<dyn Document>) -> Vec<String> {
    texts_in(doc, 1_000_000)
}

/// [`texts`] in a window `height` tall.
fn texts_in(doc: &mut Box<dyn Document>, height: i32) -> Vec<String> {
    let t: Vec<String> = doc.view(&Viewport::new(600, height), &FixedMeasure).texts().into_iter().map(str::to_string).collect();
    match t.iter().position(|s| s == "Modified") {
        Some(at) => t[at + 1..].to_vec(),
        None => t,
    }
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
    for (cost, footer) in [(Cost::Cheap, "and 703 more"), (Cost::Slow, "and more")] {
        let mut doc = ending(1203, End::Complete, cost);
        let t = texts(&mut doc);
        assert_eq!(t.len(), 501, "{cost:?}");
        assert_eq!(t.last().map(String::as_str), Some(footer), "{cost:?}");
        assert_eq!(doc.repaint_after(), None, "{cost:?}");
    }
}

/// The summary line above the column names.
fn summary(doc: &mut Box<dyn Document>) -> String {
    doc.view(&Viewport::new(600, 1_000_000), &FixedMeasure).texts()[0].to_string()
}

/// Entries that count how many were asked for.
struct Asked<'a> {
    n: usize,
    asked: &'a AtomicUsize,
}

impl Iterator for Asked<'_> {
    type Item = Entry;
    fn next(&mut self) -> Option<Entry> {
        let i = self.asked.fetch_add(1, Ordering::SeqCst);
        (i < self.n).then(|| entry(i))
    }
}

impl listing::Entries for Asked<'static> {}

#[test]
fn a_slow_source_is_read_only_one_entry_past_the_cap() {
    // A big .tar.bz2: decompressing all of it only to count what isn't shown costs up to a
    // second of CPU, and the summary would tick until it ended.
    static ASKED: AtomicUsize = AtomicUsize::new(0);
    let mut doc = listing::new(Asked { n: 5000, asked: &ASKED }, Cost::Slow, "tar", "", &inline());
    let t = texts(&mut doc);
    assert_eq!(ASKED.load(Ordering::SeqCst), listing::CAP + 1);
    assert_eq!(t.last().map(String::as_str), Some("and more"), "{t:?}");
    assert_eq!(summary(&mut doc), "500+ files");
}

#[test]
fn a_slow_source_of_exactly_the_cap_is_whole() {
    let mut doc = ending(listing::CAP, End::Complete, Cost::Slow);
    let t = texts(&mut doc);
    assert_eq!(t.len(), listing::CAP, "no footer: {:?}", t.last());
    assert_eq!(summary(&mut doc), "500 files");
}

#[test]
fn a_source_that_breaks_off_says_the_rest_is_damaged() {
    for cost in [Cost::Cheap, Cost::Slow] {
        let t = texts(&mut ending(3, End::Damaged, cost));
        assert_eq!(t, vec!["f0000", "f0001", "f0002", "The rest of this archive is damaged"], "{cost:?}");
        let t = texts(&mut ending(600, End::Damaged, cost));
        // A slow source isn't read far enough past the cap to find the damage.
        let footer = if cost == Cost::Cheap { "and 100 more. The rest of this archive is damaged" } else { "and more" };
        assert_eq!(t.last().map(String::as_str), Some(footer), "{cost:?}");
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

fn file(name: &str, size: u64) -> Entry {
    Entry { name: name.to_string(), is_dir: false, size: Some(size), modified: None, local: None }
}

/// Each text with the left edge of its rect.
fn placed(doc: &mut Box<dyn Document>) -> Vec<(String, i32)> {
    let f = doc.view(&Viewport::new(600, 10_000), &FixedMeasure);
    f.items
        .iter()
        .filter_map(|i| match i {
            Item::Text { rect, text, .. } => Some((text.clone(), rect.x)),
            _ => None,
        })
        .collect()
}

#[test]
fn paths_show_as_a_tree_with_each_folder_once() {
    let entries = vec![
        file("b.txt", 1),
        file("src\\ui\\window.rs", 2048),
        Entry { name: "src/".to_string(), is_dir: true, size: None, modified: None, local: None },
        file("src/main.rs", 1024),
        file("A.md", 3),
        file("assets/logo.png", 10),
    ];
    let mut doc = listing::new(Whole(entries.into_iter()), Cost::Cheap, "zip", "", &inline());
    let t = placed(&mut doc);
    let names: Vec<&str> = t.iter().map(|(s, _)| s.as_str()).filter(|s| !s.contains(' ') && !s.ends_with("KB")).collect();
    assert_eq!(names, vec!["Name", "Size", "Modified", "assets", "logo.png", "src", "ui", "window.rs", "main.rs", "A.md", "b.txt"]);
    let x = |name: &str| t.iter().find(|(s, _)| s == name).unwrap().1;
    assert!(x("src") < x("ui") && x("ui") < x("window.rs"), "each level indented: {t:?}");
    assert_eq!(x("main.rs"), x("ui"), "{t:?}");
    assert_eq!(x("src"), x("b.txt"), "{t:?}");
    let all: Vec<&str> = t.iter().map(|(s, _)| s.as_str()).collect();
    assert_eq!(all[0], "5 files in 3 folders, 3.0 KB", "{all:?}");
    assert!(all.contains(&"3.0 KB"), "a folder shows what it holds: {all:?}");
}

#[test]
fn folders_show_no_size_when_not_every_entry_was_read() {
    let entries = (0..listing::CAP + 3).map(|i| file(&format!("d/f{i:04}"), 1024));
    let mut doc = listing::new(Whole(entries), Cost::Cheap, "zip", "", &inline());
    let t = placed(&mut doc);
    let after = |name: &str| t.iter().position(|(s, _)| s == name).map(|i| t[i + 1].0.clone());
    assert_eq!(after("d").as_deref(), Some("f0000"), "{:?}", &t[..8]);
    assert_eq!(t[0].0, "503 files in 1 folder, 503.0 KB");
}

#[test]
fn a_long_listing_opens_with_its_folders_closed_and_a_click_opens_one() {
    let entries = ["a", "b", "c"].into_iter().flat_map(|d| (0..30).map(move |i| file(&format!("{d}/f{i:02}"), 1)));
    let mut doc = listing::new(Whole(entries.collect::<Vec<_>>().into_iter()), Cost::Cheap, "zip", "", &inline());
    let names = |doc: &mut Box<dyn Document>| -> Vec<String> {
        placed(doc).into_iter().map(|(s, _)| s).filter(|s| s.len() <= 3).collect()
    };
    assert_eq!(names(&mut doc), vec!["a", "b", "c"], "only the top level");
    // Rows start below the summary line and the column names; "b" is the second.
    let vp = Viewport::new(600, 10_000);
    let row_of = |doc: &mut Box<dyn Document>, name: &str| {
        let f = doc.view(&vp, &FixedMeasure);
        f.items.iter().find_map(|i| match i {
            Item::Text { rect, text, .. } if text == name => Some(rect.y + 2),
            _ => None,
        })
    };
    let y = row_of(&mut doc, "b").unwrap();
    assert!(doc.click(&vp, &FixedMeasure, 100, y).is_some(), "a click on a folder repaints");
    let t = names(&mut doc);
    assert_eq!(&t[..3], &["a", "b", "f00"], "{t:?}");
    assert_eq!(t.len(), 33, "{t:?}");
    let y = row_of(&mut doc, "f00").unwrap();
    assert!(doc.click(&vp, &FixedMeasure, 100, y).is_none(), "a file does nothing");
    let y = row_of(&mut doc, "b").unwrap();
    doc.click(&vp, &FixedMeasure, 100, y);
    assert_eq!(names(&mut doc), vec!["a", "b", "c"], "closed again");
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
    OpenContext { host: Host { spawn: later::on_a_thread, wake, ..Host::INLINE }, ..OpenContext::default() }
}

/// Clicks the "Show all" link, viewed in a window `height` tall; false if there is none.
fn click_show_all(doc: &mut Box<dyn Document>, height: i32) -> bool {
    let vp = Viewport::new(600, height);
    let f = doc.view(&vp, &FixedMeasure);
    let Some(r) = f.items.iter().find_map(|i| match i {
        Item::Text { rect, text, .. } if text == "Show all" => Some(*rect),
        _ => None,
    }) else {
        return false;
    };
    doc.click(&vp, &FixedMeasure, r.x + 2, r.y + 2).is_some()
}

fn again(n: usize) -> listing::Again {
    std::sync::Arc::new(move || Ok(Box::new(Whole((0..n).map(entry))) as Box<dyn listing::Entries>))
}

#[test]
fn show_all_lists_every_entry_up_to_the_ceiling_then_counts() {
    for cost in [Cost::Cheap, Cost::Headers, Cost::Slow] {
        let n = listing::ALL_CAP + 7;
        let mut doc = listing::new_with(Whole((0..n).map(entry)), cost, "tar", "", &inline(), None, Some(again(n)));
        assert!(click_show_all(&mut doc, 1_000_000), "{cost:?}");
        let t = texts_in(&mut doc, 100_000_000);
        assert_eq!(t.iter().filter(|s| s.starts_with('f')).count(), listing::ALL_CAP, "{cost:?}");
        assert_eq!(t.last().map(String::as_str), Some("and 7 more"), "{cost:?}");
        assert!(!click_show_all(&mut doc, 1_000_000), "no second link: {cost:?}");
    }
}

#[test]
fn show_all_of_a_small_rest_shows_the_whole_listing() {
    let mut doc = listing::new_with(Whole((0..1203).map(entry)), Cost::Slow, "tar", "", &inline(), None, Some(again(1203)));
    assert_eq!(summary(&mut doc), "500+ files");
    assert!(click_show_all(&mut doc, 1_000_000));
    let t = texts(&mut doc);
    assert_eq!(t.len(), 1203, "no footer: {:?}", t.last());
    assert_eq!(summary(&mut doc), "1203 files");
}

#[test]
fn no_show_all_without_a_way_to_read_again_or_when_nothing_is_left() {
    let mut doc = ending(1203, End::Complete, Cost::Slow);
    assert!(!click_show_all(&mut doc, 1_000_000));
    let mut doc = listing::new_with(Whole((0..20).map(entry)), Cost::Cheap, "tar", "", &inline(), None, Some(again(20)));
    assert!(!click_show_all(&mut doc, 1_000_000));
}

#[test]
fn a_plain_tar_is_read_only_one_entry_past_the_cap() {
    static ASKED: AtomicUsize = AtomicUsize::new(0);
    let mut doc = listing::new(Asked { n: 5000, asked: &ASKED }, Cost::Headers, "tar", "", &inline());
    let t = texts(&mut doc);
    assert_eq!(ASKED.load(Ordering::SeqCst), listing::CAP + 1);
    assert_eq!(t.last().map(String::as_str), Some("and more"), "{t:?}");
}
