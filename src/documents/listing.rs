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
//! - **Counting** what is left, on a thread, as "and N+ more". Not for a slow source: counting
//!   it would mean decompressing all of it (a second of CPU for a 36 MB tar.bz2) only to
//!   say how many more there are, so it ends at "and more" once one entry past [`CAP`] is found.
//!   Nor for a plain tar ([`Cost::Headers`]), whose headers are spread through the whole file.
//!
//! A listing that stopped at [`CAP`] offers "Show all", which reads the source again from the
//! start, on a thread, up to [`ALL_CAP`] entries, and counts the rest. It lasts for that
//! preview only, so the next file opens as fast as ever.
//! - **Done**: "and N more", and a note if the source ended early because it is damaged or
//!   encrypted.
//!
//! The thread wakes the window when it has news (at most every [`NEWS_EVERY`], and at each
//! change of phase), so nothing repaints on a timer. Inside an email nothing would repaint it,
//! so there every phase runs at once, before the first view returns. Threads are started
//! through [`OpenContext::background`], which tests set to run jobs inline so every phase runs
//! to the end without waiting.

use crate::cut::Cut;
use std::{
    cmp::Ordering,
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicU8, AtomicUsize, Ordering::Relaxed},
        Arc, Mutex,
    },
    time::{Duration, Instant, SystemTime},
};

use std::{
    fs::File,
    io::{BufWriter, Write as _},
    path::{Path, PathBuf},
};

use super::{
    file_card::{self, date_text, size_text},
    platform::Host,
    locale::CivilTime,
    theme, Align, Color, Document, Frame, Measure, OpenContext, Rect, Size, Steps, TextStyle, Viewport,
};
use crate::handover::CopyOutcome;
use crate::host_frame::mix;

/// Most entries shown; the rest are counted.
pub const CAP: usize = 500;

/// Most entries shown after "Show all" (about 10 to 15 MB); the rest are counted.
pub const ALL_CAP: usize = 50_000;

/// A listing with up to this many rows opens with every folder open.
pub const OPEN_ALL_UP_TO: usize = 60;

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

impl Entries for Box<dyn Entries> {
    fn end(&self) -> End {
        (**self).end()
    }
}

/// Reads a listing's source again from the start, for "Show all".
pub type Again = Arc<dyn Fn() -> Result<Box<dyn Entries>, String> + Send + Sync>;

/// What it costs to reach each entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cost {
    /// Headers read straight from the disk or a map: the first view reads the first [`CAP`],
    /// and a thread counts the rest.
    Cheap,
    /// Headers read from a map but spread through the whole file (a plain tar): the first
    /// view reads the first [`CAP`], and the rest isn't counted.
    Headers,
    /// Each entry has to be decompressed to: read on a thread from the start, and only as far
    /// as one entry past [`CAP`] (what is left isn't counted).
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
    new_with(entries, cost, kind, empty, ctx, None, None)
}

/// [`new`] for an archive whose files can be copied out: a click on a file previews it in
/// the same window (see [`Extract`]). With `again`, a listing that stops at [`CAP`] offers
/// "Show all".
pub fn new_with(
    entries: impl Entries + 'static,
    cost: Cost,
    kind: &'static str,
    empty: &'static str,
    ctx: &OpenContext,
    extract: Option<Extract>,
    again: Option<Again>,
) -> Box<dyn Document> {
    let bg = host(ctx);
    let mut doc = Listing::blank(kind, empty, bg, ctx, extract);
    // Inside an email nothing would repaint the listing as it filled in.
    doc.again = again.filter(|_| ctx.embedded_rows.is_none());
    doc.counts_rest = cost == Cost::Cheap;
    let shared = Arc::clone(&doc.shared);
    match cost {
        Cost::Cheap | Cost::Headers => doc.source = Some(Box::new(entries)),
        Cost::Slow => start(bg, move || read(entries, &shared, &mut News::new(bg.wake), CAP, false)),
    }
    Box::new(doc)
}

/// A listing of one file (what a compressed file that holds no tar holds). With `size`, the
/// size column shows "…" until the job has found it.
pub fn single(entry: Entry, size: Option<SizeJob>, kind: &'static str, ctx: &OpenContext) -> Box<dyn Document> {
    single_with(entry, size, kind, ctx, None)
}

/// [`single`] whose one file can be copied out and previewed.
pub fn single_with(entry: Entry, size: Option<SizeJob>, kind: &'static str, ctx: &OpenContext, extract: Option<Extract>) -> Box<dyn Document> {
    let bg = host(ctx);
    let mut doc = Listing::blank(kind, "", bg, ctx, extract);
    doc.late_size = size.is_some();
    let shared = Arc::clone(&doc.shared);
    shared.first.lock().unwrap_or_else(|p| p.into_inner()).push(entry);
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

/// Where [`Extract`] hands each file it finds: its name, and its data or why it can't be
/// read. An error back stops the extract.
pub type Sink<'a> = &'a mut dyn FnMut(&str, Result<&mut dyn std::io::Read, String>) -> Result<(), String>;

/// Copies files out of an archive: those `wanted` names (as [`Entry::name`] gives them), each
/// handed to the sink as it is reached, in the archive's order. A name not handed over isn't
/// in the archive (any more). An error means the archive itself can't be read. Called on the
/// window's thread for a click on a file, and on a thread of its own for "Copy to...".
/// A file over `limit` bytes is handed over as [`too_large`] rather than read.
pub type Extract = Arc<dyn Fn(&[String], u64, Sink<'_>) -> Result<(), String> + Send + Sync>;

/// Copies the one file `name` out into `out`, no more than [`INSIDE_CAP`].
pub fn extract_one(extract: &Extract, name: &str, out: &mut dyn std::io::Write) -> Result<(), String> {
    let mut found = false;
    extract(&[name.to_string()], INSIDE_CAP, &mut |_, data| {
        found = true;
        let mut out = Capped { out: &mut *out, written: 0, cap: INSIDE_CAP };
        std::io::copy(data?, &mut out).map(|_| ()).map_err(|e| unpack_error(&e))
    })?;
    if found { Ok(()) } else { Err("This file isn't in the archive any more".to_string()) }
}

/// Largest file copied out of an archive to preview.
pub const INSIDE_CAP: u64 = 256 << 20;

/// Too large to copy out, said the same way by every archive.
pub fn too_large(limit: u64) -> String {
    if limit >= 1 << 30 {
        format!("Too large to copy out of the archive (over {} GB)", limit >> 30)
    } else {
        format!("Too large to preview from inside the archive (over {} MB)", limit >> 20)
    }
}

/// The message for a failed unpack: the cap's own message when [`Capped`] stopped it.
pub fn unpack_error(e: &std::io::Error) -> String {
    let text = e.to_string();
    if text.starts_with("Too large") { text } else { format!("This file can't be unpacked: {text}") }
}

/// A writer that refuses to go past [`INSIDE_CAP`], so a file that says it is small but
/// decompresses to more (a zip bomb) stops there.
pub struct Capped<'a> {
    pub out: &'a mut dyn std::io::Write,
    pub written: u64,
    pub cap: u64,
}

impl std::io::Write for Capped<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.written + buf.len() as u64 > self.cap {
            return Err(std::io::Error::other(too_large(self.cap)));
        }
        let n = self.out.write(buf)?;
        self.written += n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.out.flush()
    }
}

/// Inside another document (an email) nothing repaints the listing as it fills in, so it is
/// read there and then (attachments are small).
fn host(ctx: &OpenContext) -> Host {
    if ctx.embedded_rows.is_some() {
        ctx.host.inline()
    } else {
        ctx.host
    }
}

