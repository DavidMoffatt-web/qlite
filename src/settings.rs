//! The settings file: plain TOML in the user's AppData folder, created with defaults and
//! comments on first run, read by the Helper at start and by each Viewer when it opens.
//!
//! The file is read line by line rather than as one TOML document, so one bad line (a typo,
//! a missing quote) only costs that value: it falls back to its default and is reported in
//! [`Loaded::problems`], and every other value still applies. Writes are [`Edit`]s made in
//! place ([`save_edits`]): the Helper saves a [`Change`] (a placement, a Fill/Fit choice, the
//! tray's theme), the settings window saves what the user changed, and every other line,
//! comments included, stays as the user wrote it.

use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
};

use crate::documents::{theme::Choice, OpenContext, ViewMode};
use crate::file_managers::{self, spec, FileManager, Switches};
use crate::hotkey::Hotkey;
use crate::pane::Host;

/// What Space does on a file whose type is switched off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WhenOff {
    /// Nothing: Explorer keeps the key, and a file handed to this type by its header gets a
    /// File card saying the type is off.
    Nothing,
    /// The file shows as plain text, while `text` is on (Markdown source, SVG's XML).
    AsText,
}

/// One `[types]` switch: everything about it that isn't the reader itself.
pub struct TypeSwitch {
    /// The key under `[types]`: a format's name (see `documents::formats`), or `other`.
    pub name: &'static str,
    /// Its checkbox in the settings window.
    pub label: &'static str,
    /// A word the README's "What it previews" table must contain; empty for none.
    pub readme: &'static str,
    pub off: WhenOff,
}

/// Every file type switch, in the order the settings file and window list them. A new switch
/// is a row here and a commented line in [`DEFAULT_FILE`]'s `[types]` block.
pub const SWITCHES: &[TypeSwitch] = &[
    TypeSwitch { name: "pdf", label: "PDF", readme: "PDF", off: WhenOff::Nothing },
    TypeSwitch { name: "sheet", label: "Spreadsheets (xlsx, xls, ods)", readme: "xlsx", off: WhenOff::Nothing },
    TypeSwitch { name: "csv", label: "CSV and TSV", readme: "csv", off: WhenOff::Nothing },
    TypeSwitch { name: "text", label: "Text, logs, code, JSON, XML", readme: "text", off: WhenOff::Nothing },
    TypeSwitch { name: "markdown", label: "Markdown, formatted", readme: "Markdown", off: WhenOff::AsText },
    TypeSwitch { name: "svg", label: "SVG drawings", readme: "SVG", off: WhenOff::AsText },
    TypeSwitch { name: "eps", label: "Illustrator and EPS (ai, eps)", readme: "EPS", off: WhenOff::Nothing },
    TypeSwitch { name: "image", label: "Pictures, incl. HEIC, AVIF, icons", readme: "png", off: WhenOff::Nothing },
    TypeSwitch { name: "raw", label: "Camera RAW (cr2, nef, arw, dng)", readme: "RAW", off: WhenOff::Nothing },
    TypeSwitch { name: "psd", label: "Photoshop (psd, psb)", readme: "psd", off: WhenOff::Nothing },
    TypeSwitch { name: "docx", label: "Word (docx)", readme: "docx", off: WhenOff::Nothing },
    TypeSwitch { name: "doc", label: "Word 97-2003 (doc)", readme: "doc", off: WhenOff::Nothing },
    TypeSwitch { name: "rtf", label: "Rich text (rtf)", readme: "rtf", off: WhenOff::Nothing },
    TypeSwitch { name: "odt", label: "OpenDocument text", readme: "odt", off: WhenOff::Nothing },
    TypeSwitch { name: "epub", label: "E-books (epub)", readme: "epub", off: WhenOff::Nothing },
    TypeSwitch { name: "ipynb", label: "Jupyter notebooks", readme: "ipynb", off: WhenOff::Nothing },
    TypeSwitch { name: "pptx", label: "PowerPoint (pptx)", readme: "pptx", off: WhenOff::Nothing },
    TypeSwitch { name: "odp", label: "OpenDocument slides", readme: "odp", off: WhenOff::Nothing },
    TypeSwitch { name: "ppt", label: "PowerPoint 97-2003", readme: "ppt", off: WhenOff::Nothing },
    TypeSwitch { name: "mail", label: "Emails (msg, eml)", readme: "msg", off: WhenOff::Nothing },
    TypeSwitch { name: "zip", label: "Archives (zip, 7z, rar, tar, iso)", readme: "zip", off: WhenOff::Nothing },
    TypeSwitch { name: "ics", label: "Calendar invites", readme: "calendar", off: WhenOff::Nothing },
    TypeSwitch { name: "vcf", label: "Contact cards", readme: "contact", off: WhenOff::Nothing },
    TypeSwitch { name: "sqlite", label: "SQLite databases", readme: "SQLite", off: WhenOff::Nothing },
    TypeSwitch { name: "font", label: "Fonts (ttf, otf, woff)", readme: "fonts", off: WhenOff::Nothing },
    TypeSwitch { name: "program", label: "Programs (exe, dll, msi)", readme: "exe", off: WhenOff::Nothing },
    TypeSwitch { name: "certificate", label: "Certificates (cer, pem, pfx)", readme: "certificates", off: WhenOff::Nothing },
    TypeSwitch { name: "torrent", label: "Torrents", readme: "torrents", off: WhenOff::Nothing },
    TypeSwitch { name: "audio", label: "Audio (mp3, m4a, flac, wav)", readme: "mp3", off: WhenOff::Nothing },
    TypeSwitch { name: "video", label: "Video (mp4, mov, mkv, wmv)", readme: "mp4", off: WhenOff::Nothing },
    TypeSwitch { name: "folder", label: "Folders", readme: "folders", off: WhenOff::Nothing },
    TypeSwitch { name: "other", label: "Anything else (File card)", readme: "", off: WhenOff::Nothing },
];

/// The names in [`SWITCHES`]: file types that can be switched off, by format name, plus
/// `other` for everything that would get a File card.
pub const TYPES: &[&str] = &type_names::<{ SWITCHES.len() }>();

const fn type_names<const N: usize>() -> [&'static str; N] {
    let mut out = [""; N];
    let mut i = 0;
    while i < N {
        out[i] = SWITCHES[i].name;
        i += 1;
    }
    out
}

const _: () = assert!(SWITCHES.len() <= 64, "TypeSet holds 64 switches");

/// Which [`SWITCHES`] are off, one bit each (all on by default). The Helper asks it on every
/// Space and arrow, and each opened document carries a copy in its [`OpenContext`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TypeSet {
    off: u64,
}

/// What [`TypeSet::shown`] says a type gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shown {
    /// Its own preview.
    Preview,
    /// Plain text (its switch is off, [`WhenOff::AsText`], and `text` is on).
    Text,
    /// Nothing: switched off.
    Off,
}

impl TypeSet {
    fn bit(name: &str) -> Option<u64> {
        SWITCHES.iter().position(|t| t.name == name).map(|i| 1 << i)
    }

    /// Whether switch `name` is on. A name that is no switch is never off.
    pub fn is_on(&self, name: &str) -> bool {
        Self::bit(name).is_none_or(|b| self.off & b == 0)
    }

    /// Switches `name` on or off; a name that is no switch is ignored.
    pub fn set(&mut self, name: &str, on: bool) {
        if let Some(b) = Self::bit(name) {
            if on {
                self.off &= !b;
            } else {
                self.off |= b;
            }
        }
    }

    /// This set with `name` switched off.
    pub fn without(mut self, name: &str) -> Self {
        self.set(name, false);
        self
    }

    /// Every switch off.
    pub fn none() -> Self {
        TypeSet { off: u64::MAX >> (64 - SWITCHES.len()) }
    }

    /// What a file of type `name` gets, given what that switch's off means.
    pub fn shown(&self, name: &str) -> Shown {
        if self.is_on(name) {
            return Shown::Preview;
        }
        match SWITCHES.iter().find(|t| t.name == name).map(|t| t.off) {
            Some(WhenOff::AsText) if self.is_on("text") => Shown::Text,
            _ => Shown::Off,
        }
    }
}

/// The switch named `name`, if there is one.
pub fn switch(name: &str) -> Option<&'static TypeSwitch> {
    SWITCHES.iter().find(|t| t.name == name)
}

/// Documents with a Fill/Fit toggle, by [view key](crate::documents::Document::view_key), and
/// how each opens until the user picks.
pub const VIEWS: &[(&str, ViewMode)] =
    &[("pdf", ViewMode::Fill), ("pptx", ViewMode::Fit), ("tiff", ViewMode::Fill), ("image", ViewMode::Fit)];

/// Paged documents whose wheel can turn whole pages (see `[wheel_turns_pages]`), by
/// [view key](crate::documents::Document::view_key). Off for each until the user turns it on.
pub const PAGE_WHEELS: &[&str] = &["pdf", "pptx", "tiff"];

/// What a fresh settings file says. Parsing it gives [`Settings::default`].
pub const DEFAULT_FILE: &str = r#"# qlite settings. Settings in the tray menu edits this file for you and applies changes at
# once. Edited by hand, changes apply to the next Preview (file types: the next time the
# Helper starts). A value qlite can't read falls back to its default, and the tray says so
# once.

[types]
# Set a type to false to leave it alone: Space on such a file then does nothing.
pdf = true
sheet = true    # xlsx, xlsm, xlsb, xls, ods
csv = true      # csv, tsv
text = true     # txt, log, code and other plain text; code, JSON and XML are coloured. Also any
                # type not listed here whose start looks like text (README, .bashrc)
