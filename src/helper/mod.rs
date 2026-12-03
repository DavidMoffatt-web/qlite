//! The Helper's decisions, as plain logic: [`Event`]s in, [`Action`]s out.
//!
//! [`runtime::Runtime`] runs it: it waits for events, runs the settle timer, watches the
//! Viewer and owns the hand-over, all through ports. The Win32 side (`src/win/helper.rs`)
//! only implements those ports (the keyboard hook, the shell's answer about the selection,
//! the Viewer process, the tray). Every choice about what Space, Esc or an arrow key
//! does, how long to wait for the selection to settle and how to recover from a dead
//! Viewer lives here.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use crate::documents::theme::Choice;
use crate::settings::{Change, Loaded, Settings};

pub mod runtime;

/// One Helper per user session. Named objects under `Local\` live in the
/// session's own namespace, so each user on a Shared host gets their own Helper. The
/// Viewer's names are in [`crate::handover`].
pub const HELPER_MUTEX: &str = "Local\\qlite-helper";

/// A key the keyboard hook passed on (see [`hook_wants`] for the hook's check).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// The preview key: Space, or the key the settings file names (see [`crate::hotkey`]).
    /// The Win32 side reports it with no modifiers once it matched the setting exactly.
    Space,
    Escape,
    /// Any of the four arrow keys: Explorer moves the selection, the Preview follows.
    Arrow,
    /// A left click let go in an items view while a Preview is open: the selection may have
    /// moved, and the Preview follows it as it does an arrow. A click that leaves nothing
    /// selected (empty space, or an item that isn't a file) closes it. Only reported while
    /// [`Helper::follows_selection`] says so.
    Click,
}

/// How long the selection must rest after an arrow key before the Preview follows it, so
/// holding an arrow down only renders the file where it stops.
pub const SETTLE: Duration = Duration::from_millis(100);

/// Modifier keys held when the key went down.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub win: bool,
}

impl Modifiers {
    pub fn any(self) -> bool {
        self.ctrl || self.shift || self.alt || self.win
    }
}

/// Where the keyboard focus is, as window class names: the foreground top-level window and
/// the window inside it that has the focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Focus<'a> {
    pub foreground_class: &'a str,
    pub focus_class: &'a str,
}

/// Top-level windows whose items view previews on Space: Explorer (windows and Win11 tabs),
/// the desktop, and the standard Open/Save dialogs (`#32770`, old and new style). Other
/// `#32770` dialogs have no items view, so the focus check below leaves them alone.
const BROWSER_CLASSES: &[&str] = &["CabinetWClass", "ExploreWClass", "Progman", "WorkerW", "#32770", EVERYTHING_CLASS, COPY_PATH_CLASS];

/// A file manager read through its copy-path keys (File Pilot, One Commander), as the Win32
/// side names its window: only when that app's `[apps]` switch is on. Their controls aren't
/// standard windows, so the focus is reported as [`COPY_PATH_ITEMS`], or as `Edit` while a
/// text caret is showing (typing a name, a path or a search).
pub const COPY_PATH_CLASS: &str = "COPY_PATH_APP";

/// Such an app's file list, with no text caret.
pub const COPY_PATH_ITEMS: &str = "COPY_PATH_ITEMS";

/// Everything (voidtools)'s search window, as [`foreground_class`] names it.
pub const EVERYTHING_CLASS: &str = "EVERYTHING";

/// A hidden child window Everything keeps while its result list has the keyboard focus. Its
/// text is the focused result's full path. The Win32 side reports it as the focus class,
/// so Everything's search box is left alone like Explorer's.
pub const EVERYTHING_RESULTS: &str = "EVERYTHING_RESULT_LIST_FOCUS";

/// The class name the checks below go by. Everything's window class carries its instance
/// name after "EVERYTHING" (`EVERYTHING_(1.5a)`), so any such class is Everything. The Win32
/// side names it so only while `[apps] everything` is on.
pub fn foreground_class(raw: &str) -> &str {
    if raw.starts_with(EVERYTHING_CLASS) {
        EVERYTHING_CLASS
    } else {
        raw
    }
}

/// Focused windows that are an items view. This is an allow-list on purpose: the rename box
/// ("Edit"), the Win10 address bar ("Edit"), the Win11 address and search boxes (XAML
/// islands) and the navigation pane all fall outside it, so typing there is never touched.
const ITEMS_VIEW_CLASSES: &[&str] = &["DirectUIHWND", "SysListView32", "SHELLDLL_DefView", EVERYTHING_RESULTS];

