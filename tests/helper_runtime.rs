//! The Helper's runtime with fake ports: the settle timer, watching the Viewer, and the
//! hand-over to a Viewer that is still starting. Every wait the runtime makes is recorded,
//! so the tests also pin down that an idle Helper sleeps with no deadline (no polling).

use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use qlite::handover::ViewerExit;
use qlite::helper::runtime::{
    Apply, Clock, Delivery, Inbox, Log, Logged, Runtime, Shell, Tray, ViewerProcess, Wake, HANDOVER_GIVE_UP,
};
use qlite::helper::{Event, Key, PinCheck, Selection, FIRST_SETTLE, SETTLE};

fn file(name: &str) -> PathBuf {
    PathBuf::from(format!("C:\\Users\\u\\Documents\\{name}"))
}

/// The Viewer as the fake sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Viewer {
    None,
    /// Holds the mutex, no window yet.
    Starting,
    Open,
}

/// What the script feeds the runtime, in order.
enum Step {
    Wake(Wake),
    Key(Key),
    /// An arrow key repeating (held down).
    Repeat,
    /// The shell's answer to the next selection read.
    Selection(Selection),
    /// The Viewer's state changes (a Viewer finishes starting, say).
    Viewer(Viewer),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Call {
    HandOver(PathBuf),
    Start(PathBuf, bool),
    Close,
    Notice(String),
    RaisePinned(PathBuf),
    Forget,
    Adopt,
    Save(qlite::settings::Change),
    Keys(qlite::settings::HookKeys),
    PreviewKey(qlite::hotkey::Hotkey),
    Debug(bool),
    Theme(qlite::documents::theme::Choice),
    /// A Fill/Fit choice sent to the open Previews.
    PushView(&'static str, qlite::documents::ViewMode),
    PushPageWheel(&'static str, bool),
}

/// One recorded wait: how far off its deadline was, and whether it listened for ready.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct WaitCall {
    deadline: Option<Duration>,
    ready: bool,
}

struct Fake {
    script: VecDeque<Step>,
    now: Instant,
    viewer: Viewer,
    selection: Selection,
    calls: Vec<Call>,
    waits: Vec<WaitCall>,
    debug: bool,
    logged: Vec<String>,
    /// Files shown in pinned windows.
    pinned: Vec<PathBuf>,
    /// The host spec of each hand-over and start.
    hosts: Vec<Option<String>>,
    /// Each time click watching was switched on or off.
    clicks: Vec<bool>,
}

impl Fake {
    fn new(viewer: Viewer, script: Vec<Step>) -> Self {
        Fake {
            script: script.into(),
            now: Instant::now(),
            viewer,
            selection: Selection::Nothing,
            calls: vec![],
            waits: vec![],
            debug: false,
            logged: vec![],
            pinned: vec![],
            hosts: vec![],
            clicks: vec![],
        }
    }
}

impl Inbox for Fake {
    fn wait(&mut self, deadline: Option<Instant>, ready: bool) -> Wake {
        self.waits.push(WaitCall { deadline: deadline.map(|d| d.saturating_duration_since(self.now)), ready });
        loop {
            match self.script.pop_front() {
                None => return Wake::Closed,
                Some(Step::Viewer(v)) => self.viewer = v,
                Some(Step::Selection(s)) => self.selection = s,
                Some(Step::Key(k)) => return Wake::Event(Event::Key(k)),
                Some(Step::Repeat) => return Wake::Event(Event::ArrowRepeat),
                Some(Step::Wake(Wake::Timeout)) => {
                    self.now = deadline.expect("a timeout with no deadline: the runtime would never wake");
                    return Wake::Timeout;
                }
                Some(Step::Wake(Wake::ViewerReady)) => {
                    assert!(ready, "ready signalled while the runtime wasn't listening for it");
                    return Wake::ViewerReady;
                }
                Some(Step::Wake(w)) => return w,
            }
        }
    }
}

impl Clock for Fake {
    fn now(&self) -> Instant {
        self.now
    }
}

impl Shell for Fake {
    fn selection(&mut self) -> Selection {
        self.selection.clone()
    }
    fn watch_clicks(&mut self, on: bool) {
        self.clicks.push(on);
    }
}

impl ViewerProcess for Fake {
    fn hand_over(&mut self, path: &Path, host: Option<&str>) -> Delivery {
        self.calls.push(Call::HandOver(path.to_path_buf()));
        self.hosts.push(host.map(str::to_string));
        match self.viewer {
            Viewer::Open => Delivery::Delivered,
            Viewer::Starting => Delivery::Starting,
            Viewer::None => Delivery::NoViewer,
        }
    }
    fn start(&mut self, path: &Path, failed: bool, host: Option<&str>) {
        self.hosts.push(host.map(str::to_string));
        self.calls.push(Call::Start(path.to_path_buf(), failed));
        self.viewer = Viewer::Starting;
    }
    fn close(&mut self) -> Delivery {
        match self.viewer {
            Viewer::Open => {
                self.calls.push(Call::Close);
                Delivery::Delivered
            }
            Viewer::Starting => Delivery::Starting,
            Viewer::None => Delivery::NoViewer,
        }
    }
    fn raise_pinned(&mut self, path: &Path) -> PinCheck {
        self.calls.push(Call::RaisePinned(path.to_path_buf()));
        let raised = self.pinned.iter().any(|p| p == path);
        PinCheck { raised, any_open: !self.pinned.is_empty() }
    }
    fn forget(&mut self) {
        self.calls.push(Call::Forget);
        // The pinned window is no longer the Preview this fake models.
        self.viewer = Viewer::None;
    }
    fn adopt(&mut self) {
        self.calls.push(Call::Adopt);
        self.viewer = Viewer::Open;
    }
}

impl Tray for Fake {
    fn notice(&mut self, text: &str) {
        self.calls.push(Call::Notice(text.to_string()));
    }
    fn set_paused(&mut self, _: bool) {}
    fn set_startup(&mut self, _: Option<&str>) {}
    fn open_settings(&mut self) {}
    fn set_theme(&mut self, _choice: qlite::documents::theme::Choice) {}
    fn save_setting(&mut self, change: &qlite::settings::Change) {
        self.calls.push(Call::Save(change.clone()));
    }
    fn push_view(&mut self, key: &'static str, mode: qlite::documents::ViewMode) {
        self.calls.push(Call::PushView(key, mode));
    }
    fn push_page_wheel(&mut self, key: &'static str, on: bool) {
        self.calls.push(Call::PushPageWheel(key, on));
    }
    fn exit(&mut self) {}
}

impl Apply for Fake {
    fn apply_keys(&mut self, keys: &qlite::settings::HookKeys) {
        self.calls.push(Call::Keys(*keys));
    }
    fn send_preview_key(&mut self, key: qlite::hotkey::Hotkey) {
        self.calls.push(Call::PreviewKey(key));
    }
    fn set_debug(&mut self, on: bool) {
        self.calls.push(Call::Debug(on));
    }
    fn show_theme(&mut self, choice: qlite::documents::theme::Choice) {
        self.calls.push(Call::Theme(choice));
    }
}

impl Log for Fake {
    fn debug_on(&self) -> bool {
        self.debug
    }
    fn log(&mut self, entry: Logged<'_>) {
        assert!(self.debug, "a log entry was built with debug mode off");
        self.logged.push(format!("{entry:?}"));
    }
}

fn run(viewer: Viewer, script: Vec<Step>) -> Fake {
    let mut rt = Runtime::new(Fake::new(viewer, script));
    rt.run();
    std::mem::replace(rt.ports_mut(), Fake::new(Viewer::None, vec![]))
}

/// Space with `name` selected.
fn space_on(name: &str) -> [Step; 2] {
    [Step::Selection(Selection::One(file(name))), Step::Key(Key::Space)]
}

fn script<const N: usize>(parts: impl IntoIterator<Item = [Step; N]>) -> Vec<Step> {
    parts.into_iter().flatten().collect()
}

const IDLE: WaitCall = WaitCall { deadline: None, ready: false };

#[test]
fn an_idle_helper_sleeps_with_no_deadline() {
    let f = run(Viewer::None, vec![]);
    assert_eq!(f.waits, vec![IDLE]);
}

#[test]
fn space_starts_a_viewer_then_sleeps_again() {
    let f = run(Viewer::None, script([space_on("a.pdf")]));
    assert_eq!(f.calls, vec![Call::HandOver(file("a.pdf")), Call::Start(file("a.pdf"), false)]);
    assert_eq!(f.waits, vec![IDLE, IDLE]);
}

#[test]
fn space_hands_over_to_an_open_preview() {
    let f = run(Viewer::Open, script([space_on("a.pdf"), space_on("b.pdf")]));
    assert_eq!(f.calls, vec![Call::HandOver(file("a.pdf")), Call::HandOver(file("b.pdf"))]);
}

#[test]
fn the_preview_follows_an_arrow_once_the_selection_settles() {
    let mut s = script([space_on("a.pdf")]);
    s.extend([
        Step::Key(Key::Arrow),
        Step::Repeat, // held: the repeat restarts the pause, longer
        Step::Selection(Selection::One(file("c.pdf"))),
        Step::Wake(Wake::Timeout),
    ]);
    let f = run(Viewer::Open, s);
    assert_eq!(f.calls, vec![Call::HandOver(file("a.pdf")), Call::HandOver(file("c.pdf"))]);
    let first = WaitCall { deadline: Some(FIRST_SETTLE), ready: false };
    let held = WaitCall { deadline: Some(SETTLE), ready: false };
    assert_eq!(f.waits, vec![IDLE, IDLE, first, held, IDLE]);
}

#[test]
fn a_crash_brings_up_the_file_card_without_waiting_for_a_key() {
    let mut s = script([space_on("evil.pdf")]);
    s.push(Step::Wake(Wake::ViewerExited(Some(0xC000_0005))));
    let f = run(Viewer::Open, s);
    assert_eq!(f.calls, vec![Call::HandOver(file("evil.pdf")), Call::Start(file("evil.pdf"), true)]);
}

#[test]
fn a_rust_panic_in_the_viewer_counts_as_a_crash() {
    // panic=abort ends the process with STATUS_STACK_BUFFER_OVERRUN (fail fast).
    assert_eq!(ViewerExit::from_code(Some(0xC000_0409)), ViewerExit::Crashed);
}

#[test]
fn a_viewer_killed_from_outside_is_forgotten_not_reshown() {
    let mut s = script([space_on("a.pdf")]);
    s.push(Step::Wake(Wake::ViewerExited(Some(1))));
    s.push(Step::Viewer(Viewer::None));
    s.extend(space_on("a.pdf"));
    let f = run(Viewer::Open, s);
    // Nothing popped back up; the next Space opens the file afresh.
    assert_eq!(
        f.calls,
        vec![Call::HandOver(file("a.pdf")), Call::HandOver(file("a.pdf")), Call::Start(file("a.pdf"), false)]
    );
}

#[test]
fn exit_codes_tell_a_close_from_a_crash_from_a_kill() {
    assert_eq!(ViewerExit::from_code(Some(0)), ViewerExit::Closed);
    assert_eq!(ViewerExit::from_code(Some(0xC000_00FD)), ViewerExit::Crashed);
    assert_eq!(ViewerExit::from_code(Some(1)), ViewerExit::Killed);
    assert_eq!(ViewerExit::from_code(Some(2)), ViewerExit::Killed);
    assert_eq!(ViewerExit::from_code(None), ViewerExit::Killed);
}

#[test]
fn a_file_for_a_starting_viewer_waits_for_its_ready_signal() {
    let mut s = script([space_on("a.pdf")]);
    s.extend([Step::Viewer(Viewer::Open), Step::Wake(Wake::ViewerReady)]);
    let f = run(Viewer::Starting, s);
    assert_eq!(f.calls, vec![Call::HandOver(file("a.pdf")), Call::HandOver(file("a.pdf"))]);
    let waiting = WaitCall { deadline: Some(HANDOVER_GIVE_UP), ready: true };
    assert_eq!(f.waits, vec![IDLE, waiting, IDLE]);
}

#[test]
fn arrowing_while_the_viewer_starts_delivers_only_where_the_selection_stopped() {
    let mut s = script([space_on("a.pdf")]);
    s.extend([
        Step::Key(Key::Arrow),
        Step::Selection(Selection::One(file("b.pdf"))),
        Step::Wake(Wake::Timeout),
        Step::Key(Key::Arrow),
        Step::Selection(Selection::One(file("c.pdf"))),
        Step::Wake(Wake::Timeout),
        Step::Viewer(Viewer::Open),
        Step::Wake(Wake::ViewerReady),
    ]);
    let f = run(Viewer::Starting, s);
    let delivered: Vec<_> = f.calls.iter().filter(|c| matches!(c, Call::HandOver(_))).collect();
    assert_eq!(delivered.last(), Some(&&Call::HandOver(file("c.pdf"))));
    assert!(!f.calls.iter().any(|c| matches!(c, Call::Start(..))), "{:?}", f.calls);
    assert_eq!(f.waits.last(), Some(&IDLE));
}

#[test]
fn a_stale_ready_signal_keeps_waiting() {
    let mut s = script([space_on("a.pdf")]);
    s.extend([Step::Wake(Wake::ViewerReady), Step::Viewer(Viewer::Open), Step::Wake(Wake::ViewerReady)]);
    let f = run(Viewer::Starting, s);
    assert_eq!(f.calls.len(), 3, "{:?}", f.calls);
    // The deadline does not restart: still the first give-up time.
    assert_eq!(f.waits[2], WaitCall { deadline: Some(HANDOVER_GIVE_UP), ready: true });
}

#[test]
fn a_viewer_that_dies_while_starting_hands_the_file_to_a_fresh_one() {
    let mut s = script([space_on("a.pdf")]);
    s.extend([Step::Viewer(Viewer::None), Step::Wake(Wake::ViewerExited(Some(0)))]);
    let f = run(Viewer::Starting, s);
    assert_eq!(f.calls, vec![Call::HandOver(file("a.pdf")), Call::Start(file("a.pdf"), false)]);
}

#[test]
fn a_viewer_that_never_gets_ready_is_given_up_on() {
    let mut s = script([space_on("a.pdf")]);
    s.push(Step::Wake(Wake::Timeout));
    let f = run(Viewer::Starting, s);
    assert_eq!(f.calls, vec![Call::HandOver(file("a.pdf")), Call::Start(file("a.pdf"), false)]);
    assert_eq!(f.waits.last(), Some(&IDLE));
}

#[test]
fn escape_while_the_viewer_starts_closes_it_once_ready() {
    let mut s = script([space_on("a.pdf")]);
    s.extend([Step::Key(Key::Escape), Step::Viewer(Viewer::Open), Step::Wake(Wake::ViewerReady)]);
    let f = run(Viewer::Starting, s);
    assert_eq!(f.calls, vec![Call::HandOver(file("a.pdf")), Call::Close]);
    assert_eq!(f.waits.last(), Some(&IDLE));
}

#[test]
fn a_close_still_waiting_when_the_wait_gives_up_is_tried_once_more() {
    let mut s = script([space_on("a.pdf")]);
    s.extend([Step::Key(Key::Escape), Step::Viewer(Viewer::Open), Step::Wake(Wake::Timeout)]);
    let f = run(Viewer::Starting, s);
    assert_eq!(f.calls, vec![Call::HandOver(file("a.pdf")), Call::Close]);
}

#[test]
fn nothing_is_logged_while_debug_mode_is_off() {
    // The fake's `log` panics if called with debug off.
    run(Viewer::Open, script([space_on("a.pdf")]));
}

#[test]
fn debug_mode_logs_events_and_actions() {
    let mut fake = Fake::new(Viewer::Open, script([space_on("a.pdf")]));
    fake.script.push_back(Step::Wake(Wake::ViewerExited(Some(0))));
    fake.debug = true;
    let mut rt = Runtime::new(fake);
    rt.run();
    let logged = &rt.ports().logged;
    assert!(logged.iter().any(|l| l.starts_with("Event(Key(Space))")), "{logged:?}");
    assert!(logged.iter().any(|l| l.starts_with("Action(Show(")), "{logged:?}");
}

/// The fake gets a pinned window showing `name`.
fn pin(f: &mut Fake, name: &str) {
    f.pinned.push(file(name));
}

#[test]
fn pinning_stops_watching_and_the_next_space_starts_a_fresh_viewer() {
    let mut s = script([space_on("a.pdf")]);
    s.push(Step::Wake(Wake::Event(Event::PreviewPinned)));
    s.extend(space_on("b.pdf"));
    let mut f = Fake::new(Viewer::Open, s);
    pin(&mut f, "a.pdf");
    let mut rt = Runtime::new(f);
    rt.run();
    assert_eq!(
        rt.ports().calls,
        vec![
            Call::HandOver(file("a.pdf")),
            Call::Forget,
            Call::RaisePinned(file("b.pdf")),
            Call::HandOver(file("b.pdf")),
            Call::Start(file("b.pdf"), false),
        ]
    );
}

#[test]
fn space_on_a_pinned_file_brings_its_window_forward_instead_of_a_duplicate() {
    let mut s = script([space_on("a.pdf")]);
    s.push(Step::Wake(Wake::Event(Event::PreviewPinned)));
    s.extend(space_on("a.pdf"));
    let mut f = Fake::new(Viewer::Open, s);
    pin(&mut f, "a.pdf");
    let mut rt = Runtime::new(f);
    rt.run();
    assert_eq!(rt.ports().calls, vec![Call::HandOver(file("a.pdf")), Call::Forget, Call::RaisePinned(file("a.pdf"))]);
}

#[test]
fn an_unpinned_window_that_becomes_the_preview_is_watched_again() {
    let s = vec![
        Step::Wake(Wake::Event(Event::PreviewPinned)),
        Step::Wake(Wake::Event(Event::PreviewUnpinned(file("a.pdf")))),
        Step::Key(Key::Escape),
    ];
    let f = run(Viewer::None, s);
    assert_eq!(f.calls, vec![Call::Forget, Call::Adopt, Call::Close]);
}

#[test]
fn a_refused_pin_says_so_on_the_tray_every_time() {
    let s = vec![Step::Wake(Wake::Event(Event::PinRefused)), Step::Wake(Wake::Event(Event::PinRefused))];
    let f = run(Viewer::Open, s);
    let notice = Call::Notice(qlite::helper::PIN_LIMIT_NOTICE.to_string());
    assert_eq!(f.calls, vec![notice.clone(), notice]);
}

#[test]
fn clicks_are_watched_only_while_a_preview_is_open() {
    let mut s = script([space_on("a.pdf")]);
    s.push(Step::Key(Key::Escape));
    let f = run(Viewer::Open, s);
    assert_eq!(f.clicks, vec![true, false]);
}

#[test]
fn a_click_moves_the_preview_once_the_selection_settles() {
    let mut s = script([space_on("a.pdf")]);
    s.extend([Step::Key(Key::Click), Step::Selection(Selection::One(file("b.pdf"))), Step::Wake(Wake::Timeout)]);
    let f = run(Viewer::Open, s);
    assert_eq!(f.calls, vec![Call::HandOver(file("a.pdf")), Call::HandOver(file("b.pdf"))]);
    let settle = WaitCall { deadline: Some(SETTLE), ready: false };
    assert_eq!(f.waits, vec![IDLE, IDLE, settle, IDLE]);
}

#[test]
fn pinning_stops_watching_clicks_and_a_closed_viewer_does_too() {
    let mut s = script([space_on("a.pdf")]);
    s.push(Step::Wake(Wake::Event(Event::PreviewPinned)));
    let f = run(Viewer::Open, s);
    assert_eq!(f.clicks, vec![true, false]);

    let mut s = script([space_on("a.pdf")]);
    s.push(Step::Wake(Wake::ViewerExited(Some(0))));
    let f = run(Viewer::Open, s);
    assert_eq!(f.clicks, vec![true, false]);
}

#[test]
fn after_one_give_up_a_viewer_that_never_starts_stops_delaying_previews() {
    // Something keeps the Viewer mutex alive with no Viewer behind it (a process Windows
    // can't finish ending). The first Space waits it out once; later ones don't wait.
    let mut s = script([space_on("a.pdf")]);
    s.push(Step::Wake(Wake::Timeout));
    // The Viewer the Helper started opens, then is closed and exits.
    s.extend([Step::Viewer(Viewer::Open), Step::Key(Key::Escape)]);
    s.extend([Step::Viewer(Viewer::Starting), Step::Wake(Wake::ViewerExited(Some(0)))]);
    s.extend(space_on("b.pdf"));
    let f = run(Viewer::Starting, s);
    let starts: Vec<_> = f.calls.iter().filter(|c| matches!(c, Call::Start(..))).collect();
    assert_eq!(starts, vec![&Call::Start(file("a.pdf"), false), &Call::Start(file("b.pdf"), false)], "{:?}", f.calls);
    assert_eq!(f.waits.last(), Some(&IDLE), "b.pdf started at once");
}

#[test]
fn a_viewer_the_helper_just_started_is_still_waited_for_after_a_give_up() {
    let mut s = script([space_on("a.pdf")]);
    s.push(Step::Wake(Wake::Timeout));
    // Before the fresh Viewer has a window, the next file waits for it rather than
    // starting another.
    s.extend(space_on("b.pdf"));
    s.extend([Step::Viewer(Viewer::Open), Step::Wake(Wake::ViewerReady)]);
    let f = run(Viewer::Starting, s);
    let starts = f.calls.iter().filter(|c| matches!(c, Call::Start(..))).count();
    assert_eq!(starts, 1, "{:?}", f.calls);
    assert_eq!(f.calls.last(), Some(&Call::HandOver(file("b.pdf"))));
}

#[test]
fn a_viewers_settings_changes_reach_the_file_in_order() {
    use qlite::documents::ViewMode;
    use qlite::settings::{Change, WindowRect};
    let view = Change::View("tiff", ViewMode::Fit);
    let place = Change::Window(WindowRect { x: 5, y: 6, width: 700, height: 500 });
    let f = run(Viewer::Open, vec![Step::Wake(Wake::Event(Event::SaveSetting(view.clone()))), Step::Wake(Wake::Event(Event::SaveSetting(place.clone())))]);
    assert_eq!(f.calls, vec![Call::Save(view), Call::PushView("tiff", ViewMode::Fit), Call::Save(place)]);
}

#[test]
fn a_fill_fit_change_in_the_settings_file_reaches_the_open_previews_once() {
    use qlite::documents::ViewMode;
    use qlite::settings::Settings;
    let loaded = |text: &str| Step::Wake(Wake::Event(Event::SettingsLoaded(Settings::parse(text))));
    let f = run(
        Viewer::Open,
        vec![
            loaded(""),
            // The settings window saved: only what changed is sent.
            loaded("[view]\npdf = \"fit\"\n"),
            loaded("[view]\npdf = \"fit\"\n"),
            // Back to the default.
            loaded(""),
        ],
    );
    assert_eq!(f.calls, vec![Call::PushView("pdf", ViewMode::Fit), Call::PushView("pdf", ViewMode::Fill)]);
}

#[test]
fn a_page_wheel_switch_in_the_settings_file_reaches_the_open_previews_once() {
    use qlite::settings::Settings;
    let loaded = |text: &str| Step::Wake(Wake::Event(Event::SettingsLoaded(Settings::parse(text))));
    let on = "[wheel_turns_pages]\npptx = true\n";
    let f = run(Viewer::Open, vec![loaded(""), loaded(on), loaded(on), loaded("")]);
    assert_eq!(f.calls, vec![Call::PushPageWheel("pptx", true), Call::PushPageWheel("pptx", false)]);
}

#[test]
fn a_settings_reload_reaches_only_the_ports_for_what_changed() {
    use qlite::documents::theme::Choice;
    use qlite::settings::Settings;
    let mut rt = Runtime::new(Fake::new(Viewer::None, vec![]));
    let text = "[keys]\npreview = \"ctrl+space\"\n[view]\ntheme = \"dark\"\n";
    let loaded = Settings::parse(text);
    let keys = loaded.settings.keys();
    rt.handle(Event::SettingsLoaded(loaded.clone()));
    rt.handle(Event::SettingsLoaded(loaded));
    let key = qlite::hotkey::Hotkey::parse("ctrl+space").unwrap();
    assert_eq!(rt.ports().calls, vec![Call::Keys(keys), Call::PreviewKey(key), Call::Theme(Choice::Dark)]);
}

fn request(how: qlite::handover::How, name: &str) -> Step {
    use qlite::preview_request::{Asker, PreviewRequest};
    Step::Wake(Wake::Event(Event::Asked(
        Asker::CommandLine,
        PreviewRequest::File { how, path: file(name), host: Some("theme=dark".into()) },
    )))
}

fn close_request() -> Step {
    use qlite::preview_request::{Asker, PreviewRequest};
    Step::Wake(Wake::Event(Event::Asked(Asker::CommandLine, PreviewRequest::Close)))
}

#[test]
fn a_close_sent_while_the_viewer_starts_closes_it_once_ready() {
    use qlite::handover::How;
    let f = run(
        Viewer::None,
        vec![request(How::Toggle, "a.txt"), close_request(), Step::Viewer(Viewer::Open), Step::Wake(Wake::ViewerReady)],
    );
    assert_eq!(f.calls, vec![Call::HandOver(file("a.txt")), Call::Start(file("a.txt"), false), Call::Close]);
}

#[test]
fn a_switch_sent_while_the_viewer_starts_reaches_it_with_its_host() {
    use qlite::handover::How;
    let f = run(
        Viewer::None,
        vec![request(How::Toggle, "a.txt"), request(How::Switch, "b.txt"), Step::Viewer(Viewer::Open), Step::Wake(Wake::ViewerReady)],
    );
    assert_eq!(f.calls.last(), Some(&Call::HandOver(file("b.txt"))));
    assert!(f.hosts.iter().all(|h| h.as_deref() == Some("theme=dark")), "{:?}", f.hosts);
}
