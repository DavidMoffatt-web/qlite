//! No file may crash qlite, hang it or fill its memory. Each sample (tests/support/samples.rs,
//! one or more of every format) is damaged in many ways, always the same ones, and opened,
//! scrolled, zoomed and switched through as a user would.
//!
//! What fails here: a panic (a crash in the app, which aborts), arithmetic that overflows (the
//! tests are built with the checks on), running out of stack, memory past `MEMORY`, and time
//! past `SLOW`. A failure names the sample and the case:
//!
//!     HOSTILE="deck.pptx (ppt/slides/slide1.xml) #212" cargo test --test hostile_files
//!
//! runs that one alone, writes its file to the temp folder and says where a panic came from. HOSTILE_ROUNDS=20 tries that
//! many times as many cases and HOSTILE_ONLY=docx,.pptx only the samples named so, for a longer
//! look after changing a reader.

mod support;
#[path = "support/samples.rs"]
mod samples;

use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::{Cell, RefCell},
    panic::{catch_unwind, AssertUnwindSafe},
    ops::Range,
    path::Path,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    },
    time::{Duration, Instant},
};

use qlite::preview::Preview;
use qlite::documents::{self, codec::heif::Heif, emf_profiles, media, raw, Document, FixedMeasure, Host, OpenContext, Viewport, ViewMode};
use samples::Sample;
use support::TempDir;

/// The most a damaged sample may have allocated at once. The samples are a few KB; the biggest
/// thing honestly made from one is a window's worth of pixels a few times over.
const MEMORY: usize = 96 << 20;
/// The longest one may work, all its views together. Nearly all take a few milliseconds.
const SLOW: Duration = Duration::from_secs(6);
/// The same for a drawing, which qlite lets take 20 s to draw (`documents::svg_work`).
const SLOW_DRAWING: Duration = Duration::from_secs(50);
/// The Viewer's threads have 2 MB. An unoptimised build's frames are several times bigger.
const STACK: usize = 8 << 20;
/// Cases of chance damage tried on each sample, after its [`sweep`].
const CASES: usize = 60;

// ---- memory ----------------------------------------------------------------------------------

struct Counting;

thread_local! {
    static LIVE: Cell<isize> = const { Cell::new(0) };
    static PEAK: Cell<isize> = const { Cell::new(0) };
    static CASE: RefCell<String> = const { RefCell::new(String::new()) };
}

/// Past the test runner, which holds back what a test prints until it ends.
fn say(s: &str) {
    use std::io::Write;
    let _ = writeln!(std::io::stderr(), "{s}");
}

fn count(by: isize) {
    let _ = LIVE.try_with(|l| {
        let now = l.get() + by;
        l.set(now);
        let _ = PEAK.try_with(|p| p.set(p.get().max(now)));
        // Far past any limit: stop here, before the computer runs out.
        if now > 3 << 30 && by > 0 {
            l.set(0);
            let _ = CASE.try_with(|c| say(&format!("{} took 3 GB: stopping", c.borrow())));
            if std::env::var_os("HOSTILE").is_some() {
                say(&std::backtrace::Backtrace::force_capture().to_string());
            }
            std::process::abort();
        }
    });
}

// SAFETY: every call goes on to the system's allocator unchanged.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        count(l.size() as isize);
        System.alloc(l)
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        count(l.size() as isize);
        System.alloc_zeroed(l)
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        count(-(l.size() as isize));
        System.dealloc(p, l)
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        count(new as isize - l.size() as isize);
        System.realloc(p, l, new)
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

// ---- damage ----------------------------------------------------------------------------------

/// The same numbers every run (xorshift), so a failure comes back when it is run again.
struct Dice {
    at: u64,
    /// How many bytes one repeat may add.
    most: usize,
}