markdown = true # .md formatted; false shows it as plain text
svg = true      # SVG drawings drawn as pictures; false shows them as XML text
eps = true      # Illustrator .ai (its PDF copy) and EPS (the preview picture saved in it)
image = true    # png, jpg, gif, bmp, tiff, webp, heic, avif, ico, cur, emf, wmf, jxr
raw = true      # camera RAW (cr2, cr3, nef, arw, dng, raf, rw2...): the JPEG inside it
psd = true      # Photoshop psd and psb: the flattened picture, layers aren't read
docx = true
doc = true      # Word 97-2003
rtf = true
odt = true      # OpenDocument text (.odt, .ott); .ods opens as a sheet
epub = true     # e-books: the chapters as one scrolling page; DRM-protected books can't be shown
ipynb = true    # Jupyter notebooks: cells, coloured code and saved outputs; nothing is run
pptx = true
odp = true      # OpenDocument presentations (.odp, .otp), drawn like PowerPoint slides
ppt = true      # PowerPoint 97-2003: the text of each slide
mail = true     # Outlook msg and eml emails, with their attachments
zip = true      # archives: zip, 7z, rar, tar, gz, xz, bz2, iso, and zip-based packages (jar, apk,
                # nupkg, vsix, whl, cbz, msix...): the list of files inside; nothing is extracted
ics = true      # calendar events and meeting invitations
vcf = true      # contact cards
sqlite = true   # SQLite databases (sqlite, db...): the tables and their first rows, read-only
font = true     # ttf, otf, ttc, woff, woff2: names, licence and samples in the font
program = true  # exe, dll, msi...: version, maker and signer; never run or installed
certificate = true # cer, crt, pem, p7b, pfx: who it is for, dates, thumbprints
torrent = true  # .torrent: name, size, info hash, trackers and files; nothing is downloaded
audio = true    # mp3, m4a, aac, wav, wma, flac, ogg, opus, aiff, played by Windows
video = true    # mp4, mov, wmv, avi, mkv, webm, mpg, ts, flv..., played by Windows without the GPU
folder = true
other = true    # anything else, shown as a File card (as text if it looks like text)

[sheet]
# Spreadsheets and CSV grids show at most this many rows and columns.
max_rows = 5000
max_cols = 60

[view]
# Colours: "system" (light or dark as Windows' apps are, switching when Windows does),
# "light" or "dark". Theme in the tray menu changes this. PDFs, Word and PowerPoint pages
# and pictures keep their own colours in dark mode.
theme = "system"
# How each kind of preview is sized: "fill" (as wide as the window) or "fit" (a whole page
# or picture in view). The Fill / Fit button at the top right of a Preview (or F) changes
# these.
pdf = "fill"
pptx = "fit"
tiff = "fill"   # multi-page TIFF scans and faxes
image = "fit"   # single pictures; fill scrolls a tall screenshot at window width
# A strip of page thumbnails on the left of PDFs, slide decks and multi-page TIFFs (when the
# window is wide enough); click one to go to that page. T in a Preview hides or shows it.
thumbnails = true

[wheel_turns_pages]
# true: one mouse wheel notch goes to the next or previous page, as Page Down does in Fit.
# A page taller than the window (Fill, or zoomed in) scrolls a window at a time to its end
# first, so nothing is skipped. false scrolls a few lines per notch.
pdf = false     # PDFs and Illustrator .ai
pptx = false    # PowerPoint and OpenDocument slides
tiff = false    # multi-page TIFF scans and faxes

[media]
# Audio and video start playing as soon as the Preview opens; false shows a video's first
# frame and waits for a click on it.
autoplay = true
# How loud audio and video play, 0 to 100 (100 is as loud as Windows plays them). The volume
# slider in a Preview changes this, so the next file plays as loud as the last one.
volume = 100

[program]
# Programs and installers (exe, dll, msi...): work out the file's SHA-256 once the card has
# opened, and compare it with a SHA256SUMS or <name>.sha256 file next to it. It reads the
# whole file in the background, which keeps a core busy for a moment on a big installer.
hash = false
# A "Look up on VirusTotal" link next to that hash: it opens VirusTotal's page for the hash
# in your browser. qlite itself sends nothing. Needs hash = true.
virustotal = false

[keys]
# The key that opens and closes a Preview: "space", or modifiers and one key joined by +,
# such as "ctrl+space", "alt+q" or "f3". Applies at once from the settings window, else when
# the Helper next starts.
preview = "space"

[apps]
# Experimental, not yet tested with these apps: Space in other file managers. Turning one on
# also turns on debug mode (see [debug]); if something goes wrong, please open an issue at
# https://github.com/davidmoffatt-web/qlite/issues. Applies at once from the settings
# window, else when the Helper next starts.
# Everything (voidtools): Space, the arrow keys and clicks in its results. Everything 1.4
# can't tell other programs which file is selected, so there qlite asks it to copy the path,
# reads it from the clipboard, then puts your clipboard back. Space only in 1.4.
everything = false
# File Pilot can't tell other programs which file is selected, so qlite presses its
# copy-path keys (Ctrl+Shift+C), reads the path from the clipboard, then puts your clipboard
# back. The path may show up in clipboard history (Win+V). Space only; arrows don't follow.
filepilot = false
# One Commander, the same way (its copy-path keys are also Ctrl+Shift+C).
onecommander = false
# RustyFiles, Arke and other apps that send the selected file to QuickLook themselves: qlite
# answers on QuickLook's pipe in its place. Turn on the app's QuickLook option (RustyFiles:
# Settings > DirectLook > "Space opens QuickLook"); the preview follows the selection. Quit
# QuickLook first, or it keeps the pipe.
quicklook_apps = false
# Whether Space also reaches File Pilot or One Commander after qlite opens or closes a
# preview there. Off, so their own Space actions (File Pilot's side panel, One Commander's
# preview) don't open alongside qlite's; turn on to keep them.
space_to_app = false

[preview_pane]
# Being tried out: qlite's previews, in its sandbox, inside classic Outlook's reading pane and
# File Explorer's preview pane (Alt+P). "off", "markdown" (.md files only, to try it) or "all"
# (every type qlite reads, in place of the previewers used now). "off" puts those back.
# Applies at once from the settings window, else when the Helper next starts.
types = "off"

[explorer_pane]
# How previews open in File Explorer's preview pane, as under [view]. The Fill / Fit button (or
# F) and T there change these, and leave what Space and Outlook use alone.
pdf = "fill"
pptx = "fit"
tiff = "fill"
image = "fit"
thumbnails = true

[outlook_pane]
# The same, for attachments in classic Outlook.
pdf = "fill"
pptx = "fit"
tiff = "fill"
image = "fit"
thumbnails = true

[debug]
# Log every event and metric (timings, memory, handles, key presses, selections) to
# qlite-debug.log in %LOCALAPPDATA%\qlite. Applies at once from the settings window, else when
# the Helper next starts.
enabled = false

[security]
# Each Preview locks itself down before it opens a file: it can read files but not change
# them, can't load add-in DLLs or run downloaded code, and can't read the clipboard. Set to
# false only if previews stop working (some remote-desktop add-ins need to load into every
# program). Applies to the next Preview.
sandbox = true
# Computers that pictures in a previewed file (Markdown, SVG) may be loaded from without
# asking, for example ["fs01", "files.corp.local"]. Opening a file on another computer signs
# in to it as you, so a link to a computer not listed here (or the file's own) isn't opened:
# the Preview says so and offers to load it for that file. Drive letters, mapped drives too,
# are always allowed. A short name (fs01) also covers its full name (fs01.corp.local).
trusted_servers = []
# Also start Previews in an AppContainer, so a file that takes one over can't read your
# other files, use the network or end your programs. If the container can't start, the
# Preview opens as before. Needs sandbox = true. Applies to the next Preview.
container = true
# Only ever open a file in the AppContainer: if it can't start, the Preview says why
# (for example a qlite folder AppContainers can't read) and doesn't open the file.
container_only = false
# A shield in each Preview's title bar: green while the Preview runs in the AppContainer,
# grey and crossed out while it doesn't (hover it for why). Off by default.
shield = false

[updates]
# Look for a newer qlite when the settings window opens: one plain request to github.com,
# the only time qlite uses the network. false turns it off (Check now still works).
check = true
# Which builds the check offers: "stable" (releases), "beta" (beta builds too) or "test"
# (test builds too: the newest work, least tried). Going back to "stable" keeps the build
# you have until a release is newer.
channel = "stable"

[window]
# Where the Preview was last left, in screen pixels. qlite writes these when a Preview
# closes; delete them to have the next Preview open beside Explorer again.
"#;

/// The Preview's outer window rectangle, in physical screen pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// How previews open in one program's preview pane: [`Settings::views`] and
/// [`Settings::thumbnails`] of its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaneView {
    pub views: Vec<(&'static str, ViewMode)>,
    pub thumbnails: bool,
}

