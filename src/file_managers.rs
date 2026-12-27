//! The file managers Space previews from, and everything that differs between them.
//!
//! The Win32 side names the window in front as one [`FileManager`] ([`by_class`], or
//! [`by_exe`] for apps whose windows have no class worth going by), asks where its focus is
//! ([`focus_on`]) and reads the selection the way its [`Spec`] says. Adding a file manager
//! is one new [`FileManager`], one row in [`spec`], and the Win32 code for a new [`Read`]
//! if it needs one. The settings file and the settings window go by the same table.

use std::path::PathBuf;

use crate::helper::Selection;
use crate::phrase;

/// A kind of window Space previews from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FileManager {
    /// An Explorer window (or a Win11 tab in one).
    Explorer,
    /// The desktop's icons.
    Desktop,
    /// A standard Open or Save dialog (`#32770`, old and new style). Other `#32770` dialogs
    /// have no items view, so [`focus_on`] leaves them alone.
    FileDialog,
    /// Everything (voidtools)'s search window.
    Everything,
    /// File Pilot.
    FilePilot,
    /// One Commander.
    OneCommander,
    /// Directory Opus.
    DirectoryOpus,
    /// Apps that hand the file to QuickLook over its pipe themselves (RustyFiles, Arke): no
    /// window to watch, the Helper answers on QuickLook's pipe ([`crate::quicklook_pipe`]).
    QuickLookApps,
}

/// Every kind, in the order the settings window lists the opt-in ones.
pub const ALL: &[FileManager] = &[
    FileManager::Explorer,
    FileManager::Desktop,
    FileManager::FileDialog,
    FileManager::Everything,
    FileManager::FilePilot,
    FileManager::OneCommander,
    FileManager::DirectoryOpus,
    FileManager::QuickLookApps,
];

/// How the Helper finds out which file is selected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Read {
    /// Ask the shell (`IShellWindows`) for the focused view's selection.
    Shell,
    /// Read the dialog's address bar and selected name through UI Automation
    /// (see [`crate::file_dialog`]).
    FileDialog,
    /// The text of a hidden window that holds the focused item's path ([`window_text_path`]).
    /// Everything 1.4 has no such window: there the Helper sends Everything's own "copy full
    /// name" command and reads the clipboard, as for [`Read::CopyPathKeys`].
    WindowText,
    /// Press the app's copy-path keys (Ctrl+Shift+C) and read the clipboard, then put the
    /// user's clipboard back ([`parse_copied`]). Borrows the clipboard, so Space only.
    CopyPathKeys,
    /// Ask Directory Opus with a message; it answers with XML ([`parse_opus`]).
    OpusMessage,
    /// Nothing to read: the app sends the file to QuickLook's pipe itself, on its own Space
    /// and as its selection moves. The keyboard hook never acts for it.
    QuickLookPipe,
}

/// How [`focus_on`] tells the items view from the rest of the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FocusRule {
    /// The focused window's class is a shell items view.
    ItemsViewClass,
    /// The app keeps a hidden child window while its result list has the focus.
    ResultsWindow,
    /// The app draws its own controls: a text caret is the one sign the user is typing.
    NoCaret,
}

/// Everything that differs between file managers.
#[derive(Clone, Copy, Debug)]
pub struct Spec {
    /// The key under `[apps]` that switches support on; `None` for kinds that are always on.
    pub setting: Option<&'static str>,
    /// The name people know it by (the experimental notice).
    pub name: &'static str,
    /// Its checkbox in the settings window.
    pub label: &'static str,
    /// One line for the settings window on how it works there.
    pub note: &'static str,
    /// Window classes, matched exactly or, ending in `*`, as a prefix.
    classes: &'static [&'static str],
    /// Exe names (any case), for apps whose windows are known by their process.
    exes: &'static [&'static str],
    focus: FocusRule,
    pub read: Read,
    /// Whether arrows and clicks move the Preview along with the selection.
    pub follows_selection: bool,
    /// Whether plain Space is kept from the app after qlite acts on it (unless
    /// `[apps] space_to_app`): the app's own Space action would open alongside qlite's.
    pub keeps_space: bool,
    /// Whether a new Preview opens beside this window.
    pub beside: bool,
}

