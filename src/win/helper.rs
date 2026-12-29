//! The Helper (formerly qlited.exe), Win32 side: Space on a file in Explorer, the desktop or an Open/Save dialog previews it.
//!
//! Every decision is in `qlite::helper`, and its loop, settle timer, Viewer watch and
//! hand-over are in `qlite::helper::runtime`. This file only implements the runtime's ports:
//! - a low-level keyboard hook runs `hook_wants` (cheap, never blocks, never swallows a key)
//!   and posts the key to the worker thread's inbox;
//! - the worker thread (COM apartment) runs the runtime. Its one wait is a
//!   `WaitForMultipleObjects` on the inbox's event, the watched Viewer's process handle and,
//!   while a file waits for a starting Viewer, the Viewer-ready event. No polling: an idle
//!   Helper is woken by nothing;
//! - the tray icon (`super::tray`) posts menu picks to the same inbox and shows notices;
//! - a message-only window on the hook thread takes the Viewers' pin reports (pinned,
//!   unpinned, pin refused) and posts them to the same inbox.

use std::{
    os::windows::io::IntoRawHandle,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU64, Ordering},
        mpsc, OnceLock,
    },
    time::{Duration, Instant},
};

use qlite::ui_cell::UiCell;
use qlite::file_dialog::{address, item_in_any, Address};
use qlite::debug::{Event as DebugEvent, KeyFocus};
use qlite::documents::theme::Choice;
use qlite::handover::{How, PREVIEW_REQUEST, REQUEST_WINDOW_CLASS};
use qlite::preview_request::{Asker, PreviewRequest};
use super::container::Delivered;
use qlite::launch::{self, Kind, Launch, Plan, Reason, Security};
use qlite::handover::{ViewerExit, HELPER_WINDOW_CLASS, RAISE_IF_SHOWING, VIEWER_MUTEX};
use qlite::helper::intake::{self, Request};
use qlite::helper::runtime::{Apply, Clock, Delivery, Inbox, Log, Logged, Runtime, Shell, Tray, ViewerProcess, Wake};
use qlite::file_managers::{spec, FileManager, Read};
use qlite::helper::{hook_check, keep_from_app, Event, HeldKey, HookCheck, Key, Modifiers, PinCheck, PressFor, SeenModifiers, Selection, TrayCommand, HELPER_MUTEX};
use qlite::hotkey::Hotkey;
use qlite::settings::PressMode;
use windows::{
    core::{Interface, GUID, VARIANT},
    Win32::{
        Foundation::{CloseHandle, BOOL, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, WAIT_OBJECT_0, WAIT_TIMEOUT, WPARAM},
        System::{
            Com::*,
            LibraryLoader::GetModuleHandleW,
            Threading::{
                CreateEventW, GetExitCodeProcess, OpenProcess, SetEvent, TerminateProcess, WaitForMultipleObjects,
                WaitForSingleObject, INFINITE, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
            },
        },
        UI::{Accessibility::*, Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
    },
};
use windows::Win32::System::Ole::{ReleaseStgMedium, CF_HDROP};

use super::{copy_path, debug, file_managers, instance as win_instance, quicklook_pipe, self_watch, tray};

/// The inbox's sending end: the hook thread and the tray post here.
static TX: OnceLock<mpsc::Sender<Event>> = OnceLock::new();
/// The inbox's auto-reset event (a raw HANDLE), set after each send so the worker wakes.
static INBOX_EVENT: OnceLock<isize> = OnceLock::new();
/// The hook thread's message-only window (a raw HWND): Viewers' pin reports arrive there, and
/// the worker asks it to hook or unhook the mouse.
static PIN_WINDOW: OnceLock<isize> = OnceLock::new();
/// The low-level mouse hook (a raw HHOOK; 0 = none), set and read on the hook thread only.
static MOUSE_HOOK: AtomicIsize = AtomicIsize::new(0);
/// The preview key from the settings file ([`Hotkey::pack`]), set before the hook is installed
/// and again whenever the settings window saves.
static PREVIEW_KEY: AtomicU32 = AtomicU32::new(vk_space_packed());
/// `[keys] press`: whether letting the preview key go closes the Preview, as the place in
/// [`PressMode::ALL`].
static PRESS_MODE: AtomicU32 = AtomicU32::new(0);
/// `[apps] space_to_app`: plain Space also reaches the apps qlite keeps it from
/// ([`qlite::file_managers::Spec::keeps_space`]).
static SPACE_TO_APP: AtomicBool = AtomicBool::new(false);
qlite::distinct! { u32;
    /// Posted to [`PIN_WINDOW`]: WPARAM 1 hooks the mouse, 0 unhooks it.
    const WM_WATCH_CLICKS = WM_APP + 2;
}

const fn vk_space_packed() -> u32 {
    qlite::hotkey::vk::SPACE as u32
}

/// `[keys] press`, as last applied.
fn press_mode() -> PressMode {
    PressMode::ALL.get(PRESS_MODE.load(Ordering::Relaxed) as usize).copied().unwrap_or_default()
}

/// The `[keys]` and `[apps]` values the hook and the shell side go by.
fn apply_hook_settings(k: &qlite::settings::HookKeys) {
    PREVIEW_KEY.store(k.preview_key.pack(), Ordering::Relaxed);
    PRESS_MODE.store(k.press as u32, Ordering::Relaxed);
    SPACE_TO_APP.store(k.space_to_app, Ordering::Relaxed);
    file_managers::enable(k.apps);
    quicklook_pipe::enable(k.apps.on(FileManager::QuickLookApps), post);
}

/// The settings window saved: read the file again, off the hook thread (a slow profile
/// folder must never hold up a key press). The worker then applies what changed (see
/// `qlite::helper`'s `SettingsLoaded`) and tells the open Previews.
fn reload_settings() {
    let _ = qlite::threads::spawn("reload-settings", || {
        let was = qlite::lang::in_use();
        let loaded = super::load_settings();
        if qlite::lang::in_use() != was {
            tray::refresh_tip();
        }
        set_sandbox(&loaded.settings);
        super::container::set_trusted(loaded.settings.trusted_servers.clone());
        post(Event::SettingsLoaded(loaded));
    });
}

/// `[security] sandbox`, as last read: Viewers are then started at low integrity.
static SANDBOX: AtomicBool = AtomicBool::new(false);
/// `[security] container`, as last read: Viewers are then started in an AppContainer
/// (`container`), with the sandbox on.
static CONTAINER: AtomicBool = AtomicBool::new(false);
/// `[security] container_only`, as last read: the container or nothing.
static CONTAINER_ONLY: AtomicBool = AtomicBool::new(false);

fn set_sandbox(settings: &qlite::settings::Settings) {
    let (on, container, only) = (settings.sandbox, settings.container, settings.container_only);
    SANDBOX.store(on, Ordering::Relaxed);
    CONTAINER.store(container, Ordering::Relaxed);
    CONTAINER_ONLY.store(only, Ordering::Relaxed);
    super::container::reset();
    if (on && container) || only {
        super::container::prepare();
    }
}

/// The kind of Viewer to start next, and why.
fn launch_plan() -> Plan {
    launch::plan(Security {
        sandbox: SANDBOX.load(Ordering::Relaxed),
        container: CONTAINER.load(Ordering::Relaxed),
        container_only: CONTAINER_ONLY.load(Ordering::Relaxed),
        container_works: super::container::usable(),
    })
}

/// When the last "Look up on VirusTotal" was accepted, in ms of [`Instant`] time since the
/// first one (plus 1, so 0 means never).
static LAST_LOOK_UP: AtomicU64 = AtomicU64::new(0);
/// The least time between two accepted look-ups.
const LOOK_UP_GAP_MS: u64 = 2000;

/// Opens `url` on a thread of its own (starting a browser can be slow), unless one was
/// opened less than [`LOOK_UP_GAP_MS`] ago. On the hook's thread: takes no locks.
fn look_up(url: String) -> bool {
    static START: OnceLock<Instant> = OnceLock::new();
    let now = START.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1;
    let last = LAST_LOOK_UP.load(Ordering::Relaxed);
    // A look-up that comes too soon is dropped but answered yes: a no would send the Viewer
    // to open the page itself.
    if (last != 0 && now.saturating_sub(last) < LOOK_UP_GAP_MS) || LAST_LOOK_UP.compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed).is_err() {
        return true;
    }
    // ShellExecute needs more than the usual small stack.
    std::thread::Builder::new().name("look-up".into()).stack_size(256 << 10).spawn(move || super::update::open_url(&url)).is_ok()
}