impl Dice {
    fn new(sample: &str, case: usize) -> Self {
        let h = sample.bytes().fold(0xCBF2_9CE4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01B3));
        // A drawing may take up to 20 s to draw, each time (`svg_work`): small ones, or this takes hours.
        let most = if sample.starts_with("drawing.svg") { 1 << 12 } else { 1 << 20 };
        let mut d = Dice { at: (h ^ case as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1, most };
        d.next();
        d
    }
    fn next(&mut self) -> u64 {
        self.at ^= self.at << 13;
        self.at ^= self.at >> 7;
        self.at ^= self.at << 17;
        self.at
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() >> 11) as usize % n.max(1)
    }
    fn of<T: Copy>(&mut self, from: &[T]) -> T {
        from[self.below(from.len())]
    }
}

/// Numbers that have broken readers, put in place of one in the text.
const NUMBERS: &[&str] = &["0", "-1", "1", "255", "65536", "2147483647", "-2147483648", "4294967295", "99999999999999999999", "1E+309", "-1e308", "4.9e-324", "0.0000001", "+1400", "NaN", "1048576"];
/// Text with a character of more than one byte, a mark that joins the one before it, or a
/// character that changes the reading direction.
const LETTERS: &[&str] = &["\u{e9}", "\u{4e2d}\u{6587}", "\u{1F600}", "a\u{0301}\u{0301}", "\u{202e}", "\u{0}", "\u{feff}", "\u{c3}\u{ed}"];
const INTS: &[u32] = &[0, 1, 2, 0x7F, 0x80, 0xFF, 0x7FFF, 0x8000, 0xFFFF, 0x1_0000, 0x7FFF_FFFF, 0x8000_0000, 0xFFFF_FFF0, 0xFFFF_FFFF];

/// The same few things done to each part of a sample in turn, where chance would miss some.
#[derive(Clone)]
enum Step {
    /// These bytes in place of the ones at `at`.
    Put(usize, Vec<u8>),
    /// This text in place of a range.
    Swap(Range<usize>, Vec<u8>),
    /// A range over and over, up to so many bytes, where it stands: nested, for an opening tag.
    Repeat(Range<usize>, usize),
    /// The part with spaces after it, to a size that shrinks well: small on disk, big to read.
    Pad,
}

/// What a sweep's repeats of a tag, a value or a few lines add up to, in bytes.
const REPEATED: usize = 1 << 18;
/// What [`Step::Pad`] adds.
const PADDING: usize = 100 << 20;
/// Most fields swept in one sample, evenly spread if it has more.
const FIELDS: usize = 500;