const SHELL_VIEW: Spec = Spec {
    setting: None,
    name: "",
    label: "",
    note: "",
    classes: &[],
    exes: &[],
    focus: FocusRule::ItemsViewClass,
    read: Read::Shell,
    follows_selection: true,
    keeps_space: false,
    beside: false,
};

const COPY_PATH_APP: Spec = Spec {
    setting: None,
    name: "",
    label: "",
    note: "",
    classes: &[],
    exes: &[],
    focus: FocusRule::NoCaret,
    read: Read::CopyPathKeys,
    // Each read borrows the clipboard: only Space reads it.
    follows_selection: false,
    keeps_space: true,
    beside: false,
};

/// The row for `m`.
pub const fn spec(m: FileManager) -> Spec {
    match m {
        FileManager::Explorer => {
            Spec { name: "File Explorer", label: "File Explorer", classes: &["CabinetWClass", "ExploreWClass"], beside: true, ..SHELL_VIEW }
        }
        FileManager::Desktop => Spec { name: "Desktop", label: "Desktop", classes: &["Progman", "WorkerW"], ..SHELL_VIEW },
        FileManager::FileDialog => {
            Spec { name: "Open and Save dialogs", label: "Open and Save dialogs", classes: &["#32770"], read: Read::FileDialog, beside: true, ..SHELL_VIEW }
        }
        FileManager::Everything => Spec {
            setting: Some("everything"),
            name: "Everything",
            label: phrase!("Everything (voidtools)"),
            note: phrase!("Space, the arrows and clicks in its results (1.5). In 1.4, Space only, read through the clipboard."),
            // The class carries Everything's instance name: `EVERYTHING_(1.5a)`.
            classes: &["EVERYTHING*"],
            focus: FocusRule::ResultsWindow,
            read: Read::WindowText,
            ..SHELL_VIEW
        },
        FileManager::FilePilot => Spec {
            setting: Some("filepilot"),
            name: "File Pilot",
            label: "File Pilot",
            note: phrase!("qlite presses Ctrl+Shift+C to read the path, then puts your clipboard back."),
            exes: &["FPilot.exe", "FilePilot.exe"],
            ..COPY_PATH_APP
        },
        FileManager::OneCommander => Spec {
            setting: Some("onecommander"),
            name: "One Commander",
            label: "One Commander",
            note: phrase!("The same way as File Pilot. Space only; the arrows don't follow."),
            exes: &["OneCommander.exe"],
            ..COPY_PATH_APP
        },
        FileManager::DirectoryOpus => Spec {
            setting: Some("directoryopus"),
            name: "Directory Opus",
            label: "Directory Opus",
            note: phrase!("Space, the arrows and clicks in its file list. qlite asks Opus which file is selected."),
            classes: &["dopus.lister"],
            focus: FocusRule::NoCaret,
            read: Read::OpusMessage,
            // Opus's own Space changes the selection qlite is about to ask for.
            keeps_space: true,
            ..SHELL_VIEW
        },
        FileManager::QuickLookApps => Spec {
            setting: Some("quicklook_apps"),
            name: "RustyFiles and Arke",
            label: phrase!("RustyFiles, Arke (apps that send files to QuickLook)"),
            note: phrase!("qlite answers in QuickLook's place: turn on the app's QuickLook option, and quit QuickLook."),
            read: Read::QuickLookPipe,
            ..SHELL_VIEW
        },
    }
}

impl FileManager {
    /// The opt-in app whose `[apps]` key this is.
    pub fn from_setting(key: &str) -> Option<FileManager> {
        ALL.iter().copied().find(|m| spec(*m).setting == Some(key))
    }

    fn bit(self) -> u16 {
        1 << self as u16
    }
}

/// Which opt-in file managers are switched on (`[apps]`). Kinds with no setting are always on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Switches(u16);

impl Switches {
    pub fn on(self, m: FileManager) -> bool {
        spec(m).setting.is_none() || self.0 & m.bit() != 0
    }

    pub fn set(&mut self, m: FileManager, on: bool) {
        if spec(m).setting.is_none() {
            return;
        }
        if on {
            self.0 |= m.bit();
        } else {
            self.0 &= !m.bit();
        }
    }

