//! The Helper's runtime: the loop that feeds [`Helper`] and carries out its actions, the
//! settle timer, watching the Viewer, and the Viewer hand-over. It talks to Windows only
//! through the ports below, so all of it runs under `cargo test` with fakes.
//!
//! It is event-driven end to end. Each turn is one [`Inbox::wait`] that sleeps until a key,
//! a tray pick, the Viewer's exit, the Viewer's ready signal or the one deadline it passes.
//! With no Preview opening and no arrow settling, that deadline is `None`, so an idle Helper
//! is never woken. The ports are generic parameters, not trait objects: the Win32 build is
//! one monomorphised loop.

use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use super::{Action, Event, Helper, PinCheck, Selection};
use crate::documents::{theme::Choice, ViewMode};
use crate::hotkey::Hotkey;
use crate::settings::{Change, HookKeys};
use crate::handover::ViewerExit;

/// How long a file waits for a starting Viewer's ready signal before the Helper gives up on
/// that Viewer and starts a fresh one. Only a Viewer that hangs before its window exists
/// gets here; normally the ready signal or the Viewer's exit comes first.
pub const HANDOVER_GIVE_UP: Duration = Duration::from_secs(2);

/// What ended an [`Inbox::wait`].
#[derive(Debug, PartialEq, Eq)]
pub enum Wake {
    /// A key from the hook, or a tray pick.
    Event(Event),
    /// The deadline passed.
    Timeout,
    /// The watched Viewer's process ended, with its exit code if it could be read.
    ViewerExited(Option<u32>),
    /// A Viewer's window now exists and can take a hand-over
    /// ([`crate::handover::VIEWER_READY_EVENT`]).
    ViewerReady,
    /// Nothing can send events any more: the Helper is stopping.
    Closed,
}

/// Where events come from.
pub trait Inbox {
    /// Sleeps until something happens or `deadline` passes. `ready`: also wake on a Viewer's
    /// ready signal (only asked for while a file waits for a starting Viewer). Also wakes
    /// when the Viewer last given to [`ViewerProcess`] exits.
    fn wait(&mut self, deadline: Option<Instant>, ready: bool) -> Wake;
}

pub trait Clock {
    fn now(&self) -> Instant;
}

/// The shell, asked off the hook thread.
pub trait Shell {
    /// What is selected in the focused items view.
    fn selection(&mut self) -> Selection;
    /// Starts (true) or stops reporting left clicks in an items view as [`Key::Click`]. On
    /// only while a Preview follows the selection, so a Helper with no Preview open hooks
    /// no mouse input at all.
    ///
    /// [`Key::Click`]: super::Key::Click
    fn watch_clicks(&mut self, on: bool);
}

/// Whether the Preview took a file or a close.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    Delivered,
    /// A Viewer has no window yet: from [`ViewerProcess::start`] on, also before it holds
    /// [`crate::handover::VIEWER_MUTEX`].
    Starting,
    /// No Viewer is running (or the window would not take it).
    NoViewer,
}

/// The Viewer process. The implementation watches whichever Viewer it last started or
/// delivered to, so that [`Inbox::wait`] reports its exit.
pub trait ViewerProcess {
    /// Hands `path` to the open Preview, to show in the frame of `host` (a `--host` spec) or
    /// in its own.
    fn hand_over(&mut self, path: &Path, host: Option<&str>) -> Delivery;
    /// Starts a fresh Viewer for `path`, likewise; `failed`: it shows a "couldn't be previewed"
    /// File card.
    fn start(&mut self, path: &Path, failed: bool, host: Option<&str>);
    /// Asks the open Preview to close.
    fn close(&mut self) -> Delivery;
    /// Brings forward a pinned window showing `path`, if there is one.
    fn raise_pinned(&mut self, path: &Path) -> PinCheck;
    /// Stops watching the Viewer: it was pinned.
    fn forget(&mut self);
    /// Watches the live Preview's Viewer (one that was just unpinned).
    fn adopt(&mut self);
}

