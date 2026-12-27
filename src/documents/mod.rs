//! The document layer: the seam between file formats and the window.
//!
//! Every format loads into a [`Document`] that answers one question: given a [`Viewport`]
//! (window size, scroll position, zoom, DPI scale), what should be drawn? It answers with a
//! [`Frame`]: a display list in window pixels, the content's full extent and its scroll steps.
//! The Win32 window only paints what the frame holds, so everything here except the PDF
//! document (pdfium) is plain Rust and is tested on Linux through this interface.
//!
//! # Adding a format
//!
//! Each format lives in its own module in this directory and exports one [`Format`] constant:
//! its name, the extensions it claims and its `open` function. Implement the module, fill in
//! its `EXTENSIONS`, and add it to the registry below. Its name is also the switch in the
//! settings file: add a row to `settings::SWITCHES` and a line to `settings::DEFAULT_FILE` (a
//! test in `tests/settings.rs` fails until you do). A format that hands a file on to another
//! by its bytes does it through [`hand_off`], which applies that format's switch.
//! A format whose `extensions` is empty is not yet implemented: its files get a File card.
//! Tests go in `tests/<format>_document.rs`, generating their inputs (see `tests/support`).

mod frame;
mod tabs;
mod view;

pub use frame::{Align, Bitmap, Brush, Color, Dash, Family, FixedMeasure, Frame, Item, Measure, Pen, Rect, Seg, TextStyle, Vector, Wrapped};
pub use tabs::{view_with_tabs, TabStrip};
pub use select::Selectable;
pub use view::{Nav, Size, Steps, ViewMode, Viewport, MAX_ZOOM, MIN_ZOOM, ZOOM_STEP};
pub use platform::Host;

use std::path::{Path, PathBuf};
use std::cell::Cell;

use crate::settings::Shown;

pub mod archive;
pub mod file_access;
pub mod calendar;
pub mod caption_buttons;
pub mod cards;
pub mod cert;
pub mod codec;
pub mod contact;
pub mod csv;
pub mod doc;
pub mod drawing;
pub mod eps;
pub mod epub;
pub mod docx;
pub mod file_card;
pub mod flow;
pub mod folder;
pub mod font;
pub mod grid;
pub mod icon;
pub mod emf_profiles;
pub mod image;
pub mod json;
pub mod link_strip;
pub mod linked;
pub mod later;
pub mod locale;
pub mod listing;
pub mod mail;
pub mod notebook;
pub mod markdown;
pub mod media;
pub mod odt;
pub mod ooxml;
pub mod page_stack;
#[cfg(windows)]
pub mod pdf;
pub mod picture_decoding;
pub mod pictures;
pub mod pin_button;
pub mod title_bar;
pub mod thumb_pacing;
pub mod thumb_strip;
pub mod shield;
pub mod platform;
pub mod ppt;
pub mod program;
pub mod pptx;
pub mod psd;
pub mod raw;
pub mod rich;
pub mod rtf;
pub mod row_index;
pub mod select;
pub mod show_all;
pub mod sheet;
pub mod sqlite;
pub mod svg;
mod svg_work;
pub mod syntax;
pub mod text;
pub mod theme;
pub mod toggle;
pub mod torrent;
pub mod vtext;
#[cfg(test)]
mod wrapped;
pub mod webp;
pub mod wrap;

/// The registry: every format, in the order they are tried. One line per format.
static FORMATS: &[Format] = &[
    #[cfg(windows)]
    pdf::FORMAT,
    sheet::FORMAT,
    csv::FORMAT,
    markdown::FORMAT,
    svg::FORMAT,
    eps::FORMAT,
    text::FORMAT,
    image::FORMAT,
    raw::FORMAT,
    psd::FORMAT,
    docx::FORMAT,
    doc::FORMAT,
    rtf::FORMAT,
    odt::FORMAT,
    epub::FORMAT,
    notebook::FORMAT,
    pptx::FORMAT,
    pptx::ODP,
    ppt::FORMAT,
    mail::FORMAT,
    archive::FORMAT,
    calendar::FORMAT,
    contact::FORMAT,
    sqlite::FORMAT,
    font::FORMAT,
    cert::FORMAT,
    torrent::FORMAT,
    program::FORMAT,
    media::AUDIO,
    media::VIDEO,
    folder::FORMAT,
];