/// Posts an event to the worker thread. Cheap enough for the hook: a channel send and one
/// `SetEvent`.
fn post(event: Event) {
    if let (Some(tx), Some(&h)) = (TX.get(), INBOX_EVENT.get()) {
        if tx.send(event).is_ok() {
            unsafe {
                let _ = SetEvent(HANDLE(h as *mut _));
            }
        }
    }
}

/// How long a restarted Helper keeps trying for the single-instance lock once the old one has
/// exited (or when it can't wait for it by process id).
const RESTART_CLAIM_WAIT: Duration = Duration::from_secs(5);
/// The same when the old Helper's process couldn't be opened, so its exit can't be waited for.
const RESTART_CLAIM_WAIT_BLIND: Duration = Duration::from_secs(10);

/// Waits for process `pid` to end, however long that takes. False if it can't be opened (it
/// is gone already, or not ours to wait for).
fn wait_for_exit(pid: u32) -> bool {
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) else { return false };
        let _ = WaitForSingleObject(h, INFINITE);
        let _ = CloseHandle(h);
        true
    }
}

/// [`win_instance::claim`] for [`HELPER_MUTEX`]. A restarted Helper (`--restart <pid>`) first
/// waits for the old Helper's process to exit, with no deadline while it lives, then tries
/// again every 50 ms for [`RESTART_CLAIM_WAIT`]. With no pid, or one it can't open, it just
/// tries for [`RESTART_CLAIM_WAIT_BLIND`]: its parent starts it before it exits, so the lock is
/// held for a moment longer. A handle to a mutex someone else holds is closed between tries,
/// or this one would keep the lock alive after the old Helper is gone.
fn claim_helper(restart: Option<Option<u32>>) -> (Option<HANDLE>, bool) {
    let waited = restart.flatten().is_some_and(wait_for_exit);
    let wait = if waited { RESTART_CLAIM_WAIT } else { RESTART_CLAIM_WAIT_BLIND };
    let deadline = Instant::now() + wait;
    loop {
        let (handle, existed) = win_instance::claim(HELPER_MUTEX);
        if !existed || restart.is_none() || Instant::now() > deadline {
            return (handle, existed);
        }
        if let Some(h) = handle {
            win_instance::release(h);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The Helper's exit, for `self_watch` to call once the new one is up.
/// The administrator's file changed: read the settings again, and move to the other copy if
/// the test users list now says so.
fn admin_changed() {
    reload_settings();
    super::test_copy::check(exit_for_restart);
}

/// The administrator's file written again unchanged: only the test users list is looked at
/// again (one held read; nothing starts unless this user is due to move).
fn admin_touched() {
    super::test_copy::check(exit_for_restart);
}

fn exit_for_restart() {
    post(Event::Tray(TrayCommand::Exit));
}

pub fn run() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let restarted = qlite::cli::restart_flag(&args);
    // The file this Helper started from, looked at before anything else can change it.
    let started_from = self_watch::started_from();
    // One Helper per user session: a second qlite.exe just exits.
    let (_mutex, already_running) = claim_helper(restarted.then(|| qlite::cli::restart_pid(&args)));
    if already_running {
        if restarted {
            debug::emit(|| DebugEvent::RestartGaveUp);
        }
        return;
    }
    // Update now's sign that this is the user's own update, whose `.old` files go once this
    // Helper is up: read now, while the settings window is still waiting for the Helper's
    // window (made below).
    let clean_old = restarted && win_instance::held(qlite::update_cleanup::INTENT);

    let Ok(inbox_event) = (unsafe { CreateEventW(None, false, false, None) }) else {
        debug::emit(|| DebugEvent::InboxEventFailed);
        return;
    };
    let _ = INBOX_EVENT.set(inbox_event.0 as isize);
    // The staging folders' spellings, worked out here once so the hook thread never does it.
    let _ = super::copy_out::plausible_roots();
    let (tx, rx) = mpsc::channel::<Event>();
    let _ = TX.set(tx);
    // The icon exists before the worker starts, so even a notice at start has somewhere to go.
    tray::create(post);

    // Debug mode: the Helper's own numbers once a minute (its 5 MB idle budget).
    debug::heartbeat(Duration::from_secs(60));

    // Settings are read at start, and again when the settings window saves (a Viewer reads
    // its own on open). The key is needed before the hook goes in.
    let loaded = super::load_settings();
    set_sandbox(&loaded.settings);
    super::container::set_trusted(loaded.settings.trusted_servers.clone());
    // Older versions left the log folder writable at low integrity; one check once it isn't.
    super::sandbox::restore_folder();
    super::decoder_broker::start();
    apply_hook_settings(&loaded.settings.keys());
    let key_name = loaded.settings.preview_key.name();
    debug::emit(|| DebugEvent::PreviewKey { name: &key_name });

    // Worker thread owns COM (STA). The hook thread must never block on the shell.
    let inbox_event = inbox_event.0 as isize;
    let worker = qlite::threads::spawn("worker", move || unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let ports = Win32 {
            rx,
            inbox_event: HANDLE(inbox_event as *mut _),
            ready_event: win_instance::ready_event(),
            viewer: None,
        };
        let mut runtime = Runtime::new(ports);
        tray::set_theme(loaded.settings.theme);
        runtime.handle(Event::SettingsLoaded(loaded));
        if tray::quicklook_running() {
            runtime.handle(Event::QuickLookRunning);
        }
        runtime.run();
    });
    if worker.is_err() {
        return; // no thread to do the work on: end rather than sit in the tray doing nothing
    }

    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).map(Into::into).unwrap_or_default();
        create_pin_window(hinst);
        create_request_window(hinst);
        // Foreground changes, to say once when a switched-on file manager runs as
        // administrator (the keyboard hook never hears from it then). Out of context, so it
        // runs on this thread's message loop and loads nothing into other processes.
        let _foreground = SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(foreground_changed),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        );
        check_elevated(GetForegroundWindow());
        let _hook = match SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), hinst, 0) {
            Ok(h) => {
                debug::emit(|| DebugEvent::HookInstalled);
                // Up and running: after the user's own update its `.old` files can go now.
                if clean_old {
                    // (`start` ignores an exe folder that couldn't be found.)
                    qlite::update_cleanup::start(super::exe_dir());
                }
                // And from now on, follow qlite.exe if it is replaced.
                self_watch::start(exit_for_restart, started_from);
                // On a shared host with a test copy: move to the copy this user belongs on.
                super::test_copy::check(exit_for_restart);
                // And the administrator's settings file, so its changes reach this user live.
                super::admin_watch::start(admin_changed, admin_touched);
                h
            }
            Err(e) => {
                debug::emit(|| DebugEvent::HookFailed { error: &e });
                return;
            }
        };
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

extern "system" fn foreground_changed(_: HWINEVENTHOOK, _: u32, hwnd: HWND, _: i32, _: i32, _: u32, _: u32) {
    check_elevated(hwnd);
}

/// Tells the worker if `fg` is a switched-on file manager (not Explorer and the rest, which
/// are part of Windows) running as administrator. The worker says so once per Helper run.
fn check_elevated(fg: HWND) {
    if fg.0.is_null() {
        return;
    }
    let manager = file_managers::manager(fg, &file_managers::class_of(fg));
    if let Some(m) = manager.filter(|m| spec(*m).setting.is_some()) {
        if file_managers::elevated_beyond_us(fg) {
            post(Event::ElevatedApp(m));
        }
    }
}