impl Default for PaneView {
    fn default() -> Self {
        PaneView { views: Vec::new(), thumbnails: true }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// The file type switches.
    pub types: TypeSet,
    pub max_rows: usize,
    pub max_cols: usize,
    /// Last placement of the Preview; `None` before the first Preview has closed.
    pub window: Option<WindowRect>,
    /// Debug mode (see `crate::debug`).
    pub debug: bool,
    /// Fill/Fit choices that differ from [`VIEWS`]' defaults, by view key.
    pub views: Vec<(&'static str, ViewMode)>,
    /// Keys from [`PAGE_WHEELS`] whose wheel turns whole pages (none by default).
    pub page_wheels: Vec<&'static str>,
    /// Light, dark, or as Windows is.
    pub theme: Choice,
    /// Whether a Viewer locks itself down before it opens a file.
    pub sandbox: bool,
    /// Computers a previewed file's picture links may reach without asking (see
    /// `documents::linked`).
    pub trusted_servers: Vec<String>,
    /// Whether the Helper starts Viewers in an AppContainer (on by default):
    /// they then read only the file they show, given to them as a handle.
    pub container: bool,
    /// Whether a file opens only in the AppContainer: if that can't start, the Preview says
    /// why instead of opening the file outside it (off by default).
    pub container_only: bool,
    /// Whether each Preview's title bar shows the shield saying if it runs in the
    /// AppContainer (off by default; an administrator may turn it on for everyone).
    pub shield: bool,
    /// Whether paged files (PDF, slides, multi-page TIFF) show a strip of page thumbnails on
    /// the left. T in a Preview switches it.
    pub thumbnails: bool,
    /// Whether audio and video start playing as soon as they open.
    pub autoplay: bool,
    /// How loud audio and video play, 0 to [`MAX_VOLUME`].
    pub volume: u8,
    /// Whether a program's card works out its SHA-256.
    pub program_hash: bool,
    /// Whether that hash gets a "Look up on VirusTotal" link.
    pub virustotal: bool,
    /// The key that opens and closes a Preview.
    pub preview_key: Hotkey,
    /// The opt-in file managers switched on under `[apps]` (experimental, all off unless
    /// asked): one key per [`crate::file_managers::Spec::setting`].
    pub apps: Switches,
    /// Let Space through to File Pilot and One Commander too, after qlite acts on it.
    pub space_to_app: bool,
    /// Which files qlite previews inside Outlook's and Explorer's preview panes.
    pub preview_pane: crate::pane::Types,
    /// How previews open in Explorer's pane, and in Outlook's (see [`Settings::in_pane`]).
    pub explorer_pane: PaneView,
    pub outlook_pane: PaneView,
    /// Whether the settings window looks for a newer version when it opens.
    pub update_check: bool,
    /// Which builds the update check offers.
    pub update_channel: crate::update::Channel,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            types: TypeSet::default(),
            max_rows: 5_000,
            max_cols: 60,
            window: None,
            debug: false,
            views: Vec::new(),
            page_wheels: Vec::new(),
            theme: Choice::System,
            sandbox: true,
            trusted_servers: Vec::new(),
            container: true,
            container_only: false,
            shield: false,
            thumbnails: true,
            autoplay: true,
            volume: MAX_VOLUME,
            program_hash: false,
            virustotal: false,
            preview_key: Hotkey::default(),
            apps: Switches::default(),
            space_to_app: false,
            preview_pane: crate::pane::Types::Off,
            explorer_pane: PaneView::default(),
            outlook_pane: PaneView::default(),
            update_check: true,
            update_channel: crate::update::Channel::Stable,
        }
    }
}

/// The values the Helper's keyboard hook and shell side go by: the preview key and `[apps]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HookKeys {
    pub preview_key: Hotkey,
    pub space_to_app: bool,
    pub apps: Switches,
}

/// The settings, and what could not be read (each one fell back to its default).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Loaded {
    pub settings: Settings,
    /// One line per value that fell back, for the one-time notice. Empty when all is well.
    pub problems: Vec<String>,
    /// The `(section, key)` pairs the administrator's file sets (see [`admin_path`]); their
    /// values in `settings` are the administrator's. Empty without such a file.
    pub locked: Vec<(&'static str, &'static str)>,
    /// Names in the administrator's `[admin] lock` that are no section qlite can lock (for the
    /// debug log: a typo there locks nothing).
    pub unknown_locks: Vec<String>,
}

