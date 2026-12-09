//! Listings: a folder's contents, or an archive's, as rows of name, size and date, folders
//! first, then by name ignoring case. At most [`CAP`] entries are shown; the rest are counted
//! for "and N more", so a network folder or an archive with 100,000 files neither stalls the
//! Preview nor fills its memory.
//!
//! A listing goes through three phases:
//!
//! - **Reading** the first [`CAP`] entries. Cheap sources (a folder, a zip's directory, a
//!   RAR's headers) are read by the first view, there and then. Slow ones (a tar inside gzip,
//!   which has to be decompressed to reach each header) are read on a thread, and each view
//!   shows what has been read so far, so a big file at the front never holds up the window.
//! - **Counting** what is left, on a thread, as "and N+ more".
//! - **Done**: "and N more", and a note if the source ended early because it is damaged or
//!   encrypted.
//!
//! The thread wakes the window when it has news (at most every [`NEWS_EVERY`], and at each
//! change of phase), so nothing repaints on a timer. Inside an email nothing would repaint it,
//! so there every phase runs at once, before the first view returns. Threads are started
//! through [`OpenContext::background`], which tests set to run jobs inline so every phase runs
//! to the end without waiting.

use std::{
    cmp::Ordering,
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicU8, AtomicUsize, Ordering::Relaxed},
        Arc, Mutex,
    },
    time::{Duration, Instant, SystemTime},
};

use super::{
    file_card::{date_text, size_text},
    later::Background,
    platform::CivilTime,
    theme, Align, Document, Frame, Measure, OpenContext, Rect, Size, Steps, TextStyle, Viewport,
};

/// Most entries shown; the rest are counted.
pub const CAP: usize = 500;

/// One item of a listing.
#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub is_dir: bool,
    /// File size in bytes; ignored for folders.
    pub size: Option<u64>,
    pub modified: Option<SystemTime>,
    /// A date already in local wall-clock time (a zip entry's), shown when `modified` is `None`.
    pub local: Option<CivilTime>,
}

/// How a source of entries ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// Every entry was read.
    Complete,
    /// The source broke off: what came before is listed, the rest is not.
    Damaged,
    /// The rest of the names are encrypted.
    Encrypted,
}

/// The entries of a folder or an archive, read one at a time. Once `next` has returned
/// `None`, `end` says why.
pub trait Entries: Iterator<Item = Entry> + Send {
    fn end(&self) -> End {
        End::Complete
    }
}

/// Entries that always end complete: a folder's, or ones already read into memory.
pub struct Whole<I>(pub I);

impl<I: Iterator<Item = Entry>> Iterator for Whole<I> {
    type Item = Entry;
    fn next(&mut self) -> Option<Entry> {
        self.0.next()
    }
}

impl<I: Iterator<Item = Entry> + Send> Entries for Whole<I> {}

/// What it costs to reach each entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cost {
    /// Headers read straight from the disk or a map: the first view reads the first [`CAP`].
    Cheap,
    /// Each entry has to be decompressed to: read on a thread from the start.
    Slow,
}

/// Least time between two wakes while entries come in: about seven paints a second.
pub const NEWS_EVERY: Duration = Duration::from_millis(150);

/// A job that finds the real size of the one file in a [`single`] listing (by decompressing
/// it), giving up with `None` when the flag is set or the data is damaged.
pub type SizeJob = Box<dyn FnOnce(&AtomicBool) -> Result<u64, ()> + Send>;

/// A listing of `entries`. `kind` names the document, and `empty` is the note shown when there
/// are none. Nothing is read until the first view (or, for [`Cost::Slow`], the thread).
pub fn new(entries: impl Entries + 'static, cost: Cost, kind: &'static str, empty: &'static str, ctx: &OpenContext) -> Box<dyn Document> {
    let bg = background(ctx);
    let shared = Arc::new(Shared::default());
    let mut doc = Listing { source: None, rows: Vec::new(), read: 0, shared: Arc::clone(&shared), kind, empty, bg, late_size: false };
    match cost {
        Cost::Cheap => doc.source = Some(Box::new(entries)),
        Cost::Slow => start(bg, move || read(entries, &shared, &mut News::new(bg.wake))),
    }
    Box::new(doc)
}