/// Starts a listing's job. (No thread to be had leaves the listing at "Reading…": the
/// process is out of resources and has worse problems.)
fn start(bg: Host, job: impl FnOnce() + Send + 'static) {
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
    /// Of those, the folders, and the bytes of the files whose size is known.
    more_dirs: AtomicUsize,
    more_bytes: AtomicU64,
    /// An [`End`], once done.
    end: AtomicU8,
    /// A [`single`] file's size, once found ([`u64::MAX`] until then).
    size: AtomicU64,
    /// Set when the document goes away, so the thread stops early.
    stop: AtomicBool,
    /// A [`Cost::Slow`] source had more than [`CAP`] entries, and the rest weren't counted.
    uncounted: AtomicBool,
}

impl Default for Shared {
    fn default() -> Self {
        Shared {
            phase: AtomicU8::new(READING),
            first: Mutex::new(Vec::new()),
            more: AtomicUsize::new(0),
            more_dirs: AtomicUsize::new(0),
            more_bytes: AtomicU64::new(0),
            end: AtomicU8::new(End::Complete as u8),
            size: AtomicU64::new(u64::MAX),
            stop: AtomicBool::new(false),
            uncounted: AtomicBool::new(false),
        }
    }
}

impl Shared {
    /// Counts `e`, one of the entries beyond [`CAP`]; returns how many there are now.
    fn tally(&self, e: &Entry) -> usize {
        if e.is_dir {
            self.more_dirs.fetch_add(1, Relaxed);
        } else if let Some(n) = e.size {
            self.more_bytes.fetch_add(n, Relaxed);
        }
        self.more.fetch_add(1, Relaxed) + 1
    }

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

/// The thread of a [`Cost::Slow`] listing, and of "Show all": reads the first `cap` entries
/// into `shared`, then counts the rest, or (without `count_rest`) finds only whether there
/// are more.
fn read(mut entries: impl Entries, shared: &Shared, news: &mut News, cap: usize, count_rest: bool) {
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
        if first.len() == cap {
            break;
        }
        drop(first);
        news.tell();
    }
    if count_rest {
        shared.phase.store(COUNTING, Relaxed);
        news.now();
        count(&mut entries, shared, news);
        return;
    }
    match entries.next() {
        Some(_) => {
            shared.uncounted.store(true, Relaxed);
            shared.finish(End::Complete);
        }
        None => shared.finish(entries.end()),
    }
    news.now();
}

/// Counts what is left of `entries` into `shared`, stopping early if the document goes away.
fn count(entries: &mut dyn Entries, shared: &Shared, news: &mut News) {
    while let Some(e) = entries.next() {
        if shared.stop.load(Relaxed) {
            return;
        }
        // The clock is read once every 256 entries, not for each.
        if shared.tally(&e) % 256 == 0 {
            news.tell();
        }
    }
    shared.finish(entries.end());
    news.now();
}

/// One line of the listing: a folder or a file, indented under the folders that hold it.
struct Row {
    /// The last part of the entry's path.
    name: String,
    depth: usize,
    is_dir: bool,
    /// A file's size; for a folder, what the files under it add up to, when every entry was
    /// read (else empty).
    size: String,
    date: String,
    /// A folder's path inside the archive ("a/b"), which keeps it open or closed when the rows
    /// are rebuilt; a file's name as the archive gives it, to copy it out by.
    path: String,
}

impl Row {
    /// What keeps a row picked while rows are rebuilt.
    fn key(&self) -> (bool, String) {
        (self.is_dir, self.path.clone())
    }
}

/// What the rows add up to: the line above the column names.
#[derive(Clone, Copy, Default)]
struct Tally {
    files: usize,
    dirs: usize,
    /// The sizes of the files that have one.
    bytes: u64,
}

struct Listing {
    /// A [`Cost::Cheap`] source, until the first view reads it.
    source: Option<Box<dyn Entries>>,
    rows: Vec<Row>,
    /// The rows shown: indexes into `rows` not inside a closed folder. Made by [`Listing::shown`].
    shown: Vec<usize>,
    /// Folders the user opened (true) or closed (false) by clicking, by path. The rest follow
    /// [`Listing::open_by_default`].
    toggled: HashMap<String, bool>,
    /// For each row, whether it is an open folder (its arrow points down).
    opens: Vec<bool>,
    tally: Tally,
    /// `rows` were made from every entry, so folders show their sizes.
    whole: bool,
    /// `rows` came from a [`Cost::Cheap`] source, read by the first view.
    cheap: bool,
    /// How many of [`Shared::first`] `rows` were made from (a cheap source's rows are made
    /// from the source itself, and this stays 0).
    read: usize,
    shared: Arc<Shared>,
    kind: &'static str,
    empty: &'static str,
    bg: Host,
    /// A [`single`] listing whose size is still being found.
    late_size: bool,
    /// Copies a file out of the archive; `None` for a folder or an archive that can't.
    extract: Option<Extract>,
    /// What a copied-out file is opened with.
    ctx: Option<OpenContext>,
    /// The file being previewed in the listing's place.
    inside: Option<Inside>,
    /// This preview's folder for copied-out files.
    temp: Option<OwnFolder>,
    /// Files copied out so far, for their names.
    copies: usize,
    /// Rows picked with Ctrl or Shift+click for "Copy to...", by [`Row::key`] (row numbers
    /// change as rows are rebuilt).
    selected: std::collections::BTreeSet<(bool, String)>,
    /// Where a Shift+click range starts.
    anchor: Option<(bool, String)>,
    /// The "Copy to..." under way or last done.
    copy: Option<Arc<CopyJob>>,
    /// Reads the source again for "Show all"; `None` where there is no such link.
    again: Option<Again>,
    /// "Show all" was clicked: the source is being (or was) read again, up to [`ALL_CAP`].
    all: bool,
    /// While "Show all" reads, the rows already shown stay until it has read as many.
    floor: usize,
    /// The "Show all" link, as last drawn.
    show_all: Option<Rect>,
    /// A cheap source's rest is counted (not for [`Cost::Headers`]).
    counts_rest: bool,
    /// The rows were made from every entry the thread read, and those entries let go.
    settled: bool,
    /// The bar's buttons as last drawn: Copy to..., Clear, and the whole bar.
    bar: Option<(Rect, Rect, Rect)>,
}

/// A "Copy to..." in progress: the files are unpacked into a staging folder on a thread,
/// then copied out by the platform ([`super::platform::Platform::copy_out`]), which says
/// when it is done; the staging folder is deleted then.
struct CopyJob {
    state: Mutex<CopyState>,
    /// What the job made in the staging folder, deleted once the copy is over.
    made: Mutex<Made>,
    /// The listing is gone: the job also removes the listing's own temporary folder.
    gone: AtomicBool,
    temp: PathBuf,
    wake: fn(),
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum CopyState {
    Unpacking(usize),
    /// Unpacked; the folder dialog and the copy are the platform's now.
    Waiting,
    Finished(String),
    /// The selection was cleared after a finished copy, whose message stays up.
    Shown(String),
    Cancelled,
}

impl CopyJob {
    fn set(&self, state: CopyState) {
        *self.state.lock().unwrap_or_else(|p| p.into_inner()) = state;
        (self.wake)();
    }