/// How documents with view key `key` open, by the choices in `views` (Fill for an unknown key).
fn mode_in(views: &[(&'static str, ViewMode)], key: &str) -> ViewMode {
    let set = views.iter().find(|(k, _)| *k == key);
    let default = VIEWS.iter().find(|(k, _)| *k == key);
    set.or(default).map_or(ViewMode::Fill, |(_, m)| *m)
}

fn set_mode_in(views: &mut Vec<(&'static str, ViewMode)>, key: &str, mode: ViewMode) {
    let Some(&(key, default)) = VIEWS.iter().find(|(k, _)| *k == key) else { return };
    views.retain(|(k, _)| *k != key);
    // Only choices that differ from the default are kept, so the defaults compare equal.
    if mode != default {
        views.push((key, mode));
    }
}

fn want_mode(v: &str) -> Result<ViewMode, String> {
    ViewMode::from_name(v.trim_matches('"')).ok_or_else(|| "should be \"fill\" or \"fit\"".to_string())
}

impl Settings {
    /// Whether Space previews files of this type (a name from [`TYPES`]).
    pub fn type_enabled(&self, name: &str) -> bool {
        // Markdown and SVG switched off still preview, as plain text.
        self.types.shown(name) != Shown::Off
    }

    /// How documents with view key `key` open (Fill for an unknown key).
    pub fn view_mode(&self, key: &str) -> ViewMode {
        mode_in(&self.views, key)
    }

    /// How previews open in the preview pane of `host`.
    pub fn pane(&self, host: Host) -> &PaneView {
        match host {
            Host::Explorer => &self.explorer_pane,
            Host::Outlook => &self.outlook_pane,
        }
    }

    pub fn pane_mut(&mut self, host: Host) -> &mut PaneView {
        match host {
            Host::Explorer => &mut self.explorer_pane,
            Host::Outlook => &mut self.outlook_pane,
        }
    }

    /// The settings a Viewer in the preview pane of `host` goes by: how documents open is the
    /// pane's own, the rest as everywhere.
    pub fn in_pane(self, host: Host) -> Settings {
        let PaneView { views, thumbnails } = self.pane(host).clone();
        Settings { views, thumbnails, ..self }
    }

    /// Whether a wheel notch turns a whole page in documents with view key `key`.
    pub fn wheel_turns_pages(&self, key: &str) -> bool {
        self.page_wheels.contains(&key)
    }

    /// Turns page-at-a-time wheel on or off for `key` (a key from [`PAGE_WHEELS`]; others
    /// are ignored).
    pub fn set_wheel_turns_pages(&mut self, key: &str, on: bool) {
        let Some(&key) = PAGE_WHEELS.iter().find(|k| **k == key) else { return };
        self.page_wheels.retain(|k| *k != key);
        if on {
            self.page_wheels.push(key);
            // In the list's order, so equal settings compare equal however they were set.
            self.page_wheels.sort_by_key(|k| PAGE_WHEELS.iter().position(|p| p == k));
        }
    }

    /// Records `mode` for `key`, as the file would after saving [`Change::View`].
    pub fn set_view_mode(&mut self, key: &str, mode: ViewMode) {
        set_mode_in(&mut self.views, key, mode);
    }

    /// The settings an open Preview goes by, the rest at their defaults: what the Helper sends
    /// it ([`crate::handover::settings_message`]), and whose change is worth sending. Every
    /// field is named, so a new setting has to be put on one side or the other.
    pub fn for_previews(&self) -> Settings {
        let Settings {
            types, max_rows, max_cols, views, page_wheels, theme, trusted_servers, shield, thumbnails, autoplay, volume,
            program_hash, virustotal, preview_key,
            // Each Preview's own.
            window: _,
            // Fixed when a Viewer starts: a hand-over that needs another kind of Viewer
            // starts a fresh one (`launch::fits`).
            sandbox: _, container: _, container_only: _,
            // A Viewer in a pane takes these when it starts, and shows one file.
            explorer_pane: _, outlook_pane: _,
            // The Helper's and the settings window's.
            debug: _, apps: _, space_to_app: _, preview_pane: _, update_check: _, update_channel: _,
        } = self.clone();
        Settings {
            types, max_rows, max_cols, views, page_wheels, theme, trusted_servers, shield, thumbnails, autoplay, volume,
            program_hash, virustotal, preview_key,
            ..Settings::default()
        }
    }

    /// Makes `change` here as [`save`] makes it in the file. False, changing nothing, for a
    /// setting the administrator's file sets (`locked`, see [`Loaded::locked`]).
    pub fn make(&mut self, change: &Change, locked: &[(&str, &str)]) -> bool {
        if unlocked(change.edits(), locked).is_empty() {
            return false;
        }
        match *change {
            Change::Window(rect) => self.window = Some(rect),
            Change::View(key, mode) => self.set_view_mode(key, mode),
            Change::Theme(choice) => self.theme = choice,
            Change::Volume(v) => self.volume = v.min(MAX_VOLUME),
            Change::Thumbnails(on) => self.thumbnails = on,
            Change::PaneView(host, key, mode) => set_mode_in(&mut self.pane_mut(host).views, key, mode),
            Change::PaneThumbnails(host, on) => self.pane_mut(host).thumbnails = on,
        }
        true
    }

    /// The experimental file manager supports switched on, by name, for the notice.
    pub fn experimental_apps(&self) -> Vec<&'static str> {
        self.apps.opt_in_on().into_iter().map(|m| spec(m).name).collect()
    }

    /// Debug mode: asked for, or on because an experimental file manager support is.
    /// What the Helper's keyboard hook goes by (see [`HookKeys`]).
    pub fn keys(&self) -> HookKeys {
        HookKeys {
            preview_key: self.preview_key,
            space_to_app: self.space_to_app,
            apps: self.apps,
        }
    }

    pub fn debug_on(&self) -> bool {
        self.debug || !self.experimental_apps().is_empty()
    }

    /// What a Viewer passes to every document it opens.
    pub fn open_context(&self, pdfium: Option<PathBuf>) -> OpenContext {
        OpenContext {
            max_rows: self.max_rows,
            max_cols: self.max_cols,
            pdfium,
            types: self.types,
            autoplay: self.autoplay,
            volume: self.volume,
            program_hash: self.program_hash,
            virustotal: self.virustotal,
            trusted_servers: self.trusted_servers.clone(),
            ..OpenContext::default()
        }
    }

    /// Changes `ctx` to these settings for the files it opens from now on; what isn't a
    /// setting (pinned, "Show all", the platform) stays.
    pub fn refresh(&self, ctx: &mut OpenContext) {
        *ctx = OpenContext {
            copy_files: ctx.copy_files,
            mapped: ctx.mapped.clone(),
            embedded_rows: ctx.embedded_rows,
            host: ctx.host,
            show_all: ctx.show_all,
            ..self.open_context(ctx.pdfium.take())
        };
    }

    pub fn parse(text: &str) -> Loaded {
        let mut s = Settings::default();
        let mut problems = Vec::new();
        let mut section = String::new();
        let (mut wx, mut wy, mut ww, mut wh) = (None, None, None, None);

        // Some editors (Notepad's "UTF-8 with BOM") start the file with a byte order mark.
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        for (n, raw) in text.lines().enumerate() {
            let line = strip_comment(raw).trim();
            if line.is_empty() {
                continue;
            }
            let mut bad = |what: String| problems.push(format!("line {}: {what}", n + 1));
            if let Some(name) = line.strip_prefix('[') {
                match name.strip_suffix(']').map(str::trim) {
                    Some(name) => section = name.to_string(),
                    None => {
                        bad(format!("can't read section header {line:?}"));
                        section.clear();
                    }
                }
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                bad(format!("expected `name = value`, found {line:?}"));
                continue;
            };
            let (key, value) = (key.trim(), value.trim());
            if section == "window" && matches!(key, "x" | "y" | "width" | "height") {
                match value.parse::<i32>() {
                    Ok(v) => match key {
                        "x" => wx = Some(v),
                        "y" => wy = Some(v),
                        "width" => ww = Some(v),
                        _ => wh = Some(v),
                    },
                    Err(_) => bad(format!("window.{key} should be a whole number, found {value:?}")),
                }
                continue;
            }
            match field(&section, key) {
                Some(f) => {
                    if let Err(why) = (f.read)(&mut s, key, value) {
                        let default = (f.write)(&Settings::default(), key);
                        bad(format!("{section}.{key} {why}, found {value:?}; using {}", default.trim_matches('"')));
                    }
                }
                None => {
                    let full = if section.is_empty() { key.to_string() } else { format!("{section}.{key}") };
                    bad(format!("unknown setting {full:?}, ignored"));
                }
            }
        }

        // A placement is all or nothing; a partial one means "open beside Explorer".
        if let (Some(x), Some(y), Some(width), Some(height)) = (wx, wy, ww, wh) {
            if width > 0 && height > 0 {
                s.window = Some(WindowRect { x, y, width, height });
            }
        }
        Loaded { settings: s, problems, locked: Vec::new(), unknown_locks: Vec::new() }
    }
}

/// One setting (or a family of them, like the file types) in the file: its section and keys,
/// and how its value is read from and written to the file's text. Reading and every save go
/// through this table, so a new setting is a field on [`Settings`], its default, a line in
/// [`DEFAULT_FILE`] and one row here. The window placement is the one exception: its four
/// values only count together.
struct Field {
    section: &'static str,
    keys: Keys,
    /// The value for `key` as the file writes it (strings quoted).
    write: fn(&Settings, &str) -> String,
    /// Takes the file's value for `key`; Err says what it should have been.
    read: fn(&mut Settings, &str, &str) -> Result<(), String>,
}

#[derive(Clone, Copy)]
enum Keys {
    One(&'static str),
    /// Every name in [`TYPES`].
    Types,
    /// Every key in [`VIEWS`].
    Views,
    /// Every key in [`PAGE_WHEELS`].
    PageWheels,
    /// Every opt-in file manager's switch ([`crate::file_managers::Spec::setting`]).
    Apps,
}

impl Keys {
    fn has(self, key: &str) -> bool {
        match self {
            Keys::One(k) => k == key,
            Keys::Types => TYPES.contains(&key),
            Keys::Views => VIEWS.iter().any(|(k, _)| *k == key),
            Keys::PageWheels => PAGE_WHEELS.contains(&key),
            Keys::Apps => FileManager::from_setting(key).is_some(),
        }
    }

    fn each(self) -> Vec<&'static str> {
        match self {
            Keys::One(k) => vec![k],
            Keys::Types => TYPES.to_vec(),
            Keys::Views => VIEWS.iter().map(|(k, _)| *k).collect(),
            Keys::PageWheels => PAGE_WHEELS.to_vec(),
            Keys::Apps => file_managers::ALL.iter().filter_map(|m| spec(*m).setting).collect(),
        }
    }
}

fn want_bool(v: &str) -> Result<bool, String> {
    parse_bool(v).ok_or_else(|| "should be true or false".to_string())
}

fn want_count(v: &str) -> Result<usize, String> {
    parse_count(v).ok_or_else(|| "should be a whole number above 0".to_string())
}

/// The loudest `[media] volume`: as loud as Windows plays the file.
pub const MAX_VOLUME: u8 = 100;

/// A volume as the settings file (or a Viewer's save) writes it: 0 to [`MAX_VOLUME`].
pub fn parse_volume(v: &str) -> Option<u8> {
    v.bytes().all(|b| b.is_ascii_digit()).then(|| v.parse::<u8>().ok()).flatten().filter(|&n| n <= MAX_VOLUME)
}

/// A list of names on one line: `["fs01", "files.corp.local"]` (`[]` for none). Names are
/// quoted, and may not hold a quote, a comma or a bracket.
pub fn parse_list(v: &str) -> Option<Vec<String>> {
    let inner = v.trim().strip_prefix('[')?.strip_suffix(']')?;
    let mut out: Vec<String> = Vec::new();
    for item in inner.split(',').map(str::trim) {
        if item.is_empty() {
            continue;
        }
        let name = item.strip_prefix('"')?.strip_suffix('"')?.trim();
        if name.is_empty() || name.contains(['"', '[', ']']) {
            return None;
        }
        if !out.iter().any(|n| n.eq_ignore_ascii_case(name)) {
            out.push(name.to_string());
        }
    }
    Some(out)
}

fn write_list(names: &[String]) -> String {
    format!("[{}]", names.iter().map(|n| quoted(n)).collect::<Vec<_>>().join(", "))
}

fn quoted(v: &str) -> String {
    format!("\"{v}\"")
}

/// A true/false setting held in one field of [`Settings`].
macro_rules! flag {
    ($section:literal, $key:literal, $($field:ident).+) => {
        Field {
            section: $section,
            keys: Keys::One($key),
            write: |s, _| s.$($field).+.to_string(),
            read: |s, _, v| {
                s.$($field).+ = want_bool(v)?;
                Ok(())
            },
        }
    };
}

/// Every setting, in the order [`DEFAULT_FILE`] lists them.
const FIELDS: &[Field] = &[
    Field {
        section: "types",
        keys: Keys::Types,
        write: |s, k| s.types.is_on(k).to_string(),
        read: |s, k, v| {
            s.types.set(k, want_bool(v)?);
            Ok(())
        },
    },
    Field {
        section: "sheet",
        keys: Keys::One("max_rows"),
        write: |s, _| s.max_rows.to_string(),
        read: |s, _, v| {
            s.max_rows = want_count(v)?;
            Ok(())
        },
    },
    Field {
        section: "sheet",
        keys: Keys::One("max_cols"),
        write: |s, _| s.max_cols.to_string(),
        read: |s, _, v| {
            s.max_cols = want_count(v)?;
            Ok(())
        },
    },
    Field {
        section: "view",
        keys: Keys::One("theme"),
        write: |s, _| quoted(s.theme.name()),
        read: |s, _, v| {
            s.theme = Choice::from_name(v.trim_matches('"')).ok_or_else(|| "should be \"system\", \"light\" or \"dark\"".to_string())?;
            Ok(())
        },
    },
    Field {
        section: "view",
        keys: Keys::Views,
        write: |s, k| quoted(s.view_mode(k).name()),
        read: |s, k, v| {
            s.set_view_mode(k, want_mode(v)?);
            Ok(())
        },
    },
    flag!("view", "thumbnails", thumbnails),
    Field {
        section: "wheel_turns_pages",
        keys: Keys::PageWheels,
        write: |s, k| s.wheel_turns_pages(k).to_string(),
        read: |s, k, v| {
            s.set_wheel_turns_pages(k, want_bool(v)?);
            Ok(())
        },
    },
    flag!("media", "autoplay", autoplay),
    Field {
        section: "media",
        keys: Keys::One("volume"),
        write: |s, _| s.volume.to_string(),
        read: |s, _, v| {
            s.volume = parse_volume(v.trim()).ok_or_else(|| format!("should be a whole number from 0 to {MAX_VOLUME}"))?;
            Ok(())
        },
    },
    flag!("program", "hash", program_hash),
    flag!("program", "virustotal", virustotal),
    Field {
        section: "keys",
        keys: Keys::One("preview"),
        write: |s, _| quoted(&s.preview_key.name()),
        read: |s, _, v| {
            s.preview_key = Hotkey::parse(v.trim_matches('"')).map_err(|why| format!("can't be used: {why}"))?;
            Ok(())
        },
    },
    Field {
        section: "apps",
        keys: Keys::Apps,
        write: |s, k| FileManager::from_setting(k).is_some_and(|m| s.apps.on(m)).to_string(),
        read: |s, k, v| {
            if let Some(m) = FileManager::from_setting(k) {
                s.apps.set(m, want_bool(v)?);
            }
            Ok(())
        },
    },
    flag!("apps", "space_to_app", space_to_app),
    Field {
        section: "preview_pane",
        keys: Keys::One("types"),
        write: |s, _| quoted(s.preview_pane.name()),
        read: |s, _, v| {
            s.preview_pane = crate::pane::Types::from_name(v.trim_matches('"')).ok_or_else(|| "should be \"off\", \"markdown\" or \"all\"".to_string())?;
            Ok(())
        },
    },
    Field {
        section: "explorer_pane",
        keys: Keys::Views,
        write: |s, k| quoted(mode_in(&s.explorer_pane.views, k).name()),
        read: |s, k, v| {
            set_mode_in(&mut s.explorer_pane.views, k, want_mode(v)?);
            Ok(())
        },
    },
    flag!("explorer_pane", "thumbnails", explorer_pane.thumbnails),
    Field {
        section: "outlook_pane",
        keys: Keys::Views,
        write: |s, k| quoted(mode_in(&s.outlook_pane.views, k).name()),
        read: |s, k, v| {
            set_mode_in(&mut s.outlook_pane.views, k, want_mode(v)?);
            Ok(())
        },
    },
    flag!("outlook_pane", "thumbnails", outlook_pane.thumbnails),
    flag!("debug", "enabled", debug),
    flag!("security", "sandbox", sandbox),
    Field {
        section: "security",
        keys: Keys::One("trusted_servers"),
        write: |s, _| write_list(&s.trusted_servers),
        read: |s, _, v| {
            s.trusted_servers = parse_list(v).ok_or_else(|| "should be a list of names, like [\"fs01\", \"files.corp.local\", \"*.corp.local\"]".to_string())?;
            Ok(())
        },
    },
    flag!("security", "container", container),
    flag!("security", "container_only", container_only),
    flag!("security", "shield", shield),
    flag!("updates", "check", update_check),
    Field {
        section: "updates",
        keys: Keys::One("channel"),
        write: |s, _| quoted(s.update_channel.name()),
        read: |s, _, v| {
            s.update_channel = crate::update::Channel::from_name(v.trim_matches('"')).ok_or_else(|| "should be \"stable\", \"beta\" or \"test\"".to_string())?;
            Ok(())
        },
    },
];

/// The row for `section.key`, if qlite knows that setting.
fn field(section: &str, key: &str) -> Option<&'static Field> {
    FIELDS.iter().find(|f| f.section == section && f.keys.has(key))
}

/// Every setting the table knows, as `(section, key)`, in file order. The window placement
/// isn't included.
pub fn known_keys() -> Vec<(&'static str, &'static str)> {
    FIELDS.iter().flat_map(|f| f.keys.each().into_iter().map(move |k| (f.section, k))).collect()
}

/// The settings file: `settings.toml` beside qlite.exe if there is one (portable use, say
/// from a USB stick), else `%APPDATA%\qlite\settings.toml` (roaming, so it follows the user
/// between Shared hosts).
///
/// Worked out once per process. The Helper passes its answer to the processes it starts
/// (`launch::Launch::settings_path`), so a Viewer doesn't look in the exe's folder again: on a Shared host
/// that folder is often a network share, and every Preview would pay the round trip.
pub fn default_path() -> Option<PathBuf> {
    static PATH: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    PATH.get_or_init(|| {
        if let Some(p) = &crate::launch::given().settings_path {
            return Some(p.clone());
        }
        let exe_dir = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf));
        let usable = |p: &Path| match BESIDE_EXE_CHECK.get() {
            Some(check) => check(p).map_err(|why| *PORTABLE_IGNORED.lock().unwrap_or_else(|e| e.into_inner()) = Some(why)).is_ok(),
            None => true,
        };
        choose_path(exe_dir.as_deref(), std::env::var_os("APPDATA").map(PathBuf::from).as_deref(), &usable)
    })
    .clone()
}