/// A listing of one file (what a compressed file that holds no tar holds). With `size`, the
/// size column shows "…" until the job has found it.
pub fn single(entry: Entry, size: Option<SizeJob>, kind: &'static str, ctx: &OpenContext) -> Box<dyn Document> {
    let bg = background(ctx);
    let shared = Arc::new(Shared::default());
    let late_size = size.is_some();
    shared.first.lock().unwrap_or_else(|p| p.into_inner()).push(entry);
    let doc = Listing { source: None, rows: Vec::new(), read: 0, shared: Arc::clone(&shared), kind, empty: "", bg, late_size };
    match size {
        Some(job) => {
            shared.phase.store(COUNTING, Relaxed);
            start(bg, move || {
                match job(&shared.stop) {
                    Ok(n) => shared.size.store(n, Relaxed),
                    Err(()) if shared.stop.load(Relaxed) => return,
                    Err(()) => shared.end.store(End::Damaged as u8, Relaxed),
                }
                shared.phase.store(DONE, Relaxed);
                (bg.wake)();
            });
        }
        None => shared.phase.store(DONE, Relaxed),
    }
    Box::new(doc)
}

/// Inside another document (an email) nothing repaints the listing as it fills in, so it is
/// read there and then (attachments are small).
fn background(ctx: &OpenContext) -> Background {
    if ctx.embedded_rows.is_some() {
        ctx.background.inline()
    } else {
        ctx.background
    }
}

/// Starts a listing's job. (No thread to be had leaves the listing at "Reading…": the
/// process is out of resources and has worse problems.)
fn start(bg: Background, job: impl FnOnce() + Send + 'static) {
    let _ = (bg.spawn)("listing", Box::new(job));
}

/// Wakes the window when a listing's thread has news, at most every [`NEWS_EVERY`].
struct News {
    wake: fn(),
    last: Option<Instant>,
}

impl News {
    fn new(wake: fn()) -> News {
        News { wake, last: None }
    }

    /// Something changed: wake the window unless it was woken very recently.
    fn tell(&mut self) {
        let now = Instant::now();
        if self.last.is_none_or(|t| now.duration_since(t) >= NEWS_EVERY) {
            self.last = Some(now);
            (self.wake)();
        }
    }

    /// The phase changed: always wake.
    fn now(&mut self) {
        self.last = Some(Instant::now());
        (self.wake)();
    }
}

const READING: u8 = 0;
const COUNTING: u8 = 1;
const DONE: u8 = 2;

/// What the listing's thread and its views share.
struct Shared {
    phase: AtomicU8,
    /// For a [`Cost::Slow`] source: the first entries, as the thread reads them. A
    /// [`single`] listing's one entry.
    first: Mutex<Vec<Entry>>,
    /// Entries beyond [`CAP`].
    more: AtomicUsize,
    /// An [`End`], once done.
    end: AtomicU8,
    /// A [`single`] file's size, once found ([`u64::MAX`] until then).
    size: AtomicU64,
    /// Set when the document goes away, so the thread stops early.
    stop: AtomicBool,
}

impl Default for Shared {
    fn default() -> Self {
        Shared {
            phase: AtomicU8::new(READING),
            first: Mutex::new(Vec::new()),
            more: AtomicUsize::new(0),
            end: AtomicU8::new(End::Complete as u8),
            size: AtomicU64::new(u64::MAX),
            stop: AtomicBool::new(false),
        }
    }
}

impl Shared {
    fn finish(&self, end: End) {
        self.end.store(end as u8, Relaxed);
        self.phase.store(DONE, Relaxed);
    }