/// The rename box (and the Win10 address bar), where Esc cancels the edit.
const RENAME_CLASS: &str = "Edit";

/// The keyboard hook's whole check, cheap enough to run on every key press: does this key
/// press go to the Helper? Space and the arrows only from an items view; Esc from anywhere
/// in Explorer, the desktop or a file dialog except the rename box, so it always closes an
/// open Preview (with none open the Helper ignores it). It never blocks or swallows the key;
/// the shell is asked later, off the hook thread, which of the items is selected.
pub fn hook_wants(key: Key, mods: Modifiers, focus: Focus) -> bool {
    hook_check(key, mods, focus) == HookCheck::Wanted
}

/// The outcome of [`hook_wants`] with the reason, for the debug log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HookCheck {
    Wanted,
    /// Ctrl, Shift, Alt or Win was held.
    Modifier,
    /// The foreground window is not Explorer, the desktop, a dialog or Everything.
    NotABrowser,
    /// Esc in the rename box or the Win10 address bar.
    RenameBox,
    /// Space or an arrow with the focus outside the items view.
    NotItemsView,
}

impl HookCheck {
    pub fn name(self) -> &'static str {
        match self {
            HookCheck::Wanted => "wanted",
            HookCheck::Modifier => "modifier held",
            HookCheck::NotABrowser => "not Explorer, desktop, dialog or Everything",
            HookCheck::RenameBox => "rename box",
            HookCheck::NotItemsView => "focus not in the items view",
        }
    }
}

/// [`hook_wants`], saying why a key is left alone.
pub fn hook_check(key: Key, mods: Modifiers, focus: Focus) -> HookCheck {
    if mods.any() {
        return HookCheck::Modifier;
    }
    if !BROWSER_CLASSES.contains(&focus.foreground_class) {
        return HookCheck::NotABrowser;
    }
    match key {
        Key::Escape if focus.focus_class == RENAME_CLASS => HookCheck::RenameBox,
        // Reading these apps' selection goes through the clipboard, so only Space does it;
        // the Preview doesn't follow arrows or clicks there.
        Key::Space if focus.foreground_class == COPY_PATH_CLASS && focus.focus_class == COPY_PATH_ITEMS => HookCheck::Wanted,
        Key::Space | Key::Arrow | Key::Click if focus.foreground_class == COPY_PATH_CLASS => HookCheck::NotItemsView,
        Key::Escape => HookCheck::Wanted,
        Key::Space | Key::Arrow | Key::Click if ITEMS_VIEW_CLASSES.contains(&focus.focus_class) => HookCheck::Wanted,
        Key::Space | Key::Arrow | Key::Click => HookCheck::NotItemsView,
    }
}

/// Whether a key the hook passed on is also kept from the app. Only the preview key ever is:
/// when it isn't plain Space (the user picked it for qlite, and Ctrl+Space would change
/// Explorer's selection), and in apps read through their copy-path keys, whose own use of
/// Space (File Pilot's side panel, One Commander's preview) would open alongside qlite's.
/// Plain Space in Explorer goes on as it always has, and so does plain Space in those apps
/// when the user asked for it (`space_to_app`).
pub fn keep_from_app(key: Key, plain_space: bool, space_to_app: bool, focus: Focus) -> bool {
    key == Key::Space && (!plain_space || (focus.foreground_class == COPY_PATH_CLASS && !space_to_app))
}

/// What the shell says is selected in the focused items view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Selection {
    /// The view answered: nothing is selected, or the one item has no file system path.
    Nothing,
    /// The selection couldn't be read (the focus isn't in an items view, or the shell didn't
    /// answer). Space treats it as [`Selection::Nothing`]; a click never closes on it.
    Unknown,
    One(PathBuf),
    /// Several items selected: Space keeps Explorer's normal behaviour.
    Many,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Key(Key),
    /// The shell's answer to [`Action::ReadSelection`].
    Selected(Selection),
    /// The Viewer is no longer running: it closed itself, or was ended from outside
    /// ([`crate::handover::ViewerExit::Closed`] or `Killed`). Reported the moment its
    /// process ends.
    ViewerGone,
    /// The Viewer crashed ([`crate::handover::ViewerExit::Crashed`]): the file it was showing
    /// is to blame. Reported the moment its process ends.
    ViewerCrashed,
    /// [`SETTLE`] passed after the last [`Action::Wait`] with no newer key.
    Settled,
    /// The settings file was read (at start, and again whenever the Win32 side re-reads it).
    SettingsLoaded(Loaded),
    /// The user picked an item from the tray menu.
    Tray(TrayCommand),
    /// QuickLook was found running when the Helper started.
    QuickLookRunning,
    /// The live Preview was pinned: it keeps its file and no longer follows the selection.
    /// The next Space opens a fresh Preview.
    PreviewPinned,
    /// A pinned window became the live Preview again, still showing this file.
    PreviewUnpinned(PathBuf),
    /// A pin was refused: [`crate::handover::MAX_PINNED`] windows are pinned already.
    PinRefused,
    /// The answer to [`Action::RaisePinned`].
    PinnedChecked(PinCheck),
    /// A Viewer asked for this change in the settings file
    /// ([`crate::handover::SAVE_SETTING`]).
    SaveSetting(Change),
}

