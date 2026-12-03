//! The settings file: plain TOML in the user's AppData folder, created with defaults and
//! comments on first run, read by the Helper at start and by each Viewer when it opens.
//!
//! The file is read line by line rather than as one TOML document, so one bad line (a typo,
//! a missing quote) only costs that value: it falls back to its default and is reported in
//! [`Loaded::problems`], and every other value still applies. The Viewer writes the Preview's
//! last placement back with [`with_window`], which edits only the `[window]` lines and keeps
//! everything else the user wrote.

use std::{
    collections::BTreeSet,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use crate::documents::{theme::Choice, OpenContext, ViewMode};
use crate::hotkey::Hotkey;

/// File types that can be switched off, by format name (see `documents::formats`), plus
/// `other` for everything that would get a File card.
pub const TYPES: &[&str] = &["pdf", "sheet", "csv", "text", "markdown", "image", "docx", "doc", "rtf", "odt", "pptx", "ppt", "mail", "zip", "ics", "vcf", "audio", "video", "folder", "other"];

/// Documents with a Fill/Fit toggle, by [view key](crate::documents::Document::view_key), and
/// how each opens until the user picks.
pub const VIEWS: &[(&str, ViewMode)] =
    &[("pdf", ViewMode::Fill), ("pptx", ViewMode::Fit), ("tiff", ViewMode::Fill), ("image", ViewMode::Fit)];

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
text = true     # txt, log, code and other plain text; JSON and XML are coloured
markdown = true # .md formatted; false shows it as plain text
image = true    # png, jpg, gif, bmp, tiff, webp, heic
docx = true
doc = true      # Word 97-2003
rtf = true
odt = true      # OpenDocument text (.odt, .ott); .ods opens as a sheet
pptx = true
ppt = true      # PowerPoint 97-2003: the text of each slide
mail = true     # Outlook msg and eml emails, with their attachments
zip = true      # the list of files inside; nothing is extracted
ics = true      # calendar events and meeting invitations
vcf = true      # contact cards
audio = true    # mp3, m4a, aac, wav, wma, flac, played by Windows
video = true    # mp4, m4v, mov, wmv, avi, mkv, webm, 3gp, played by Windows without the GPU
folder = true
other = true    # anything else, shown as a File card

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

[media]
# Audio and video start playing as soon as the Preview opens; false shows a video's first
# frame and waits for a click on it.
autoplay = true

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
# Everything (voidtools): Space, the arrow keys and clicks in its results.
everything = false
# File Pilot can't tell other programs which file is selected, so qlite presses its
# copy-path keys (Ctrl+Shift+C), reads the path from the clipboard, then puts your clipboard
# back. The path may show up in clipboard history (Win+V). Space only; arrows don't follow.
filepilot = false
# One Commander, the same way (its copy-path keys are also Ctrl+Shift+C).
onecommander = false
# Whether Space also reaches File Pilot or One Commander after qlite opens or closes a
# preview there. Off, so their own Space actions (File Pilot's side panel, One Commander's
# preview) don't open alongside qlite's; turn on to keep them.
space_to_app = false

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// Names from [`TYPES`] that are switched off.
    pub disabled: BTreeSet<String>,
    pub max_rows: usize,
    pub max_cols: usize,
    /// Last placement of the Preview; `None` before the first Preview has closed.
    pub window: Option<WindowRect>,
    /// Debug mode (see `crate::debug`).
    pub debug: bool,
    /// Fill/Fit choices that differ from [`VIEWS`]' defaults, by view key.
    pub views: Vec<(&'static str, ViewMode)>,
    /// Light, dark, or as Windows is.
    pub theme: Choice,
    /// Whether a Viewer locks itself down before it opens a file.
    pub sandbox: bool,
    /// Whether audio and video start playing as soon as they open.
    pub autoplay: bool,
    /// The key that opens and closes a Preview.
    pub preview_key: Hotkey,
    /// Preview from Everything's results (experimental, off unless asked).
    pub everything: bool,
    /// Preview from File Pilot through its copy-path keys and the clipboard (experimental,
    /// off unless asked).
    pub filepilot: bool,
    /// Preview from One Commander the same way (experimental, off unless asked).
    pub onecommander: bool,
    /// Let Space through to File Pilot and One Commander too, after qlite acts on it.
    pub space_to_app: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            disabled: BTreeSet::new(),
            max_rows: 5_000,
            max_cols: 60,
            window: None,
            debug: false,
            views: Vec::new(),
            theme: Choice::System,
            sandbox: true,
            autoplay: true,
            preview_key: Hotkey::default(),
            everything: false,
            filepilot: false,
            onecommander: false,
            space_to_app: false,
        }
    }
}