    fn end(&self) -> End {
        match self.end.load(Relaxed) {
            x if x == End::Damaged as u8 => End::Damaged,
            x if x == End::Encrypted as u8 => End::Encrypted,
            _ => End::Complete,
        }
    }
}

/// The thread of a [`Cost::Slow`] listing: reads the first [`CAP`] entries into `shared`,
/// then counts the rest.
fn read(mut entries: impl Entries, shared: &Shared, news: &mut News) {
    loop {
        if shared.stop.load(Relaxed) {
            return;
        }
        let Some(e) = entries.next() else {
            shared.finish(entries.end());
            news.now();
            return;
        };
        let mut first = shared.first.lock().unwrap_or_else(|p| p.into_inner());
        first.push(e);
        if first.len() == CAP {
            break;
        }
        drop(first);
        news.tell();
    }
    shared.phase.store(COUNTING, Relaxed);
    news.now();
    count(&mut entries, shared, news);
}

/// Counts what is left of `entries` into `shared`, stopping early if the document goes away.
fn count(entries: &mut dyn Entries, shared: &Shared, news: &mut News) {
    while entries.next().is_some() {
        if shared.stop.load(Relaxed) {
            return;
        }
        // The clock is read once every 256 entries, not for each.
        if shared.more.fetch_add(1, Relaxed) % 256 == 255 {
            news.tell();
        }
    }
    shared.finish(entries.end());
    news.now();
}

struct Row {
    name: String,
    is_dir: bool,
    size: String,
    date: String,
}

struct Listing {
    /// A [`Cost::Cheap`] source, until the first view reads it.
    source: Option<Box<dyn Entries>>,
    rows: Vec<Row>,
    /// How many of [`Shared::first`] `rows` were made from (a cheap source's rows are made
    /// from the source itself, and this stays 0).
    read: usize,
    shared: Arc<Shared>,
    kind: &'static str,
    empty: &'static str,
    bg: Background,
    /// A [`single`] listing whose size is still being found.
    late_size: bool,
}

impl Drop for Listing {
    fn drop(&mut self) {
        self.shared.stop.store(true, Relaxed);
    }
}

fn order(a: &Entry, b: &Entry) -> Ordering {
    b.is_dir
        .cmp(&a.is_dir)
        .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        .then_with(|| a.name.cmp(&b.name))
}

fn rows(mut entries: Vec<Entry>) -> Vec<Row> {
    entries.sort_by(order);
    entries
        .into_iter()
        .map(|e| Row {
            size: match e.size {
                Some(n) if !e.is_dir => size_text(n),
                _ => String::new(),
            },
            date: match (e.modified, e.local) {
                (Some(t), _) => date_text(t),
                (None, Some(c)) => {
                    format!("{:04}-{:02}-{:02} {:02}:{:02}", c.year, c.month, c.day, c.hour, c.minute)
                }
                (None, None) => String::new(),
            },
            name: e.name,
            is_dir: e.is_dir,
        })
        .collect()
}

impl Listing {
    /// Brings `rows` up to date with the source: the first view reads a cheap one; each view
    /// takes what the thread of a slow one has read since the last.
    fn catch_up(&mut self) {
        if let Some(mut source) = self.source.take() {
            let first: Vec<Entry> = source.by_ref().take(CAP).collect();
            let all_read = first.len() < CAP;
            self.rows = rows(first);
            let shared = &self.shared;
            if all_read || source.next().is_none() {
                shared.finish(source.end());
            } else {
                shared.more.store(1, Relaxed);
                shared.phase.store(COUNTING, Relaxed);
                let shared = Arc::clone(shared);
                let wake = self.bg.wake;
                start(self.bg, move || count(&mut *source, &shared, &mut News::new(wake)));
            }
            return;
        }
        let first = self.shared.first.lock().unwrap_or_else(|p| p.into_inner());
        if first.len() != self.read {
            self.read = first.len();
            let first = first.clone();
            self.rows = rows(first);
        }
        if self.late_size && self.shared.phase.load(Relaxed) == DONE {
            self.late_size = false;
            if let (Some(row), n) = (self.rows.first_mut(), self.shared.size.load(Relaxed)) {
                row.size = if n == u64::MAX { String::new() } else { size_text(n) };
            }
        }
    }