/// A loaded file, ready to be viewed.
///
/// A document that shows another in its place (an archive's listing with a file open from it,
/// the note about linked pictures, a card that offers "Show all") says which through
/// [`front`](Self::front) and [`front_mut`](Self::front_mut). Every method it doesn't write
/// itself is then answered by that document, so a wrapper holds only what it changes. A new
/// method's default must ask the front document too; the tests in `wrapped.rs` check each.
pub trait Document {
    /// The document shown in this one's place, if any.
    fn front(&self) -> Option<&dyn Document> {
        None
    }

    /// [`front`](Self::front), to change it. The two always agree.
    fn front_mut(&mut self) -> Option<&mut dyn Document> {
        None
    }

    /// The part of `vp` the front document gets, for a wrapper that keeps some of the window.
    fn front_viewport(&self, vp: &Viewport) -> Viewport {
        *vp
    }

    /// Short stable name of the format ("sheet", "pdf", "file-card"...), for tracing and tests.
    fn kind(&self) -> &'static str;

    /// What is visible in `vp`. Called on every paint, so it should only lay out and decode
    /// what falls inside the viewport (caching is the document's business, hence `&mut`).
    /// `vp` may be scrolled past the end; the window clamps it with the returned extent.
    fn view(&mut self, vp: &Viewport, measure: &dyn Measure) -> Frame;

    /// Tabs to offer above the content (a workbook's sheets). Empty means no tab strip.
    fn tabs(&self) -> Vec<String> {
        self.front().map_or(Vec::new(), |d| d.tabs())
    }

    /// Index into [`tabs`](Self::tabs) of the tab being shown.
    fn active_tab(&self) -> usize {
        self.front().map_or(0, |d| d.active_tab())
    }

    /// Switch to another tab. Returns false if the document has no such tab or cannot switch.
    fn select_tab(&mut self, index: usize) -> bool {
        self.front_mut().is_some_and(|d| d.select_tab(index))
    }

    /// A plain click: [`click_with`](Self::click_with) and no key held. Documents write that one.
    fn click(&mut self, vp: &Viewport, measure: &dyn Measure, x: i32, y: i32) -> Option<Viewport> {
        self.click_with(vp, measure, x, y, false, false)
    }

    /// A click at window point (`x`, `y`) in `vp`, outside any tab strip, with Ctrl and/or
    /// Shift held or not (an archive's listing picks rows with them; most documents ignore
    /// them). Returns where to scroll to if the click was on something that moves the view (an
    /// email's attachment name).
    fn click_with(&mut self, vp: &Viewport, measure: &dyn Measure, x: i32, y: i32, ctrl: bool, shift: bool) -> Option<Viewport> {
        let inner = self.front_viewport(vp);
        let to = self.front_mut()?.click_with(&inner, measure, x, y, ctrl, shift)?;
        Some(Viewport { width: vp.width, height: vp.height, ..to })
    }

    /// True if a click at window point (`x`, `y`) in `vp` does something (an archive listing's
    /// rows), so the mouse shows an arrow there rather than the text I-beam.
    fn clickable_at(&mut self, vp: &Viewport, measure: &dyn Measure, x: i32, y: i32) -> bool {
        let inner = self.front_viewport(vp);
        self.front_mut().is_some_and(|d| d.clickable_at(&inner, measure, x, y))
    }