fn sweep(sample: &Sample) -> Vec<Step> {
    let seed = &sample.seed;
    let mut out = Vec::new();
    if sample.part != "the file" {
        out.push(Step::Pad);
    }
    let spread = |all: Vec<usize>| {
        let every = all.len().div_ceil(FIELDS).max(1);
        all.into_iter().step_by(every).collect::<Vec<_>>()
    };
    let Ok(text) = std::str::from_utf8(seed) else {
        // Any byte that isn't 0 may be a count, a length or a place in the file.
        for at in spread((0..seed.len()).filter(|&i| seed[i] != 0).collect()) {
            // It is the last byte of its field in a file that stores the high byte first.
            for (before, bytes) in [(1, vec![0xFF; 2]), (3, vec![0xFF; 4]), (3, i32::MAX.to_be_bytes().to_vec())] {
                out.extend(at.checked_sub(before).map(|at| Step::Put(at, bytes)));
            }
            let least = [i32::MIN; 2].map(i32::to_be_bytes).concat();
            let most = [i32::MAX; 2].map(i32::to_be_bytes).concat();
            // A left and top at their least with a right and bottom at their most.
            let corners = [least.clone(), most.clone()].concat();
            let turned: Vec<u8> = corners.chunks(4).flat_map(|c| c.iter().rev().copied()).collect();
            out.extend(at.checked_sub(3).map(|at| Step::Put(at, corners)));
            // The small numbers are pages, items and records by number: one that leads back to itself.
            for bytes in [vec![0xFF], vec![0xFF; 2], vec![0xFF; 4], vec![0], vec![1], vec![2], vec![3], i32::MAX.to_le_bytes().to_vec(), turned] {
                out.push(Step::Put(at, bytes));
            }
        }
        return out;
    };
    // Each character that occurs, very many of it: brackets in brackets, lines of nothing.
    for c in 1..0x80u8 {
        out.extend(seed.iter().position(|&s| s == c).map(|at| {
            // (A letter over and over is one long word, a line for each at the narrowest.)
            Step::Repeat(at..at + 1, if c.is_ascii_alphanumeric() { 1 << 16 } else { 1 << 20 })
        }));
    }
    let runs = |f: &dyn Fn(u8) -> bool| {
        let starts = (0..seed.len()).filter(|&i| f(seed[i]) && (i == 0 || !f(seed[i - 1])));
        starts.map(|s| s..(s..seed.len()).find(|&i| !f(seed[i])).unwrap_or(seed.len())).collect::<Vec<_>>()
    };
    let digits = runs(&|c| c.is_ascii_digit());
    for i in spread((0..digits.len()).collect()) {
        for n in ["99999999", "2147483647", "9223372036854775807", "-9223372036854775808", "1E+309", "4.9e-324", "0"] {
            out.push(Step::Swap(digits[i].clone(), n.into()));
        }
    }
    // Each tag alone, with the text after it, and with the next tag; each value; each few lines.
    let tags: Vec<usize> = text.match_indices('<').map(|m| m.0).filter(|&i| seed.get(i + 1).is_some_and(u8::is_ascii_alphabetic)).collect();
    for i in spread(tags) {
        let end = |from: usize, mark: &str| text.get(from..).and_then(|t| t.find(mark)).map(|n| from + n);
        let Some(close) = end(i, ">") else { continue };
        out.push(Step::Repeat(i..close + 1, REPEATED));
        let Some(next) = end(close, "<") else { continue };
        if next > close + 1 {
            out.push(Step::Repeat(i..next, REPEATED));
        }
        if let Some(two) = end(next, ">") {
            out.push(Step::Repeat(i..two + 1, REPEATED));
        }
    }
    let values: Vec<Range<usize>> = runs(&|c| c != b'"').into_iter().skip(1).step_by(2).collect();
    for i in spread((0..values.len()).collect()) {
        out.push(Step::Repeat(values[i].clone(), REPEATED));
        for other in [i.wrapping_sub(1), i + 1] {
            out.extend(values.get(other).map(|o| Step::Swap(values[i].clone(), seed[o.clone()].to_vec())));
        }
        // What links one part to another, turned to lead anywhere else, back again too.
        for word in &sample.links {
            out.push(Step::Swap(values[i].clone(), word.clone().into()));
        }
    }
    let lines: Vec<Range<usize>> = runs(&|c| c != b'\n');
    for i in spread((0..lines.len()).collect()) {
        for more in 0..5 {
            out.extend(lines.get(i + more).map(|l| Step::Repeat(lines[i].start..(l.end + 1).min(seed.len()), REPEATED)));
        }
    }
    out
}

impl Step {
    fn done_to(&self, seed: &[u8], most: usize) -> Vec<u8> {
        let mut v = seed.to_vec();
        match self {
            Step::Put(at, bytes) => {
                let end = (at + bytes.len()).min(v.len());
                v[*at..end].copy_from_slice(&bytes[..end - at]);
            }
            Step::Swap(r, with) => drop(v.splice(r.clone(), with.iter().copied())),
            Step::Repeat(r, size) => {
                let piece = &seed[r.clone()];
                let times = (*size).min(most) / piece.len().max(1);
                v.splice(r.start..r.start, piece.repeat(times));
            }
            Step::Pad => v.resize(v.len() + PADDING, b' '),
        }
        v
    }
}