    fn state(&self) -> CopyState {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// The copy is over: deletes what it unpacked, and the listing's folder if it is gone.
    fn finish(&self, state: CopyState) {
        self.made.lock().unwrap_or_else(|p| p.into_inner()).clean();
        if self.gone.load(Relaxed) {
            let _ = std::fs::remove_dir(&self.temp);
        }
        self.set(state);
    }
}

/// Files and folders a "Copy to..." made, all inside its own new staging folder: the only
/// things it deletes, files first, then folders deepest first, and only when empty.
#[derive(Default)]
struct Made {
    files: Vec<PathBuf>,
    dirs: Vec<PathBuf>,
}

impl Made {
    fn clean(&mut self) {
        for f in self.files.drain(..) {
            let _ = std::fs::remove_file(f);
        }
        for d in self.dirs.drain(..).rev() {
            let _ = std::fs::remove_dir(d);
        }
    }
}

/// Bytes unpacked for one "Copy to..." at most.
pub const COPY_CAP: u64 = 4 << 30;

impl Drop for Listing {
    fn drop(&mut self) {
        self.shared.stop.store(true, Relaxed);
        // The open file and its copy go before the folder they are in.
        self.inside = None;
        // A copy still under way removes its staging folder (and then this listing's) when done.
        if let Some(job) = &self.copy {
            job.gone.store(true, Relaxed);
        }
    }
}

/// A file from the archive, previewed in the listing's place.
struct Inside {
    /// Let go before `copy`, which it may have mapped.
    doc: Box<dyn Document>,
    copy: Option<TempCopy>,
    /// Which file of the archive it is.
    at: Place,
    /// The Back button, as last drawn.
    button: Rect,
}

/// A file open from an archive's listing, enough to open it again.
struct Place {
    /// Its path inside the archive, and its name.
    path: String,
    name: String,
    /// Where the listing was scrolled, to go back to.
    back: Viewport,
    /// "Show all" was chosen on it.
    all: bool,
}

/// The copy a file was opened from, in a folder of its own: both are deleted when it closes.
struct TempCopy(PathBuf);

impl Drop for TempCopy {
    fn drop(&mut self) {
        if !delete_copy(&self.0) {
            LEFT.lock().unwrap_or_else(|p| p.into_inner()).push(Left::Copy(self.0.clone()));
        }
    }
}

/// Deletes the copy at `file`, then its folder. False if either is still there: a video's
/// player closes in the background and has the file open for a moment longer.
fn delete_copy(file: &Path) -> bool {
    gone(std::fs::remove_file(file)) && file.parent().is_none_or(|folder| gone(std::fs::remove_dir(folder)))
}

fn gone(deleted: std::io::Result<()>) -> bool {
    deleted.map_or_else(|e| e.kind() == std::io::ErrorKind::NotFound, |()| true)
}

/// What a [`TempCopy`] or an [`OwnFolder`] couldn't delete as it closed.
enum Left {
    Copy(PathBuf),
    Folder(PathBuf),
}

static LEFT: Mutex<Vec<Left>> = Mutex::new(Vec::new());

/// Tries again to delete the copies (and their folders) that were still in use when their
/// preview closed. True if none is left. The Viewer calls it before it exits.
pub fn delete_leftovers() -> bool {
    let mut left = LEFT.lock().unwrap_or_else(|p| p.into_inner());
    // In the order they were let go: a copy comes before the folder it is in.
    left.retain(|l| match l {
        Left::Copy(file) => !delete_copy(file),
        Left::Folder(dir) => !gone(std::fs::remove_dir(dir)),
    });
    left.is_empty()
}

/// A listing's own folder for copied-out files, removed with it: only once empty, never a
/// recursive delete.
struct OwnFolder(PathBuf);

impl Drop for OwnFolder {
    fn drop(&mut self) {
        if !gone(std::fs::remove_dir(&self.0)) {
            LEFT.lock().unwrap_or_else(|p| p.into_inner()).push(Left::Folder(self.0.clone()));
        }
    }
}

/// What was open from inside a file, kept while the file is opened again
/// ([`Document::take_inside`], [`Document::put_inside`]).
pub struct Kept(Keep);

enum Keep {
    /// The open document itself: the archive hasn't changed (its window was just pinned), so a
    /// video plays on and nothing is copied out twice.
    Open { inside: Inside, temp: Option<OwnFolder>, copies: usize },
    /// Only which file it was (and which file inside that): it is read again.
    Again { at: Place, inner: Option<Box<Kept>> },
}

impl Kept {
    /// Lets the document and its copy go: the file is to be read again (it changed, or F5).
    pub fn again(self) -> Kept {
        match self.0 {
            Keep::Open { mut inside, .. } => {
                let inner = inside.doc.take_inside().map(|k| Box::new(k.again()));
                Kept(Keep::Again { at: inside.at, inner })
            }
            Keep::Again { .. } => self,
        }
    }
}

impl Listing {
    fn blank(kind: &'static str, empty: &'static str, bg: Host, ctx: &OpenContext, extract: Option<Extract>) -> Listing {
        // Inside an email a click doesn't reach the listing: nothing is copied out there.
        let extract = extract.filter(|_| ctx.embedded_rows.is_none());
        Listing {
            source: None,
            rows: Vec::new(),
            shown: Vec::new(),
            toggled: HashMap::new(),
            opens: Vec::new(),
            tally: Tally::default(),
            whole: false,
            cheap: false,
            read: 0,
            shared: Arc::new(Shared::default()),
            kind,
            empty,
            bg,
            late_size: false,
            ctx: extract.as_ref().map(|_| ctx.clone()),
            extract,
            inside: None,
            temp: None,
            copies: 0,
            selected: Default::default(),
            anchor: None,
            copy: None,
            bar: None,
            again: None,
            all: false,
            floor: 0,
            show_all: None,
            counts_rest: true,
            settled: false,
        }
    }

    /// The row shown at window height `y`, if any.
    fn row_at(&self, vp: &Viewport, m: &dyn Measure, y: i32) -> Option<usize> {
        let Layout { row_h, top, .. } = self.layout(vp, m);
        let y = y + vp.scroll_y - top;
        if y < 0 {
            return None;
        }
        self.shown.get((y / row_h) as usize).copied()
    }

    /// True if a click on a file row opens it.
    fn opens_files(&self) -> bool {
        self.extract.is_some() && !self.late_size
    }

    /// A folder of this preview's own in the temporary folder, made on first use.
    fn temp_dir(&mut self) -> Result<PathBuf, String> {
        // A copy of an earlier listing's, still under way when that was let go, may have
        // removed the folder since.
        if let Some(t) = self.temp.as_ref().filter(|t| t.0.is_dir()) {
            return Ok(t.0.clone());
        }
        static N: AtomicUsize = AtomicUsize::new(0);
        let mut err = None;
        for _ in 0..16 {
            let dir = std::env::temp_dir().join(format!("qlite-archive-{}-{}", std::process::id(), N.fetch_add(1, Relaxed)));
            match std::fs::create_dir(&dir) {
                Ok(()) => {
                    self.temp = Some(OwnFolder(dir.clone()));
                    return Ok(dir);
                }
                Err(e) => err = Some(e),
            }
        }
        Err(format!("Couldn't copy the file out: {}", err.map(|e| e.to_string()).unwrap_or_default()))
    }

    /// Copies the file at `at` out and opens it in the listing's place. A file that can't be
    /// copied opens as its File card, saying why.
    fn open_inside(&mut self, at: Place) {
        let Place { path, name, .. } = &at;
        // A video opened before this one has let go of its copy by now.
        delete_leftovers();
        self.copies += 1;
        let result = self.temp_dir().and_then(|dir| {
            // Each copy in a folder of its own, under (a safe form of) its own name, so a File
            // card or a window title shows the name it has in the archive.
            let folder = dir.join(self.copies.to_string());
            std::fs::create_dir(&folder).map_err(|e| format!("Couldn't copy the file out: {e}"))?;
            let file = folder.join(safe_name(name));
            // create_new: never write over (or later delete) a file this preview did not make.
            let f = File::options().write(true).create_new(true).open(&file).map_err(|e| format!("Couldn't copy the file out: {e}"))?;
            let mut w = BufWriter::new(f);
            let extract = self.extract.as_ref().ok_or("This archive's files can't be opened")?;
            let copied = extract_one(extract, path, &mut w).and_then(|()| w.flush().map_err(|e| format!("Couldn't copy the file out: {e}")));
            drop(w);
            match copied {
                Ok(()) => Ok(file),
                Err(e) => {
                    let _ = std::fs::remove_file(&file);
                    let _ = std::fs::remove_dir(&folder);
                    Err(e)
                }
            }
        });
        let (doc, copy) = match result {
            Ok(file) => (self.open_copy(&file, at.all), Some(TempCopy(file))),
            Err(reason) => (file_card::not_on_disk(Path::new(name), &reason), None),
        };
        self.inside = Some(Inside { doc, copy, at, button: Rect::new(0, 0, 0, 0) });
    }