    /// What the user can select and copy in it: its text (the default), a grid's cells, or
    /// nothing. The Preview holds the selection (see [`select`]); the document only says this.
    fn selectable(&mut self) -> Selectable<'_> {
        match self.front_mut() {
            Some(d) => d.selectable(),
            None => Selectable::Text,
        }
    }

    /// True while the document has more to load near the viewport (an email's attachments):
    /// the window paints again soon, and each paint loads a little more.
    fn busy(&self) -> bool {
        self.front().is_some_and(|d| d.busy())
    }

    /// True if the document shows only part of the file because of a cap (a sheet past its row
    /// limit), so a container can say so.
    fn capped(&self) -> bool {
        self.front().is_some_and(|d| d.capped())
    }

    /// For a document that stopped short of the end of its file because of a cap (a sheet's
    /// row cap, a calendar's first events), what reading the rest would cost: the Preview
    /// offers "Show all", which opens the file again with [`OpenContext::show_all`]. `None`
    /// when it shows everything, or already shows all it can.
    fn show_all(&self) -> Option<show_all::AllCost> {
        self.front().and_then(|d| d.show_all())
    }

    /// "Show all" was chosen: true if the document opened its capped part again itself (a file
    /// open from an archive's listing); false leaves it to the Preview, which opens the whole
    /// file again.
    fn show_all_here(&mut self) -> bool {
        self.front_mut().is_some_and(|d| d.show_all_here())
    }

    /// The path, inside this file, of what is open from it: a file in an archive, then a file
    /// in that if it is an archive too. Empty when the file itself is on show.
    fn inside_path(&self) -> Vec<String> {
        self.front().map_or(Vec::new(), |d| d.inside_path())
    }

    /// Takes out what is open from inside this file, to put into the same file opened again
    /// (see [`put_inside`](Self::put_inside)). The document goes back to showing itself.
    fn take_inside(&mut self) -> Option<listing::Kept> {
        self.front_mut().and_then(|d| d.take_inside())
    }

    /// Shows `kept`, from [`take_inside`](Self::take_inside), again. A document that opens
    /// nothing from inside it lets it go.
    fn put_inside(&mut self, kept: listing::Kept) {
        if let Some(d) = self.front_mut() {
            d.put_inside(kept);
        }
    }

    /// The settings key for this document's Fill/Fit choice ("pdf", "pptx", "tiff", "image"),
    /// or `None` if it has no such choice and the Preview shows no toggle. It honours
    /// [`Viewport::mode`] only when this is `Some`.
    fn view_key(&self) -> Option<&'static str> {
        self.front().and_then(|d| d.view_key())
    }

    /// True if the user can choose whether its long lines wrap (plain text and code). It
    /// honours [`Viewport::wrap`] only when this is true, and the Preview then shows the button.
    fn can_wrap(&self) -> bool {
        self.front().is_some_and(|d| d.can_wrap())
    }

    /// For a document that [can wrap](Self::can_wrap): the scroll position in a view with
    /// wrapping `on` or off that has the line now at the top of the window in `vp` there again.
    /// `None` for other documents.
    fn wrap_scroll(&mut self, vp: &Viewport, on: bool) -> Option<i32> {
        let inner = self.front_viewport(vp);
        self.front_mut().and_then(|d| d.wrap_scroll(&inner, on))
    }

    /// True if the document runs something of the system's (an audio or video player) that is
    /// stopped when the document is let go. The Viewer lets every document go before it ends,
    /// and gives one like this a time limit, in case stopping it hangs.
    fn stop_before_exit(&self) -> bool {
        self.front().is_some_and(|d| d.stop_before_exit())
    }

    /// For a stack of pages: the page at the top of the window in `vp` (the last one whose
    /// top is at or above the window's top). `None` for other documents.
    fn page_at(&self, vp: &Viewport) -> Option<usize> {
        self.front().and_then(|d| d.page_at(&self.front_viewport(vp)))
    }

    /// For a stack of pages: how many there are. `None` for other documents.
    fn page_count(&self) -> Option<usize> {
        self.front().and_then(|d| d.page_count())
    }

    /// For a stack of pages: page `page`'s width and height, in any unit (only the shape
    /// counts), for its thumbnail. `None` for other documents and past the last page.
    fn page_shape(&self, page: usize) -> Option<(f32, f32)> {
        self.front().and_then(|d| d.page_shape(page))
    }

    /// For a stack of pages: draws page `page` shrunk to `rect` (window pixels), for the
    /// strip of page thumbnails. Other documents draw nothing.
    fn draw_thumbnail(&mut self, f: &mut Frame, page: usize, rect: Rect, m: &dyn Measure) {
        if let Some(d) = self.front_mut() {
            d.draw_thumbnail(f, page, rect, m);
        }
    }

    /// Whether each thumbnail costs a whole page's decode (a TIFF can't decode smaller): the
    /// strip then waits until the preview has stayed open a moment, and draws one per paint.
    fn thumbnails_costly(&self) -> bool {
        self.front().is_some_and(|d| d.thumbnails_costly())
    }

    /// For a stack of pages: the scroll position that puts page `page` at the top of the
    /// window in `vp`'s mode and zoom (its margin showing above it). `None` past the last page.
    fn page_scroll(&self, vp: &Viewport, page: usize) -> Option<i32> {
        self.front().and_then(|d| d.page_scroll(&self.front_viewport(vp), page))
    }

    /// Enter, Left or Right while the Preview has the focus, for audio and video. True when
    /// the document took the key (the window repaints); false lets it scroll as usual.
    fn media_key(&mut self, key: media::PlayKey) -> bool {
        self.front_mut().is_some_and(|d| d.media_key(key))
    }

    /// The mouse moved to window point (`x`, `y`) in `vp` with the button still down, after
    /// a [`click`](Self::click) the document took (on a media preview's volume slider). True
    /// when the document took the drag (the window repaints); false lets it select as usual.
    fn drag(&mut self, vp: &Viewport, x: i32, y: i32) -> bool {
        let inner = self.front_viewport(vp);
        self.front_mut().is_some_and(|d| d.drag(&inner, x, y))
    }

    /// A volume set on the document (a media preview's slider or speaker) since the last call,
    /// for the window to save once the mouse button is up. `None` when it hasn't changed.
    fn take_volume(&mut self) -> Option<u8> {
        self.front_mut().and_then(|d| d.take_volume())
    }

    /// The settings changed while this is on show. Only for a document that opens further files
    /// itself (an archive): the next one opens with them, what is on show stays.
    fn settings_changed(&mut self, settings: &crate::settings::Settings) {
        if let Some(d) = self.front_mut() {
            d.settings_changed(settings);
        }
    }

    /// While something changes with no input (an audio file's clock while it plays): the
    /// window paints again after this many milliseconds.
    fn repaint_after(&self) -> Option<u32> {
        self.front().and_then(|d| d.repaint_after())
    }

    /// The user answered question `ask` about loading pictures from other computers, asked
    /// for this document in the Helper's own window. True if it was this document's question
    /// (the window paints again).
    fn servers_answered(&mut self, ask: u32, yes: bool) -> bool {
        self.front_mut().is_some_and(|d| d.servers_answered(ask, yes))
    }
}

