//! The Helper's decisions, as plain logic: [`Event`]s in, [`Action`]s out.
//!
//! [`runtime::Runtime`] runs it: it waits for events, runs the settle timer, watches the
//! Viewer and owns the hand-over, all through ports. The Win32 side (`src/win/helper.rs`)
//! only implements those ports (the keyboard hook, the shell's answer about the selection,
//! the Viewer process, the tray). Every choice about what Space, Esc or an arrow key
//! does, how long to wait for the selection to settle and how to recover from a dead
//! Viewer lives here.

use crate::cut::Cut;
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use crate::documents::theme::Choice;
use crate::file_managers::{focus_on, spec, FileManager, FocusOn};
use crate::handover::{same_file, How};
use crate::preview_request::{Asker, PreviewRequest};
use crate::settings::{Change, HookKeys, Loaded, PressMode, Settings};
use crate::lang::t;
use crate::{phrase, tf};

pub mod grant;
pub mod intake;
pub mod runtime;

/// What [`Event::PipeHeldElsewhere`] tells the user.
pub const PIPE_ELSEWHERE_NOTICE: &str =
    "Another account holds your QuickLook pipe, so RustyFiles, Arke and other apps that use it won't reach qlite.";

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

/// How long after the first key-down of an arrow the selection is read: Explorer has moved it
/// by then. A key being held sends repeats, which fall back to [`SETTLE`], so holding an arrow
/// down still renders only where it stops (and the first file it passes, once).
pub const FIRST_SETTLE: Duration = Duration::from_millis(35);

/// How long after a held arrow is let go the selection is read.
pub const RELEASE_SETTLE: Duration = Duration::from_millis(25);

/// The one extra wait when the first read found the selection where it already was (Explorer
/// had not moved it yet).
pub const RECHECK: Duration = Duration::from_millis(40);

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

/// Modifier keys the keyboard hook saw go down itself, as a second opinion beside Windows'
/// own key state. Another app's hook earlier in line can swallow a modifier (PowerToys
/// does this with Alt for Alt+Space), so Windows never marks it held and Alt+Space would
/// read as plain Space. The hook sees the key go down before the other app swallows it.
///
/// A modifier counts as held from its key-down until its key-up, but only for
/// [`SeenModifiers::FRESH_MS`] after the last key-down: a held key repeats, and a key-up
/// lost to a desktop switch (Win+L, Ctrl+Alt+Del) must not leave it held for good.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SeenModifiers {
    /// The hook time stamp of the last key-down of Ctrl, Shift, Alt and Win, while still down.
    down_at: [Option<u32>; 4],
}

impl SeenModifiers {
    /// Longer than the slowest keyboard repeat delay Windows offers (1 s).
    pub const FRESH_MS: u32 = 1500;

    /// A key went down or up at hook time `time`. Keys that aren't modifiers are ignored.
    pub fn key(&mut self, vk: u16, down: bool, time: u32) {
        let slot = match vk {
            0x11 | 0xA2 | 0xA3 => 0,
            0x10 | 0xA0 | 0xA1 => 1,
            0x12 | 0xA4 | 0xA5 => 2,
            0x5B | 0x5C => 3,
            _ => return,
        };
        self.down_at[slot] = down.then_some(time);
    }

    /// The modifiers seen down, and recently enough, at hook time `now`.
    pub fn held(&self, now: u32) -> Modifiers {
        let on = |i: usize| self.down_at[i].is_some_and(|t| now.wrapping_sub(t) < Self::FRESH_MS);
        Modifiers { ctrl: on(0), shift: on(1), alt: on(2), win: on(3) }
    }
}

/// The preview key while it is held down. Its repeats are never new presses: they would open
/// and close the Preview over and over. Letting it go can close the Preview, by how long it was
/// down ([`PressMode`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HeldKey {
    down: Option<Press>,
}

/// One press of a key still down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Press {
    vk: u16,
    /// The hook time stamps of its first and its last key-down.
    first: u32,
    last: u32,
    whose: PressFor,
}

/// Who a press of the preview key was for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PressFor {
    /// The Helper was sent it. Its repeats are kept from every app.
    Helper,
    /// The app with the focus: a space typed in a text box, or the Preview's own window
    /// closing on it. Its repeats never reach the Helper, nor a file manager's items view.
    App,
}

impl HeldKey {
    pub fn press(&mut self, vk: u16, time: u32, whose: PressFor) {
        self.down = Some(Press { vk, first: time, last: time, whose });
    }