/// What [`Action::RaisePinned`] found among the pinned windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PinCheck {
    /// A pinned window shows the file and was brought to the front.
    pub raised: bool,
    /// Any pinned window is open at all.
    pub any_open: bool,
}

/// Where people report problems with qlite.
pub const ISSUES_URL: &str = "https://github.com/davidmoffatt-web/qlite/issues";

/// The notice when an experimental file manager support is on (see `[apps]` in the settings).
pub fn experimental_notice(apps: &[&str]) -> String {
    format!(
        "{} support is experimental and hasn't been tested with the real app yet. Debug mode is on, \
         logging to %LOCALAPPDATA%\\qlite\\qlite-debug.log. If something goes wrong, please open an \
         issue at {ISSUES_URL}.",
        match apps {
            [one] => one.to_string(),
            [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
            [] => String::new(),
        }
    )
}

/// The notice for a refused pin.
pub const PIN_LIMIT_NOTICE: &str = "3 previews are already pinned. Close or unpin one to pin another.";

/// The tray menu's items.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrayCommand {
    /// Pause or resume: while paused, Space opens no Preview.
    Pause,
    /// Switch the per-user startup entry (standing in for an installer) on or off.
    /// `on_now`: whether the entry exists now; `exe`: this qlite.exe.
    StartWithWindows { on_now: bool, exe: PathBuf },
    /// Open the settings window (`qlite.exe --settings`).
    OpenSettings,
    /// Draw previews light, dark, or as Windows is.
    Theme(Choice),
    /// Close any open Preview and stop the Helper.
    Exit,
}

/// The name of the per-user startup entry (a value under the user's `Run` key).
pub const STARTUP_ENTRY_NAME: &str = "qlite";

/// The command the startup entry runs: this exe, quoted, as the Helper.
pub fn startup_command(exe: &Path) -> String {
    format!("\"{}\" --helper", exe.display())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Ask the shell for the selection in the focused view, then report [`Event::Selected`].
    /// Done off the hook thread: the hook must never wait on the shell.
    ReadSelection,
    /// Show this file in the Preview: start a Viewer, or hand the path to the open one.
    Show(PathBuf),
    /// Close the Preview; the Viewer exits.
    Close,
    /// Report [`Event::Settled`] once this long passes without another key; a later `Wait`
    /// (or any key) restarts it.
    Wait(Duration),
    /// Start a fresh Viewer showing a File card saying this file couldn't be previewed (the
    /// last Viewer crashed on it), without opening the file again.
    ShowFailed(PathBuf),
    /// Tell the user something once (a tray notice). The Helper never repeats a notice.
    Notice(String),
    /// Paused (true) or resumed (false): show it on the tray icon and menu.
    Paused(bool),
    /// Write the startup entry with this command, or remove it (`None`).
    SetStartup(Option<String>),
    /// Open the settings window (`qlite.exe --settings`).
    OpenSettings,
    /// Save this theme choice to the settings file, show it in the tray menu, and tell every
    /// open Preview (pinned ones too) to redraw in it.
    SetTheme(Choice),
    /// Make this change in the settings file, after any asked for before it.
    SaveSetting(Change),
    /// Remove the tray icon and stop the Helper.
    Exit,
    /// If a pinned window shows this file, bring it to the front; report
    /// [`Event::PinnedChecked`] either way.
    RaisePinned(PathBuf),
    /// The watched Viewer is pinned now: stop watching it, its exit is no longer the
    /// Preview's.
    Forget,
    /// Watch the live Preview's Viewer (a window that was just unpinned).
    Adopt,
}