/// The tray icon and the per-user settings it reaches.
pub trait Tray {
    fn notice(&mut self, text: &str);
    fn set_paused(&mut self, paused: bool);
    /// Writes the startup entry with this command, or removes it.
    fn set_startup(&mut self, command: Option<&str>);
    fn open_settings(&mut self);
    /// Saves the theme choice, marks it in the tray menu and tells the open Previews.
    fn set_theme(&mut self, choice: Choice);
    /// Makes `change` in the settings file.
    fn save_setting(&mut self, change: &Change);
    /// Tells every open Preview the Fill/Fit choice for `key` is now `mode`.
    fn push_view(&mut self, key: &'static str, mode: ViewMode);
    /// Tells every open Preview that page-at-a-time wheel is on or off for `key`.
    fn push_page_wheel(&mut self, key: &'static str, on: bool);
    /// Removes the icon and stops the Helper.
    fn exit(&mut self);
}

/// Where settings read again from the file take effect ([`Event::SettingsLoaded`]). Called
/// only for what changed.
pub trait Apply {
    /// The keyboard hook and the shell side go by these from now on.
    fn apply_keys(&mut self, keys: &HookKeys);
    /// Tells every open Preview, pinned ones too, the new preview key.
    fn send_preview_key(&mut self, key: Hotkey);
    /// Debug mode as the settings file asks (a `--debug` flag keeps it on regardless).
    fn set_debug(&mut self, on: bool);
    /// Marks the theme choice in the tray menu and tells the open Previews, saving nothing.
    fn show_theme(&mut self, choice: Choice);
}

/// What the runtime reports to the debug log. Built only while [`Log::debug_on`] says so.
#[derive(Debug)]
pub enum Logged<'a> {
    Event(&'a Event),
    Action(&'a Action),
    /// A Viewer is starting: `path` waits for its ready signal.
    HandOverWaiting(&'a Path),
    /// The starting Viewer never signalled ready within [`HANDOVER_GIVE_UP`].
    HandOverGaveUp(&'a Path),
}

pub trait Log {
    fn debug_on(&self) -> bool {
        false
    }
    fn log(&mut self, _entry: Logged<'_>) {}
}

/// Everything the runtime needs, in one implementation.
pub trait Ports: Inbox + Clock + Shell + ViewerProcess + Tray + Apply + Log {}
impl<T: Inbox + Clock + Shell + ViewerProcess + Tray + Apply + Log> Ports for T {}

/// What waits for a starting Viewer. Only the latest is kept: holding an arrow while the
/// Viewer starts delivers only the file where it stopped.
#[derive(Debug)]
enum Waiting {
    /// The file, and the `--host` spec it goes with.
    Show(PathBuf, Option<String>),
    Close,
}

pub struct Runtime<P> {
    helper: Helper,
    ports: P,
    /// When to report [`Event::Settled`].
    settle_at: Option<Instant>,
    /// A delivery for a Viewer that is still starting, and when to give up on it.
    waiting: Option<(Waiting, Instant)>,
    /// What [`Shell::watch_clicks`] was last told.
    clicks: bool,
    /// A wait for a starting Viewer has run out once: something that never gets ready (a
    /// Viewer process Windows can't finish ending, say) keeps the Viewer mutex alive. From
    /// then on "starting" is believed only for a Viewer this Helper started itself, so not
    /// every preview waits out [`HANDOVER_GIVE_UP`] first.
    stale_starting: bool,
    /// A Viewer this Helper started has not yet been seen with a window, or exiting.
    own_starting: bool,
}

impl<P: Ports> Runtime<P> {
    pub fn new(ports: P) -> Self {
        Self {
            helper: Helper::new(),
            ports,
            settle_at: None,
            waiting: None,
            clicks: false,
            stale_starting: false,
            own_starting: false,
        }
    }

    pub fn ports(&self) -> &P {
        &self.ports
    }

    pub fn ports_mut(&mut self) -> &mut P {
        &mut self.ports
    }

    /// Runs until the inbox closes.
    pub fn run(&mut self) {
        while self.step() {}
    }

    /// One wait and what follows it. False once the inbox has closed.
    pub fn step(&mut self) -> bool {
        let deadline = match (self.settle_at, self.waiting.as_ref().map(|w| w.1)) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        match self.ports.wait(deadline, self.waiting.is_some()) {
            Wake::Event(event) => self.handle(event),
            Wake::Timeout => self.timers(),
            Wake::ViewerExited(code) => self.viewer_exited(code),
            Wake::ViewerReady => self.viewer_ready(),
            Wake::Closed => return false,
        }
        true
    }

    /// Feeds one event to the Helper and carries out what it decides, including the events
    /// those actions produce (a selection read).
    pub fn handle(&mut self, event: Event) {
        let mut queue = vec![event];
        while let Some(event) = queue.pop() {
            if self.ports.debug_on() {
                self.ports.log(Logged::Event(&event));
            }
            for action in self.helper.handle(event) {
                if self.ports.debug_on() {
                    self.ports.log(Logged::Action(&action));
                }
                if let Some(next) = self.perform(action) {
                    queue.push(next);
                }
            }
        }
        let follows = self.helper.follows_selection();
        if follows != self.clicks {
            self.clicks = follows;
            self.ports.watch_clicks(follows);
        }
    }

    fn perform(&mut self, action: Action) -> Option<Event> {
        match action {
            Action::ReadSelection => return Some(Event::Selected(self.ports.selection())),
            Action::Show(path) => self.show(path, None),
            Action::ShowHosted { path, host, failed: false } => self.show(path, Some(host)),
            Action::ShowHosted { path, host, failed: true } => {
                self.waiting = None;
                self.start(&path, true, Some(&host));
            }
            Action::ShowFailed(path) => {
                self.waiting = None;
                self.start(&path, true, None);
            }
            Action::Close => match self.close() {
                Delivery::Starting => self.wait_for_viewer(Waiting::Close),
                Delivery::Delivered | Delivery::NoViewer => self.waiting = None,
            },
            Action::Wait(d) => self.settle_at = Some(self.ports.now() + d),
            Action::Notice(text) => self.ports.notice(&text),
            Action::Paused(paused) => self.ports.set_paused(paused),
            Action::SetStartup(command) => self.ports.set_startup(command.as_deref()),
            Action::OpenSettings => self.ports.open_settings(),
            Action::SetTheme(choice) => self.ports.set_theme(choice),
            Action::SaveSetting(change) => self.ports.save_setting(&change),
            Action::ApplyKeys(keys) => self.ports.apply_keys(&keys),
            Action::SendPreviewKey(key) => self.ports.send_preview_key(key),
            Action::SetDebug(on) => self.ports.set_debug(on),
            Action::ShowTheme(choice) => self.ports.show_theme(choice),
            Action::PushView(key, mode) => self.ports.push_view(key, mode),
            Action::PushPageWheel(key, on) => self.ports.push_page_wheel(key, on),
            Action::Exit => self.ports.exit(),
            Action::RaisePinned(path) => return Some(Event::PinnedChecked(self.ports.raise_pinned(&path))),
            Action::Forget => self.ports.forget(),
            Action::Adopt => self.ports.adopt(),
        }
        None
    }

    fn start(&mut self, path: &Path, failed: bool, host: Option<&str>) {
        self.own_starting = true;
        self.ports.start(path, failed, host);
    }

    /// A Viewer said to be starting, unless the mutex has proved stale (see `stale_starting`).
    fn believe(&mut self, delivery: Delivery) -> Delivery {
        match delivery {
            Delivery::Delivered => {
                self.own_starting = false;
                Delivery::Delivered
            }
            Delivery::Starting if self.stale_starting && !self.own_starting => Delivery::NoViewer,
            other => other,
        }
    }

    fn close(&mut self) -> Delivery {
        let delivery = self.ports.close();
        self.believe(delivery)
    }

    fn show(&mut self, path: PathBuf, host: Option<String>) {
        let delivery = self.ports.hand_over(&path, host.as_deref());
        match self.believe(delivery) {
            Delivery::Delivered => self.waiting = None,
            Delivery::NoViewer => {
                self.waiting = None;
                self.start(&path, false, host.as_deref());
            }
            Delivery::Starting => {
                if self.ports.debug_on() {
                    self.ports.log(Logged::HandOverWaiting(&path));
                }
                self.wait_for_viewer(Waiting::Show(path, host));
            }
        }
    }

    fn wait_for_viewer(&mut self, what: Waiting) {
        let give_up = match &self.waiting {
            // A newer delivery replaces the older one but keeps its deadline, so a stream
            // of arrows can't keep a hung Viewer's wait alive.
            Some((_, at)) => *at,
            None => self.ports.now() + HANDOVER_GIVE_UP,
        };
        self.waiting = Some((what, give_up));
    }

    fn timers(&mut self) {
        let now = self.ports.now();
        if self.waiting.as_ref().is_some_and(|w| w.1 <= now) {
            match self.waiting.take() {
                Some((Waiting::Show(path, host), _)) => {
                    if self.ports.debug_on() {
                        self.ports.log(Logged::HandOverGaveUp(&path));
                    }
                    self.stale_starting = true;
                    self.start(&path, false, host.as_deref());
                }
                // A Close that waited out the deadline gets one last try, so a Viewer that
                // came up without its ready signal doesn't stay on screen.
                Some((Waiting::Close, _)) => {
                    self.close();
                }
                None => {}
            }
        }
        if self.settle_at.is_some_and(|at| at <= now) {
            self.settle_at = None;
            self.handle(Event::Settled);
        }
    }

    /// A Viewer can take a hand-over now: deliver what was waiting. A stale signal (left set
    /// by a Viewer nobody was waiting for) finds the window still missing and waits on.
    fn viewer_ready(&mut self) {
        match &self.waiting {
            Some((Waiting::Show(path, host), _)) => {
                let (path, host) = (path.clone(), host.clone());
                self.show(path, host);
            }
            Some((Waiting::Close, _)) => {
                if self.close() != Delivery::Starting {
                    self.waiting = None;
                }
            }
            None => {}
        }
    }

    fn viewer_exited(&mut self, code: Option<u32>) {
        // The Win32 side logs the exit itself, with the process id the runtime never sees.
        let exit = ViewerExit::from_code(code);
        self.own_starting = false;
        match self.waiting.take() {
            // The Viewer the file was waiting for is gone: the Preview goes on in a fresh one.
            Some((Waiting::Show(path, host), _)) => {
                self.start(&path, false, host.as_deref());
                return;
            }
            Some((Waiting::Close, _)) | None => {}
        }
        self.handle(match exit {
            ViewerExit::Crashed => Event::ViewerCrashed,
            ViewerExit::Closed | ViewerExit::Killed => Event::ViewerGone,
        });
    }
}