    /// Opens a copied-out file, every part of it with `all`.
    fn open_copy(&self, file: &Path, all: bool) -> Box<dyn Document> {
        let ctx = self.ctx.as_ref().expect("a context wherever files can be copied out");
        super::open(file, &OpenContext { show_all: all, ..ctx.clone() })
    }
}

impl Listing {
    /// A click on a folder's row opens or closes it; on a file's, previews it in the
    /// listing's place, where the Back button returns to the listing as it was.
    fn plain_click(&mut self, vp: &Viewport, m: &dyn Measure, x: i32, y: i32) -> Option<Viewport> {
        if self.bar.is_some_and(|(_, _, bar)| inside(bar, x, y)) {
            return None;
        }
        if self.show_all.is_some_and(|r| inside(r, x, y)) {
            self.read_all();
            return Some(*vp);
        }
        let at = self.row_at(vp, m, y)?;
        let row = &self.rows[at];
        if !row.is_dir {
            if !self.opens_files() {
                return None;
            }
            let at = Place { path: row.path.clone(), name: row.name.clone(), back: *vp, all: false };
            self.open_inside(at);
            return Some(vp.scrolled(0, 0));
        }
        let open = !self.opens[at];
        self.toggled.insert(row.path.clone(), open);
        self.shown();
        Some(*vp)
    }

    /// Ctrl+click (`range` false) adds or removes row `at`; Shift+click picks the rows shown
    /// from the last one clicked to `at`.
    fn pick(&mut self, at: usize, range: bool) {
        let key = self.rows[at].key();
        if let Some(CopyState::Shown(_) | CopyState::Cancelled) = self.copy.as_ref().map(|j| j.state()) {
            self.copy = None;
        }
        let from = self.anchor.as_ref().and_then(|a| self.shown.iter().position(|&i| self.rows[i].key() == *a));
        match (range, from, self.shown.iter().position(|&i| i == at)) {
            (true, Some(from), Some(to)) => {
                self.selected.clear();
                for &i in &self.shown[from.min(to)..=from.max(to)] {
                    self.selected.insert(self.rows[i].key());
                }
            }
            _ => {
                if !self.selected.remove(&key) {
                    self.selected.insert(key.clone());
                }
                self.anchor = Some(key);
            }
        }
    }

    /// What "Copy to..." unpacks: each picked file under its own name, and every file listed
    /// under each picked folder under its path from that folder (the folder's name first).
    fn copy_plan(&self) -> Vec<(String, Vec<String>)> {
        let mut plan = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for (i, r) in self.rows.iter().enumerate() {
            if !self.selected.contains(&r.key()) {
                continue;
            }
            if !r.is_dir {
                if seen.insert(r.path.clone()) {
                    plan.push((r.path.clone(), vec![safe_name(&r.name)]));
                }
                continue;
            }
            // A folder's rows follow it, deeper, up to the next row as shallow as it.
            for c in self.rows[i + 1..].iter().take_while(|c| c.depth > r.depth).filter(|c| !c.is_dir) {
                if seen.insert(c.path.clone()) {
                    let rel: Vec<String> = parts(&c.path).get(r.depth..).unwrap_or_default().iter().map(|p| safe_name(p)).collect();
                    if !rel.is_empty() {
                        plan.push((c.path.clone(), rel));
                    }
                }
            }
        }
        plan
    }

    /// "Copy to...": unpacks the picked files into a new staging folder on a thread, then
    /// hands them to the platform to copy where the user says.
    fn start_copy(&mut self) {
        let Some(extract) = self.extract.clone() else { return };
        let plan = self.copy_plan();
        let items = self.selected.len();
        let staging = self.temp_dir().and_then(|dir| {
            self.copies += 1;
            let staging = dir.join(format!("out-{}", self.copies));
            std::fs::create_dir(&staging).map(|()| (dir, staging)).map_err(|e| format!("Couldn't unpack the files: {e}"))
        });
        let (temp, staging) = match staging {
            Ok(s) => s,
            Err(e) => {
                let job = CopyJob::new(PathBuf::new(), self.bg.wake, Made::default());
                job.set(CopyState::Shown(e));
                self.copy = Some(Arc::new(job));
                return;
            }
        };
        let job = Arc::new(CopyJob::new(temp, self.bg.wake, Made { files: Vec::new(), dirs: vec![staging.clone()] }));
        job.set(CopyState::Unpacking(plan.len()));
        self.copy = Some(Arc::clone(&job));
        let platform = self.bg.platform;
        start(self.bg, move || {
            let (files, skipped) = match unpack(&extract, &plan, &staging, &job) {
                Ok(done) => done,
                Err(e) => return job.finish(CopyState::Finished(format!("Couldn't unpack the files: {e}"))),
            };
            let note = match skipped.as_slice() {
                [] => String::new(),
                [one] => format!(". Not copied: {one}"),
                [first, rest @ ..] => format!(". {} not copied, such as {first}", rest.len() + 1),
            };
            if files == 0 {
                return job.finish(CopyState::Finished(format!("Nothing was copied{note}")));
            }
            // The Preview moved on while unpacking: no folder dialog for a file no longer
            // shown (whose Mark-of-the-Web the Helper may no longer know).
            if job.gone.load(Relaxed) {
                return job.finish(CopyState::Cancelled);
            }
            job.set(CopyState::Waiting);
            (platform.copy_out)(&staging, items, Box::new(move |outcome| match outcome {
                CopyOutcome::Done(text) => job.finish(CopyState::Finished(format!("{text}{note}"))),
                CopyOutcome::Failed(text) => job.finish(CopyState::Finished(text)),
                CopyOutcome::Cancelled => job.finish(CopyState::Cancelled),
            }));
        });
    }
}

impl CopyJob {
    fn new(temp: PathBuf, wake: fn(), made: Made) -> CopyJob {
        CopyJob { state: Mutex::new(CopyState::Waiting), made: Mutex::new(made), gone: AtomicBool::new(false), temp, wake }
    }
}

/// Unpacks the files of `plan` into `staging`, each at its path there. Returns how many were
/// unpacked, and the ones that couldn't be, with why.
fn unpack(extract: &Extract, plan: &[(String, Vec<String>)], staging: &Path, job: &CopyJob) -> Result<(usize, Vec<String>), String> {
    let names: Vec<String> = plan.iter().map(|(n, _)| n.clone()).collect();
    let (mut files, mut total, mut skipped) = (0usize, 0u64, Vec::new());
    extract(&names, COPY_CAP, &mut |name, data| {
        let Some((_, rel)) = plan.iter().find(|(n, _)| n == name) else { return Ok(()) };
        let shown = rel.join("/");
        let data = match data {
            Ok(d) => d,
            Err(why) => {
                skipped.push(format!("{shown} ({why})"));
                return Ok(());
            }
        };
        let Some((leaf, folders)) = rel.split_last() else { return Ok(()) };
        let mut dir = staging.to_path_buf();
        for part in folders {
            dir = dir.join(part);
            // The staging folder is new: a folder already there was made by this copy.
            match std::fs::create_dir(&dir) {
                Ok(()) => job.made.lock().unwrap_or_else(|p| p.into_inner()).dirs.push(dir.clone()),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.to_string()),
            }
        }
        // create_new: never over a file this copy did not make (two files of one name get " (2)").
        let made = (1..100).find_map(|n| {
            let p = dir.join(crate::copy_out::numbered(leaf, n));
            File::options().write(true).create_new(true).open(&p).ok().map(|f| (p, f))
        });
        let Some((path, f)) = made else { return Err(format!("Couldn't unpack {shown}")) };
        job.made.lock().unwrap_or_else(|p| p.into_inner()).files.push(path);
        let mut w = BufWriter::new(f);
        let mut out = Capped { out: &mut w, written: 0, cap: COPY_CAP - total.min(COPY_CAP) };
        let copied = std::io::copy(data, &mut out).and_then(|_| out.flush());
        total += out.written;
        match copied {
            Ok(()) => files += 1,
            Err(e) => skipped.push(format!("{shown} ({})", unpack_error(&e))),
        }
        Ok(())
    })?;
    Ok((files, skipped))
}

/// `name` made safe to create on Windows: letters, digits and a few marks kept, anything
/// else (`:`, `\`, control characters) turned into `_`, no trailing dots or spaces, and no
/// device name (CON, NUL, COM1...).
/// Longest name `safe_name` returns, in characters.
const MAX_NAME: usize = 120;

pub(crate) fn safe_name(name: &str) -> String {
    let mut s: String = name
        .chars()
        .map(|c| if c.is_alphanumeric() || " -_.()[],+&'!#$%@~".contains(c) { c } else { '_' })
        .collect();
    // A long name is shortened in the middle of its stem, so the extension still says what it is.
    if s.chars().count() > MAX_NAME {
        let ext_at = s.rfind('.').filter(|&i| s.cut(i..).chars().count() <= 16).unwrap_or(s.len());
        let keep = MAX_NAME.saturating_sub(s.cut(ext_at..).chars().count());
        let cut = s.char_indices().nth(keep).map_or(ext_at, |(i, _)| i.min(ext_at));
        s.replace_range(cut..ext_at, "");
    }
    while s.ends_with(['.', ' ']) {
        s.pop();
    }
    let stem = s.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    if s.is_empty() || s.starts_with(' ') || is_device(&stem) {
        s.insert(0, '_');
    }
    s
}

/// Whether `stem` (upper case, before any dot) is a name Windows keeps for a device: CON,
/// PRN, AUX, NUL, CONIN$, CONOUT$, and COM or LPT with one digit, superscript ¹²³ included.
fn is_device(stem: &str) -> bool {
    let numbered = ["COM", "LPT"].iter().any(|p| {
        let mut rest = stem.strip_prefix(p).unwrap_or("").chars();
        matches!((rest.next(), rest.next()), (Some('0'..='9' | '¹' | '²' | '³'), None))
    });
    numbered || ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&stem)
}