/// The settings, and what could not be read (each one fell back to its default).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Loaded {
    pub settings: Settings,
    /// One line per value that fell back, for the one-time notice. Empty when all is well.
    pub problems: Vec<String>,
}

impl Settings {
    /// Whether Space previews files of this type (a name from [`TYPES`]).
    pub fn type_enabled(&self, name: &str) -> bool {
        // Markdown switched off still previews, as plain text.
        if name == "markdown" && self.disabled.contains(name) {
            return !self.disabled.contains("text");
        }
        !self.disabled.contains(name)
    }

    /// How documents with view key `key` open (Fill for an unknown key).
    pub fn view_mode(&self, key: &str) -> ViewMode {
        let set = self.views.iter().find(|(k, _)| *k == key);
        let default = VIEWS.iter().find(|(k, _)| *k == key);
        set.or(default).map_or(ViewMode::Fill, |(_, m)| *m)
    }

    /// Records `mode` for `key`, as the file would after saving [`Change::View`].
    pub fn set_view_mode(&mut self, key: &str, mode: ViewMode) {
        let Some(&(key, _)) = VIEWS.iter().find(|(k, _)| *k == key) else { return };
        self.views.retain(|(k, _)| *k != key);
        // Only choices that differ from the default are kept, so the defaults compare equal.
        if VIEWS.iter().any(|&(k, m)| k == key && m != mode) {
            self.views.push((key, mode));
        }
    }

    /// The experimental file manager supports switched on, by name, for the notice.
    pub fn experimental_apps(&self) -> Vec<&'static str> {
        [(self.everything, "Everything"), (self.filepilot, "File Pilot"), (self.onecommander, "One Commander")].iter().filter(|(on, _)| *on).map(|(_, n)| *n).collect()
    }

    /// Debug mode: asked for, or on because an experimental file manager support is.
    pub fn debug_on(&self) -> bool {
        self.debug || !self.experimental_apps().is_empty()
    }

    /// What a Viewer passes to every document it opens.
    pub fn open_context(&self, pdfium: Option<PathBuf>) -> OpenContext {
        OpenContext {
            max_rows: self.max_rows,
            max_cols: self.max_cols,
            pdfium,
            markdown: !self.disabled.contains("markdown"),
            autoplay: self.autoplay,
            ..OpenContext::default()
        }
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
            match (section.as_str(), key) {
                ("types", name) if TYPES.contains(&name) => match parse_bool(value) {
                    Some(true) => {
                        s.disabled.remove(name);
                    }
                    Some(false) => {
                        s.disabled.insert(name.to_string());
                    }
                    None => bad(format!("types.{name} should be true or false, found {value:?}; using true")),
                },
                ("sheet", "max_rows") => match parse_count(value) {
                    Some(v) => s.max_rows = v,
                    None => bad(format!("sheet.max_rows should be a whole number above 0, found {value:?}; using 5000")),
                },
                ("sheet", "max_cols") => match parse_count(value) {
                    Some(v) => s.max_cols = v,
                    None => bad(format!("sheet.max_cols should be a whole number above 0, found {value:?}; using 60")),
                },
                ("debug", "enabled") => match parse_bool(value) {
                    Some(v) => s.debug = v,
                    None => bad(format!("debug.enabled should be true or false, found {value:?}; using false")),
                },
                ("security", "sandbox") => match parse_bool(value) {
                    Some(v) => s.sandbox = v,
                    None => bad(format!("security.sandbox should be true or false, found {value:?}; using true")),
                },
                ("media", "autoplay") => match parse_bool(value) {
                    Some(v) => s.autoplay = v,
                    None => bad(format!("media.autoplay should be true or false, found {value:?}; using true")),
                },
                ("apps", "everything") => match parse_bool(value) {
                    Some(v) => s.everything = v,
                    None => bad(format!("apps.everything should be true or false, found {value:?}; using false")),
                },
                ("apps", "filepilot") => match parse_bool(value) {
                    Some(v) => s.filepilot = v,
                    None => bad(format!("apps.filepilot should be true or false, found {value:?}; using false")),
                },
                ("apps", "onecommander") => match parse_bool(value) {
                    Some(v) => s.onecommander = v,
                    None => bad(format!("apps.onecommander should be true or false, found {value:?}; using false")),
                },
                ("apps", "space_to_app") => match parse_bool(value) {
                    Some(v) => s.space_to_app = v,
                    None => bad(format!("apps.space_to_app should be true or false, found {value:?}; using false")),
                },
                ("keys", "preview") => match Hotkey::parse(value.trim_matches('"')) {
                    Ok(k) => s.preview_key = k,
                    Err(why) => bad(format!("keys.preview: {why} (found {value:?}); using space")),
                },
                ("view", "theme") => match Choice::from_name(value.trim_matches('"')) {
                    Some(c) => s.theme = c,
                    None => bad(format!("view.theme should be \"system\", \"light\" or \"dark\", found {value:?}; using system")),
                },
                ("view", name) if VIEWS.iter().any(|(k, _)| *k == name) => {
                    match ViewMode::from_name(value.trim_matches('"')) {
                        Some(mode) => s.set_view_mode(name, mode),
                        None => {
                            let default = s.view_mode(name).name();
                            bad(format!("view.{name} should be \"fill\" or \"fit\", found {value:?}; using {default}"))
                        }
                    }
                }
                ("window", k @ ("x" | "y" | "width" | "height")) => match value.parse::<i32>() {
                    Ok(v) => match k {
                        "x" => wx = Some(v),
                        "y" => wy = Some(v),
                        "width" => ww = Some(v),
                        _ => wh = Some(v),
                    },
                    Err(_) => bad(format!("window.{k} should be a whole number, found {value:?}")),
                },
                (sec, key) => {
                    let full = if sec.is_empty() { key.to_string() } else { format!("{sec}.{key}") };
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
        Loaded { settings: s, problems }
    }
}

/// The settings file: `settings.toml` beside qlite.exe if there is one (portable use, say
/// from a USB stick), else `%APPDATA%\qlite\settings.toml` (roaming, so it follows the user
/// between Shared hosts).
///
/// Worked out once per process. The Helper passes its answer to the Viewers it starts in
/// [`SETTINGS_ENV`], so a Viewer doesn't look in the exe's folder again: on a Shared host
/// that folder is often a network share, and every Preview would pay the round trip.
pub fn default_path() -> Option<PathBuf> {
    static PATH: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    PATH.get_or_init(|| {
        if let Some(p) = std::env::var_os(SETTINGS_ENV).filter(|p| !p.is_empty()) {
            return Some(PathBuf::from(p));
        }
        let exe_dir = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf));
        choose_path(exe_dir.as_deref(), std::env::var_os("APPDATA").map(PathBuf::from).as_deref())
    })
    .clone()
}