    /// Whose press this key-down repeats, or None for a new press. A gap longer than any repeat
    /// delay makes it a new press: the key-up was lost, to a desktop switch such as Win+L.
    pub fn repeats(&mut self, vk: u16, time: u32) -> Option<PressFor> {
        match &mut self.down {
            Some(p) if p.vk == vk && time.wrapping_sub(p.last) < SeenModifiers::FRESH_MS => {
                p.last = time;
                Some(p.whose)
            }
            _ => None,
        }
    }

    /// For a key-up at hook time `time` that lets go of a press the Helper was sent: how many
    /// milliseconds the key was down.
    pub fn release(&mut self, vk: u16, time: u32) -> Option<u32> {
        self.down.take_if(|p| p.vk == vk).filter(|p| p.whose == PressFor::Helper).map(|p| time.wrapping_sub(p.first))
    }
}

impl std::ops::BitOr for Modifiers {
    type Output = Modifiers;
    fn bitor(self, o: Modifiers) -> Modifiers {
        Modifiers { ctrl: self.ctrl || o.ctrl, shift: self.shift || o.shift, alt: self.alt || o.alt, win: self.win || o.win }
    }
}

/// Where the keyboard focus is: the file manager in front (`None` for any other window),
/// and where inside it the focus sits. The Win32 side works both out through
/// [`crate::file_managers`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Focus {
    pub manager: Option<FileManager>,
    pub on: FocusOn,
}

impl Focus {
    /// The focus inside `manager`'s window (see [`crate::file_managers::focus_on`]); any
    /// other window is no file manager, wherever its focus is.
    pub fn inside(manager: Option<FileManager>, focus_class: &str, cue: impl FnOnce() -> bool) -> Focus {
        match manager {
            Some(m) => Focus { manager, on: focus_on(m, focus_class, cue) },
            None => Focus { manager: None, on: FocusOn::Other },
        }
    }
}

/// The keyboard hook's whole check, cheap enough to run on every key press: does this key
/// press go to the Helper? Space and the arrows only from an items view; Esc from anywhere
/// in a file manager except a text box, so it always closes an open Preview (with none open
/// the Helper ignores it). It never blocks or swallows the key; the shell is asked later,
/// off the hook thread, which of the items is selected.
pub fn hook_wants(key: Key, mods: Modifiers, focus: Focus) -> bool {
    hook_check(key, mods, focus) == HookCheck::Wanted
}

/// The outcome of [`hook_wants`] with the reason, for the debug log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HookCheck {
    Wanted,
    /// Ctrl, Shift, Alt or Win was held.
    Modifier,
    /// The foreground window is not a file manager qlite previews from (or its support is off).
    NotABrowser,
    /// Esc in the rename box, the Win10 address bar or another text box.
    RenameBox,
    /// Space or an arrow with the focus outside the items view, or an arrow or click in a
    /// file manager whose selection is only read on Space.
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
    let Some(manager) = focus.manager else { return HookCheck::NotABrowser };
    match (key, focus.on) {
        (Key::Escape, FocusOn::TextBox) => HookCheck::RenameBox,
        (Key::Escape, _) => HookCheck::Wanted,
        (Key::Space | Key::Arrow | Key::Click, FocusOn::TextBox | FocusOn::Other) => HookCheck::NotItemsView,
        (Key::Arrow | Key::Click, FocusOn::Items) if !spec(manager).follows_selection => HookCheck::NotItemsView,
        (Key::Arrow | Key::Click, FocusOn::ItemsSpaceOnly) => HookCheck::NotItemsView,
        (Key::Space, FocusOn::ItemsSpaceOnly) | (Key::Space | Key::Arrow | Key::Click, FocusOn::Items | FocusOn::XamlItems) => {
            HookCheck::Wanted
        }
    }
}