#[derive(Debug, Default)]
pub struct Helper {
    /// The file the Preview is showing, while one is open.
    shown: Option<PathBuf>,
    /// The key whose [`Action::ReadSelection`] is outstanding. A selection that arrives
    /// without one is stale and ignored.
    asked_by: Option<Key>,
    /// The key whose [`Action::Wait`] is outstanding (an arrow or a click), if any.
    settling: Option<Key>,
    /// The file a Viewer crashed on twice in a row, so no File card was put up for it: the
    /// next Space or selection change says so instead. Cleared then.
    failed: Option<PathBuf>,
    /// The file the last crash was blamed on. A second crash on it (or on its File card) puts
    /// up no new card, so a Viewer that keeps dying never respawns in a loop.
    last_crash: Option<PathBuf>,
    /// File types Space previews, from the settings file.
    settings: Settings,
    /// Notices already given, so each is given once per Helper run.
    noticed: Vec<String>,
    /// Paused from the tray: Space opens no Preview.
    paused: bool,
    /// A Preview was pinned this run and no check has found them all closed since. Only
    /// then does Space look for a pinned window showing the file.
    pins_open: bool,
    /// The file Space selected while [`Action::RaisePinned`] is outstanding.
    pending_space: Option<PathBuf>,
}

impl Helper {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn handle(&mut self, event: Event) -> Vec<Action> {
        match event {
            Event::Key(Key::Space) if self.paused => vec![],
            Event::Key(Key::Space) => {
                self.settling = None;
                self.asked_by = Some(Key::Space);
                vec![Action::ReadSelection]
            }
            Event::Key(Key::Escape) => {
                self.settling = None;
                self.failed = None;
                self.close()
            }
            Event::Key(key @ (Key::Arrow | Key::Click)) => self.arrow(key),
            Event::Settled => self.settled(),
            Event::Selected(sel) => match self.asked_by.take() {
                Some(Key::Space) => match self.failed.take() {
                    Some(failed) => self.space_after_crash(failed, sel),
                    None => self.space_on(sel),
                },
                Some(Key::Arrow) => self.browse_to(sel),
                Some(Key::Click) => self.clicked_to(sel),
                _ => vec![],
            },
            Event::ViewerGone => {
                self.shown = None;
                self.settling = None;
                vec![]
            }
            Event::ViewerCrashed => self.crashed(),
            Event::SettingsLoaded(loaded) => {
                let apps = loaded.settings.experimental_apps();
                self.settings = loaded.settings;
                let mut actions = Vec::new();
                if !loaded.problems.is_empty() {
                    let text = format!(
                        "Some qlite settings couldn't be read and use their defaults:\n{}",
                        loaded.problems.join("\n")
                    );
                    actions.extend(self.notice_once(text));
                }
                if !apps.is_empty() {
                    actions.extend(self.notice_once(experimental_notice(&apps)));
                }
                actions
            }
            Event::Tray(TrayCommand::Pause) => {
                self.paused = !self.paused;
                vec![Action::Paused(self.paused)]
            }
            Event::Tray(TrayCommand::StartWithWindows { on_now, exe }) => {
                vec![Action::SetStartup((!on_now).then(|| startup_command(&exe)))]
            }
            Event::Tray(TrayCommand::OpenSettings) => vec![Action::OpenSettings],
            Event::Tray(TrayCommand::Theme(choice)) => {
                self.settings.theme = choice;
                vec![Action::SetTheme(choice)]
            }
            Event::Tray(TrayCommand::Exit) => {
                let mut actions = self.close();
                actions.push(Action::Exit);
                actions
            }
            Event::QuickLookRunning => self.notice_once(
                "QuickLook is running too, so both will react to Space. Quit one of them.".to_string(),
            ),
            Event::PreviewPinned => {
                // The window keeps going as a pinned one: nothing to close, nothing to follow.
                self.shown = None;
                self.settling = None;
                self.pins_open = true;
                vec![Action::Forget]
            }
            Event::PreviewUnpinned(path) => {
                self.shown = Some(path);
                self.settling = None;
                vec![Action::Adopt]
            }
            Event::PinRefused => vec![Action::Notice(PIN_LIMIT_NOTICE.to_string())],
            Event::SaveSetting(change) => vec![Action::SaveSetting(change)],
            Event::PinnedChecked(check) => {
                self.pins_open = check.any_open;
                match self.pending_space.take() {
                    Some(_) if check.raised => vec![],
                    Some(path) => {
                        self.shown = Some(path.clone());
                        vec![Action::Show(path)]
                    }
                    None => vec![],
                }
            }
        }
    }