/// The message-only window Viewers send their pin reports to (`qlite::handover`). It lives on
/// the hook thread, whose message loop already runs, and only forwards to the inbox.
unsafe fn create_pin_window(hinst: HINSTANCE) {
    if let Some(h) = message_window(hinst, HELPER_WINDOW_CLASS, pin_window_proc) {
        let _ = PIN_WINDOW.set(h.0 as isize);
        // Viewers run at low integrity when sandboxed, and Windows drops WM_COPYDATA sent
        // to a window of a higher-integrity process unless that window allows it.
        let _ = windows::Win32::UI::WindowsAndMessaging::ChangeWindowMessageFilterEx(
            h,
            WM_COPYDATA,
            windows::Win32::UI::WindowsAndMessaging::MSGFLT_ALLOW,
            None,
        );
    }
}

/// The message-only window the command line sends its requests to (`qlite::preview_request`).
/// Never let low integrity in here, as the window above does: a request names any file, and a
/// contained Viewer is handed the file it is to show. Windows only keeps low integrity out
/// while UAC is on, so without it there is no such window and the command line goes to the
/// Preview itself.
unsafe fn create_request_window(hinst: HINSTANCE) {
    if super::trust::uac_on() {
        message_window(hinst, REQUEST_WINDOW_CLASS, request_window_proc);
    }
}

unsafe fn message_window(
    hinst: HINSTANCE,
    class: &str,
    proc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
) -> Option<HWND> {
    let class: Vec<u16> = class.encode_utf16().chain(Some(0)).collect();
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(proc),
        hInstance: hinst,
        lpszClassName: windows::core::PCWSTR(class.as_ptr()),
        ..Default::default()
    };
    RegisterClassExW(&wc);
    let name = windows::core::PCWSTR(class.as_ptr());
    CreateWindowExW(WINDOW_EX_STYLE(0), name, windows::core::PCWSTR::null(), WINDOW_STYLE(0), 0, 0, 0, 0, HWND_MESSAGE, None, hinst, None).ok()
}