/// The seed with one thing, sometimes two, done to it.
fn damaged(seed: &[u8], dice: &mut Dice) -> Vec<u8> {
    let mut v = seed.to_vec();
    let text = std::str::from_utf8(seed).is_ok();
    for _ in 0..1 + dice.below(2) {
        if v.is_empty() {
            break;
        }
        if text && dice.below(3) > 0 {
            damage_text(&mut v, dice);
        } else {
            damage_bytes(&mut v, dice);
        }
    }
    v
}

fn repeat_into(v: &mut Vec<u8>, from: std::ops::Range<usize>, at: usize, dice: &mut Dice) {
    let piece = v[from].to_vec();
    if piece.is_empty() {
        return;
    }
    let most = dice.most / piece.len();
    let times = dice.of(&[2, 20, 1000, 30_000]).min(most.max(1));
    v.splice(at..at, piece.repeat(times));
}

fn damage_bytes(v: &mut Vec<u8>, dice: &mut Dice) {
    let n = v.len();
    // Half the time near the start, where headers and counts are.
    let at = if dice.below(2) == 0 { dice.below(n.min(128)) } else { dice.below(n) };
    match dice.below(8) {
        0 => v[at] = dice.of(INTS) as u8,
        1 | 2 => {
            let i = dice.of(INTS);
            let mut b = match dice.below(3) {
                0 => (i as u16).to_le_bytes().to_vec(),
                1 => i.to_le_bytes().to_vec(),
                _ => u64::from(i).to_le_bytes().to_vec(),
            };
            if dice.below(2) == 0 {
                b.reverse();
            }
            let end = (at + b.len()).min(n);
            v[at..end].copy_from_slice(&b[..end - at]);
        }
        3 => v[at] ^= 1 << dice.below(8),
        4 => v.truncate(at),
        5 => {
            let end = (at + 1 + dice.below(64)).min(n);
            v.drain(at..end);
        }
        6 => {
            let end = (at + 1 + dice.below(512)).min(n);
            repeat_into(v, at..end, end, dice);
        }
        // One part of the file copied over another.
        _ => {
            let len = (1 + dice.below(32)).min(n - at);
            let from = dice.below(n - len + 1);
            v.copy_within(from..from + len, at);
        }
    }
}

fn damage_text(v: &mut Vec<u8>, dice: &mut Dice) {
    let n = v.len();
    let at = dice.below(n);
    // The next (or first) place where `f` holds, and how far it holds from there.
    let run = |v: &[u8], f: &dyn Fn(u8) -> bool| {
        let start = (at..n).chain(0..at).find(|&i| f(v[i]) && (i == 0 || !f(v[i - 1])))?;
        Some((start, (start..n).find(|&i| !f(v[i])).unwrap_or(n)))
    };
    match dice.below(7) {
        0 | 1 => {
            if let Some((s, e)) = run(v, &|c| c.is_ascii_digit()) {
                v.splice(s..e, dice.of(NUMBERS).bytes());
            }
        }
        2 => {
            // In a word, where a reader looks for a plain letter or a fixed length.
            if let Some((s, e)) = run(v, &|c| c.is_ascii_alphanumeric()) {
                let i = s + dice.below(e - s);
                let cut = if dice.below(2) == 0 { i + 1 } else { i };
                v.splice(i..cut, dice.of(LETTERS).bytes());
            }
        }
        // An opening mark with no closing one, many deep: a tag, a bracket, an indent.
        3 | 4 => {
            let opens = |v: &[u8], i: usize| v[i] == b'<' && v.get(i + 1).is_some_and(u8::is_ascii_alphabetic);
            if let Some(s) = (at..n).chain(0..at).find(|&i| opens(v, i)) {
                let mut e = (s..n).find(|&i| v[i] == b'>').map_or(n, |i| i + 1);
                // With what it holds first, sometimes: rows need cells, lists need items.
                for _ in 0..dice.below(4) {
                    if e < n && opens(v, e) {
                        e = (e..n).find(|&i| v[i] == b'>').map_or(n, |i| i + 1);
                    }
                }
                repeat_into(v, s..e, s, dice);
            } else if let Some(s) = (at..n).chain(0..at).find(|&i| b"{[(>*-\\".contains(&v[i])) {
                let e = (s + 1 + dice.below(8)).min(n);
                repeat_into(v, s..e, s, dice);
            }
        }
        // A line, or what stands between two marks, over and over.
        5 => {
            let mark = dice.of(b"\n,;<\"");
            if let Some((s, e)) = run(v, &|c| c != mark) {
                repeat_into(v, s..(e + 1).min(n), s, dice);
            }
        }
        // Nothing where something was.
        _ => {
            if let Some((s, e)) = run(v, &|c| c.is_ascii_alphanumeric()) {
                v.drain(s..e);
            }
        }
    }
}

