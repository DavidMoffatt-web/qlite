//! Folders: a list of the folder's contents (name, size, date), folders first, then by name
//! ignoring case. Listed lazily: `open` only opens the directory; the first `view` reads its
//! first [`CAP`] entries and no more, and a background thread counts the rest for
//! "and N more", so a network folder with 100,000 files neither stalls the Preview nor fills
//! its memory. Folders come first among the entries read; a folder beyond the cap is counted.

use std::{
    cmp::Ordering,
    path::Path,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
        Arc,
    },
    time::SystemTime,
};

use super::{
    file_card::{date_text, size_text},
    platform::CivilTime,
    theme, Align, Document, Format, Frame, Measure, OpenContext, Rect, Size, Steps, TextStyle, Viewport,
};

pub const EXTENSIONS: &[&str] = &[];

pub const FORMAT: Format = Format { name: "folder", extensions: EXTENSIONS, folders: true, open };

/// Most entries shown; the rest are counted.
pub const CAP: usize = 500;


/// One item of a folder, as its listing shows it.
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

type Entries = Box<dyn Iterator<Item = Entry> + Send>;

fn open(path: &Path, _ctx: &OpenContext) -> Result<Box<dyn Document>, String> {
    let dir = std::fs::read_dir(path).map_err(|e| format!("This folder can't be read: {e}"))?;
    Ok(from_entries(dir.flatten().map(|e| {
        let name = e.file_name().to_string_lossy().into_owned();
        // On Windows both come from the directory enumeration itself, with no extra I/O.
        let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
        let meta = e.metadata().ok();
        let modified = meta.as_ref().and_then(|m| m.modified().ok());
        Entry { name, is_dir, size: meta.as_ref().map(|m| m.len()), modified, local: None }
    })))
}

/// A folder listing of `entries`, in the order the directory gives them. Nothing is read
/// until the first view, which reads [`CAP`] entries plus one to know whether there are more.
pub fn from_entries(entries: impl Iterator<Item = Entry> + Send + 'static) -> Box<dyn Document> {
    listing(entries, "folder", "This folder is empty")
}

/// [`from_entries`] for something else that lists like a folder (a zip's contents): `kind`
/// names the document, and `empty` is the note shown when there are no entries.
pub fn listing(
    entries: impl Iterator<Item = Entry> + Send + 'static,
    kind: &'static str,
    empty: &'static str,
) -> Box<dyn Document> {
    Box::new(Folder { pending: Some(Box::new(entries)), rows: Vec::new(), more: Arc::new(Count::default()), kind, empty, loading: None, background: false })
}

/// [`listing`] for entries that are slow to reach (a compressed tar, decompressed to find
/// each one): a thread reads them, and each view shows the ones read so far, so a big file
/// at the front of the archive never holds up the window.
pub fn listing_in_background(
    entries: impl Iterator<Item = Entry> + Send + 'static,
    kind: &'static str,
    empty: &'static str,
) -> Box<dyn Document> {
    let more = Arc::new(Count::default());
    let loading = Arc::new(Loading::default());
    let (thread_more, thread_loading) = (Arc::clone(&more), Arc::clone(&loading));
    let mut entries = entries;
    std::thread::spawn(move || {
        for e in entries.by_ref() {
            if thread_more.stop.load(Relaxed) {
                return;
            }
            let mut got = thread_loading.entries.lock().unwrap_or_else(|p| p.into_inner());
            got.push(e);
            if got.len() == CAP {
                break;
            }
        }
        thread_loading.done.store(true, Relaxed);
        count_rest(&mut entries, &thread_more);
    });
    Box::new(Folder { pending: None, rows: Vec::new(), more, kind, empty, loading: Some(loading), background: true })
}

/// The first entries of a [`listing_in_background`], as its thread reads them.
#[derive(Default)]
struct Loading {
    entries: std::sync::Mutex<Vec<Entry>>,
    /// Set once the first [`CAP`] entries (or all of them) are read.
    done: AtomicBool,
}

/// Counts what is left of `entries` into `more`, stopping early if the document goes away.
fn count_rest(entries: &mut dyn Iterator<Item = Entry>, more: &Count) {
    for _ in entries {
        if more.stop.load(Relaxed) {
            return;
        }
        more.n.fetch_add(1, Relaxed);
    }
    more.done.store(true, Relaxed);
}

struct Row {
    name: String,
    is_dir: bool,
    size: String,
    date: String,
}

/// Entries beyond [`CAP`], counted off the UI thread.
#[derive(Default)]
struct Count {
    n: AtomicUsize,
    done: AtomicBool,
    /// Set when the document goes away, so the count stops early.
    stop: AtomicBool,
}

struct Folder {
    /// The directory, until the first view reads it.
    pending: Option<Entries>,
    rows: Vec<Row>,
    more: Arc<Count>,
    kind: &'static str,
    empty: &'static str,
    /// For [`listing_in_background`], until its first entries are all read.
    loading: Option<Arc<Loading>>,
    /// True for a [`listing_in_background`]: it repaints while reading and counting.
    background: bool,
}

impl Drop for Folder {
    fn drop(&mut self) {
        self.more.stop.store(true, Relaxed);
    }
}

fn order(a: &Entry, b: &Entry) -> Ordering {
    b.is_dir
        .cmp(&a.is_dir)
        .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        .then_with(|| a.name.cmp(&b.name))
}

/// The first [`CAP`] entries in display order. If there are more, a thread counts them into
/// `more`; otherwise `more` is marked done at zero.
fn list(mut entries: Entries, more: &Arc<Count>) -> Vec<Row> {
    let mut first: Vec<Entry> = entries.by_ref().take(CAP).collect();
    first.sort_by(order);
    if first.len() == CAP && entries.next().is_some() {
        more.n.store(1, Relaxed);
        let count = Arc::clone(more);
        std::thread::spawn(move || count_rest(&mut entries, &count));
    } else {
        more.done.store(true, Relaxed);
    }
    rows(first)
}

fn rows(entries: Vec<Entry>) -> Vec<Row> {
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

impl Document for Folder {
    fn kind(&self) -> &'static str {
        self.kind
    }

    fn repaint_after(&self) -> Option<u32> {
        let counting = self.more.n.load(Relaxed) > 0 && !self.more.done.load(Relaxed);
        (self.background && (self.loading.is_some() || counting)).then_some(150)
    }

    fn view(&mut self, vp: &Viewport, m: &dyn Measure) -> Frame {
        if let Some(dir) = self.pending.take() {
            self.rows = list(dir, &self.more);
        }
        if let Some(loading) = self.loading.clone() {
            let done = loading.done.load(Relaxed);
            let got = loading.entries.lock().unwrap_or_else(|p| p.into_inner());
            if got.len() != self.rows.len() || done {
                let mut first = got.clone();
                drop(got);
                first.sort_by(order);
                self.rows = rows(first);
            }
            if done {
                self.loading = None;
            }
        }
        let reading = self.loading.is_some();
        let (more, counted) = (self.more.n.load(Relaxed), self.more.done.load(Relaxed));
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

        // Rows after the entries: "and N more" ("N+" while still counting), or a note for an
        // empty folder.
        let footer = if reading {
            Some("Reading\u{2026}".to_string())
        } else if self.rows.is_empty() {
            Some(self.empty.to_string())
        } else if more > 0 {
            Some(format!("and {more}{} more", if counted { "" } else { "+" }))
        } else {
            None
        };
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
                    if !r.size.is_empty() {
                        f.text(Rect::new(size_x, y, size_w, row_h), r.size.clone(), TextStyle { align: Align::Right, ..dim });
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