unsafe extern "system" fn request_window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_COPYDATA {
        let request = match win_instance::received(lparam) {
            Some((PREVIEW_REQUEST, Some(data))) => PreviewRequest::decode(&data.to_string_lossy()),
            _ => None,
        };
        let taken = request.is_some();
        if let Some(request) = request {
            post(Event::Asked(Asker::CommandLine, request));
        }
        return LRESULT(taken as isize);
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe extern "system" fn pin_window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_WATCH_CLICKS {
        unsafe { set_mouse_hook(wparam.0 != 0) };
        return LRESULT(0);
    }
    if msg == WM_COPYDATA {
        // A sandboxed Viewer, or anything else at low integrity, may have sent it: the inbox
        // decides what it may cause (`qlite::helper::intake`).
        let Some((tag, data)) = (unsafe { win_instance::received(lparam) }) else { return LRESULT(0) };
        let data = data.map(|d| d.to_string_lossy().into_owned());
        let handled = match intake::read(intake::Window::Helper, tag, data.as_deref()) {
            // The settings window saved the file (it writes it itself: see `settings_window`).
            Some(Request::ReloadSettings) => {
                reload_settings();
                true
            }
            // "Copy to..." in an archive's listing: only its spelling is checked here (no file
            // is touched); the worker does the rest and answers the Viewer when it is done or
            // refused.
            Some(Request::CopyOut(req)) => {
                let ok = super::copy_out::plausible(&req);
                if ok {
                    post(Event::CopyOut(req));
                }
                ok
            }
            // A program card's "Look up on VirusTotal", opened off this (the keyboard hook's)
            // thread, since starting a browser can be slow.
            Some(Request::LookUp(url)) => look_up(url),
            // Pin reports and settings saves: the work happens on the worker, never on this
            // (the keyboard hook's) thread.
            Some(Request::Event(e)) => {
                post(e);
                true
            }
            // Copy text from a Viewer in an AppContainer.
            Some(Request::CopyText(text)) => super::viewer::clipboard(hwnd, &text),
            // The title bar's Open: only the file this Helper handed that Preview.
            Some(Request::OpenFile(req)) => super::open_file::requested(req),
            Some(Request::SpawnDecoder(_) | Request::SpawnPlayer(_) | Request::File(_)) | None => false,
        };
        return LRESULT(handled as isize);
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Hooks or unhooks the mouse, on the hook thread (a low-level hook runs on the thread that
/// set it, through that thread's message loop). Hooked only while a Preview follows the
/// selection, so an idle Helper sees no mouse input at all.
unsafe fn set_mouse_hook(on: bool) {
    let current = MOUSE_HOOK.load(Ordering::Relaxed);
    if on && current == 0 {
        let hinst: HINSTANCE = GetModuleHandleW(None).map(Into::into).unwrap_or_default();
        if let Ok(h) = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), hinst, 0) {
            MOUSE_HOOK.store(h.0 as isize, Ordering::Relaxed);
        }
    } else if !on && current != 0 {
        let _ = UnhookWindowsHookEx(HHOOK(current as *mut _));
        MOUSE_HOOK.store(0, Ordering::Relaxed);
    }
}

/// Every mouse event passes through here while hooked, so all but a left button release
/// return at once. A release over an items view (Explorer, the desktop, an Open/Save dialog)
/// is a click that may have moved the selection: the Preview follows it like an arrow, once
/// the selection has settled, by asking the shell as it does for arrows.
extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if code >= 0 && wparam.0 as u32 == WM_LBUTTONUP {
            // The window under the cursor, not the focus: a low-level hook runs before the
            // click reaches Explorer, so the focus may not have moved there yet.
            let m = &*(lparam.0 as *const MSLLHOOKSTRUCT);
            let under = WindowFromPoint(m.pt);
            if !under.0.is_null() {
                let (focus, fg, focused) = file_managers::focus(GetAncestor(under, GA_ROOT), under);
                let mods = modifiers();
                let check = hook_check(Key::Click, mods, focus);
                debug::emit_later(|| DebugEvent::Key {
                    key: Key::Click,
                    waited_ms: waited_ms(m.time),
                    focus: Some(KeyFocus { check, foreground: &fg, focus: &focused, modifier: mods.any() }),
                });
                if check == HookCheck::Wanted {
                    post(Event::Key(Key::Click));
                }
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }
}

/// The runtime's ports, on the worker thread.
struct Win32 {
    rx: mpsc::Receiver<Event>,
    inbox_event: HANDLE,
    ready_event: Option<HANDLE>,
    /// The Viewer last started or handed a file.
    viewer: Option<Watched>,
}

/// A Viewer the Helper watches: its process id, a handle to wait on, and the kind it runs as
/// (as started, or looked up once for one the Helper didn't start).
#[derive(Clone, Copy)]
struct Watched {
    pid: u32,
    process: HANDLE,
    kind: Kind,
    ran: Ran,
}

/// Whether a Viewer's own code started (so it can't have failed to load).
#[derive(Clone, Copy)]
enum Ran {
    /// The event it sets as its code starts (one the Helper started in the container).
    Event(HANDLE),
    /// It has a window, so it ran.
    Yes,
    /// Not known and not needed (not in the container).
    Unknown,
}

impl Watched {
    fn ran(&self) -> bool {
        match self.ran {
            Ran::Event(h) => (unsafe { WaitForSingleObject(h, 0) }) == WAIT_OBJECT_0,
            Ran::Yes => true,
            Ran::Unknown => false,
        }
    }

    fn close(self) {
        unsafe {
            let _ = CloseHandle(self.process);
            if let Ran::Event(h) = self.ran {
                let _ = CloseHandle(h);
            }
        }
    }
}

impl Win32 {
    /// Watches this Viewer process from now on (and stops watching the previous one).
    fn watch(&mut self, pid: u32, process: HANDLE, kind: Kind, ran: Ran) {
        if let Some(old) = self.viewer.replace(Watched { pid, process, kind, ran }) {
            old.close();
        }
    }

    /// Whether a Viewer with no window yet is on its way. It holds the mutex before its window
    /// exists (one in the AppContainer, in that container's own namespace), but only some
    /// milliseconds after its process starts. Until then the process this Helper started says
    /// so: a close sent right after Space would otherwise find nothing to close, and the
    /// Preview would come up and stay.
    fn viewer_coming(&self) -> bool {
        let running = |w: &Watched| unsafe { WaitForSingleObject(w.process, 0) } == WAIT_TIMEOUT;
        self.viewer.as_ref().is_some_and(running)
            || win_instance::held(VIEWER_MUTEX)
            || super::container::held_in_container(VIEWER_MUTEX)
    }

    /// The kind the Viewer `pid` runs as: as recorded when it is the one watched, else looked
    /// up (a few microseconds).
    fn kind_of(&self, pid: u32) -> Kind {
        match self.viewer {
            Some(w) if w.pid == pid => w.kind,
            _ if super::container::is_contained(pid) => Kind::Contained,
            _ => Kind::Low,
        }
    }

    /// Starts a Viewer of `plan`'s kind for `path`: its process id and handle, or why not.
    /// `texts` are the settings' text for a Viewer in the container ([`container_texts`]).
    fn start_kind(
        &self,
        plan: Plan,
        exe: &Path,
        args: &[&std::ffi::OsStr],
        base: &Launch,
        texts: Option<&(String, Option<String>)>,
        path: &Path,
        host: Option<&str>,
    ) -> Result<(u32, HANDLE, Ran), (Reason, String)> {
        // Held from making the inheritable handles (the log's, and the container's) until the
        // Viewer exists and they are closed.
        let spawning = super::low_spawn::spawn_lock();
        match plan.kind {
            Kind::Plain => {
                let mut cmd = Command::new(exe);
                cmd.args(args);
                if let Some(value) = base.encode() {
                    cmd.env(launch::ENV, value);
                }
                let child = cmd.spawn().map_err(|e| (Reason::LowStartFailed, e.to_string()))?;
                drop(spawning);
                // Keep only the process handle (std already closed the thread handle).
                Ok((child.id(), HANDLE(child.into_raw_handle()), Ran::Unknown))
            }
            // A refusal is shown by a Viewer at low integrity that never opens the file.
            Kind::Low | Kind::Contained | Kind::Refused => {
                // A sandboxed Viewer can't open the debug log itself: it is given a handle
                // that may only append.
                let log = debug::for_viewer();
                let mut launch = Launch { log: log.map(|h| h.0 as usize), ..base.clone() };
                let started = if plan.kind == Kind::Contained {
                    // The settings' text: the Viewer can't open the files.
                    match texts {
                        Some((user, admin)) => {
                            launch.settings_text = Some(user.clone());
                            launch.admin_text = admin.clone();
                            super::container::start(exe, args, launch, path, log, self.ready_event, host)
                                .map(|(child, ran)| (child, ran.map_or(Ran::Unknown, Ran::Event)))
                        }
                        None => Err((Reason::SettingsNotPassed, "settings file unreadable".to_string())),
                    }
                } else {
                    match launch.encode() {
                        Some(value) => {
                            super::low_spawn::start(exe, args, &[(launch::ENV, value.as_os_str())], None, log, false)
                                .map(|child| (child, Ran::Unknown))
                                .map_err(|e| (Reason::LowStartFailed, e))
                        }
                        None => Err((Reason::LowStartFailed, "launch value too long".to_string())),
                    }
                };
                if let Some(handle) = log {
                    unsafe {
                        let _ = CloseHandle(handle);
                    }
                }
                drop(spawning);
                started.map(|(child, ran)| (child.pid, child.process, ran))
            }
        }
    }

    /// Watches the process behind the Preview window, unless it is the one watched already.
    /// Works for a Viewer the Helper didn't start too (double-clicked, or one that kept a
    /// hand-over), so its crash is seen the same way.
    fn watch_window(&mut self, hwnd: HWND) {
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if pid == 0 || self.viewer.is_some_and(|w| w.pid == pid) {
            return;
        }
        let access = PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION;
        if let Ok(h) = unsafe { OpenProcess(access, false, pid) } {
            let kind = if super::container::is_contained_process(h) { Kind::Contained } else { Kind::Low };
            self.watch(pid, h, kind, Ran::Yes);
        }
    }

    /// The watched Viewer ended: its exit code, and stop watching it.
    fn viewer_exited(&mut self) -> Option<u32> {
        let watched = self.viewer.take()?;
        let Watched { pid, process: h, kind, .. } = watched;
        let mut code = 0u32;
        let read = unsafe { GetExitCodeProcess(h, &mut code) }.is_ok();
        let ran = watched.ran();
        watched.close();
        let code = read.then_some(code);
        if let Some(c) = code.filter(|_| kind == Kind::Contained) {
            if super::container::note_exit(c, ran) {
                let error = format!("{c:#x}");
                debug::emit(|| DebugEvent::ContainerError { step: "exit", error: &error });
            }
        }
        debug::emit(|| DebugEvent::ViewerExit {
            viewer_pid: pid,
            code: code.map(|c| c as i32),
            how: ViewerExit::from_code(code),
        });
        code
    }
}

impl Inbox for Win32 {
    fn wait(&mut self, deadline: Option<Instant>, ready: bool) -> Wake {
        loop {
            match self.rx.try_recv() {
                // A "Copy to...": started here, on the worker, not by the logic.
                Ok(Event::CopyOut(req)) => super::copy_out::requested(req),
                Ok(event) => return Wake::Event(event),
                Err(mpsc::TryRecvError::Disconnected) => return Wake::Closed,
                Err(mpsc::TryRecvError::Empty) => {}
            }
            // Inbox first, so keys are never starved by a Viewer signal.
            let mut handles = [self.inbox_event; 3];
            let mut n = 1;
            let viewer_at = self.viewer.map(|w| {
                handles[n] = w.process;
                n += 1;
                n - 1
            });
            let ready_at = self.ready_event.filter(|_| ready).map(|h| {
                handles[n] = h;
                n += 1;
                n - 1
            });
            let timeout = match deadline {
                // Rounded up, so the runtime never wakes just before its deadline.
                Some(at) => {
                    let us = at.saturating_duration_since(Instant::now()).as_micros();
                    us.div_ceil(1000).min(u128::from(INFINITE - 1)) as u32
                }
                None => INFINITE,
            };
            let r = unsafe { WaitForMultipleObjects(&handles[..n], false, timeout) };
            if r == WAIT_TIMEOUT {
                return Wake::Timeout;
            }
            let i = r.0.wrapping_sub(WAIT_OBJECT_0.0) as usize;
            if i == 0 {
                continue; // something was posted: take it from the channel
            }
            if Some(i) == viewer_at {
                return Wake::ViewerExited(self.viewer_exited());
            }
            if Some(i) == ready_at {
                return Wake::ViewerReady;
            }
            // WAIT_FAILED: only a bad handle can cause it. Drop the Viewer's (as gone), then
            // the ready event, rather than spin; with only the inbox left, stop.
            debug::emit(|| DebugEvent::WaitFailed { result: r.0 });
            if let Some(w) = self.viewer.take() {
                w.close();
                return Wake::ViewerExited(None);
            }
            if self.ready_event.take().is_none() {
                return Wake::Closed;
            }
        }
    }
}

impl Clock for Win32 {
    fn now(&self) -> Instant {
        Instant::now()
    }
}

impl Shell for Win32 {
    fn selection(&mut self) -> Selection {
        let asked = Instant::now();
        let sel = selection();
        debug::emit(|| DebugEvent::Selection { selection: &sel, lookup_ms: asked.elapsed().as_secs_f64() * 1000.0 });
        sel
    }

    fn watch_clicks(&mut self, on: bool) {
        if let Some(&w) = PIN_WINDOW.get() {
            unsafe {
                let _ = PostMessageW(HWND(w as *mut _), WM_WATCH_CLICKS, WPARAM(on as usize), LPARAM(0));
            }
        }
    }
}

/// The text of the user's settings file and of the administrator's (if any), for a Viewer in
/// the AppContainer. None if the user's can't be read: that Viewer then starts at low
/// integrity and reads them itself.
fn container_texts(user: Option<&Path>) -> Option<(String, Option<String>)> {
    let user = match user {
        Some(p) => std::fs::read_to_string(p).ok()?,
        None => String::new(),
    };
    // Whether both fit in the Viewer's one launch value is checked when it is made.
    Some((user, super::trust::admin_file().text().map(str::to_string)))
}

/// Ends the Viewer behind a Preview window that has stopped answering. Its exit code is not
/// a crash code, so nothing is blamed on the file it was showing.
fn end_stuck(hwnd: HWND) {
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 || pid == std::process::id() {
            return;
        }
        if let Ok(h) = OpenProcess(PROCESS_TERMINATE, false, pid) {
            let _ = TerminateProcess(h, 1);
            // The fresh Viewer looks for a Preview window: wait until this one is gone.
            WaitForSingleObject(h, 2000);
            let _ = CloseHandle(h);
        }
    }
    debug::emit(|| DebugEvent::ViewerStuck { viewer_pid: pid });
}