/// Whether a key the hook passed on is also kept from the app. Only the preview key ever is:
/// when it isn't plain Space (the user picked it for qlite, and Ctrl+Space would change
/// Explorer's selection), and in file managers whose own use of Space (File Pilot's side
/// panel, One Commander's preview, Directory Opus selecting files) would run alongside qlite's
/// ([`crate::file_managers::Spec::keeps_space`]). Plain Space in Explorer goes on as it
/// always has, and so does plain Space in those apps when the user asked for it
/// (`space_to_app`). Explorer's XAML list (Home) always keeps it: there Space drops the
/// selection before qlite can read it.
pub fn keep_from_app(key: Key, plain_space: bool, space_to_app: bool, focus: Focus) -> bool {
    let keeps = focus.manager.is_some_and(|m| spec(m).keeps_space);
    key == Key::Space && (!plain_space || focus.on == FocusOn::XamlItems || (keeps && !space_to_app))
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
    /// An arrow key repeated: it is being held down.
    ArrowRepeat,
    /// A held arrow key was let go.
    ArrowReleased,
    /// The preview key was let go, after a press the Helper was sent, and that closes the
    /// Preview ([`PressMode::closes_after`]).
    PreviewKeyReleased,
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
    /// A switched-on file manager came to the front running as administrator, which the
    /// (unelevated) Helper can't read or send keys to: Windows drops them without a word.
    ElevatedApp(FileManager),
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
    /// A Viewer asked to "Copy to..." ([`crate::handover::COPY_OUT`]), its staging folder
    /// spelled right. The Win32 inbox takes it before the logic sees it: it only starts the
    /// copy, which changes no decision.
    CopyOut(crate::handover::CopyOutRequest),
    /// QuickLook's pipe for this user is held by a process in another session (another
    /// account on a Shared host, most likely), so apps that use it won't reach qlite.
    PipeHeldElsewhere,
    /// An app on QuickLook's pipe ([`crate::quicklook_pipe`], `[apps] quicklook_apps`) or the
    /// command line asked for this: Toggle is that app's Space, Switch its selection moving.
    Asked(Asker, PreviewRequest),
}

/// What [`Action::RaisePinned`] found among the pinned windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PinCheck {
    /// A pinned window shows the file and was brought to the front.
    pub raised: bool,
    /// Any pinned window is open at all.
    pub any_open: bool,
}

/// What has to happen for settings read from the file to take effect, given the settings the
/// Helper had before (at start: the defaults, which the Win32 side starts out with). Only
/// what changed. Open Previews get all of theirs in one message, and know themselves when each
/// takes effect ([`crate::shown::ShownFile::apply_settings`]).
fn applied(before: &Settings, after: &Settings) -> Vec<Action> {
    let mut actions = Vec::new();
    if before.keys() != after.keys() {
        actions.push(Action::ApplyKeys(after.keys()));
    }
    if before.debug_on() != after.debug_on() {
        actions.push(Action::SetDebug(after.debug_on()));
    }
    if before.theme != after.theme {
        actions.push(Action::ShowTheme(after.theme));
    }
    if before.for_previews() != after.for_previews() {
        actions.push(Action::PushSettings);
    }
    actions
}

/// Where people report problems with qlite.
pub const ISSUES_URL: &str = "https://github.com/davidmoffatt-web/qlite/issues";

/// The notice when an experimental file manager support is on (see `[apps]` in the settings).
pub fn experimental_notice(apps: &[&str]) -> String {
    tf!(
        "{apps} support is experimental and hasn't been tested with the real app yet. Debug mode is on, \
         logging to %LOCALAPPDATA%\\qlite\\qlite-debug.log. If something goes wrong, please open an \
         issue at {address}.",
        apps = match apps {
            [one] => one.to_string(),
            [rest @ .., last] => tf!("{first} and {last}", first = rest.join(", "), last),
            [] => String::new(),
        },
        address = ISSUES_URL
    )
}

/// The notice when a file manager qlite previews from runs as administrator.
pub fn elevated_notice(m: FileManager) -> String {
    let name = spec(m).name;
    let how = match m {
        FileManager::Everything => {
            t("Run Everything normally, not as administrator. To index your drives, install the Everything \
               Service (Tools > Options > General).")
        }
        _ => t("Run it normally, not as administrator."),
    };
    tf!("{name} is running as administrator, so qlite can't preview from it. {how}", name, how)
}

/// The notice for a refused pin.
pub const PIN_LIMIT_NOTICE: &str = phrase!("3 previews are already pinned. Close or unpin one to pin another.");

/// The tray menu's items.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrayCommand {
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