/// The parts of an entry's path. Archives made on Windows may use backslashes.
fn parts(name: &str) -> Vec<&str> {
    name.split(['/', '\\']).filter(|p| !p.is_empty() && *p != ".").collect()
}

/// Tree order: at each level folders first, then by name ignoring case. A path that is a
/// folder of the other comes first.
fn order(a: &(Vec<&str>, bool), b: &(Vec<&str>, bool)) -> Ordering {
    for i in 0.. {
        match (a.0.get(i), b.0.get(i)) {
            (None, None) => return b.1.cmp(&a.1),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x == y => {}
            (Some(x), Some(y)) => {
                let a_dir = i + 1 < a.0.len() || a.1;
                let b_dir = i + 1 < b.0.len() || b.1;
                return b_dir.cmp(&a_dir).then_with(|| x.to_lowercase().cmp(&y.to_lowercase())).then_with(|| x.cmp(y));
            }
        }
    }
    Ordering::Equal
}

fn date(e: &Entry) -> String {
    match (e.modified, e.local) {
        (Some(t), _) => date_text(t),
        (None, Some(c)) => format!("{:04}-{:02}-{:02} {:02}:{:02}", c.year, c.month, c.day, c.hour, c.minute),
        (None, None) => String::new(),
    }
}

/// The rows of `entries` as a tree: each folder once, above what it holds, whether or not
/// the archive has an entry of its own for it. `complete` (every entry was read) lets
/// folders show the size of what they hold.
fn rows(entries: &[Entry], complete: bool) -> (Vec<Row>, Tally) {
    let mut keyed: Vec<((Vec<&str>, bool), &Entry)> = entries.iter().map(|e| ((parts(&e.name), e.is_dir), e)).collect();
    keyed.sort_by(|a, b| order(&a.0, &b.0));
    let mut rows: Vec<Row> = Vec::with_capacity(keyed.len());
    let mut sizes: Vec<Option<u64>> = Vec::with_capacity(keyed.len());
    let mut tally = Tally::default();
    // The folders the last row is in: their path parts and row index.
    let mut open: Vec<(&str, usize)> = Vec::new();
    for ((p, is_dir), e) in &keyed {
        if p.is_empty() {
            continue; // "/" or "./": nothing to show
        }
        let folders = if *is_dir { &p[..] } else { &p[..p.len() - 1] };
        let same = open.iter().zip(folders).take_while(|((a, _), b)| a == *b).count();
        open.truncate(same);
        for (k, part) in folders.iter().enumerate().skip(same) {
            let own = *is_dir && k + 1 == folders.len();
            open.push((part, rows.len()));
            tally.dirs += 1;
            sizes.push(Some(0));
            let path = folders[..=k].join("/");
            rows.push(Row { name: part.to_string(), depth: open.len() - 1, is_dir: true, size: String::new(), date: if own { date(e) } else { String::new() }, path });
        }
        if *is_dir {
            continue;
        }
        tally.files += 1;
        let size = e.size;
        if let Some(n) = size {
            tally.bytes += n;
            for &(_, at) in &open {
                if let Some(total) = &mut sizes[at] {
                    *total += n;
                }
            }
        } else {
            for &(_, at) in &open {
                sizes[at] = None;
            }
        }
        sizes.push(size);
        rows.push(Row { name: p[p.len() - 1].to_string(), depth: open.len(), is_dir: false, size: String::new(), date: date(e), path: e.name.clone() });
    }
    for (row, size) in rows.iter_mut().zip(sizes) {
        if let Some(n) = size.filter(|_| complete || !row.is_dir) {
            row.size = size_text(n);
        }
    }
    (rows, tally)
}

impl Listing {
    /// Brings `rows` up to date with the source: the first view reads a cheap one; each view
    /// takes what the thread of a slow one has read since the last.
    fn catch_up(&mut self) {
        if let Some(mut source) = self.source.take() {
            let first: Vec<Entry> = source.by_ref().take(CAP).collect();
            let next = if first.len() < CAP { None } else { source.next() };
            (self.rows, self.tally) = rows(&first, next.is_none() && source.end() == End::Complete);
            self.shown();
            self.cheap = true;
            let shared = &self.shared;
            match next {
                None => shared.finish(source.end()),
                Some(_) if !self.counts_rest => {
                    shared.uncounted.store(true, Relaxed);
                    shared.finish(End::Complete);
                }
                Some(e) => {
                    shared.tally(&e);
                    shared.phase.store(COUNTING, Relaxed);
                    let shared = Arc::clone(shared);
                    let wake = self.bg.wake;
                    start(self.bg, move || count(&mut *source, &shared, &mut News::new(wake)));
                }
            }
            return;
        }
        if self.cheap {
            return;
        }
        let shared = Arc::clone(&self.shared);
        let mut first = shared.first.lock().unwrap_or_else(|p| p.into_inner());
        // The rows were made from every entry read, after the thread was done with them.
        if self.settled {
            drop(first);
        } else {
            let done = shared.phase.load(Relaxed) == DONE;
            let complete = done && shared.more.load(Relaxed) == 0 && !shared.uncounted.load(Relaxed) && shared.end() == End::Complete;
            // Rebuilt when entries came in, and once more at the end, for the folders' sizes.
            // While "Show all" reads again, the rows shown stay until it has read past them.
            let behind = first.len() < self.floor && shared.phase.load(Relaxed) == READING;
            if !behind && (first.len() != self.read || complete != self.whole) {
                self.read = first.len();
                self.whole = complete;
                (self.rows, self.tally) = rows(&first, complete);
                self.shown();
            }
            // Once read (and counted) for good, the entries are only kept as rows. (Not for a
            // single file, whose row gets its size below.)
            if done && !self.late_size {
                self.settled = true;
                *first = Vec::new();
            }
            drop(first);
        }
        if self.late_size && self.shared.phase.load(Relaxed) == DONE {
            self.late_size = false;
            if let (Some(row), n) = (self.rows.iter_mut().find(|r| !r.is_dir), self.shared.size.load(Relaxed)) {
                row.size = if n == u64::MAX { String::new() } else { size_text(n) };
                self.tally.bytes = if n == u64::MAX { 0 } else { n };
            }
        }
    }