impl ViewerProcess for Win32 {
    fn hand_over(&mut self, path: &Path, host: Option<&str>) -> Delivery {
        match win_instance::our_viewer_window() {
            Some(hwnd) => {
                let mut pid = 0u32;
                unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
                // A Viewer takes the file only if it is of the kind the plan would start now
                // (say the container was turned on or off since): else a fresh Viewer of the
                // right kind takes it.
                let running = self.kind_of(pid);
                let wanted = launch_plan();
                if !launch::fits(running, wanted.kind) {
                    let why = format!("{} Viewer, {} wanted ({}): {}", running.name(), wanted.kind.name(), wanted.reason.name(), path.display());
                    debug::emit(|| DebugEvent::ContainerError { step: "handover_kind", error: &why });
                    win_instance::close(hwnd);
                    super::container::dismiss_asks(pid);
                    return Delivery::NoViewer;
                }
                // One in the AppContainer can't open the file by name: the handle goes with the path.
                let delivered = match running {
                    Kind::Contained => super::container::deliver_to(pid, hwnd, How::Show, path, host),
                    _ => super::container::deliver_by_name(hwnd, How::Show, path, host),
                };
                let answer = match delivered {
                    Delivered::Answered(answer) => answer,
                    Delivered::NotGiven => {
                        let shown = path.display();
                        debug::emit(|| DebugEvent::ContainerError { step: "deliver", error: &shown });
                        // The file can't be opened here either, or the Viewer refused it: a fresh
                        // Viewer says why.
                        win_instance::close(hwnd);
                        super::container::dismiss_asks(pid);
                        return Delivery::NoViewer;
                    }
                };
                match answer {
                    win_instance::Answer::Yes => {}
                    // Going away, or pinned a moment ago: a fresh Viewer takes the file.
                    win_instance::Answer::No => {
                        debug::emit(|| DebugEvent::Trace { step: "handover: the Viewer said no" });
                        return Delivery::NoViewer;
                    }
                    win_instance::Answer::Silent => {
                        debug::emit(|| DebugEvent::Trace { step: "handover: the Viewer didn't answer" });
                        // Stuck on its file. Left alone it would stay on screen, not
                        // responding and using a processor, behind the fresh Viewer.
                        end_stuck(hwnd);
                        super::container::dismiss_asks(pid);
                        return Delivery::NoViewer;
                    }
                }
                debug::emit(|| DebugEvent::Handover { file: path });
                // A "Load the pictures?" box asked about the file it showed before.
                super::container::dismiss_asks(pid);
                // Copies out of an archive carry the mark of the file handed here.
                super::copy_out::note_shown(pid, path);
                self.watch_window(hwnd);
                Delivery::Delivered
            }
            None if self.viewer_coming() => Delivery::Starting,
            None => {
                if debug::on() {
                    // Preview windows that aren't ours to hand to (pinned, or another qlite.exe).
                    let others = win_instance::preview_windows().len();
                    let step = format!("handover: no Viewer to take it ({others} other preview windows)");
                    debug::emit(|| DebugEvent::Trace { step: &step });
                }
                Delivery::NoViewer
            }
        }
    }

    fn start(&mut self, path: &Path, failed: bool, host: Option<&str>) {
        let Ok(exe) = std::env::current_exe() else { return };
        let line = qlite::cli::viewer_args(path, failed, host, debug::on());
        let args: Vec<&std::ffi::OsStr> = line.iter().map(|a| a.as_os_str()).collect();
        let base = Launch { settings_path: qlite::settings::default_path(), language: Some(super::windows_language()), ..Launch::default() };
        let started = Instant::now();
        let mut plan = Some(launch_plan());
        // Read before the spawn lock is taken (a roaming profile can be slow).
        let texts = plan.filter(|p| p.kind == Kind::Contained).and_then(|_| container_texts(base.settings_path.as_deref()));
        // Why the last try failed, for a refusal card.
        let mut last_error: Option<String> = None;
        while let Some(p) = plan {
            let refused_line;
            let refused_args: Vec<&std::ffi::OsStr>;
            let args: &[&std::ffi::OsStr] = if p.kind == Kind::Refused {
                let why = last_error.clone().or_else(super::container::why_not).unwrap_or_default();
                refused_line = qlite::cli::viewer_args_refused(path, false, Some(&why), host, debug::on());
                refused_args = refused_line.iter().map(|a| a.as_os_str()).collect();
                &refused_args
            } else {
                &args
            };
            let base = Launch { outside: launch::outside_text(p, last_error.clone().or_else(super::container::why_not)), ..base.clone() };
            match self.start_kind(p, &exe, args, &base, texts.as_ref(), path, host) {
                Ok((pid, process, ran)) => {
                    debug::emit(|| DebugEvent::ViewerSpawn {
                        viewer_pid: pid,
                        file: path,
                        failed,
                        spawn_ms: started.elapsed().as_secs_f64() * 1000.0,
                        kind: p.kind.name(),
                        reason: p.reason.name(),
                    });
                    if p.kind == Kind::Contained {
                        super::container::note_started();
                    }
                    super::copy_out::note_shown(pid, path);
                    // A refusal card runs at low integrity: hand-overs treat it as such.
                    self.watch(pid, process, if p.kind == Kind::Refused { Kind::Low } else { p.kind }, ran);
                    return;
                }
                Err((why, error)) => {
                    last_error = Some(match why {
                        Reason::SettingsNotPassed => format!("qlite's settings couldn't be handed to the Viewer ({error})"),
                        _ => error.clone(),
                    });
                    let error = format!("{}: {error}", why.name());
                    match p.kind {
                        Kind::Contained => debug::emit(|| DebugEvent::ContainerError { step: "start", error: &error }),
                        _ => debug::emit(|| DebugEvent::ViewerSpawnError { error: &error }),
                    }
                    // Bug A: a container that can't start a Viewer won't start the next one
                    // either, so later previews plan low integrity (and hand-overs fit) until
                    // the settings are read again.
                    if why.gives_up_container() {
                        super::container::give_up(last_error.clone().unwrap_or_default());
                    }
                    plan = p.fallback(why);
                }
            }
        }
    }

    fn close(&mut self) -> Delivery {
        match win_instance::viewer_window() {
            Some(hwnd) => {
                win_instance::close(hwnd);
                Delivery::Delivered
            }
            None if self.viewer_coming() => Delivery::Starting,
            None => Delivery::NoViewer,
        }
    }

    fn raise_pinned(&mut self, path: &Path) -> PinCheck {
        let pinned = win_instance::our_pinned_windows();
        let raised = pinned.iter().any(|&h| win_instance::send(h, RAISE_IF_SHOWING, Some(path)));
        PinCheck { raised, any_open: !pinned.is_empty() }
    }

    fn forget(&mut self) {
        if let Some(w) = self.viewer.take() {
            w.close();
        }
    }

    fn adopt(&mut self) {
        if let Some(hwnd) = win_instance::our_viewer_window() {
            self.watch_window(hwnd);
        }
    }
}