/// The program a startup entry's `command` runs: the quoted path at its start, or the whole
/// command up to its first ` --` flag when it isn't quoted (an entry typed by hand, such as
/// `C:\qlite\qlite.exe`).
pub fn startup_program(command: &str) -> Option<PathBuf> {
    let command = command.trim();
    let path = match command.strip_prefix('"') {
        Some(rest) => rest.cut(..rest.find('"')?),
        None => command.split(" --").next().unwrap_or_default().trim_end(),
    };
    (!path.is_empty()).then(|| PathBuf::from(path))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Ask the shell for the selection in the focused view, then report [`Event::Selected`].
    /// Done off the hook thread: the hook must never wait on the shell.
    ReadSelection,
    /// Show this file in the Preview: start a Viewer, or hand the path to the open one.
    Show(PathBuf),
    /// [`Show`](Self::Show) (or [`ShowFailed`](Self::ShowFailed)), in another program's frame:
    /// `host` is its `--host` spec.
    ShowHosted { path: PathBuf, host: String, failed: bool },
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
    /// Write the startup entry with this command, or remove it (`None`).
    SetStartup(Option<String>),
    /// Open the settings window (`qlite.exe --settings`).
    OpenSettings,
    /// Save this theme choice to the settings file and show it in the tray menu.
    SetTheme(Choice),
    /// Make this change in the settings file, after any asked for before it.
    SaveSetting(Change),
    /// The settings file was read again with new hook values: the keyboard hook and the
    /// shell side go by these from now on.
    ApplyKeys(HookKeys),
    /// Debug mode as the settings file now asks (the `--debug` flag still forces it on).
    SetDebug(bool),
    /// The settings file has a new theme choice: show it in the tray menu. Unlike
    /// [`Action::SetTheme`], nothing is saved.
    ShowTheme(Choice),
    /// A setting Previews go by changed: send every open one (pinned ones too)
    /// [`Helper::settings`].
    PushSettings,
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
    /// The `--host` spec of the program whose frame that Preview is in. Explorer's arrows,
    /// clicks and Esc leave such a Preview alone; Space on a file takes it over.
    host: Option<String>,
    /// The key whose [`Action::ReadSelection`] is outstanding. A selection that arrives
    /// without one is stale and ignored.
    asked_by: Option<Key>,
    /// The key whose [`Action::Wait`] is outstanding (an arrow or a click), if any.
    settling: Option<Key>,
    /// The first read after an arrow may still find the old selection once: then it asks again
    /// after [`RECHECK`].
    recheck: bool,
    /// The file a Viewer crashed on twice in a row, so no File card was put up for it: the
    /// next Space or selection change says so instead. Cleared then.
    failed: Option<PathBuf>,
    /// The file the last crash was blamed on. A second crash on it (or on its File card) puts
    /// up no new card, so a Viewer that keeps dying never respawns in a loop.
    last_crash: Option<PathBuf>,
    /// File types Space previews, from the settings file.
    settings: Settings,
    /// What the administrator's file sets ([`Loaded::locked`]): no Viewer or tray choice
    /// changes these.
    locked: Vec<(&'static str, &'static str)>,
    /// Notices already given, so each is given once per Helper run.
    noticed: Vec<String>,
    /// A Preview was pinned this run and no check has found them all closed since. Only
    /// then does Space look for a pinned window showing the file.
    pins_open: bool,
    /// The file Space selected while [`Action::RaisePinned`] is outstanding.
    pending_space: Option<PathBuf>,
    /// The preview key is down and letting it go closes the Preview
    /// ([`Settings::press`]).
    holding: bool,
}

impl Helper {
    pub fn new() -> Self {
        Self::default()
    }

    /// The settings as last read, with what Viewers and the tray changed since.
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Follows a change made outside the settings window with a message to the open Previews,
    /// unless they don't go by it or the administrator's file decides it.
    fn make(&mut self, change: &Change, first: Action) -> Vec<Action> {
        let before = self.settings.for_previews();
        self.settings.make(change, &self.locked);
        let mut actions = vec![first];
        if self.settings.for_previews() != before {
            actions.push(Action::PushSettings);
        }
        actions
    }