    /// The opt-in apps switched on, in [`ALL`]'s order.
    pub fn opt_in_on(self) -> Vec<FileManager> {
        ALL.iter().copied().filter(|m| spec(*m).setting.is_some() && self.on(*m)).collect()
    }

    /// Whether any app read through its copy-path keys is on (the only ones found by exe).
    pub fn any_copy_path(self) -> bool {
        ALL.iter().any(|m| spec(*m).read == Read::CopyPathKeys && self.on(*m))
    }

    /// The switches in one word, for an atomic the keyboard hook reads.
    pub fn bits(self) -> u16 {
        self.0
    }

    pub fn from_bits(bits: u16) -> Switches {
        Switches(bits)
    }
}

fn class_matches(pattern: &str, class: &str) -> bool {
    match pattern.strip_suffix('*') {
        Some(prefix) => class.starts_with(prefix),
        None => class == pattern,
    }
}

/// The file manager a top-level window of this class belongs to, if it's one that is on.
pub fn by_class(class: &str, on: Switches) -> Option<FileManager> {
    ALL.iter().copied().find(|m| on.on(*m) && spec(*m).classes.iter().any(|p| class_matches(p, class)))
}

/// The file manager this exe (a file name, not a path) is, if it's one that is on.
pub fn by_exe(exe: &str, on: Switches) -> Option<FileManager> {
    ALL.iter().copied().find(|m| on.on(*m) && spec(*m).exes.iter().any(|e| e.eq_ignore_ascii_case(exe)))
}

/// Where the keyboard focus is inside a file manager's window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusOn {
    /// The list of files: Space, the arrows and clicks act here.
    Items,
    /// The list of files of an app whose selection is only read by borrowing the clipboard
    /// (Everything 1.4): Space acts here, the arrows and clicks don't.
    ItemsSpaceOnly,
    /// Explorer's XAML list (Home, Gallery): like [`FocusOn::Items`], but plain Space is
    /// kept from Explorer, since Home drops the selection on Space before qlite can read it.
    XamlItems,
    /// A box the user types in (rename, address bar, search): Space is a space, and Esc
    /// cancels the edit.
    TextBox,
    /// Anywhere else (a folder tree, a button): only Esc acts.
    Other,
}

/// Focused windows that are an items view. This is an allow-list on purpose: the rename box
/// ("Edit"), the Win10 address bar ("Edit"), the Win11 address and search boxes (XAML
/// islands) and the navigation pane all fall outside it, so typing there is never touched.
const ITEMS_VIEW_CLASSES: &[&str] = &["DirectUIHWND", "SysListView32", "SHELLDLL_DefView"];

/// Not a real window class: what the Win32 side passes as the focused class when the focus
/// is in a XAML island's input window below a shell view (Explorer's Home and Gallery). The
/// address and search boxes are XAML islands too, but outside the shell view.
pub const XAML_ITEMS_VIEW: &str = "qlite:XamlItemsView";

/// The rename box (and the Win10 address bar, and Everything's search box).
const TEXT_BOX_CLASS: &str = "Edit";

/// Everything 1.4's result list. 1.4 has no hidden result-list window (1.5 added it), so the
/// focused window's class is the only sign the focus is in its results.
const EVERYTHING_14_RESULTS_CLASS: &str = "SysListView32";

/// Where the focus is in `m`'s window. `focus_class` is the focused window's class; `cue`
/// is asked only for apps that need a second look: whether Everything's hidden result-list
/// window is there (1.5; 1.4 goes by the focused class), or whether an app that
/// draws its own controls shows a text caret.
pub fn focus_on(m: FileManager, focus_class: &str, cue: impl FnOnce() -> bool) -> FocusOn {
    match spec(m).focus {
        FocusRule::ItemsViewClass if ITEMS_VIEW_CLASSES.contains(&focus_class) => FocusOn::Items,
        FocusRule::ItemsViewClass if focus_class == XAML_ITEMS_VIEW => FocusOn::XamlItems,
        FocusRule::ItemsViewClass | FocusRule::ResultsWindow if focus_class == TEXT_BOX_CLASS => FocusOn::TextBox,
        FocusRule::ItemsViewClass => FocusOn::Other,
        FocusRule::ResultsWindow => {
            if cue() {
                FocusOn::Items
            } else if focus_class == EVERYTHING_14_RESULTS_CLASS {
                FocusOn::ItemsSpaceOnly
            } else {
                FocusOn::Other
            }
        }
        FocusRule::NoCaret => {
            if cue() {
                FocusOn::TextBox
            } else {
                FocusOn::Items
            }
        }
    }
}