    /// True if the listing stopped short of the source's end and can read it all.
    fn can_show_all(&self) -> bool {
        let shared = &self.shared;
        self.again.is_some() && !self.all && (shared.uncounted.load(Relaxed) || shared.more.load(Relaxed) > 0)
    }

    /// "Show all": reads the source again from the start, on a thread, up to [`ALL_CAP`]
    /// entries, and counts the rest. The rows shown stay until it has read past them.
    fn read_all(&mut self) {
        let Some(again) = self.again.clone() else { return };
        self.shared.stop.store(true, Relaxed);
        let shared = Arc::new(Shared::default());
        self.shared = Arc::clone(&shared);
        self.all = true;
        self.cheap = false;
        self.source = None;
        // The rows shown came from the first CAP entries (a listing that can show all has more).
        self.floor = CAP;
        self.read = 0;
        self.whole = false;
        self.show_all = None;
        self.settled = false;
        let wake = self.bg.wake;
        start(self.bg, move || match again() {
            Ok(entries) => read(entries, &shared, &mut News::new(wake), ALL_CAP, true),
            Err(_) => {
                shared.finish(End::Damaged);
                wake();
            }
        });
    }

    /// Whether a folder starts open: every folder of a listing that fits on a screen or two;
    /// in a longer one only the top level (and the one folder at the top, if everything is in
    /// one), so a big archive opens as a short list of folders.
    fn open_by_default(&self, row: &Row, roots: usize) -> bool {
        self.rows.len() <= OPEN_ALL_UP_TO || (roots == 1 && row.depth == 0)
    }

    fn is_open(&self, row: &Row, roots: usize) -> bool {
        self.toggled.get(&row.path).copied().unwrap_or_else(|| self.open_by_default(row, roots))
    }

    /// Recomputes [`Listing::shown`] from the rows and which folders are open.
    fn shown(&mut self) {
        let roots = self.rows.iter().filter(|r| r.depth == 0).count();
        let mut shown = Vec::with_capacity(self.rows.len());
        // Rows deeper than this are inside a closed folder.
        let mut closed_below = usize::MAX;
        for (i, r) in self.rows.iter().enumerate() {
            if r.depth > closed_below {
                continue;
            }
            closed_below = usize::MAX;
            shown.push(i);
            if r.is_dir && !self.is_open(r, roots) {
                closed_below = r.depth;
            }
        }
        self.shown = shown;
        self.opens = self.rows.iter().map(|r| r.is_dir && self.is_open(r, roots)).collect();
    }

    /// The line above the column names: how many files and folders, and their size.
    fn summary(&self) -> String {
        let more = self.shared.more.load(Relaxed);
        let more_dirs = self.shared.more_dirs.load(Relaxed).min(more);
        let counting = self.shared.phase.load(Relaxed) != DONE;
        let uncounted = self.shared.uncounted.load(Relaxed);
        let plus = if (counting && more > 0) || uncounted { "+" } else { "" };
        let files = self.tally.files + more - more_dirs;
        let dirs = self.tally.dirs + more_dirs;
        let count = |n: usize, one: &str, many: &str| format!("{n}{plus} {}", if n == 1 { one } else { many });
        let mut s = count(files, "file", "files");
        if dirs > 0 {
            s = format!("{s} in {}", count(dirs, "folder", "folders"));
        }
        let bytes = self.tally.bytes + self.shared.more_bytes.load(Relaxed);
        if bytes > 0 && !self.late_size {
            s = format!("{s}, {}{plus}", size_text(bytes));
        }
        s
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
                End::Complete if self.shared.uncounted.load(Relaxed) => Some("and more".to_string()),
                End::Complete if more > 0 => Some(format!("and {more} more")),
                End::Complete if !some => Some(self.empty.to_string()),
                End::Complete => None,
            },
        }
    }
}

/// The link at the end of a listing that stopped at [`CAP`].
const SHOW_ALL: &str = "Show all";

/// "and N more. " ahead of a note, when there are more.
fn and_more(more: usize) -> String {
    if more > 0 {
        format!("and {more} more. ")
    } else {
        String::new()
    }
}

/// A folder in box `r`, from flat fills only (shapes would start GDI+ for every listing, about
/// 10 ms on the first paint): a tab on the top left, then the body.
fn folder_icon(f: &mut Frame, r: Rect, color: Color) {
    let tab_h = (r.h / 5).max(1);
    f.fill(Rect::new(r.x, r.y, r.w * 2 / 5, tab_h + 1), color);
    f.fill(Rect::new(r.x, r.y + tab_h, r.w, r.h - tab_h), color);
}

/// A page in box `r`: its outline, `pen` thick, and two lines of "text".
fn file_icon(f: &mut Frame, r: Rect, color: Color, pen: i32) {
    f.fill(Rect::new(r.x, r.y, r.w, pen), color);
    f.fill(Rect::new(r.x, r.bottom() - pen, r.w, pen), color);
    f.fill(Rect::new(r.x, r.y, pen, r.h), color);
    f.fill(Rect::new(r.right() - pen, r.y, pen, r.h), color);
    let inner = r.w - 4 * pen;
    if inner > 0 {
        f.fill(Rect::new(r.x + 2 * pen, r.y + r.h / 3, inner, pen), color);
        f.fill(Rect::new(r.x + 2 * pen, r.y + r.h * 2 / 3 - pen / 2, inner * 2 / 3, pen), color);
    }
}