/// [`default_path`], given qlite.exe's folder, `%APPDATA%`, and whether a settings file beside
/// qlite.exe may be used (see [`beside_exe_usable`]).
pub fn choose_path(exe_dir: Option<&Path>, appdata: Option<&Path>, usable: &dyn Fn(&Path) -> bool) -> Option<PathBuf> {
    let beside = exe_dir.map(|d| d.join(PORTABLE_FILE));
    beside.filter(|p| p.is_file() && usable(p)).or_else(|| appdata.map(|d| d.join("qlite").join("settings.toml")))
}

/// How [`default_path`] asks whether the settings file beside qlite.exe may be used; set once
/// at start by the Windows side (`win::trust::check_beside_exe`). Unset (tests, other
/// systems), any such file is used.
static BESIDE_EXE_CHECK: std::sync::OnceLock<fn(&Path) -> Result<(), NotUsed>> = std::sync::OnceLock::new();

/// Why [`default_path`] passed over a settings file beside qlite.exe, if it did.
static PORTABLE_IGNORED: std::sync::Mutex<Option<NotUsed>> = std::sync::Mutex::new(None);

/// Sets how [`default_path`] checks a settings file beside qlite.exe. Call before it is first
/// asked; a second call does nothing.
pub fn check_beside_exe_with(check: fn(&Path) -> Result<(), NotUsed>) {
    let _ = BESIDE_EXE_CHECK.set(check);
}

/// Why a settings file beside qlite.exe was passed over, if one was (for the debug log).
pub fn portable_file_ignored() -> Option<NotUsed> {
    *PORTABLE_IGNORED.lock().unwrap_or_else(|e| e.into_inner())
}

/// The settings file's name beside qlite.exe that makes qlite portable.
pub const PORTABLE_FILE: &str = "settings.toml";

/// `%LOCALAPPDATA%\qlite`: the user's own folder for the debug log and the logs of every
/// process but the Viewer, which writes in `AppData\LocalLow\qlite` (`win::low_dir`). The
/// exe's folder is shared (and often read-only) on a Shared host.
pub fn log_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("qlite"))
}

/// Reads the settings file, creating it with [`DEFAULT_FILE`] if there is none. Never fails:
/// a file that can't be read gives the defaults and says why in `problems`.
pub fn load_or_create(path: &Path) -> Loaded {
    match std::fs::read_to_string(path) {
        Ok(text) => Settings::parse(&text),
        Err(e) if e.kind() == ErrorKind::NotFound => {
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(path, DEFAULT_FILE);
            Settings::parse(DEFAULT_FILE)
        }
        Err(e) => Loaded {
            settings: Settings::default(),
            problems: vec![format!("can't read {}: {e}; using the defaults", path.display())],
            locked: Vec::new(),
            unknown_locks: Vec::new(),
        },
    }
}

/// The administrator's settings file: `%ProgramData%\qlite\settings.toml`, in the same format
/// as the user's. Every key it sets overrides the user's value in every qlite process (see
/// [`merge_admin`]). qlite only reads it: it never writes or creates it. None without
/// `%ProgramData%`. Any user can create files here, so a caller must only honour the file
/// when [`admin_file_trusted`] says so (`win::trust` gathers what it needs).
pub fn admin_path() -> Option<PathBuf> {
    admin_dir().map(|d| d.join("settings.toml"))
}

/// `%ProgramData%\qlite`, the folder of the administrator's settings file and (for an
/// elevated `--admin-update`) the update log.
pub fn admin_dir() -> Option<PathBuf> {
    let dir = std::env::var_os("PROGRAMDATA").filter(|d| !d.is_empty())?;
    Some(PathBuf::from(dir).join("qlite"))
}

/// The owners whose files in `%ProgramData%\qlite` count as the administrator's:
/// BUILTIN\Administrators, SYSTEM and TrustedInstaller, as string SIDs.
pub const ADMIN_OWNERS: [&str; 3] = [
    "S-1-5-32-544",
    "S-1-5-18",
    "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464",
];

/// Whether an owner (a string SID, None when it couldn't be read) is an administrator
/// principal.
pub fn admin_owner_allowed(owner: Option<&str>) -> bool {
    owner.is_some_and(|sid| ADMIN_OWNERS.iter().any(|a| a.eq_ignore_ascii_case(sid)))
}

/// What was seen of one open file or folder: its owner, whether it is a reparse point (a
/// link or junction), and how many names (hard links) it has.
#[derive(Clone, Copy, Debug)]
pub struct Seen<'a> {
    pub owner: Option<&'a str>,
    pub reparse: bool,
    pub links: u32,
}

impl Seen<'_> {
    /// Itself, not a way to somewhere else: neither a link nor a second name of a file that
    /// lives elsewhere.
    pub fn plain(&self) -> bool {
        !self.reparse && self.links <= 1
    }

    /// An administrator's own, and [`plain`](Self::plain).
    pub fn trusted(&self) -> bool {
        self.plain() && admin_owner_allowed(self.owner)
    }
}