    /// Whether the live Preview follows the selection now (one is open, or its Viewer just
    /// died): only then is a click in Explorer worth reporting.
    pub fn follows_selection(&self) -> bool {
        self.shown.is_some() || self.failed.is_some()
    }

    /// The Viewer crashed: the Preview comes straight back as a File card for the file it
    /// was showing, since the user is looking at it. If that same file already crashed a
    /// Viewer just before, nothing respawns; the next Space or arrow reports it instead.
    fn crashed(&mut self) -> Vec<Action> {
        self.settling = None;
        match self.shown.take() {
            Some(path) if self.last_crash.as_ref() != Some(&path) => {
                self.last_crash = Some(path.clone());
                self.shown = Some(path.clone());
                vec![Action::ShowFailed(path)]
            }
            other => {
                self.failed = other.or(self.failed.take());
                vec![]
            }
        }
    }

    /// While a Preview is open (or its Viewer just died), an arrow key starts the pause;
    /// otherwise it is Explorer's alone.
    /// A click counts as one too, and is remembered as such until the pause ends.
    fn arrow(&mut self, key: Key) -> Vec<Action> {
        if self.shown.is_none() && self.failed.is_none() {
            return vec![];
        }
        self.settling = Some(key);
        vec![Action::Wait(SETTLE)]
    }

    fn settled(&mut self) -> Vec<Action> {
        let Some(key) = self.settling.take() else { return vec![] };
        self.asked_by = Some(key);
        vec![Action::ReadSelection]
    }

    /// The selection moved: the Preview follows it to a different single file. Anything
    /// else (same file, nothing, several) leaves the Preview as it is.
    fn browse_to(&mut self, sel: Selection) -> Vec<Action> {
        let Selection::One(path) = sel else { return vec![] };
        if !self.previews(&path) {
            // A type switched off in settings: the Preview stays on the last file.
            return vec![];
        }
        if let Some(failed) = self.failed.take() {
            self.shown = Some(path.clone());
            return vec![if path == failed { Action::ShowFailed(path) } else { Action::Show(path) }];
        }
        match &self.shown {
            Some(shown) if *shown != path => {
                self.shown = Some(path.clone());
                vec![Action::Show(path)]
            }
            _ => vec![],
        }
    }

    /// A click in an items view settled: the Preview follows it to another file like an arrow,
    /// and closes when the click left nothing selected (empty space, or an item that isn't a
    /// file). Several files, or a selection that couldn't be read, leave it as it is.
    fn clicked_to(&mut self, sel: Selection) -> Vec<Action> {
        match sel {
            Selection::Nothing => self.close(),
            sel => self.browse_to(sel),
        }
    }

    /// First Space after the Viewer died on `failed`: a different single file is previewed;
    /// otherwise a fresh Preview says `failed` couldn't be previewed.
    fn space_after_crash(&mut self, failed: PathBuf, sel: Selection) -> Vec<Action> {
        match sel {
            Selection::One(path) if path != failed => {
                self.shown = Some(path.clone());
                vec![Action::Show(path)]
            }
            _ => {
                self.shown = Some(failed.clone());
                vec![Action::ShowFailed(failed)]
            }
        }
    }

    /// Whether Space previews this file, given the types switched off in settings.
    fn previews(&self, path: &Path) -> bool {
        self.settings.type_enabled(crate::documents::type_of(path))
    }

    /// The one-time notice mechanism: an [`Action::Notice`] the first time `text` comes up.
    fn notice_once(&mut self, text: String) -> Vec<Action> {
        if self.noticed.contains(&text) {
            return vec![];
        }
        self.noticed.push(text.clone());
        vec![Action::Notice(text)]
    }

    /// Space toggles: a different single file is shown in the Preview (reusing it if open);
    /// anything else (including a type switched off in settings) closes an open Preview, and
    /// with none open leaves Explorer alone.
    fn space_on(&mut self, sel: Selection) -> Vec<Action> {
        match sel {
            Selection::One(path) if self.shown.as_ref() != Some(&path) && self.previews(&path) => {
                if self.pins_open {
                    // A pinned window already showing it comes forward instead (no duplicate).
                    self.pending_space = Some(path.clone());
                    return vec![Action::RaisePinned(path)];
                }
                self.shown = Some(path.clone());
                vec![Action::Show(path)]
            }
            _ => self.close(),
        }
    }

    fn close(&mut self) -> Vec<Action> {
        match self.shown.take() {
            Some(_) => vec![Action::Close],
            None => vec![],
        }
    }
}