impl Document for Listing {
    fn kind(&self) -> &'static str {
        match &self.inside {
            Some(i) => i.doc.kind(),
            None => self.kind,
        }
    }

    fn front(&self) -> Option<&dyn Document> {
        self.inside.as_ref().map(|i| i.doc.as_ref() as &dyn Document)
    }

    fn front_mut(&mut self) -> Option<&mut dyn Document> {
        self.inside.as_mut().map(|i| i.doc.as_mut() as &mut dyn Document)
    }

    /// Opens the file on show again, all of it. With an archive open in this one, that one's
    /// file is the one on show, so it is asked first.
    fn show_all_here(&mut self) -> bool {
        let Some(mut inside) = self.inside.take() else { return false };
        if !inside.doc.show_all_here() {
            if let Some(copy) = &inside.copy {
                let tab = super::active_tab(inside.doc.as_ref());
                inside.at.all = true;
                // Dropped first: never two copies of the document at once.
                inside.doc = file_card::open(&copy.0, Some("Reloading"));
                inside.doc = self.open_copy(&copy.0, true);
                if let Some((name, index)) = tab {
                    super::restore_tab(inside.doc.as_mut(), &name, index);
                }
            }
        }
        self.inside = Some(inside);
        true
    }

    fn inside_path(&self) -> Vec<String> {
        let Some(inside) = &self.inside else { return Vec::new() };
        let mut path = vec![inside.at.path.clone()];
        path.extend(inside.doc.inside_path());
        path
    }

    fn take_inside(&mut self) -> Option<Kept> {
        let inside = self.inside.take()?;
        Some(Kept(Keep::Open { inside, temp: self.temp.take(), copies: self.copies }))
    }

    fn put_inside(&mut self, kept: Kept) {
        if self.extract.is_none() {
            return;
        }
        match kept.0 {
            Keep::Open { inside, temp, copies } => {
                self.temp = temp;
                self.copies = copies;
                self.inside = Some(inside);
            }
            Keep::Again { at, inner } => {
                self.open_inside(at);
                if let (Some(inside), Some(inner)) = (&mut self.inside, inner) {
                    inside.doc.put_inside(*inner);
                }
            }
        }
    }

    fn settings_changed(&mut self, settings: &crate::settings::Settings) {
        if let Some(ctx) = &mut self.ctx {
            settings.refresh(ctx);
        }
        // An archive open in this one opens files too.
        if let Some(inside) = &mut self.inside {
            inside.doc.settings_changed(settings);
        }
    }

    /// The next file opened from the archive plays as loud too.
    fn take_volume(&mut self) -> Option<u8> {
        let volume = self.inside.as_mut()?.doc.take_volume()?;
        if let Some(ctx) = &mut self.ctx {
            ctx.volume = volume;
        }
        Some(volume)
    }

    fn view(&mut self, vp: &Viewport, m: &dyn Measure) -> Frame {
        if let Some(inside) = &mut self.inside {
            let mut f = inside.doc.view(vp, m);
            if !vp.text_only {
                inside.button = back_button(&mut f, vp, m);
            }
            return f;
        }
        self.catch_up();
        let footer = self.footer();
        let show_all = self.can_show_all();
        self.show_all = None;
        let colors = theme::surround();
        let style = TextStyle::sized(vp.px(12)).colored(colors.text);
        let dir_style = TextStyle { bold: true, ..style };
        let dim = style.colored(colors.dim);
        let Layout { pad, row_h, top } = self.layout(vp, m);
        let date_w = m.text_width("0000-00-00 00:00", &dim) + vp.px(4);
        let size_w = m.text_width("000.0 KB", &dim) + vp.px(4);
        let gap = vp.px(16);
        let date_x = (vp.width - pad - date_w).max(pad);
        let size_x = (date_x - gap - size_w).max(pad);
        let name_w = (size_x - gap - pad).max(0);
        let indent = vp.px(16);
        let arrow_w = vp.px(14);
        let icon_w = vp.px(14);
        let icon_h = vp.px(11);
        let icon_gap = vp.px(6);
        let dark = theme::is_dark();
        let folder_color = if dark { Color::hex(0xD8A545) } else { Color::hex(0xE0A93A) };
        let stripe = mix(colors.bg, colors.text, if dark { 0.05 } else { 0.035 });
        let rule = mix(colors.bg, colors.text, 0.18);
        let picked = if dark { Color::hex(0x2E4A66) } else { Color::hex(0xCCE4F7) };

        // A finished copy clears the picks; its message stays in the bar until the next click.
        let state = self.copy.as_ref().map(|j| j.state());
        if let (Some(CopyState::Finished(text)), Some(job)) = (&state, &self.copy) {
            self.selected.clear();
            self.anchor = None;
            *job.state.lock().unwrap_or_else(|p| p.into_inner()) = CopyState::Shown(text.clone());
        }
        let state = self.copy.as_ref().map(|j| j.state());
        let bar_text = match &state {
            Some(CopyState::Unpacking(n)) => Some(format!("Unpacking {n} {}\u{2026}", if *n == 1 { "file" } else { "files" })),
            Some(CopyState::Waiting) => Some("Pick a folder to copy to\u{2026}".to_string()),
            Some(CopyState::Shown(text)) if self.selected.is_empty() => Some(text.clone()),
            _ if !self.selected.is_empty() => Some(format!("{} selected", self.selected.len())),
            _ => None,
        };
        let bar_h = if bar_text.is_some() && !vp.text_only { 2 * row_h } else { 0 };

        let count = self.shown.len() + usize::from(footer.is_some());
        let extent = Size { width: vp.width, height: top + pad + count as i32 * row_h + bar_h };
        let line = row_h;
        let steps = Steps { line_x: line, line_y: line, page_y: (vp.height - line).max(line), wheel_y: 3 * line };
        let mut f = Frame::new(colors.bg, extent, steps);

        // A summary line and the column names above the rows, once there are rows.
        if !self.rows.is_empty() && vp.scroll_y < top {
            let y = pad - vp.scroll_y;
            f.text(Rect::new(pad, y, (vp.width - 2 * pad).max(0), row_h), self.summary(), style.colored(colors.soft));
            let y = y + row_h;
            f.text(Rect::new(pad, y, name_w, row_h), "Name", dim);
            f.text(Rect::new(size_x, y, size_w, row_h), "Size", TextStyle { align: Align::Right, ..dim });
            f.text(Rect::new(date_x, y, date_w, row_h), "Modified", dim);
            f.fill(Rect::new(pad, y + row_h + vp.px(2), (vp.width - 2 * pad).max(0), vp.px(1)), rule);
        }

        let first = ((vp.scroll_y - top).max(0) / row_h) as usize;
        let last = ((vp.scroll_y + vp.height - top).max(0) / row_h) as usize + 1;
        for i in first..last.min(count) {
            let y = top + i as i32 * row_h - vp.scroll_y;
            match self.shown.get(i).map(|&at| (at, &self.rows[at])) {
                Some((at, r)) => {
                    if self.selected.contains(&r.key()) {
                        f.fill(Rect::new(pad / 2, y, (vp.width - pad).max(0), row_h), picked);
                    } else if i % 2 == 1 {
                        f.fill(Rect::new(pad / 2, y, (vp.width - pad).max(0), row_h), stripe);
                    }
                    let x = pad + r.depth.min(32) as i32 * indent;
                    if r.is_dir {
                        arrow(&mut f, x + arrow_w / 2, y + row_h / 2, vp.px(4), self.opens[at], colors.dim);
                    }
                    let x = x + arrow_w;
                    if r.is_dir {
                        folder_icon(&mut f, Rect::new(x, y + (row_h - icon_h) / 2, icon_w, icon_h), folder_color);
                    } else {
                        let h = icon_h + vp.px(2);
                        let w = (h as f32 * 0.78).round() as i32;
                        file_icon(&mut f, Rect::new(x + (icon_w - w) / 2, y + (row_h - h) / 2, w, h), colors.dim, vp.px(1));
                    }
                    let text_x = x + icon_w + icon_gap;
                    let s = if r.is_dir { dir_style } else { style };
                    f.text(Rect::new(text_x, y + vp.px(3), (pad + name_w - text_x).max(0), row_h), r.name.clone(), s);
                    let size = if self.late_size && !r.is_dir { "\u{2026}" } else { r.size.as_str() };
                    if !size.is_empty() {
                        f.text(Rect::new(size_x, y + vp.px(3), size_w, row_h), size.to_string(), TextStyle { align: Align::Right, ..dim });
                    }
                    if !r.date.is_empty() {
                        f.text(Rect::new(date_x, y + vp.px(3), date_w, row_h), r.date.clone(), dim);
                    }
                }
                None => {
                    if let Some(text) = &footer {
                        f.text(Rect::new(pad, y + vp.px(3), (vp.width - 2 * pad).max(0), row_h), text.clone(), dim);
                        if show_all && !vp.text_only {
                            let link = TextStyle { underline: true, ..style.colored(theme::palette().link) };
                            let x = pad + m.text_width(text, &dim) + vp.px(12);
                            let w = m.text_width(SHOW_ALL, &link);
                            f.text(Rect::new(x, y + vp.px(3), w, row_h), SHOW_ALL, link);
                            self.show_all = Some(Rect::new(x - vp.px(4), y, w + vp.px(8), row_h));
                        }
                    }
                }
            }
        }
        self.bar = None;
        if let (Some(text), true) = (bar_text, bar_h > 0) {
            let y = vp.height - bar_h;
            f.fill(Rect::new(0, y, vp.width, bar_h), mix(colors.bg, colors.text, 0.08));
            f.fill(Rect::new(0, y, vp.width, vp.px(1)), rule);
            let busy = matches!(state, Some(CopyState::Unpacking(_) | CopyState::Waiting));
            let button = |f: &mut Frame, right: i32, label: &str, dark_fill: bool| -> Rect {
                let st = if dark_fill { style.colored(Color::hex(0xFFFFFF)) } else { style };
                let w = m.text_width(label, &st) + vp.px(24);
                let h = m.line_height(&st) + vp.px(10);
                let r = Rect::new(right - w, y + (bar_h - h) / 2, w, h);
                f.fill(r, if dark_fill { Color::hex(0x2B6CB0) } else { mix(colors.bg, colors.text, 0.16) });
                f.text(Rect::new(r.x + vp.px(12), r.y + vp.px(5), w - vp.px(24), h), label.to_string(), st);
                r
            };
            let none = Rect::new(0, 0, 0, 0);
            let (copy, clear) = if busy {
                (none, none)
            } else if self.selected.is_empty() {
                (none, button(&mut f, vp.width - pad, "OK", false))
            } else {
                let clear = button(&mut f, vp.width - pad, "Clear", false);
                (button(&mut f, clear.x - vp.px(8), "Copy to\u{2026}", true), clear)
            };
            let text_right = if copy.w > 0 { copy.x } else if clear.w > 0 { clear.x } else { vp.width - pad };
            f.text(Rect::new(pad, y + (bar_h - row_h) / 2 + vp.px(3), (text_right - pad - vp.px(8)).max(0), row_h), text, style);
            self.bar = Some((copy, clear, Rect::new(0, y, vp.width, bar_h)));
        }
        f
    }

    /// Ctrl+click picks a row (or drops it), Shift+click picks a run of rows; the bar at the
    /// bottom then offers "Copy to...".
    fn click_with(&mut self, vp: &Viewport, m: &dyn Measure, x: i32, y: i32, ctrl: bool, shift: bool) -> Option<Viewport> {
        if let Some(i) = &mut self.inside {
            if inside(i.button, x, y) {
                let back = i.at.back;
                // Its document (and any map of the copy) goes first, then the copy.
                self.inside = None;
                return Some(back);
            }
            return i.doc.click_with(vp, m, x, y, ctrl, shift);
        }
        if !self.opens_files() {
            return self.plain_click(vp, m, x, y);
        }
        if let Some((copy, clear, bar)) = self.bar {
            if inside(bar, x, y) {
                let state = self.copy.as_ref().map(|j| j.state());
                let busy = matches!(state, Some(CopyState::Unpacking(_) | CopyState::Waiting));
                if inside(copy, x, y) && !busy && !self.selected.is_empty() {
                    self.start_copy();
                } else if inside(clear, x, y) && !busy {
                    self.selected.clear();
                    self.anchor = None;
                    self.copy = None;
                }
                return Some(*vp);
            }
        }
        if !(ctrl || shift) {
            return self.plain_click(vp, m, x, y);
        }
        let at = self.row_at(vp, m, y)?;
        self.pick(at, shift);
        Some(*vp)
    }

    fn clickable_at(&mut self, vp: &Viewport, m: &dyn Measure, x: i32, y: i32) -> bool {
        if let Some(i) = &mut self.inside {
            return inside(i.button, x, y) || i.doc.clickable_at(vp, m, x, y);
        }
        if self.bar.is_some_and(|(_, _, bar)| inside(bar, x, y)) {
            return true;
        }
        if self.show_all.is_some_and(|r| inside(r, x, y)) {
            return true;
        }
        self.row_at(vp, m, y).is_some_and(|at| self.rows[at].is_dir || self.opens_files())
    }
}