/// What was seen of qlite.exe, or of a file beside it, for [`beside_exe_usable`].
#[derive(Clone, Copy, Debug)]
pub struct BesideExe<'a> {
    pub seen: Seen<'a>,
    /// Whether other users' permissions let them change it ([`others_may_change`]); None when
    /// they couldn't be read.
    pub others_may_change: Option<bool>,
}

impl BesideExe<'_> {
    /// Owned by `user` or an administrator, and other users can't change it.
    fn closed_to_others(&self, user: Option<&str>) -> bool {
        let own = matches!((self.seen.owner, user), (Some(o), Some(u)) if o.eq_ignore_ascii_case(u));
        (own || admin_owner_allowed(self.seen.owner)) && self.others_may_change == Some(false)
    }
}

/// Why a file beside qlite.exe isn't used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotUsed {
    /// It is a link, junction or one of several names of a file.
    Link,
    /// Someone other than this user or an administrator owns it, or other users may change
    /// it, while qlite.exe itself is closed to them.
    Others,
    /// It couldn't be opened to be checked.
    Unreadable,
}

impl NotUsed {
    pub fn reason(self) -> &'static str {
        match self {
            NotUsed::Link => "it is a link or a second name of another file",
            NotUsed::Others => "it isn't yours or an administrator's, or other users can change it, and they can't change qlite.exe",
            NotUsed::Unreadable => "it couldn't be opened to check who owns it",
        }
    }
}

/// Whether `file` beside qlite.exe (the portable `settings.toml`, `pdfium.dll`) may be used,
/// given what was seen of qlite.exe itself (`exe`; None if it couldn't be) and this user's
/// SID. On a Shared host the exe's folder can be one other users may add files to without
/// being able to change qlite.exe: a file one of them put there could turn the sandbox off, or
/// be a DLL that runs as every user. So when qlite.exe is closed to other users (this user's
/// or an administrator's, and their permissions can't change it), a file beside it must be
/// too. When it isn't (a USB stick, a folder everyone may change), whoever could plant the
/// file could replace qlite.exe as well, so the file is used as before. A link is never used.
pub fn beside_exe_usable(file: BesideExe, exe: Option<BesideExe>, user: Option<&str>) -> Result<(), NotUsed> {
    if !file.seen.plain() {
        return Err(NotUsed::Link);
    }
    let exe_closed = exe.is_some_and(|exe| exe.closed_to_others(user));
    if exe_closed && !file.closed_to_others(user) {
        return Err(NotUsed::Others);
    }
    Ok(())
}

/// One entry of a file's or folder's permission list, as [`others_may_change`] reads it.
#[derive(Clone, Copy, Debug)]
pub struct Ace<'a> {
    /// An "allow" entry (deny entries only take rights away, so they never count here).
    pub allow: bool,
    /// The entry is only passed on to what is made inside, not applied to the item itself.
    pub inherit_only: bool,
    pub mask: u32,
    pub sid: &'a str,
}

/// Whether a permission list lets everyone, all signed-in users, or the Users or Guests group
/// change the item: write to a file or add to a folder, or change its permissions or owner.
/// What an administrator or the item's own creator was given doesn't count: these are the
/// entries that would let any other user of a shared computer change it. `None` (no list at
/// all) lets anyone do anything.
pub fn others_may_change<'a>(aces: Option<impl IntoIterator<Item = Ace<'a>>>) -> bool {
    // Everyone, Anonymous, Interactive, Authenticated Users, Users, Guests.
    const OTHERS: [&str; 6] = ["S-1-1-0", "S-1-5-7", "S-1-5-4", "S-1-5-11", "S-1-5-32-545", "S-1-5-32-546"];
    // Write data / add file, append data / add folder, change permissions, take ownership,
    // generic all, generic write.
    const CHANGE: u32 = 0x2 | 0x4 | 0x4_0000 | 0x8_0000 | 0x1000_0000 | 0x4000_0000;
    let Some(aces) = aces else { return true };
    aces.into_iter().any(|a| a.allow && !a.inherit_only && a.mask & CHANGE != 0 && OTHERS.contains(&a.sid))
}

/// Whether the administrator's settings file is honoured: its folder and the file are both
/// an administrator's and neither is a reparse point.
pub fn admin_file_trusted(folder: Seen, file: Seen) -> bool {
    folder.trusted() && file.trusted()
}

/// What became of the administrator's settings file (`win::trust::admin_file` reads it; the
/// Helper holds the last result, see [`AdminFileState::after`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum AdminFileState {
    /// There is none: every user's own settings apply.
    #[default]
    Missing,
    /// It is the administrator's, and every user's qlite follows this text.
    Honoured(String),
    /// It is there, but every user's qlite ignores it.
    Ignored(Ignored),
}

/// Why the administrator's settings file is ignored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ignored {
    /// Its folder isn't an administrator's, or is a link.
    Folder,
    /// The file is a link or a hard link, or isn't an administrator's.
    File,
    /// An administrator's file that other users' permissions let them change.
    Writable,
    /// It couldn't be opened or read (the text says why).
    Unreadable(String),
}

impl Ignored {
    /// Why, as the end of "qlite ignores it because ...".
    pub fn reason(&self) -> &str {
        match self {
            Ignored::Unreadable(why) => why,
            other => other.reason_static(),
        }
    }

    /// [`reason`](Self::reason) without the error's own words.
    pub fn reason_static(&self) -> &'static str {
        match self {
            Ignored::Folder => "its folder isn't owned by an administrator or is a link",
            Ignored::File => "it is a link, or isn't owned by an administrator",
            Ignored::Writable => "its permissions let other users change it",
            Ignored::Unreadable(_) => "it couldn't be read",
        }
    }

    /// What an administrator does about it, for the administrator's windows.
    pub fn fix(&self) -> &'static str {
        match self {
            Ignored::Folder | Ignored::File => {
                "In Explorer: right-click C:\\ProgramData\\qlite > Properties > Security > Advanced, change the owner to this computer's \
                 Administrators group and tick \"Replace owner on subcontainers and objects\". Or delete that folder and qlite makes a new one."
            }
            Ignored::Writable => {
                "In Explorer: right-click settings.toml in C:\\ProgramData\\qlite > Properties > Security, and take Modify and Write away from \
                 Everyone, Users, Authenticated Users and Guests (Read is fine). Or delete the file and save Settings for everyone again."
            }
            Ignored::Unreadable(_) => "Check that nothing holds the file open, then save Settings for everyone again.",
        }
    }
}

impl AdminFileState {
    /// The text every user's qlite follows, if any.
    pub fn text(&self) -> Option<&str> {
        match self {
            AdminFileState::Honoured(text) => Some(text),
            _ => None,
        }
    }

    /// What to hold after reading the file again while `held` was held: a file that is there
    /// but couldn't be read this time (held open for a moment, say) keeps the honoured text,
    /// so a hiccup doesn't drop the administrator's values and locks. Anything else replaces it.
    pub fn after(self, held: &AdminFileState) -> AdminFileState {
        match (self, held) {
            (AdminFileState::Ignored(Ignored::Unreadable(_)), AdminFileState::Honoured(text)) => AdminFileState::Honoured(text.clone()),
            (now, _) => now,
        }
    }

    /// One line for the administrator's window.
    pub fn status(&self) -> String {
        match self {
            AdminFileState::Missing => "Settings for everyone: none set yet.".to_string(),
            AdminFileState::Honoured(_) => "Settings for everyone: in use by every user's qlite.".to_string(),
            AdminFileState::Ignored(why) => format!("Settings for everyone are IGNORED by every user's qlite: {}. How to fix it is in the box below.", why.reason()),
        }
    }
}

/// Puts what the administrator's file `admin` sets on top of `s`: only the keys it has, each
/// read as the user's file reads it. A line that can't be read, or names no setting, is
/// skipped (so a typo costs that one value, and a file that isn't settings at all changes
/// nothing). The window placement is the user's own and isn't taken.
///
/// `lock = ["types", "apps"]` under `[admin]` locks whole sections: every key in them takes
/// qlite's default unless the file sets it, whatever the user's file says. Returns the keys
/// set, those sections' keys included.
pub fn merge_admin(s: &mut Settings, admin: &str) -> Vec<(&'static str, &'static str)> {
    let admin = admin.strip_prefix('\u{feff}').unwrap_or(admin);
    let mut locked: Vec<(&'static str, &'static str)> = Vec::new();
    let defaults = Settings::default();
    let sections = admin_locks(admin);
    for f in FIELDS.iter().filter(|f| sections.contains(&f.section)) {
        for key in f.keys.each() {
            let _ = (f.read)(s, key, &(f.write)(&defaults, key));
            if !locked.contains(&(f.section, key)) {
                locked.push((f.section, key));
            }
        }
    }
    for key in merge_keys(s, admin) {
        if !locked.contains(&key) {
            locked.push(key);
        }
    }
    locked
}

/// Takes each value `admin` sets into `s` (as the user's file reads it) and returns those
/// keys, in file order. Lines that can't be read, or name no setting, are skipped.
fn merge_keys(s: &mut Settings, admin: &str) -> Vec<(&'static str, &'static str)> {
    let mut set: Vec<(&'static str, &'static str)> = Vec::new();
    let mut section = String::new();
    for raw in admin.lines() {
        let line = strip_comment(raw).trim();
        if let Some(name) = header(line) {
            section = name.to_string();
            continue;
        }
        if line.starts_with('[') {
            // A header that can't be read: its keys belong to no section we know, as in `parse`.
            section.clear();
            continue;
        }
        let Some((key, value)) = line.split_once('=') else { continue };
        let (key, value) = (key.trim(), value.trim());
        let Some(f) = field(&section, key) else { continue };
        let Some(known) = f.keys.each().into_iter().find(|k| *k == key) else { continue };
        if (f.read)(s, key, value).is_ok() && !set.contains(&(f.section, known)) {
            set.push((f.section, known));
        }
    }
    set
}