/// The environment variable the Helper sets on the Viewers it starts: the settings file's
/// path, as [`default_path`] found it.
pub const SETTINGS_ENV: &str = "QLITE_SETTINGS";

/// [`default_path`], given qlite.exe's folder and `%APPDATA%`.
pub fn choose_path(exe_dir: Option<&Path>, appdata: Option<&Path>) -> Option<PathBuf> {
    let beside = exe_dir.map(|d| d.join(PORTABLE_FILE));
    beside.filter(|p| p.is_file()).or_else(|| appdata.map(|d| d.join("qlite").join("settings.toml")))
}

/// The settings file's name beside qlite.exe that makes qlite portable.
pub const PORTABLE_FILE: &str = "settings.toml";

/// `%LOCALAPPDATA%\qlite`: the user's own folder for the trace log, the error log and the
/// bench CSV. The exe's folder is shared (and often read-only) on a Shared host.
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
        },
    }
}

/// One thing qlite writes back to the settings file by itself (everything else is the
/// user's). Every write goes through [`save`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// Where the live Preview was when it closed.
    Window(WindowRect),
    /// The Fill/Fit choice for a key from [`VIEWS`].
    View(&'static str, ViewMode),
    /// The theme picked from the tray menu.
    Theme(Choice),
}

impl Change {
    /// `text` with this change made, every other line kept as the user wrote it.
    pub fn apply(&self, text: &str) -> String {
        match *self {
            Change::Window(rect) => with_window(text, rect),
            Change::View(key, mode) => with_view(text, key, mode),
            Change::Theme(choice) => with_theme(text, choice),
        }
    }
}