    /// The line after the entries, if any.
    fn footer(&self) -> Option<String> {
        let more = self.shared.more.load(Relaxed);
        let some = !self.rows.is_empty();
        match self.shared.phase.load(Relaxed) {
            READING => Some("Reading\u{2026}".to_string()),
            COUNTING if self.late_size => None,
            COUNTING if more > 0 => Some(format!("and {more}+ more")),
            COUNTING => Some("Reading\u{2026}".to_string()),
            _ => match self.shared.end() {
                End::Damaged if some => Some(format!("{}The rest of this archive is damaged", and_more(more))),
                End::Damaged => Some("This archive is damaged".to_string()),
                End::Encrypted if some => Some(format!("{}The rest of this archive's file names are encrypted", and_more(more))),
                End::Encrypted => Some("This archive's file names are encrypted, so they can't be listed".to_string()),
                End::Complete if more > 0 => Some(format!("and {more} more")),
                End::Complete if !some => Some(self.empty.to_string()),
                End::Complete => None,
            },
        }
    }
}

/// "and N more. " ahead of a note, when there are more.
fn and_more(more: usize) -> String {
    if more > 0 {
        format!("and {more} more. ")
    } else {
        String::new()
    }
}

impl Document for Listing {
    fn kind(&self) -> &'static str {
        self.kind
    }

    fn view(&mut self, vp: &Viewport, m: &dyn Measure) -> Frame {
        self.catch_up();
        let footer = self.footer();
        let colors = theme::surround();
        let style = TextStyle::sized(vp.px(12)).colored(colors.text);
        let dir_style = TextStyle { bold: true, ..style };
        let dim = style.colored(colors.dim);
        let pad = vp.px(16);
        let row_h = m.line_height(&style) + vp.px(4);
        let date_w = m.text_width("0000-00-00 00:00", &dim) + vp.px(4);
        let size_w = m.text_width("000.0 KB", &dim) + vp.px(4);
        let gap = vp.px(16);
        let date_x = (vp.width - pad - date_w).max(pad);
        let size_x = (date_x - gap - size_w).max(pad);
        let name_w = (size_x - gap - pad).max(0);

        let count = self.rows.len() + usize::from(footer.is_some());
        let extent = Size { width: vp.width, height: 2 * pad + count as i32 * row_h };
        let line = row_h;
        let steps = Steps { line_x: line, line_y: line, page_y: (vp.height - line).max(line), wheel_y: 3 * line };
        let mut f = Frame::new(colors.bg, extent, steps);

        let first = ((vp.scroll_y - pad).max(0) / row_h) as usize;
        let last = ((vp.scroll_y + vp.height - pad).max(0) / row_h) as usize + 1;
        for i in first..last.min(count) {
            let y = pad + i as i32 * row_h - vp.scroll_y;
            match self.rows.get(i) {
                Some(r) => {
                    let s = if r.is_dir { dir_style } else { style };
                    f.text(Rect::new(pad, y, name_w, row_h), r.name.clone(), s);
                    let size = if self.late_size { "\u{2026}" } else { r.size.as_str() };
                    if !size.is_empty() {
                        f.text(Rect::new(size_x, y, size_w, row_h), size.to_string(), TextStyle { align: Align::Right, ..dim });
                    }
                    if !r.date.is_empty() {
                        f.text(Rect::new(date_x, y, date_w, row_h), r.date.clone(), dim);
                    }
                }
                None => {
                    if let Some(text) = &footer {
                        f.text(Rect::new(pad, y, (vp.width - 2 * pad).max(0), row_h), text.clone(), dim);
                    }
                }
            }
        }
        f
    }
}