    pub fn handle(&mut self, event: Event) -> Vec<Action> {
        match event {
            Event::Key(Key::Space) => {
                self.settling = None;
                self.holding = self.settings.press != PressMode::Tap;
                self.asked_by = Some(Key::Space);
                vec![Action::ReadSelection]
            }
            Event::Key(Key::Escape) if self.host.is_some() => vec![],
            Event::Key(Key::Escape) => {
                self.settling = None;
                self.failed = None;
                self.close()
            }
            Event::Key(Key::Click) => self.arrow(Key::Click, SETTLE),
            Event::Key(Key::Arrow) => {
                self.recheck = true;
                self.arrow(Key::Arrow, FIRST_SETTLE)
            }
            Event::ArrowRepeat => {
                self.recheck = false;
                self.arrow(Key::Arrow, SETTLE)
            }
            Event::ArrowReleased => {
                self.recheck = false;
                self.arrow(Key::Arrow, RELEASE_SETTLE)
            }
            Event::PreviewKeyReleased => {
                if !std::mem::take(&mut self.holding) || self.host.is_some() {
                    return vec![];
                }
                self.settling = None;
                self.close()
            }
            Event::Settled => self.settled(),
            Event::Selected(sel) => match self.asked_by.take() {
                Some(Key::Space) => match self.failed.take() {
                    Some(failed) => self.space_after_crash(failed, sel),
                    None => self.space_on(sel),
                },
                Some(Key::Arrow) => {
                    let unmoved = matches!((&sel, &self.shown), (Selection::One(p), Some(s)) if p == s);
                    let actions = self.browse_to(sel);
                    if unmoved && actions.is_empty() && std::mem::take(&mut self.recheck) {
                        self.settling = Some(Key::Arrow);
                        return vec![Action::Wait(RECHECK)];
                    }
                    actions
                }
                Some(Key::Click) => self.clicked_to(sel),
                _ => vec![],
            },
            Event::ViewerGone => {
                self.shown = None;
                self.host = None;
                self.settling = None;
                vec![]
            }
            Event::ViewerCrashed => self.crashed(),
            Event::SettingsLoaded(loaded) => {
                let apps = loaded.settings.experimental_apps();
                let mut actions = applied(&self.settings, &loaded.settings);
                self.settings = loaded.settings;
                self.locked = loaded.locked;
                if !loaded.problems.is_empty() {
                    let text = tf!(
                        "Some qlite settings couldn't be read and use their defaults:\n{problems}",
                        problems = loaded.problems.join("\n")
                    );
                    actions.extend(self.notice_once(text));
                }
                if !apps.is_empty() {
                    actions.extend(self.notice_once(experimental_notice(&apps)));
                }
                actions
            }
            Event::Tray(TrayCommand::StartWithWindows { on_now, exe }) => {
                vec![Action::SetStartup((!on_now).then(|| startup_command(&exe)))]
            }
            Event::Tray(TrayCommand::OpenSettings) => vec![Action::OpenSettings],
            Event::Tray(TrayCommand::Theme(choice)) => self.make(&Change::Theme(choice), Action::SetTheme(choice)),
            Event::Tray(TrayCommand::Exit) => {
                let mut actions = self.close();
                actions.push(Action::Exit);
                actions
            }
            Event::QuickLookRunning => self.notice_once(
                t("QuickLook is running too, so both will react to Space. Quit one of them.").to_string(),
            ),
            Event::PreviewPinned => {
                // The window keeps going as a pinned one: nothing to close, nothing to follow.
                self.holding = false;
                self.shown = None;
                self.host = None;
                self.settling = None;
                self.pins_open = true;
                vec![Action::Forget]
            }
            Event::PreviewUnpinned(path) => {
                self.shown = Some(path);
                self.host = None;
                self.settling = None;
                vec![Action::Adopt]
            }
            Event::ElevatedApp(m) => self.notice_once(elevated_notice(m)),
            Event::PipeHeldElsewhere => self.notice_once(PIPE_ELSEWHERE_NOTICE.to_string()),
            Event::CopyOut(_) => Vec::new(),
            Event::PinRefused => vec![Action::Notice(t(PIN_LIMIT_NOTICE).to_string())],
            Event::SaveSetting(change) => self.make(&change, Action::SaveSetting(change.clone())),
            Event::Asked(by, request) => self.asked(by, request),
            Event::PinnedChecked(check) => {
                self.pins_open = check.any_open;
                match self.pending_space.take() {
                    Some(_) if check.raised => vec![],
                    Some(path) => vec![self.show_for(path, None)],
                    None => vec![],
                }
            }
        }
    }