/// Puts a document that was opened again back on the tab it was on, `name` at `index`: the tab
/// of the same name, or else the same place in the list.
pub fn restore_tab(doc: &mut dyn Document, name: &str, index: usize) {
    let tabs = doc.tabs();
    let at = tabs.iter().position(|t| t == name).unwrap_or(index);
    if at != doc.active_tab() && at < tabs.len() {
        doc.select_tab(at);
    }
}

/// The tab `doc` is on, for [`restore_tab`].
pub fn active_tab(doc: &dyn Document) -> Option<(String, usize)> {
    let at = doc.active_tab();
    doc.tabs().get(at).cloned().map(|name| (name, at))
}

/// Settings a document needs when it opens. Filled from the settings file by the Viewer.
#[derive(Clone, Debug)]
pub struct OpenContext {
    /// Sheet/grid caps.
    pub max_rows: usize,
    pub max_cols: usize,
    /// pdfium.dll to load; `None` = next to the exe.
    pub pdfium: Option<PathBuf>,
    /// The `[types]` switches. [`open`] and every hand-off by header ([`hand_off`]) honour
    /// them: a switched-off type shows as text or as a File card saying it is off.
    pub types: crate::settings::TypeSet,
    /// Read files of up to [`COPY_LIMIT`] into memory instead of mapping them. Set while the
    /// Preview is pinned: a mapped view stops the user's editor from saving the file in place
    /// (Windows refuses to truncate a file with a mapped section open), and a pinned window is
    /// usually on a file being worked on.
    pub copy_files: bool,
    /// Set by [`map_file`] whenever it maps a file rather than copying it. The shown file
    /// clears it before each open and checks it after pinning.
    pub mapped: Cell<bool>,
    /// Set for documents shown inside another (an email's attachments): a CSV shows at most
    /// this many rows, says so through [`Document::capped`], and stops there. Sheets are
    /// capped by `max_rows`, which the outer document lowers to the same number.
    pub embedded_rows: Option<usize>,
    /// Audio and video start playing as soon as they open; off, a video shows its first
    /// frame and waits for a click.
    pub autoplay: bool,
    /// How loud audio and video play, 0 to 100 (`[media] volume`).
    pub volume: u8,
    /// Work out a program's SHA-256 for its card (`[program] hash`, off by default).
    pub program_hash: bool,
    /// Offer "Look up on VirusTotal" next to that hash (`[program] virustotal`, off by default).
    pub virustotal: bool,
    /// Servers a previewed file's links may reach without asking (`[security]
    /// trusted_servers`); see [`linked`].
    pub trusted_servers: Vec<String>,
    /// How a document reaches outside itself (see [`platform`]): threads, the window and
    /// Windows in the Viewer; in tests [`Host::INLINE`] (every job has answered when `open`
    /// returns) with fakes for Windows where a test needs them.
    pub host: Host,
    /// "Show all" was clicked on this file: the caps that keep a preview fast (a sheet's row
    /// cap, a calendar's first events) give way to much higher ceilings. For that preview only.
    pub show_all: bool,
}