impl Tray for Win32 {
    fn notice(&mut self, text: &str) {
        tray::notify(text);
    }
    fn set_startup(&mut self, command: Option<&str>) {
        tray::set_startup(command);
    }
    fn open_settings(&mut self) {
        // The settings window is a process of its own, so the Helper's memory doesn't grow
        // for it. Should it fail to start, the file opens in Notepad as before.
        let started = std::env::current_exe().and_then(|exe| {
            let mut cmd = Command::new(exe);
            cmd.arg("--settings");
            // The new settings window after an update gets the flag this one has: only `--debug`.
            if qlite::cli::debug_flag(&std::env::args().skip(1).collect::<Vec<_>>()) {
                cmd.arg("--debug");
            }
            let given = Launch { settings_path: qlite::settings::default_path(), language: Some(super::windows_language()), ..Launch::default() };
            if let Some(value) = given.encode() {
                cmd.env(launch::ENV, value);
            }
            // The tray menu made this process the foreground one; let the window take over.
            unsafe {
                let _ = AllowSetForegroundWindow(ASFW_ANY);
            }
            let _spawning = super::low_spawn::spawn_lock();
            cmd.spawn()
        });
        if started.is_err() {
            if let Some(path) = qlite::settings::default_path() {
                tray::open_in_notepad(&path);
            }
        }
    }
    fn save_setting(&mut self, change: &qlite::settings::Change) {
        if let Some(path) = qlite::settings::default_path() {
            // Never a value the administrator's file sets.
            let edits = qlite::settings::unlocked(change.edits(), &super::locked_keys());
            let _ = super::settings_save::locked(|| qlite::settings::save_edits(&path, &edits));
        }
    }
    fn set_theme(&mut self, choice: Choice) {
        // The administrator's theme stays.
        if super::locked_keys().contains(&("view", "theme")) {
            return;
        }
        self.save_setting(&qlite::settings::Change::Theme(choice));
        self.show_theme(choice);
    }
    fn exit(&mut self) {
        tray::quit();
    }
}

impl Apply for Win32 {
    fn apply_keys(&mut self, keys: &qlite::settings::HookKeys) {
        apply_hook_settings(keys);
        let key_name = keys.preview_key.name();
        debug::emit(|| DebugEvent::PreviewKey { name: &key_name });
    }
    fn set_debug(&mut self, on: bool) {
        let cli = qlite::cli::debug_flag(&std::env::args().skip(1).collect::<Vec<_>>());
        debug::set_on(qlite::debug::enabled(cli, on));
    }
    fn show_theme(&mut self, choice: Choice) {
        tray::set_theme(choice);
    }
    fn push_settings(&mut self, settings: &qlite::settings::Settings) {
        super::settings_save::push(settings);
    }
}

impl Log for Win32 {
    fn debug_on(&self) -> bool {
        debug::on()
    }
    fn log(&mut self, entry: Logged<'_>) {
        debug::emit(|| match entry {
            Logged::Event(what) => DebugEvent::Helper { what },
            Logged::Action(action) => DebugEvent::Action { action },
            Logged::HandOverWaiting(file) => DebugEvent::HandoverWaiting { file },
            Logged::HandOverGaveUp(file) => DebugEvent::HandoverGaveUp { file },
        });
    }
}

/// An arrow the Helper was told about is down, and whether it then repeated (was held).
static ARROW_HELD: AtomicBool = AtomicBool::new(false);
static ARROW_REPEATED: AtomicBool = AtomicBool::new(false);

extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if code >= 0 {
            let k = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
            let down = matches!(wparam.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
            SEEN.with(|s| {
                let mut seen = s.get();
                seen.key(k.vkCode as u16, down, k.time);
                s.set(seen);
            });
        }
        // A held arrow, let go: the Preview follows where it stopped. A tap sends nothing here.
        if code >= 0 && matches!(wparam.0 as u32, WM_KEYUP | WM_SYSKEYUP) {
            let k = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
            if matches!(VIRTUAL_KEY(k.vkCode as u16), VK_UP | VK_DOWN | VK_LEFT | VK_RIGHT)
                && ARROW_HELD.swap(false, Ordering::Relaxed)
                && ARROW_REPEATED.swap(false, Ordering::Relaxed)
            {
                post(Event::ArrowReleased);
            }
            // The held preview key, let go, wherever the focus is by now.
            if k.dwExtraInfo != copy_path::INJECTED
                && held_key(|h| h.release(k.vkCode as u16, k.time)).is_some_and(|ms| press_mode().closes_after(ms))
            {
                post(Event::PreviewKeyReleased);
            }
        }
        // Alt held turns a key press into WM_SYSKEYDOWN, so an Alt+ preview key comes as one.
        if code >= 0 && matches!(wparam.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN) {
            let k = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
            // The copy-path keys the Helper itself sends to File Pilot.
            if k.dwExtraInfo == copy_path::INJECTED {
                return CallNextHookEx(None, code, wparam, lparam);
            }
            let preview_key = Hotkey::unpack(PREVIEW_KEY.load(Ordering::Relaxed));
            let vk = VIRTUAL_KEY(k.vkCode as u16);
            // A held preview key repeats: never a new press. The Helper's own is kept from every
            // app: the Preview would close on it if it has the focus by now, and Ctrl let go
            // before Space would send plain Spaces.
            let repeats = held_key(|h| h.repeats(vk.0, k.time));
            if repeats == Some(PressFor::Helper) {
                return LRESULT(1);
            }
            if repeats.is_none() && vk.0 == preview_key.vk {
                held_key(|h| h.press(vk.0, k.time, PressFor::App));
            }
            // The modifiers are read only for the keys the Helper cares about.
            let key = if vk.0 == preview_key.vk {
                let held = key_modifiers(k);
                // The preview key's own modifiers are part of it, not "a modifier held".
                preview_key.matches(vk.0, held).then_some((Key::Space, Modifiers::default()))
            } else {
                match vk {
                    VK_ESCAPE => Some(Key::Escape),
                    // Never swallowed: Explorer moves the selection, the Helper reads it once settled.
                    VK_UP | VK_DOWN | VK_LEFT | VK_RIGHT => Some(Key::Arrow),
                    _ => None,
                }
                .map(|key| (key, key_modifiers(k)))
            };
            if let Some((key, mods)) = key {
                if let Some((fg, focused)) = focus_hwnds() {
                    let (focus, fg, focused) = file_managers::focus(fg, focused);
                    let check = hook_check(key, mods, focus);
                    // Pressed in the Preview, say, which closed on it, and still down now that a
                    // file manager has the focus: not a new press, and not the file manager's
                    // either, where Ctrl+D would delete the file.
                    if repeats.is_some() {
                        let kept = check == HookCheck::Wanted;
                        return if kept { LRESULT(1) } else { CallNextHookEx(None, code, wparam, lparam) };
                    }
                    debug::emit_later(|| DebugEvent::Key {
                        key,
                        waited_ms: waited_ms(k.time),
                        focus: Some(KeyFocus { check, foreground: &fg, focus: &focused, modifier: mods.any() }),
                    });
                    if check == HookCheck::Wanted {
                        if key == Key::Arrow && ARROW_HELD.swap(true, Ordering::Relaxed) {
                            ARROW_REPEATED.store(true, Ordering::Relaxed);
                            post(Event::ArrowRepeat);
                        } else {
                            post(Event::Key(key));
                        }
                        if key == Key::Space {
                            held_key(|h| h.press(vk.0, k.time, PressFor::Helper));
                        }
                        if keep_from_app(key, preview_key.is_plain_space(), SPACE_TO_APP.load(Ordering::Relaxed), focus) {
                            return LRESULT(1);
                        }
                    }
                } else {
                    debug::emit_later(|| DebugEvent::Key { key, waited_ms: waited_ms(k.time), focus: None });
                }
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }
}

/// How long ago Windows stamped an input whose hook struct carries `time` (the tick count
/// then). Only the debug log asks; the tick count wraps after 49 days, hence the wrapping.
fn waited_ms(time: u32) -> u32 {
    unsafe { windows::Win32::System::SystemInformation::GetTickCount() }.wrapping_sub(time)
}

thread_local! {
    /// The modifiers this hook saw go down (the hook runs on the thread that installed it).
    static SEEN: std::cell::Cell<SeenModifiers> = std::cell::Cell::new(SeenModifiers::default());
}

thread_local! {
    /// The preview key while held.
    static HELD_KEY: std::cell::Cell<HeldKey> = std::cell::Cell::new(HeldKey::default());
}

fn held_key<R>(f: impl FnOnce(&mut HeldKey) -> R) -> R {
    HELD_KEY.with(|c| {
        let mut held = c.get();
        let r = f(&mut held);
        c.set(held);
        r
    })
}

/// The modifiers Windows says are held.
unsafe fn modifiers() -> Modifiers {
    let down = |k: VIRTUAL_KEY| GetAsyncKeyState(k.0 as i32) as u16 & 0x8000 != 0;
    Modifiers {
        ctrl: down(VK_CONTROL),
        shift: down(VK_SHIFT),
        alt: down(VK_MENU),
        win: down(VK_LWIN) || down(VK_RWIN),
    }
}

/// The modifiers held as key `k` went down: Windows' key state, the hook's own Alt flag,
/// and the modifiers the hook saw go down itself, any of which can say "held" when another
/// app's hook swallowed the modifier ([`SeenModifiers`]).
unsafe fn key_modifiers(k: &KBDLLHOOKSTRUCT) -> Modifiers {
    let alt_flag = Modifiers { alt: k.flags.0 & LLKHF_ALTDOWN.0 != 0, ..Default::default() };
    modifiers() | alt_flag | SEEN.with(|s| s.get().held(k.time))
}

/// The foreground window and the window with the keyboard focus inside it.
unsafe fn focus_hwnds() -> Option<(HWND, HWND)> {
    let fg = GetForegroundWindow();
    if fg.0.is_null() {
        return None;
    }
    let tid = GetWindowThreadProcessId(fg, None);
    let mut gti = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
    GetGUIThreadInfo(tid, &mut gti).ok()?;
    if gti.hwndFocus.0.is_null() {
        return None;
    }
    Some((fg, gti.hwndFocus))
}

/// Asks the shell what is selected in whichever Explorer view, desktop or Open/Save dialog
/// has the focus.
fn selection() -> Selection {
    unsafe {
        let Some((fg, focus)) = focus_hwnds() else { return Selection::Unknown };
        // Any other window in front still asks the shell, as before: the focused view is
        // looked for among every Explorer window.
        let read = file_managers::manager(fg, &file_managers::class_of(fg)).map_or(Read::Shell, |m| spec(m).read);
        match read {
            Read::Shell => shell_selection(focus),
            Read::FileDialog => dialog_selection(fg, focus),
            Read::WindowText => file_managers::window_text_selection(fg, PIN_WINDOW.get().map(|&o| HWND(o as *mut _))),
            Read::CopyPathKeys => {
                // The clipboard's owner must pump messages: the hook thread's window does.
                let Some(&owner) = PIN_WINDOW.get() else { return Selection::Unknown };
                copy_path::selection(HWND(owner as *mut _))
            }
            Read::OpusMessage => super::directory_opus::selection(),
            // No window of these apps is ever found (they have no classes or exes).
            Read::QuickLookPipe => Selection::Unknown,
        }
    }
}

/// The selection of whichever Explorer window, tab or desktop view holds the focus.
unsafe fn shell_selection(focus: HWND) -> Selection {
    // Each Explorer window answers on its own thread, and on a busy Shared host a
    // window that isn't the one in use can be slow to answer. So the window that had the
    // focus last time is asked first, then the other windows, and the desktop last.
    if let Some(sel) = LAST_BROWSER.with(|l| l.borrow().as_ref().and_then(|d| selection_if_focused(d, focus))) {
        return sel;
    }
    let Some(windows) = shell_windows() else { return Selection::Unknown };
    let count = match windows.Count() {
        Ok(n) => n,
        // Explorer restarted since: the kept object is gone. Ask a fresh one.
        Err(_) => {
            SHELL_WINDOWS.with(|w| w.borrow_mut().take());
            let Some(w) = shell_windows() else { return Selection::Unknown };
            return found(browsers(&w, w.Count().unwrap_or(0)), focus);
        }
    };
    found(browsers(&windows, count), focus)
}

thread_local! {
    /// The shell's window list, kept on the worker (an STA) between lookups.
    static SHELL_WINDOWS: UiCell<IShellWindows> = const { UiCell::empty() };
    /// The browser whose view had the focus at the last lookup.
    static LAST_BROWSER: UiCell<IDispatch> = const { UiCell::empty() };
}

fn shell_windows() -> Option<IShellWindows> {
    SHELL_WINDOWS.with(|w| {
        let mut w = w.borrow_mut();
        if w.is_none() {
            *w = unsafe { CoCreateInstance::<_, IShellWindows>(&ShellWindows, None, CLSCTX_ALL) }.ok();
        }
        w.clone()
    })
}

/// Every open Explorer window/tab, fetched one at a time as asked for, then the desktop.
fn browsers(windows: &IShellWindows, count: i32) -> impl Iterator<Item = IDispatch> + '_ {
    let explorers = (0..count).filter_map(move |i| unsafe { windows.Item(&VARIANT::from(i)) }.ok());
    let desktop = std::iter::once(()).filter_map(move |_| {
        let mut hwnd_out = 0i32;
        let empty = VARIANT::default();
        unsafe { windows.FindWindowSW(&empty, &empty, SWC_DESKTOP, &mut hwnd_out, SWFO_NEEDDISPATCH) }.ok()
    });
    explorers.chain(desktop)
}

/// The selection in whichever browser's view holds the focus, remembered for next time.
fn found(mut candidates: impl Iterator<Item = IDispatch>, focus: HWND) -> Selection {
    let hit = candidates.find_map(|d| unsafe { selection_if_focused(&d, focus) }.map(|sel| (d, sel)));
    match hit {
        Some((d, sel)) => {
            LAST_BROWSER.with(|l| *l.borrow_mut() = Some(d));
            sel
        }
        None => Selection::Unknown,
    }
}

/// The selection of this browser's active view, if that view contains the keyboard focus
/// (which picks the right Win11 tab).
unsafe fn selection_if_focused(disp: &IDispatch, focus: HWND) -> Option<Selection> {
    let sp: IServiceProvider = disp.cast().ok()?;
    let sb: IShellBrowser = sp.QueryService(&SID_STopLevelBrowser).ok()?;
    let sv = sb.QueryActiveShellView().ok()?;
    let view_hwnd = sv.GetWindow().ok()?;
    if view_hwnd != focus && !IsChild(view_hwnd, focus).as_bool() {
        return None;
    }
    let fv: IFolderView2 = sv.cast().ok()?;
    let Ok(items) = fv.Items::<IShellItemArray>(SVGIO_SELECTION) else {
        // An empty selection can come back as an error rather than an empty array.
        return Some(match fv.ItemCount(SVGIO_SELECTION) {
            Ok(0) => Selection::Nothing,
            _ => Selection::Unknown,
        });
    };
    Some(match items.GetCount().unwrap_or(0) {
        0 => Selection::Nothing,
        1 => items
            .GetItemAt(0)
            .ok()
            .and_then(|i| file_path(&i))
            .or_else(|| dropped_file(&fv))
            .map_or(Selection::Nothing, Selection::One),
        _ => Selection::Many,
    })
}

/// The file behind a selected item that has no file system path of its own, such as a file
/// in the Recent list or a folder under Quick access on Explorer's Home page (those items
/// belong to Home, not to the folder that holds the file). Explorer hands such items to
/// other apps as a dropped file when they are dragged, so the selection's data object
/// gives the path the same way. Only asked when the plain path lookup found nothing.
unsafe fn dropped_file(fv: &IFolderView2) -> Option<PathBuf> {
    let data: IDataObject = fv.Items(SVGIO_SELECTION).ok()?;
    let format = FORMATETC {
        cfFormat: CF_HDROP.0,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    };
    let mut medium = data.GetData(&format).ok()?;
    let drop = HDROP(medium.u.hGlobal.0);
    let path = (DragQueryFileW(drop, u32::MAX, None) == 1).then(|| {
        let mut buf = vec![0u16; DragQueryFileW(drop, 0, None) as usize + 1];
        let n = DragQueryFileW(drop, 0, Some(&mut buf)) as usize;
        PathBuf::from(String::from_utf16_lossy(&buf[..n]))
    });
    ReleaseStgMedium(&mut medium);
    path.filter(|p| p.is_absolute())
}