// ---- what is done with each file ----------------------------------------------------------------

/// Opens it as the window does, looks around, and copies all of it.
fn use_document(doc: Box<dyn Document>) {
    let vp = Viewport::new(900, 700);
    let m = &FixedMeasure;
    let mut shown = Preview::new(doc);
    shown.paint(900, 700, m);
    shown.select_all();
    shown.copy(m);
    let doc = shown.document_mut();
    let mut extent = doc.view(&vp, m).extent;
    for _ in 0..30 {
        if !doc.busy() {
            break;
        }
        extent = doc.view(&vp, m).extent;
    }
    for y in [extent.height / 2, extent.height.saturating_sub(700).max(0)] {
        doc.view(&Viewport { scroll_y: y, ..vp }, m);
    }
    doc.view(&Viewport { scroll_x: extent.width / 2, width: 230, ..vp }, m);
    doc.view(&Viewport { text_only: true, mode: ViewMode::Fit, ..vp }, m);
    doc.view(&Viewport { zoom: 6.0, scale: 1.5, scroll_y: extent.height / 2, ..vp }, m);
    doc.click(&vp, m, 60, 120);
    for t in 0..doc.tabs().len().min(4) {
        doc.select_tab(t);
        doc.view(&vp, m);
    }
    if let Some(n) = doc.page_count() {
        for page in [0, n.saturating_sub(1)] {
            let _ = (doc.page_shape(page), doc.page_scroll(&vp, page));
        }
    }
}

fn open_and_use(path: &Path, bytes: &[u8], format: &str) {
    let ctx = || OpenContext { host: Host { platform: &samples::PLATFORM, ..Host::INLINE }, ..OpenContext::default() };
    use_document(documents::open(path, &ctx()));
    // Readers whose pictures only Windows decodes, as far as their own part goes.
    match format {
        "image" => {
            for h in [Heif::parse(bytes), Heif::parse_thumbnail(bytes)].into_iter().flatten() {
                let _ = h.columns();
                for p in h.pictures().iter().take(4) {
                    let _ = h.annex_b(p);
                }
            }
            let _ = emf_profiles::without_profiles(bytes);
        }
        "raw" => {
            let _ = raw::find_preview(&mut std::io::Cursor::new(bytes));
        }
        "audio" | "video" => {
            let _ = media::cover_art(bytes);
        }
        _ => {}
    }
}

/// How long this thread has worked for, so a busy computer doesn't make a file look slow.
#[cfg(target_os = "linux")]
fn own_time() -> Duration {
    #[repr(C)]
    struct Timespec {
        seconds: std::ffi::c_long,
        nanos: std::ffi::c_long,
    }
    extern "C" {
        fn clock_gettime(clock: std::ffi::c_int, now: *mut Timespec) -> std::ffi::c_int;
    }
    const CLOCK_THREAD_CPUTIME_ID: std::ffi::c_int = 3;
    let mut now = Timespec { seconds: 0, nanos: 0 };
    // SAFETY: `now` is the struct the call fills in.
    assert_eq!(unsafe { clock_gettime(CLOCK_THREAD_CPUTIME_ID, &mut now) }, 0);
    Duration::new(now.seconds as u64, now.nanos as u32)
}