impl Default for OpenContext {
    fn default() -> Self {
        OpenContext { max_rows: 5_000, max_cols: 60, pdfium: None, types: crate::settings::TypeSet::default(), copy_files: false, mapped: Cell::new(false), embedded_rows: None, autoplay: true, volume: 100, program_hash: false, virustotal: false, trusted_servers: Vec::new(), host: Host::THREADS, show_all: false }
    }
}

pub type OpenFn = fn(&Path, &OpenContext) -> Result<Box<dyn Document>, String>;

/// Files larger than this are mapped even while pinned: copying them would cost their whole
/// size in RAM.
pub const COPY_LIMIT: u64 = 32 * 1024 * 1024;

/// The bytes of a file a document reads: mapped, or a copy in the process's own memory.
pub enum FileBytes {
    Mapped(memmap2::Mmap),
    /// A copy, or text made from the file (reformatted JSON). Plain heap memory: memmap2's
    /// anonymous maps on Windows are created executable, which the Viewer's sandbox refuses.
    Owned(Box<[u8]>),
}

impl std::ops::Deref for FileBytes {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        match self {
            FileBytes::Mapped(m) => m,
            FileBytes::Owned(b) => b,
        }
    }
}

impl AsRef<[u8]> for FileBytes {
    fn as_ref(&self) -> &[u8] {
        self
    }
}

/// A read-only view of the whole file: mapped, or (with [`OpenContext::copy_files`] on, for
/// files up to [`COPY_LIMIT`]) read into memory that holds nothing open on the file.
pub fn map_file(file: &std::fs::File, ctx: &OpenContext) -> std::io::Result<FileBytes> {
    let len = file.metadata()?.len();
    if ctx.copy_files && len > 0 && len <= COPY_LIMIT {
        let mut copy = vec![0u8; len as usize];
        // By offset: the handle may be a copy of one a contained Viewer was given, whose
        // position every copy shares.
        file_access::read_exact_at(file, &mut copy, 0)?;
        return Ok(FileBytes::Owned(copy.into_boxed_slice()));
    }
    ctx.mapped.set(true);
    // SAFETY: as at every call site before: the file may change under the map; the
    // documents only read it and treat the bytes as untrusted.
    unsafe { memmap2::Mmap::map(file) }.map(FileBytes::Mapped)
}

/// Calls `f` with a file's bytes through a map held only for the call, so nothing is copied
/// into the process's own memory and nothing stays open on the file afterwards. For
/// readers that parse a file once and keep only what they made from it.
pub fn with_file_bytes<T>(path: &Path, f: impl FnOnce(&[u8]) -> T) -> std::io::Result<T> {
    let file = file_access::open(path)?;
    if file.metadata()?.len() == 0 {
        return Ok(f(&[]));
    }
    // SAFETY: the file may change under the map; callers only read it and treat the bytes
    // as untrusted.
    let map = unsafe { memmap2::Mmap::map(file.file()) }?;
    Ok(f(&map))
}

/// One entry in the registry.
pub struct Format {
    pub name: &'static str,
    /// Lower-case extensions without the dot.
    pub extensions: &'static [&'static str],
    /// True for the format that previews folders.
    pub folders: bool,
    /// Loads the file. An `Err` is shown to the user on a File card.
    pub open: OpenFn,
}

pub fn formats() -> &'static [Format] {
    FORMATS
}

pub fn extension(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

/// The format that would preview `path`, if any.
pub fn format_for(path: &Path) -> Option<&'static Format> {
    if file_access::is_dir(path) {
        return FORMATS.iter().find(|f| f.folders);
    }
    let ext = extension(path);
    if ext.is_empty() {
        return None;
    }
    FORMATS.iter().find(|f| f.extensions.contains(&ext.as_str()))
}

/// Bytes of a file's start read to tell text from anything else.
const SNIFF_BYTES: usize = 8 * 1024;