/// The sections that can be locked whole with `[admin] lock`: every section of the file but
/// `[window]`, which is each user's own (and isn't in [`FIELDS`]), in the file's order.
pub fn lockable() -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for f in FIELDS {
        if !out.contains(&f.section) {
            out.push(f.section);
        }
    }
    out
}

/// The sections `lock` under `[admin]` names: a list (`["types", "apps"]`, on one line or
/// several) or one name (`"apps"`). Names qlite doesn't know are skipped ([`admin_lock_names`]
/// gives them).
pub fn admin_locks(admin: &str) -> Vec<&'static str> {
    admin_lock_names(admin).0
}

/// [`admin_locks`], and the names in `lock` that are no section qlite can lock.
pub fn admin_lock_names(admin: &str) -> (Vec<&'static str>, Vec<String>) {
    let (mut out, mut unknown) = (Vec::new(), Vec::new());
    let lockable = lockable();
    for name in admin_list(admin, "lock") {
        match lockable.iter().find(|l| l.eq_ignore_ascii_case(&name)) {
            Some(known) if !out.contains(known) => out.push(*known),
            Some(_) => {}
            None => unknown.push(name),
        }
    }
    (out, unknown)
}

/// The strings `key` under `[admin]` holds: a list (`["a", "b"]`, on one line or several) or
/// one value (`"a"`), unquoted (`\\` in a quoted value is one backslash). Empty without it.
pub fn admin_list(admin: &str, key: &str) -> Vec<String> {
    let mut section = "";
    let mut out = Vec::new();
    let mut lines = admin.lines();
    while let Some(raw) = lines.next() {
        let line = strip_comment(raw).trim();
        if line.starts_with('[') {
            section = header(line).unwrap_or("");
            continue;
        }
        let Some((k, value)) = line.split_once('=') else { continue };
        if section != "admin" || k.trim() != key {
            continue;
        }
        let mut value = value.trim().to_string();
        // A list spread over several lines runs to its `]`.
        if value.starts_with('[') {
            while !value.contains(']') {
                let Some(more) = lines.next() else { break };
                value.push(' ');
                value.push_str(strip_comment(more).trim());
            }
        }
        let list = value.strip_prefix('[').map_or(value.as_str(), |v| v.split(']').next().unwrap_or(v));
        for name in list.split(',').map(|n| n.trim()).filter(|n| !n.is_empty()) {
            let name = match name.strip_prefix('"').and_then(|n| n.strip_suffix('"')) {
                Some(quoted) => quoted.replace("\\\\", "\\"),
                None => name.trim_matches('"').to_string(),
            };
            if !name.trim().is_empty() {
                out.push(name.trim().to_string());
            }
        }
    }
    out
}

/// [`load_or_create`] for `path` (the defaults when None), with the text of the
/// administrator's file `admin` merged over it. The caller reads that file, through a handle
/// it has checked (see [`admin_file_trusted`]).
pub fn load(path: Option<&Path>, admin: Option<&str>) -> Loaded {
    let loaded = match path {
        Some(p) => load_or_create(p),
        None => Settings::parse(DEFAULT_FILE),
    };
    with_admin(loaded, admin)
}

/// [`load`] from the files' text, read by someone else: a Viewer in an AppContainer can open
/// neither file, so the Helper passes their text (`launch::Launch::settings_text`, `admin_text`).
pub fn load_text(user: &str, admin: Option<&str>) -> Loaded {
    with_admin(Settings::parse(user), admin)
}

fn with_admin(mut loaded: Loaded, admin: Option<&str>) -> Loaded {
    if let Some(text) = admin {
        loaded.locked = merge_admin(&mut loaded.settings, &text);
        loaded.unknown_locks = admin_lock_names(text.strip_prefix('\u{feff}').unwrap_or(&text)).1;
    }
    loaded
}

/// `edits` without the ones for a key in `locked`: the administrator's values are never
/// written into the user's file.
pub fn unlocked(edits: Vec<Edit>, locked: &[(&str, &str)]) -> Vec<Edit> {
    edits.into_iter().filter(|e| !matches!(e, Edit::Set { section, key, .. } if locked.contains(&(*section, *key)))).collect()
}

/// What the administrator's file says, as the administrator's settings window shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdminFile {
    /// qlite's defaults, with each value the file sets taken in.
    pub settings: Settings,
    /// The keys the file sets, in file order: every other key is each user's choice.
    pub set: Vec<(&'static str, &'static str)>,
    /// The sections `[admin] lock` names.
    pub locks: Vec<&'static str>,
}

impl AdminFile {
    /// Reads the administrator's file `text` (empty when there is none).
    pub fn read(text: &str) -> AdminFile {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let mut settings = Settings::default();
        let set = merge_keys(&mut settings, text);
        AdminFile { settings, set, locks: admin_locks(text) }
    }

    /// Whether the file sets `section.key`.
    pub fn sets(&self, section: &str, key: &str) -> bool {
        self.set.iter().any(|(s, k)| *s == section && *k == key)
    }

    /// The edits that turn the file `before` describes into this one: a value for each key
    /// this one sets that `before` didn't set or set differently, a removal for each key only
    /// `before` set, and `[admin] lock` when the locked sections differ. Nothing else in the
    /// file changes, so comments, keys qlite doesn't know and lines it couldn't read all stay.
    pub fn edits_from(&self, before: &AdminFile) -> Vec<Edit> {
        let mut out = Vec::new();
        for f in FIELDS {
            for key in f.keys.each() {
                let (was, now) = (before.sets(f.section, key), self.sets(f.section, key));
                let value = (f.write)(&self.settings, key);
                if now && (!was || (f.write)(&before.settings, key) != value) {
                    out.push(Edit::Set { section: f.section, key, value });
                } else if was && !now {
                    out.push(Edit::Remove { section: f.section, key });
                }
            }
        }
        let same = self.locks.len() == before.locks.len() && self.locks.iter().all(|l| before.locks.contains(l));
        if !same {
            if self.locks.is_empty() {
                out.push(Edit::Remove { section: "admin", key: "lock" });
            } else {
                // In the file's section order, so the line reads the same however it was ticked.
                let names: Vec<String> = lockable().into_iter().filter(|l| self.locks.contains(l)).map(quoted).collect();
                out.push(Edit::Set { section: "admin", key: "lock", value: format!("[{}]", names.join(", ")) });
            }
        }
        out
    }
}

/// What a new administrator's file starts as, before the first value goes in.
pub const ADMIN_FILE_HEADER: &str = "# qlite settings for every user of this computer, made by qlite's administrator window.\n\
# A key set here overrides each user's own value; a key left out stays each user's choice.\n\
# [admin] lock = [\"types\", ...] takes whole sections out of users' hands.\n";

/// The administrator's file's new text: `current` (None when there is no file yet, which
/// starts as [`ADMIN_FILE_HEADER`], never [`DEFAULT_FILE`], which would set every key for
/// everyone) with `edits` made.
pub fn admin_text(current: Option<&str>, edits: &[Edit]) -> String {
    let text = current.unwrap_or(ADMIN_FILE_HEADER);
    apply_edits(text.strip_prefix('\u{feff}').unwrap_or(text), edits)
}

/// Makes `edits` in the administrator's file at `path`, read fresh (see [`admin_text`]),
/// written as [`save_edits`] writes, in one step. For tests and tools: qlite's own
/// administrator window writes through handles it has checked (`win::admin_window`).
pub fn save_admin_edits(path: &Path, edits: &[Edit]) -> std::io::Result<()> {
    if edits.is_empty() {
        return Ok(());
    }
    let current = match std::fs::read_to_string(path) {
        Ok(t) => Some(t),
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    replace_file(path, &admin_text(current.as_deref(), edits))
}

/// One value to write into the settings file, as the file holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Edit {
    /// Sets `section.key` to `value` (already in the file's form: strings quoted).
    Set { section: &'static str, key: &'static str, value: String },
    /// Takes `section.key` out of the file (only the administrator's file does this: a key it
    /// doesn't set is each user's choice again).
    Remove { section: &'static str, key: &'static str },
    /// Drops the Preview's remembered placement, so the next one opens beside Explorer.
    ForgetWindow,
}

/// What it takes to turn `before` into `after`: one [`Edit`] per value that differs, and
/// nothing for the rest. The settings window passes what it loaded and what its controls
/// show, so only what the user changed is written, and whatever the file has gained since
/// (a placement a Preview saved, a theme picked from the tray) stays.
pub fn edits(before: &Settings, after: &Settings) -> Vec<Edit> {
    let mut out = Vec::new();
    for f in FIELDS {
        for key in f.keys.each() {
            let now = (f.write)(after, key);
            if (f.write)(before, key) != now {
                out.push(Edit::Set { section: f.section, key, value: now });
            }
        }
    }
    if before.window != after.window {
        match after.window {
            Some(rect) => out.extend(window_edits(rect)),
            None => out.push(Edit::ForgetWindow),
        }
    }
    out
}