    /// A file to show or a close from another app or the command line: the asker chose the
    /// file, so it is taken as the one selected.
    fn asked(&mut self, by: Asker, request: PreviewRequest) -> Vec<Action> {
        self.settling = None;
        // What it shows was not opened by the key being held.
        self.holding = false;
        // A selection read still outstanding is stale now.
        self.asked_by = None;
        let PreviewRequest::File { how, path, host } = request else {
            self.failed = None;
            let actions = self.close();
            // A Preview this Helper doesn't know of (open since before it started) closes too.
            return if actions.is_empty() && by == Asker::CommandLine { vec![Action::Close] } else { actions };
        };
        // A host asking for its file means in its frame: a Preview of it elsewhere moves there.
        let showing = self.shown.as_deref().is_some_and(|s| same_file(s, &path)) && (host.is_none() || self.host.is_some());
        match (by, how) {
            (_, How::Toggle) if showing => self.close(),
            (Asker::Pipe, How::Toggle | How::Show) => match self.failed.take() {
                Some(failed) => self.space_after_crash(failed, Selection::One(path)),
                None => self.space_on(Selection::One(path)),
            },
            // The selection of some other app than the host.
            (Asker::Pipe, How::Switch) if self.host.is_some() => vec![],
            (Asker::Pipe, How::Switch) => self.browse_to(Selection::One(path)),
            (Asker::CommandLine, How::Switch) if self.shown.is_none() && self.failed.is_none() => vec![],
            (Asker::CommandLine, How::Switch) if showing && host.is_none() => vec![],
            // It stays in the frame it is in.
            (Asker::CommandLine, How::Switch) => {
                let host = host.or(self.host.take());
                vec![self.show_for(path, host)]
            }
            (Asker::CommandLine, How::Toggle) if host.is_none() && self.failed.is_none() && self.pins_open => {
                self.pending_space = Some(path.clone());
                vec![Action::RaisePinned(path)]
            }
            (Asker::CommandLine, How::Toggle | How::Show) => vec![self.show_for(path, host)],
        }
    }

    /// The Preview moves to `path`, in `host`'s frame or its own.
    fn show_for(&mut self, path: PathBuf, host: Option<String>) -> Action {
        let failed = self.failed.take().as_ref() == Some(&path);
        self.shown = Some(path.clone());
        self.host = host.clone();
        match host {
            Some(host) => Action::ShowHosted { path, host, failed },
            None if failed => Action::ShowFailed(path),
            None => Action::Show(path),
        }
    }

    /// Whether the live Preview follows the selection now (one is open, or its Viewer just
    /// died): only then is a click in Explorer worth reporting.
    pub fn follows_selection(&self) -> bool {
        (self.shown.is_some() && self.host.is_none()) || self.failed.is_some()
    }

    /// The Viewer crashed: the Preview comes straight back as a File card for the file it
    /// was showing, since the user is looking at it. If that same file already crashed a
    /// Viewer just before, nothing respawns; the next Space or arrow reports it instead.
    fn crashed(&mut self) -> Vec<Action> {
        self.settling = None;
        match self.shown.take() {
            Some(path) if self.last_crash.as_ref() != Some(&path) => {
                self.last_crash = Some(path.clone());
                self.failed = Some(path.clone());
                let host = self.host.take();
                vec![self.show_for(path, host)]
            }
            // Nothing in Explorer has to do with it.
            Some(_) if self.host.take().is_some() => vec![],
            other => {
                self.failed = other.or(self.failed.take());
                vec![]
            }
        }
    }

    /// While a Preview is open (or its Viewer just died), an arrow key starts the pause;
    /// otherwise it is Explorer's alone.
    /// A click counts as one too, and is remembered as such until the pause ends.
    fn arrow(&mut self, key: Key, wait: Duration) -> Vec<Action> {
        if !self.follows_selection() {
            return vec![];
        }
        self.settling = Some(key);
        vec![Action::Wait(wait)]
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
    /// with none open leaves Explorer alone. With [`PressMode::Hold`], the file already shown
    /// stays: letting go closes it.
    fn space_on(&mut self, sel: Selection) -> Vec<Action> {
        match sel {
            Selection::One(path) if self.holding && self.settings.press == PressMode::Hold && self.host.is_none() && self.shown.as_ref() == Some(&path) => vec![],
            Selection::One(path) if (self.shown.as_ref() != Some(&path) || self.host.is_some()) && self.previews(&path) => {
                if self.pins_open {
                    // A pinned window already showing it comes forward instead (no duplicate).
                    self.pending_space = Some(path.clone());
                    return vec![Action::RaisePinned(path)];
                }
                vec![self.show_for(path, None)]
            }
            _ if self.host.is_some() => vec![],
            _ => self.close(),
        }
    }

    fn close(&mut self) -> Vec<Action> {
        self.host = None;
        match self.shown.take() {
            Some(_) => vec![Action::Close],
            None => vec![],
        }
    }
}