/// True if the start of the file at `path` reads as text. A file that is only in the cloud
/// (OneDrive and the like) is not read, since reading it would download it.
fn sniffs_as_text(path: &Path) -> bool {
    use std::io::Read;
    let Ok(meta) = file_access::metadata(path) else { return false };
    if !meta.is_file() || meta.len() == 0 {
        return false;
    }
    if cloud_only(&meta) {
        return false;
    }
    let Ok(file) = file_access::open(path) else { return false };
    let mut head = Vec::with_capacity(SNIFF_BYTES);
    if file.take(SNIFF_BYTES as u64).read_to_end(&mut head).is_err() {
        return false;
    }
    looks_like_text(&head)
}

/// True if the file is only in the cloud (OneDrive and the like) or offline, so that reading
/// it would download it or wait on a network. Always false off Windows.
pub fn cloud_only(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // FILE_ATTRIBUTE_OFFLINE, _RECALL_ON_OPEN, _RECALL_ON_DATA_ACCESS.
        meta.file_attributes() & (0x1000 | 0x4_0000 | 0x40_0000) != 0
    }
    #[cfg(not(windows))]
    {
        let _ = meta;
        false
    }
}

/// True if `b`, the start of a file, is text: a Unicode byte order mark, or no NUL bytes and
/// almost no control characters (UTF-8 or a legacy code page alike).
pub fn looks_like_text(b: &[u8]) -> bool {
    if b.is_empty() {
        return false;
    }
    if b.starts_with(&[0xEF, 0xBB, 0xBF]) || b.starts_with(&[0xFF, 0xFE]) || b.starts_with(&[0xFE, 0xFF]) {
        return true;
    }
    if memchr::memchr(0, b).is_some() {
        return false;
    }
    // Tab, line feed, form feed, carriage return and escape (coloured logs) are text.
    let control = b.iter().filter(|&&c| (c < 0x20 && !matches!(c, 0x09 | 0x0A | 0x0C | 0x0D | 0x1B)) || c == 0x7F).count();
    control * 100 <= b.len()
}

/// The type name settings switch on and off: the format's name, or `other` for files
/// that would get a File card.
pub fn type_of(path: &Path) -> &'static str {
    if file_access::is_dir(path) {
        return "folder";
    }
    format_for(path).map_or("other", |f| f.name)
}

/// True if `path` gets a real preview rather than a File card.
pub fn handles(path: &Path) -> bool {
    format_for(path).is_some()
}

/// A file opened to show inside another document (an email's attachment) by [`open_embedded`].
pub enum Embedded {
    /// A picture, and its size to fit its box to.
    Picture { doc: Box<dyn Document>, size: Size },
    /// A workbook of more than one sheet: the first sheet's document, and the book to open the
    /// others from when they are wanted, one document each.
    Workbook { book: sheet::Book, first: Box<dyn Document> },
    Document(Box<dyn Document>),
}

/// Opens `path` to show inside another document, which stacks what comes back: each sheet
/// of a workbook under its own name, a picture fitted to the width. Grids and text stop at
/// [`OpenContext::embedded_rows`] and say so through [`Document::capped`]. `Err` says why the
/// file can't be shown (no preview for its type, or it failed to open).
pub fn open_embedded(path: &Path, ctx: &OpenContext) -> Result<Embedded, String> {
    let format = embeddable(path)?;
    match ctx.types.shown(format.name) {
        Shown::Preview => {}
        Shown::Text => return text::open_text(path, ctx).map(|d| Embedded::Document(Box::new(d))),
        Shown::Off => return Err(switched_off(format.name)),
    }
    if [image::FORMAT.name, raw::FORMAT.name, psd::FORMAT.name, svg::FORMAT.name].contains(&format.name) {
        // The header may pick another picture type's reader (a Photoshop file named .png).
        let picture = picture_decoding::PictureFile::new(path, ctx.host.platform);
        let read_as = picture.reader().type_name();
        match ctx.types.shown(read_as) {
            Shown::Preview => {}
            Shown::Text => return text::open_text(path, ctx).map(|d| Embedded::Document(Box::new(d))),
            Shown::Off => return Err(switched_off(read_as)),
        }
        let src = picture.open(ctx)?;
        let size = src.size();
        return Ok(Embedded::Picture { doc: image::document_on_paper(src), size });
    }
    if format.name == sheet::FORMAT.name {
        let (book, first) = sheet::open_book(path, ctx)?;
        return Ok(if book.names().len() > 1 { Embedded::Workbook { book, first } } else { Embedded::Document(first) });
    }
    (format.open)(path, ctx).map(Embedded::Document)
}