/// The same on Windows, where a virus scanner reads each new file before it opens.
#[cfg(windows)]
fn own_time() -> Duration {
    extern "system" {
        fn GetCurrentThread() -> isize;
        fn GetThreadTimes(thread: isize, made: &mut [u32; 2], ended: &mut [u32; 2], system: &mut [u32; 2], user: &mut [u32; 2]) -> i32;
    }
    let ([mut made, mut ended], [mut system, mut user]) = ([[0u32; 2]; 2], [[0u32; 2]; 2]);
    // SAFETY: each is the pair of halves (low, then high) the call fills in.
    assert_ne!(unsafe { GetThreadTimes(GetCurrentThread(), &mut made, &mut ended, &mut system, &mut user) }, 0);
    let ticks = |[low, high]: [u32; 2]| (u64::from(high) << 32) | u64::from(low);
    Duration::from_nanos((ticks(system) + ticks(user)) * 100)
}

#[cfg(not(any(target_os = "linux", windows)))]
fn own_time() -> Duration {
    static START: std::sync::LazyLock<Instant> = std::sync::LazyLock::new(Instant::now);
    START.elapsed()
}

/// Runs one case; what was wrong with it, if anything.
fn run(sample: &Sample, sweep: &[Step], case: usize, path: &Path, keep: bool) -> Option<String> {
    let name = format!("{} #{case}", sample.name());
    let mut dice = Dice::new(&sample.name(), case);
    let step = sweep.get(case);
    let mut seed = match step {
        Some(step) => step.done_to(&sample.seed, dice.most),
        None => damaged(&sample.seed, &mut dice),
    };
    // Now and then the file itself is damaged, not the part inside it.
    let whole = step.is_none() && sample.part != "the file" && case % 13 == 0;
    if whole {
        seed = sample.seed.clone();
    }
    let mut bytes = sample.bytes(&seed);
    if whole {
        bytes = damaged(&bytes, &mut Dice::new(&sample.name(), case));
    }
    let size = seed.len();
    drop(seed);
    std::fs::write(path, &bytes).unwrap();
    if keep {
        let to = std::env::temp_dir().join(format!("hostile-{case}-{}", sample.file));
        std::fs::write(&to, &bytes).unwrap();
        eprintln!("{name} is {}", to.display());
    }
    CASE.with(|c| *c.borrow_mut() = name.clone());
    let before = LIVE.get();
    PEAK.set(before);
    let (start, clock) = (own_time(), Instant::now());
    let result = catch_unwind(AssertUnwindSafe(|| open_and_use(path, &bytes, sample.format)));
    let took = own_time() - start;
    if keep {
        eprintln!("{name}: {took:.1?} of its own, {:.1?} by the clock", clock.elapsed());
    }
    let peak = (PEAK.get() - before) as usize;
    if result.is_err() {
        return Some(format!("{name} panicked: {}", PANIC.take()));
    }
    // A part made a thousand times bigger may take some memory for its size, each few letters
    // of it a line at the narrowest; one padded with spaces, which pack to nothing, may not.
    let room = if matches!(step, Some(Step::Pad)) { 4 * bytes.len() } else { 64 * size.min(1 << 20) };
    if peak > MEMORY + room {
        return Some(format!("{name} took {} MB for a file of {} KB", peak >> 20, bytes.len() >> 10));
    }
    (took > if sample.format == "svg" { SLOW_DRAWING } else { SLOW }).then(|| format!("{name} took {took:.1?} for a file of {} KB", bytes.len() >> 10))
}

thread_local! {
    static PANIC: Cell<String> = const { Cell::new(String::new()) };
}