unsafe fn file_path(item: &IShellItem) -> Option<PathBuf> {
    display_name(item, SIGDN_FILESYSPATH).map(PathBuf::from)
}

unsafe fn display_name(item: &IShellItem, form: SIGDN) -> Option<String> {
    let name = item.GetDisplayName(form).ok()?;
    let text = name.to_string().ok();
    CoTaskMemFree(Some(name.0 as *const _));
    text
}

/// What is selected in an Open/Save dialog. Its shell view lives in the app that opened it,
/// out of reach of the Helper's COM, so this reads what the dialog shows instead: the
/// folder from the address bar and the selected names through UI Automation.
unsafe fn dialog_selection(dialog: HWND, focus: HWND) -> Selection {
    // Only a dialog whose focus is inside a shell view is a file dialog.
    if !inside_shell_view(dialog, focus) {
        return Selection::Unknown;
    }
    let Some(shown) = dialog_address(dialog) else { return Selection::Unknown };
    let names = (|| -> windows::core::Result<Vec<String>> {
        let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
        let view = uia.ElementFromHandle(focus)?;
        let has_selection = uia.CreatePropertyCondition(UIA_IsSelectionPatternAvailablePropertyId, &VARIANT::from(true))?;
        let list = view.FindFirst(TreeScope_Subtree, &has_selection)?;
        let pattern: IUIAutomationSelectionPattern = list.GetCurrentPatternAs(UIA_SelectionPatternId)?;
        let selected = pattern.GetCurrentSelection()?;
        let n = selected.Length()?.min(2);
        (0..n).map(|i| Ok(selected.GetElement(i)?.CurrentName()?.to_string())).collect()
    })();
    match names.as_deref() {
        Ok([name]) => {
            // Only now, on Space: nothing about known folders is kept between presses.
            let found = match shown {
                Address::Path(p) => item_in_any(&[p], name),
                Address::Named(n) => {
                    // The shell is asked only when the name matched no folder at all, not when
                    // it matched one whose item is ambiguous ("download" for .png and .svg).
                    let folders = named_folders(&n);
                    let folders = if folders.is_empty() { shell_named_folders(&n) } else { folders };
                    item_in_any(&folders, name)
                }
            };
            // A name that matched no file is unknown, not empty: a click never closes on it.
            found.map_or(Selection::Unknown, Selection::One)
        }
        Ok([_, _, ..]) => Selection::Many,
        Ok([]) => Selection::Nothing,
        Err(_) => Selection::Unknown,
    }
}

/// Is `focus` a `SHELLDLL_DefView` or inside one, below `dialog`?
unsafe fn inside_shell_view(dialog: HWND, mut focus: HWND) -> bool {
    while !focus.0.is_null() && focus != dialog {
        if file_managers::class_of(focus) == "SHELLDLL_DefView" {
            return true;
        }
        focus = GetParent(focus).unwrap_or_default();
    }
    false
}

/// What a dialog's address bar shows: the breadcrumb's toolbar carries it as its window
/// text ("Address: C:\\..." or, for a known folder, "Address: Downloads").
unsafe fn dialog_address(dialog: HWND) -> Option<Address> {
    unsafe extern "system" fn visit(hwnd: HWND, found: LPARAM) -> BOOL {
        let found = &mut *(found.0 as *mut Option<Address>);
        if file_managers::class_of(hwnd) == "ToolbarWindow32" {
            let mut buf = [0u16; 1024];
            let n = GetWindowTextW(hwnd, &mut buf) as usize;
            let text = String::from_utf16_lossy(&buf[..n]);
            // The other toolbars ("Navigation buttons", "Up band") have no ": ".
            if text.contains(": ") {
                *found = address(&text);
            }
        }
        BOOL::from(found.is_none())
    }
    let mut found: Option<Address> = None;
    let _ = EnumChildWindows(dialog, Some(visit), LPARAM(&mut found as *mut _ as isize));
    found
}

/// Known folders a dialog's address bar can name instead of giving a path, each with the
/// public folder its library also holds. "Libraries\\Documents" carries the same name as
/// Documents, so a library is looked up as its two default folders, without loading the
/// shell's library handler.
const NAMED_FOLDERS: &[(GUID, Option<GUID>)] = &[
    (FOLDERID_Desktop, None),
    (FOLDERID_Downloads, None),
    (FOLDERID_Documents, Some(FOLDERID_PublicDocuments)),
    (FOLDERID_Pictures, Some(FOLDERID_PublicPictures)),
    (FOLDERID_Music, Some(FOLDERID_PublicMusic)),
    (FOLDERID_Videos, Some(FOLDERID_PublicVideos)),
    (FOLDERID_Profile, None),
    (FOLDERID_SkyDrive, None),
];

/// The file system folders a name in the address bar likely stands for, found the cheap
/// way: a known folder whose path (a registry read) ends in the name, which covers English
/// Windows and folders moved into OneDrive, and for an OneDrive root (shown as
/// "<Name> - Personal" or "OneDrive - <Company>") the OneDrive folders from the environment.
/// The caller still checks the selected file exists there; on an OneDrive-like name that
/// isn't the OneDrive root, the file is simply not found. Asked only when Space is pressed.
unsafe fn named_folders(name: &str) -> Vec<PathBuf> {
    let mut folders: Vec<PathBuf> = NAMED_FOLDERS
        .iter()
        .filter(|(id, _)| {
            known_path(id).is_some_and(|p| p.file_name().is_some_and(|l| l.to_string_lossy().eq_ignore_ascii_case(name)))
        })
        .flat_map(with_public)
        .collect();
    if looks_like_onedrive_root(name) {
        for var in ["OneDriveConsumer", "OneDriveCommercial", "OneDrive"] {
            if let Some(p) = std::env::var_os(var).map(PathBuf::from) {
                if !folders.contains(&p) {
                    folders.push(p);
                }
            }
        }
    }
    folders
}

/// The OneDrive root's address-bar names: "<Name> - Personal", "OneDrive - <Company>", "OneDrive".
fn looks_like_onedrive_root(name: &str) -> bool {
    name.contains(" - ") || name.eq_ignore_ascii_case("OneDrive")
}

fn with_public((id, public): &(GUID, Option<GUID>)) -> Vec<PathBuf> {
    unsafe {
        let mut v: Vec<PathBuf> = known_path(id).into_iter().collect();
        v.extend(public.as_ref().and_then(|p| known_path(p)));
        v
    }
}

/// The slow way, when [`named_folders`] matched no folder: the known folders whose shell display
/// name is the name (a localized Windows). This loads shell COM servers (~2 MB), which are
/// let go afterwards.
unsafe fn shell_named_folders(name: &str) -> Vec<PathBuf> {
    let shown_as_name = |id: &GUID| -> bool {
        let Ok(item) = SHGetKnownFolderItem::<_, IShellItem>(id, KF_FLAG_DEFAULT, HANDLE::default()) else {
            return false;
        };
        display_name(&item, SIGDN_NORMALDISPLAY).is_some_and(|d| d.eq_ignore_ascii_case(name))
    };
    let folders = NAMED_FOLDERS.iter().filter(|(id, _)| shown_as_name(id)).flat_map(with_public).collect();
    CoFreeUnusedLibraries();
    folders
}

/// A known folder's path, without going through the shell namespace.
unsafe fn known_path(id: &GUID) -> Option<PathBuf> {
    let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, HANDLE::default()).ok()?;
    let path = p.to_string().ok();
    CoTaskMemFree(Some(p.0 as *const _));
    path.map(PathBuf::from)
}