/// The format [`open_embedded`] would open a file named `name` with, or why there is none
/// (asked before the file is written out of its container).
pub fn embeddable(name: &Path) -> Result<&'static Format, String> {
    let ext = extension(name);
    // Audio and video are not played inside another document: they get a card there.
    let media = |f: &Format| f.name == media::AUDIO.name || f.name == media::VIDEO.name;
    FORMATS.iter().find(|f| !f.folders && !media(f) && !ext.is_empty() && f.extensions.contains(&ext.as_str())).ok_or_else(|| {
        match name.extension() {
            Some(e) => format!("No preview for .{} files", e.to_string_lossy()),
            None => "No preview for this file type".to_string(),
        }
    })
}

/// Opens `path` with its format. Never fails: anything that cannot be previewed (unknown
/// type, missing, locked, corrupt) comes back as a File card saying why.
///
/// A type no format claims (or a file with no extension: README, Makefile, .bashrc) is
/// shown as text when the `text` switch is on and its start looks like text. Only
/// this, in the Viewer, reads the file to decide: [`format_for`] and [`type_of`], which the
/// Helper asks, go by the name alone.
pub fn open(path: &Path, ctx: &OpenContext) -> Box<dyn Document> {
    if REFUSE_FILES.load(std::sync::atomic::Ordering::Relaxed) {
        return file_card::not_on_disk(path, SANDBOX_FAILED);
    }
    match format_for(path) {
        Some(f) => hand_off(f, path, ctx).unwrap_or_else(|reason| file_card::open(path, Some(&reason))),
        None => unclaimed(path, ctx),
    }
}

/// Set once the sandbox was asked for and couldn't be put in place: every file this process
/// would open gets a card saying so instead, and none is read.
static REFUSE_FILES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// What the card says when [`refuse_files`] is on.
pub const SANDBOX_FAILED: &str =
    "Not previewed: qlite's sandbox couldn't start. To preview without it, untick \"Lock each Preview down\" in Settings, Advanced";

/// From now on, [`open`] shows a card instead of opening any file: the sandbox the settings
/// ask for couldn't be put in place, and a file is never read without it.
pub fn refuse_files() {
    REFUSE_FILES.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Opens `path` with `format` if its `[types]` switch is on. Switched off, the file shows as
/// plain text if that is what off means for the type (Markdown, SVG), else as a File card
/// saying the type is off. [`open`] goes through this, and so must a format that finds from
/// a file's bytes that another format should read it (a `.ts` file that is video): the
/// Helper only checked the switch of the type the name says.
pub fn hand_off(format: &Format, path: &Path, ctx: &OpenContext) -> Result<Box<dyn Document>, String> {
    switched(format.name, path, ctx).unwrap_or_else(|| (format.open)(path, ctx))
}

/// What `path` shows if type `name`'s switch is off (plain text, or a File card saying the
/// type is off); `None` while it is on. For a format that finds another type's reader by the
/// file's bytes and opens it itself (a Photoshop file named .png).
pub fn switched(name: &str, path: &Path, ctx: &OpenContext) -> Option<Result<Box<dyn Document>, String>> {
    match ctx.types.shown(name) {
        Shown::Preview => None,
        Shown::Text => Some(text::open_text(path, ctx).map(|d| Box::new(d) as Box<dyn Document>)),
        Shown::Off => Some(Ok(file_card::open(path, Some(&switched_off(name))))),
    }
}

/// What a File card says about a file whose type `name` is switched off.
pub fn switched_off(name: &str) -> String {
    match crate::settings::switch(name) {
        Some(t) => format!("{} previews are off in Settings", t.label),
        None => "Previews of this type are off in Settings".to_string(),
    }
}

/// What [`open`] shows for a file no format claims: text if its start looks like text, else
/// the File card. Also for a file whose extension a format shares with unrelated files
/// (`.db`, `.img`) when its first bytes aren't that format's.
pub(crate) fn unclaimed(path: &Path, ctx: &OpenContext) -> Box<dyn Document> {
    if ctx.types.is_on("text") && sniffs_as_text(path) {
        (text::FORMAT.open)(path, ctx).unwrap_or_else(|reason| file_card::open(path, Some(&reason)))
    } else {
        file_card::open(path, None)
    }
}

/// True if `path`'s extension is `ext` (case ignored).
pub(crate) fn has_extension(path: &Path, ext: &str) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case(ext))
}