#[test]
fn no_damaged_file_crashes_hangs_or_fills_memory() {
    let one = std::env::var("HOSTILE").ok();
    let alone = one.is_some();
    std::panic::set_hook(Box::new(move |p| {
        if alone {
            say(&std::backtrace::Backtrace::force_capture().to_string());
        }
        PANIC.set(p.to_string().replace('\n', " "));
    }));
    let rounds: usize = std::env::var("HOSTILE_ROUNDS").ok().and_then(|r| r.parse().ok()).unwrap_or(1);
    let samples = samples::all();
    let samples: Vec<Sample> = match std::env::var("HOSTILE_ONLY") {
        Ok(only) => samples.into_iter().filter(|s| only.split(',').any(|o| s.name().contains(o))).collect(),
        _ => samples,
    };
    let samples: Vec<(Sample, Vec<Step>)> = samples.into_iter().map(|s| (sweep(&s), s)).map(|(steps, s)| (s, steps)).collect();
    let cases: Vec<(&(Sample, Vec<Step>), usize)> = match &one {
        Some(one) => {
            let (name, case) = one.rsplit_once(" #").expect("HOSTILE is \"<sample> #<case>\"");
            let s = samples.iter().find(|s| s.0.name() == name).expect("no such sample");
            vec![(s, case.parse().unwrap())]
        }
        None => {
            // Drawings take four fifths of the time: one in eight is tried, or all with more rounds.
            let every = |s: &Sample| if s.format == "svg" && rounds == 1 { 8 } else { 1 };
            samples.iter().flat_map(|s| (0..s.1.len() + CASES * rounds).step_by(every(&s.0)).map(move |c| (s, c))).collect()
        }
    };
    let dir = TempDir::new("hostile");
    let next = AtomicUsize::new(0);
    let failures = Mutex::new(Vec::new());
    let running: Vec<Mutex<Option<(String, Instant)>>> = (0..std::thread::available_parallelism().map_or(4, |n| n.get())).map(|_| Mutex::new(None)).collect();
    let done = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for (t, now) in running.iter().enumerate() {
            let (next, cases, failures, dir, done, keep) = (&next, &cases, &failures, &dir, &done, one.is_some());
            // The thread's name is what Rust prints if it runs out of stack.
            std::thread::Builder::new()
                .name(format!("hostile files {t}"))
                .stack_size(STACK)
                .spawn_scoped(scope, move || {
                    std::fs::create_dir(dir.join(&t.to_string())).unwrap();
                    while let Some(((sample, steps), case)) = cases.get(next.fetch_add(1, Ordering::Relaxed)) {
                        let name = format!("{} #{case}", sample.name());
                        *now.lock().unwrap() = Some((name, Instant::now()));
                        // Left behind if the process dies there and then (no stack left).
                        std::fs::write(dir.join(&format!("{t}/now")), sample.name() + &format!(" #{case}")).unwrap();
                        if let Some(bad) = run(sample, steps, *case, &dir.join(&format!("{t}/{}", sample.file)), keep) {
                            failures.lock().unwrap().push(bad);
                        }
                    }
                    *now.lock().unwrap() = None;
                    done.fetch_add(1, Ordering::Relaxed);
                })
                .unwrap();
        }
        // One that never ends would leave nothing to read: say which, and stop.
        while done.load(Ordering::Relaxed) < running.len() {
            std::thread::sleep(Duration::from_millis(50));
            for r in &running {
                if let Some((name, since)) = &*r.lock().unwrap() {
                    if since.elapsed() > SLOW_DRAWING * 2 {
                        say(&format!("{name} is still going after {:?}: stopping", since.elapsed()));
                        std::process::abort();
                    }
                }
            }
        }
    });
    let mut failures = failures.into_inner().unwrap();
    failures.sort();
    let _ = std::panic::take_hook();
    assert!(failures.is_empty(), "{} of {} damaged files:\n{}", failures.len(), cases.len(), failures.join("\n"));
}