/// What an app put on the clipboard for its copy-path keys: one path, maybe in quotes; one
/// per line for several files.
pub fn parse_copied(text: &str) -> Selection {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    match lines.as_slice() {
        [] => Selection::Nothing,
        [one] => one_path(one.trim_matches('"').trim()),
        _ => Selection::Many,
    }
}

/// The path in a hidden window's text (Everything's focused result).
pub fn window_text_path(text: &str) -> Selection {
    one_path(text.trim_matches(|c: char| c.is_whitespace() || c == '\0'))
}

/// Directory Opus's answer to `listsel`: XML with an `<items>` holding one `<item path="...">`
/// for each selected file or folder.
pub fn parse_opus(xml: &str) -> Selection {
    use quick_xml::{events::Event, Reader, XmlVersion};
    let mut reader = Reader::from_str(xml);
    let mut answered = false;
    let mut selected = Selection::Nothing;
    loop {
        let e = match reader.read_event() {
            Ok(Event::Start(e) | Event::Empty(e)) => e,
            Ok(Event::Eof) => return if answered { selected } else { Selection::Unknown },
            Ok(_) => continue,
            Err(_) => return Selection::Unknown,
        };
        match e.name().as_ref() {
            "items" => answered = true,
            "item" => {
                if selected != Selection::Nothing {
                    return Selection::Many;
                }
                let path = e.attributes().flatten().find(|a| a.key.as_ref() == "path");
                let Some(path) = path.and_then(|a| Some(a.normalized_value(XmlVersion::Implicit1_0).ok()?.into_owned())) else { continue };
                // A folder may end in a backslash; a drive keeps its own.
                let path = if path.len() > 3 { path.trim_end_matches('\\') } else { &path };
                selected = one_path(path);
            }
            _ => {}
        }
    }
}

/// A full Windows path (drive or UNC). Checked by hand so the rule is the same on every
/// platform `cargo test` runs on.
fn one_path(text: &str) -> Selection {
    let b = text.as_bytes();
    let drive = b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/');
    if drive || text.starts_with("\\\\") {
        Selection::One(PathBuf::from(text))
    } else {
        Selection::Nothing
    }
}

/// The last process the hook looked up by exe, the switches it was looked up under, and the
/// answer, in one word so the hook reads and writes it with a single atomic. A lookup made
/// under other switches doesn't count, so switching an app on while it is in front takes
/// effect at the next key press. Bits 0-31 are the process id, 32-47 the switches, 48-55
/// the file manager found, 62 and 63 whether one was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExeCache(u64);

const FOUND: u64 = 1 << 63;
const NONE_FOUND: u64 = 1 << 62;

impl ExeCache {
    /// Remembers nothing.
    pub const EMPTY: ExeCache = ExeCache(0);

    pub fn remember(pid: u32, on: Switches, found: Option<FileManager>) -> ExeCache {
        let answer = match found {
            Some(m) => FOUND | (m as u64) << 48,
            None => NONE_FOUND,
        };
        ExeCache(answer | (on.bits() as u64) << 32 | pid as u64)
    }

    /// The remembered answer for this process under these switches; `None` to look again.
    pub fn recall(self, pid: u32, on: Switches) -> Option<Option<FileManager>> {
        let v = self.0;
        if v & (FOUND | NONE_FOUND) == 0 || v as u32 != pid || (v >> 32) as u16 != on.bits() {
            return None;
        }
        if v & NONE_FOUND != 0 {
            return Some(None);
        }
        let index = (v >> 48) as u8;
        Some(ALL.iter().copied().find(|m| *m as u8 == index))
    }

    pub fn bits(self) -> u64 {
        self.0
    }

    pub fn from_bits(bits: u64) -> ExeCache {
        ExeCache(bits)
    }
}