/// Makes `change` in the settings file, keeping everything else in it. A missing file starts
/// from [`DEFAULT_FILE`]. The new text replaces the file in one step, so a reader (or another
/// writer) never sees half of it.
pub fn save(path: &Path, change: &Change) -> std::io::Result<()> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == ErrorKind::NotFound => DEFAULT_FILE.to_string(),
        Err(e) => return Err(e),
    };
    replace_file(path, &change.apply(&text))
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
    let values = [("x", rect.x.to_string()), ("y", rect.y.to_string()), ("width", rect.width.to_string()), ("height", rect.height.to_string())];
    with_values(text, "window", &values)
}

/// `text` with `[view]`'s `theme` set to `choice`, every other line kept as the user wrote it.
pub fn with_theme(text: &str, choice: Choice) -> String {
    with_values(text, "view", &[("theme", format!("\"{}\"", choice.name()))])
}

/// `text` with `[view]`'s `key` set to `mode`, every other line kept as the user wrote it.
pub fn with_view(text: &str, key: &str, mode: ViewMode) -> String {
    with_values(text, "view", &[(key, format!("\"{}\"", mode.name()))])
}

/// `text` with every value in `new` that differs from what `text` says written in, the way
/// the settings window saves: each changed value is set where it stands (as [`with_values`]
/// does), unchanged lines and every comment are kept as the user wrote them, and a `new`
/// with no window placement drops the `[window]` lines (the next Preview opens beside
/// Explorer). Values `text` can't read count as their defaults, so a typo the window
/// didn't touch stays for the user to see.
pub fn rewrite(text: &str, new: &Settings) -> String {
    let old = Settings::parse(text).settings;
    let mut out = text.to_string();
    let types: Vec<(&str, String)> = TYPES
        .iter()
        .filter(|t| old.disabled.contains(**t) != new.disabled.contains(**t))
        .map(|t| (*t, (!new.disabled.contains(*t)).to_string()))
        .collect();
    if !types.is_empty() {
        out = with_values(&out, "types", &types);
    }
    let mut sheet = Vec::new();
    if old.max_rows != new.max_rows {
        sheet.push(("max_rows", new.max_rows.to_string()));
    }
    if old.max_cols != new.max_cols {
        sheet.push(("max_cols", new.max_cols.to_string()));
    }
    if !sheet.is_empty() {
        out = with_values(&out, "sheet", &sheet);
    }
    let mut view = Vec::new();
    if old.theme != new.theme {
        view.push(("theme", format!("\"{}\"", new.theme.name())));
    }
    for (key, _) in VIEWS {
        if old.view_mode(key) != new.view_mode(key) {
            view.push((*key, format!("\"{}\"", new.view_mode(key).name())));
        }
    }
    if !view.is_empty() {
        out = with_values(&out, "view", &view);
    }
    if old.preview_key != new.preview_key {
        out = with_values(&out, "keys", &[("preview", format!("\"{}\"", new.preview_key.name()))]);
    }
    let apps: Vec<(&str, String)> = [
        ("everything", old.everything, new.everything),
        ("filepilot", old.filepilot, new.filepilot),
        ("onecommander", old.onecommander, new.onecommander),
        ("space_to_app", old.space_to_app, new.space_to_app),
    ]
    .iter()
    .filter(|(_, was, now)| was != now)
    .map(|(k, _, now)| (*k, now.to_string()))
    .collect();
    if !apps.is_empty() {
        out = with_values(&out, "apps", &apps);
    }
    if old.autoplay != new.autoplay {
        out = with_values(&out, "media", &[("autoplay", new.autoplay.to_string())]);
    }
    if old.debug != new.debug {
        out = with_values(&out, "debug", &[("enabled", new.debug.to_string())]);
    }
    if old.sandbox != new.sandbox {
        out = with_values(&out, "security", &[("sandbox", new.sandbox.to_string())]);
    }
    match new.window {
        Some(rect) if old.window != new.window => out = with_window(&out, rect),
        None if old.window.is_some() => out = without_window(&out),
        _ => {}
    }
    out
}

/// Writes [`rewrite`]'s result over the settings file (read fresh, so a placement a Preview
/// saved a moment ago is kept unless `new` drops it), replacing it in one step as [`save`]
/// does. Only the settings window calls this, as the user: unlike a [`Change`], what it
/// writes (the sandbox switch, say) is never taken from a Viewer, so it doesn't go through
/// the Helper. It tells the Helper to read the file again afterwards.
pub fn save_all(path: &Path, new: &Settings) -> std::io::Result<()> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == ErrorKind::NotFound => DEFAULT_FILE.to_string(),
        Err(e) => return Err(e),
    };
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    replace_file(path, &rewrite(text, new))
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

fn parse_bool(v: &str) -> Option<bool> {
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