/// The "Back" button over a file previewed from the archive: top centre, like a tab, so it
/// stays clear of a PDF's page label (top left), the Pin and Fill/Fit buttons (top right) and
/// a workbook's sheet tabs (bottom). Returns where it was drawn.
fn back_button(f: &mut Frame, vp: &Viewport, m: &dyn Measure) -> Rect {
    let style = TextStyle::sized(vp.px(12)).colored(Color::hex(0xFFFFFF));
    let text = "\u{2039}  Back to the archive";
    let w = m.text_width(text, &style) + vp.px(20);
    let h = m.line_height(&style) + vp.px(8);
    let r = Rect::new((vp.width - w) / 2, vp.px(8), w, h);
    f.fill(r, Color::hex(0x2B2B2B));
    f.text(Rect::new(r.x + vp.px(10), r.y + vp.px(4), w - vp.px(20), h), text, style);
    r
}

fn inside(r: Rect, x: i32, y: i32) -> bool {
    x >= r.x && x < r.right() && y >= r.y && y < r.bottom()
}

/// Where the rows go in a viewport.
struct Layout {
    pad: i32,
    row_h: i32,
    /// The top of the first row, below the summary line and the column names.
    top: i32,
}

impl Listing {
    fn layout(&self, vp: &Viewport, m: &dyn Measure) -> Layout {
        let style = TextStyle::sized(vp.px(12));
        let pad = vp.px(16);
        let row_h = m.line_height(&style) + vp.px(6);
        let head_h = if self.rows.is_empty() { 0 } else { 2 * row_h + vp.px(4) };
        Layout { pad, row_h, top: pad + head_h }
    }
}

/// A small solid triangle centred on (`cx`, `cy`), `s` from centre to tip: pointing down for
/// an open folder, right for a closed one. Drawn as one-pixel strips, so no shapes.
fn arrow(f: &mut Frame, cx: i32, cy: i32, s: i32, open: bool, color: Color) {
    if open {
        for j in 0..=s {
            let half = s - j;
            f.fill(Rect::new(cx - half, cy - s / 2 + j, 2 * half + 1, 1), color);
        }
    } else {
        for j in -s..=s {
            let w = s - j.abs() + 1;
            f.fill(Rect::new(cx - s / 2, cy + j, w, 1), color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::safe_name;

    #[test]
    fn device_names_get_a_prefix() {
        for name in ["con", "NUL.txt", "CONIN$", "conout$.log", "COM1", "lpt9.zip", "COM¹", "LPT³.txt", "COM0"] {
            assert!(safe_name(name).starts_with('_'), "{name} -> {}", safe_name(name));
        }
        for name in ["CONSOLE", "COM10", "COMa", "LPT", "config.txt", "COM¹x"] {
            assert_eq!(safe_name(name), name);
        }
    }

    #[test]
    fn long_names_keep_their_extension() {
        let long = format!("{}.pdf", "a".repeat(300));
        let short = safe_name(&long);
        assert_eq!(short.chars().count(), 120);
        assert!(short.ends_with(".pdf"));
        let no_ext = safe_name(&"b".repeat(300));
        assert_eq!(no_ext.chars().count(), 120);
        let wide = safe_name(&format!("{}.jpg", "é".repeat(200)));
        assert!(wide.ends_with(".jpg") && wide.chars().count() <= 120);
    }
}

#[cfg(test)]
mod wrapped_tests {
    use super::*;
    use crate::documents::wrapped::{answers_as_the_probe, Probe};

    #[test]
    fn a_file_open_from_an_archive_answers_as_it_would_alone() {
        let ctx = OpenContext::default();
        let mut l = Listing::blank("zip", "", Host::INLINE, &ctx, None);
        let at = Place { path: "a/deck.pdf".into(), name: "deck.pdf".into(), back: Viewport::new(1, 1), all: false };
        l.inside = Some(Inside { doc: Box::new(Probe), copy: None, at, button: Rect::default() });
        assert_eq!(l.inside_path(), ["a/deck.pdf", "deep.txt"]);
        answers_as_the_probe(Box::new(l), &[]);
    }
}