fn window_edits(rect: WindowRect) -> Vec<Edit> {
    [("x", rect.x), ("y", rect.y), ("width", rect.width), ("height", rect.height)]
        .into_iter()
        .map(|(key, v)| Edit::Set { section: "window", key, value: v.to_string() })
        .collect()
}

/// `text` with `edits` made. Each value already in the file changes where it stands, keeping
/// its comment; a missing one goes under its section's header (a missing section is added at
/// the end). Every other line, comments included, is kept as the user wrote it.
pub fn apply_edits(text: &str, edits: &[Edit]) -> String {
    let mut sections: Vec<(&str, Vec<(&str, String)>)> = Vec::new();
    let mut forget = false;
    let mut removed: Vec<(&str, &str)> = Vec::new();
    for e in edits {
        match e {
            Edit::Set { section, key, value } => match sections.iter_mut().find(|(s, _)| s == section) {
                Some((_, values)) => values.push((key, value.clone())),
                None => sections.push((section, vec![(key, value.clone())])),
            },
            Edit::Remove { section, key } => removed.push((*section, *key)),
            Edit::ForgetWindow => forget = true,
        }
    }
    let mut out = text.to_string();
    if !removed.is_empty() {
        out = without_keys(&out, &removed);
    }
    for (section, values) in &sections {
        out = with_values(&out, section, values);
    }
    if forget {
        out = without_window(&out);
    }
    out
}

/// Makes `edits` in the settings file, read fresh (a missing file starts from
/// [`DEFAULT_FILE`]). No edits, no write. The new text replaces the file in one step, so a
/// reader never sees half of it. Two writers (the Helper and the settings window) must not
/// run this at the same moment; on Windows they take the session's settings lock around it.
pub fn save_edits(path: &Path, edits: &[Edit]) -> std::io::Result<()> {
    if edits.is_empty() {
        return Ok(());
    }
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == ErrorKind::NotFound => DEFAULT_FILE.to_string(),
        Err(e) => return Err(e),
    };
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    replace_file(path, &apply_edits(text, edits))
}

/// The session-wide named mutex that the Helper and the settings window hold around
/// [`save_edits`].
pub const SETTINGS_LOCK: &str = "Local\\qlite-settings";

/// One thing qlite writes back to the settings file by itself (everything else is the
/// user's, through the settings window). Every one goes through [`save`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// Where the live Preview was when it closed.
    Window(WindowRect),
    /// The Fill/Fit choice for a key from [`VIEWS`].
    View(&'static str, ViewMode),
    /// The theme picked from the tray menu.
    Theme(Choice),
    /// The volume last set on an audio or video Preview's slider (0 to [`MAX_VOLUME`]).
    Volume(u8),
    /// Page thumbnails shown or hidden with T.
    Thumbnails(bool),
    /// The same two in a preview pane, which has its own.
    PaneView(Host, &'static str, ViewMode),
    PaneThumbnails(Host, bool),
}

impl Change {
    /// The edits that make this change.
    pub fn edits(&self) -> Vec<Edit> {
        match *self {
            Change::Window(rect) => window_edits(rect),
            Change::View(key, mode) => vec![Edit::Set { section: "view", key, value: quoted(mode.name()) }],
            Change::Theme(choice) => vec![Edit::Set { section: "view", key: "theme", value: quoted(choice.name()) }],
            Change::Volume(v) => vec![Edit::Set { section: "media", key: "volume", value: v.min(MAX_VOLUME).to_string() }],
            Change::Thumbnails(on) => vec![Edit::Set { section: "view", key: "thumbnails", value: on.to_string() }],
            Change::PaneView(host, key, mode) => vec![Edit::Set { section: host.section(), key, value: quoted(mode.name()) }],
            Change::PaneThumbnails(host, on) => vec![Edit::Set { section: host.section(), key: "thumbnails", value: on.to_string() }],
        }
    }

    /// `text` with this change made, every other line kept as the user wrote it.
    pub fn apply(&self, text: &str) -> String {
        apply_edits(text, &self.edits())
    }
}

/// Makes `change` in the settings file, keeping everything else in it (see [`save_edits`]).
pub fn save(path: &Path, change: &Change) -> std::io::Result<()> {
    save_edits(path, &change.edits())
}

/// Writes `text` to `settings.toml.new` beside `path` and renames it over `path`. If the
/// rename is refused (say an editor holds the file open without sharing delete), writes
/// `path` in place instead; the `.new` file stays and the next save overwrites it.
fn replace_file(path: &Path, text: &str) -> std::io::Result<()> {
    let mut temp = path.as_os_str().to_owned();
    temp.push(".new");
    let temp = PathBuf::from(temp);
    if std::fs::write(&temp, text).is_ok() && std::fs::rename(&temp, path).is_ok() {
        return Ok(());
    }
    std::fs::write(path, text)
}

/// `text` with its `[window]` placement replaced by `rect`. Every other line, comments
/// included, is kept as the user wrote it; a missing `[window]` section is added at the end.
pub fn with_window(text: &str, rect: WindowRect) -> String {
    Change::Window(rect).apply(text)
}

/// `text` with `[view]`'s `theme` set to `choice`, every other line kept as the user wrote it.
pub fn with_theme(text: &str, choice: Choice) -> String {
    Change::Theme(choice).apply(text)
}

/// `text` with `[view]`'s `key` set to `mode`, every other line kept as the user wrote it.
pub fn with_view(text: &str, key: &'static str, mode: ViewMode) -> String {
    Change::View(key, mode).apply(text)
}

/// `text` without the lines that set any of `keys` (each a `(section, key)`); every other
/// line, the sections' headers and comments included, stays as it was.
fn without_keys(text: &str, keys: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut current = String::new();
    for raw in text.lines() {
        let line = strip_comment(raw).trim();
        if let Some(name) = header(line) {
            current = name.to_string();
        } else if let Some((k, _)) = line.split_once('=') {
            if keys.iter().any(|(s, key)| *s == current && *key == k.trim()) {
                continue;
            }
        }
        out.push_str(raw);
        out.push('\n');
    }
    out
}

/// `text` without the `[window]` placement values; the section and its comments stay.
fn without_window(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut current = String::new();
    for raw in text.lines() {
        let line = strip_comment(raw).trim();
        if let Some(name) = header(line) {
            current = name.to_string();
        } else if current == "window" {
            let key = line.split_once('=').map(|(k, _)| k.trim());
            if matches!(key, Some("x" | "y" | "width" | "height")) {
                continue;
            }
        }
        out.push_str(raw);
        out.push('\n');
    }
    out
}

/// `text` with `section`'s `values` set. A value already in the section is changed where it
/// stands (keeping its trailing comment, dropping any repeat of it); the rest go after the
/// first `[section]` header and the comments directly under it, and a missing section is
/// added at the end. Every other line, comments included, is kept as the user wrote it.
fn with_values(text: &str, section: &str, values: &[(&str, String)]) -> String {
    let mut done = vec![false; values.len()];
    let mut out = String::with_capacity(text.len() + 64);
    let mut current = String::new();
    // Where the first `[section]` header's comments end, for values not already there.
    let mut insert_at = None;
    let mut in_header_comments = false;
    for raw in text.lines() {
        let line = strip_comment(raw).trim();
        if let Some(name) = header(line) {
            current = name.to_string();
            out.push_str(raw);
            out.push('\n');
            in_header_comments = current == section && insert_at.is_none();
            if in_header_comments {
                insert_at = Some(out.len());
            }
            continue;
        }
        if in_header_comments && raw.trim_start().starts_with('#') {
            out.push_str(raw);
            out.push('\n');
            insert_at = Some(out.len());
            continue;
        }
        in_header_comments = false;
        let found = (current == section)
            .then(|| line.split_once('=').and_then(|(k, _)| values.iter().position(|(name, _)| *name == k.trim())))
            .flatten();
        match found {
            Some(i) if done[i] => continue, // a repeat: the first one now holds the value
            Some(i) => {
                done[i] = true;
                let comment = &raw[strip_comment(raw).len()..];
                let (k, v) = &values[i];
                let spacer = if comment.is_empty() { "" } else { "   " };
                out.push_str(&format!("{k} = {v}{spacer}{}\n", comment.trim_start()));
            }
            None => {
                out.push_str(raw);
                out.push('\n');
            }
        }
    }
    let mut rest = String::new();
    for (i, (k, v)) in values.iter().enumerate() {
        if !done[i] {
            rest.push_str(&format!("{k} = {v}\n"));
        }
    }
    match insert_at {
        Some(at) => out.insert_str(at, &rest),
        None if !rest.is_empty() => {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&format!("[{section}]\n"));
            out.push_str(&rest);
        }
        None => {}
    }
    out
}

/// The section name, if `line` (comment already stripped) is a `[section]` header.
fn header(line: &str) -> Option<&str> {
    line.strip_prefix('[')?.strip_suffix(']').map(str::trim)
}

/// The line without a trailing `# comment` (a `#` inside a quoted string is kept).
fn strip_comment(line: &str) -> &str {
    let mut quoted = false;
    for (i, c) in line.char_indices() {
        match c {
            '"' => quoted = !quoted,
            '#' if !quoted => return &line[..i],
            _ => {}
        }
    }
    line
}

/// `true` or `false`, as the settings file writes a switch.
pub fn parse_bool(v: &str) -> Option<bool> {
    match v {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

/// A positive whole number; TOML allows `_` between digits (`5_000`).
fn parse_count(v: &str) -> Option<usize> {
    v.replace('_', "").parse::<usize>().ok().filter(|&n| n > 0)
}
