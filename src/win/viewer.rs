//! The Viewer: one window showing one document. It turns window messages into viewports
//! and navigation, asks the document what is visible, and paints the returned frame.
//!
//! One Viewer per user session: a second one hands its file to the open Preview and exits,
//! and the Helper swaps files the same way (WM_COPYDATA, see `qlite::handover`).
//!
//! Pinning (P, or Pin in the window menu) detaches this window: it gives up the Viewer
//! mutex, stops taking hand-overs and keeps its file, reloading it when it is saved. The next
//! Space opens a fresh Viewer. Unpinning closes it, or makes it the live Preview again when
//! none is open.

use std::{
    cell::RefCell,
    io::Write,
    path::Path,
    time::Instant,
};

use qlite::{
    bench::Run,
    cli::ViewerArgs,
    host_frame::HostSpec,
    documents::{self, select::Kind, theme::Choice, Nav},
    preview::{PaintKind, Pointer},
    shown::{Pin, ShownFile},
    settings::{Change, Settings, WindowRect},
    handover::{self, Unpin, PINNED, PIN_REFUSED, PREVIEW_KEY_CHANGED, RAISE_IF_SHOWING, SHOW_PATH, THEME, UNPINNED, VIEW, VIEWER_MUTEX, VIEWER_WINDOW_CLASS},
    wheel::{WheelTally, WheelUse},
};
use windows::{
    core::{w, PCWSTR},
    Win32::{
        Foundation::{HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Gdi::*,
        System::{
            LibraryLoader::GetModuleHandleW,
            ProcessStatus::EmptyWorkingSet,
            Threading::GetCurrentProcess,
        },
        UI::{
            HiDpi::GetDpiForWindow,
            Input::{Ime::ImmDisableIME, KeyboardAndMouse::*},
            WindowsAndMessaging::*,
        },
    },
};

use super::{
    debug, instance as win_instance,
    paint::Gdi,
    placement,
    theme as win_theme, set_trace, start_time, trace,
    watch::{Watch, WM_FILE_CHANGED},
};
use qlite::debug::Event;

struct Viewer {
    /// The file on show, its document, and whether it is pinned.
    shown: ShownFile,
    gdi: Gdi,
    start: Instant,
    bench: bool,
    bench_scroll: bool,
    /// Debug mode: when the current file was handed over, until its first paint is logged.
    swapped_at: Option<Instant>,
    /// The live Preview was closed and this Viewer waits, hidden and empty, for the next file.
    hidden: bool,
    /// The Viewer mutex, held while this is the live Preview and released while pinned.
    mutex: Option<HANDLE>,
    /// While pinned: the watch on the file, for reloading it when it is saved.
    watch: Option<Watch>,
    /// The settings read when this Viewer started, kept current by the Helper: the theme
    /// (tray menu) and the Fill/Fit choices (F in another Preview, the settings window).
    settings: Settings,
}

/// The window menu's Pin item (a system command id: below 0xF000, low four bits clear).
const IDM_PIN: usize = 0x0010;
/// Timer that lets a burst of writes settle before a pinned window reloads.
const RELOAD_TIMER: usize = 1;
/// A hidden, lingering live Viewer ends when this fires (see [`handover::LINGER_MS`]).
const LINGER_TIMER: usize = 4;
/// Ticks while a text drag is held past the window's top or bottom edge, scrolling it.
const AUTOSCROLL_TIMER: usize = 2;
const AUTOSCROLL_MS: u32 = 30;
const RELOAD_SETTLE_MS: u32 = 300;
/// Repaints an audio preview's clock while it plays (see `Document::repaint_after`).
const MEDIA_TIMER: usize = 3;
/// Sent once the mouse leaves the window, after a `TrackMouseEvent` (in Win32::UI::Controls,
/// a feature this crate does not otherwise need).
const WM_MOUSELEAVE: u32 = 0x02A3;

/// The preview key from the settings file ([`qlite::hotkey::Hotkey::pack`]): it closes the
/// Preview as Space does. Read when the Preview opens, and changed by the Helper when the
/// settings window saves a new one.
static PREVIEW_KEY: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(qlite::hotkey::vk::SPACE as u32);

/// What this key press does, from the shared key map (the preview key comes first).
unsafe fn key_action(vk: VIRTUAL_KEY) -> Option<qlite::hotkey::Action> {
    let down = |k: VIRTUAL_KEY| GetKeyState(k.0 as i32) < 0;
    let held = qlite::helper::Modifiers {
        ctrl: down(VK_CONTROL),
        shift: down(VK_SHIFT),
        alt: down(VK_MENU),
        win: down(VK_LWIN) || down(VK_RWIN),
    };
    qlite::hotkey::Hotkey::unpack(PREVIEW_KEY.load(std::sync::atomic::Ordering::Relaxed)).action(vk.0, held)
}

thread_local! {
    static STATE: RefCell<Option<Viewer>> = const { RefCell::new(None) };
    /// The part wheel notch carried between wheel messages (touchpads send less than 120).
    static WHEEL: RefCell<WheelTally> = RefCell::new(WheelTally::default());
    /// Set while the Preview sits in another program's frame (`--host`, see `qlite::host_frame`).
    static HOSTED: RefCell<Option<HostSpec>> = const { RefCell::new(None) };
    /// A `--host` spec sent just before its path (HOST, then SHOW/TOGGLE/SWITCH): applied only
    /// if that path is shown, so a closed or refused hand-over leaves no hosted window behind.
    static PENDING_HOST: RefCell<Option<HostSpec>> = const { RefCell::new(None) };
    /// Where the window was before a host moved it, to go back there when it closes.
    static BEFORE_HOST: std::cell::Cell<Option<RECT>> = const { std::cell::Cell::new(None) };
}

/// What a path message does to hosting: with a spec just before it, the Preview goes into
/// that frame; without one, a hosted Preview becomes an ordinary one again (Explorer's Space
/// on another file must not land in the host's frame).
unsafe fn host_for_next_show(hwnd: HWND) {
    match PENDING_HOST.with(|p| p.borrow_mut().take()) {
        Some(spec) => {
            let theme = STATE.with(|s| s.borrow().as_ref().map_or(Choice::System, |v| v.settings.theme));
            apply_host(hwnd, spec, theme);
        }
        None => leave_host(hwnd),
    }
}

fn hosted() -> bool {
    HOSTED.with(|h| h.borrow().is_some())
}

/// Puts the Preview in the host's frame: no title bar or border, the host's corners and
/// colours. Works on a window that is open, hidden (lingering) or about to be shown.
unsafe fn apply_host(hwnd: HWND, spec: HostSpec, user_theme: Choice) {
    let dark = spec.dark.unwrap_or_else(|| win_theme::resolve(user_theme));
    documents::theme::set_dark(dark);
    documents::theme::set_host_colours(Some(spec.colours));
    win_theme::title_bar(hwnd, dark);
    let visible = IsWindowVisible(hwnd).as_bool();
    if !hosted() {
        let mut was = RECT::default();
        if GetWindowRect(hwnd, &mut was).is_ok() {
            BEFORE_HOST.with(|b| b.set(Some(was)));
        }
    }
    let style = WS_POPUP.0 | WS_CLIPCHILDREN.0 | if visible { WS_VISIBLE.0 } else { 0 };
    SetWindowLongPtrW(hwnd, GWL_STYLE, style as isize);
    // No title bar in the host's frame: the frame change below applies it.
    super::caption::set(hwnd, false, false);
    let (corners, frame) = (spec.corners, spec.frame);
    HOSTED.with(|h| *h.borrow_mut() = Some(spec));
    host_corners(hwnd, corners);
    let flags = SWP_NOACTIVATE | SWP_FRAMECHANGED;
    match frame {
        Some(f) => {
            // No bigger than all the screens together: the back buffer follows the window size.
            let (w, h) = (GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1), GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1));
            let _ = SetWindowPos(hwnd, HWND_TOPMOST, f.x, f.y, f.width.min(w), f.height.min(h), flags);
        }
        None => {
            let _ = SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, flags | SWP_NOMOVE | SWP_NOSIZE);
        }
    }
    // The host owns the frame: no Pin button inside it.
    STATE.with(|s| {
        if let Some(v) = s.borrow_mut().as_mut() {
            v.shown.preview_mut().set_pinned(None);
        }
    });
    let _ = InvalidateRect(hwnd, None, false);
}

/// Back to an ordinary Preview where the user last left one (the host's frame is not saved).
unsafe fn leave_host(hwnd: HWND) {
    if HOSTED.with(|h| h.borrow_mut().take()).is_none() {
        return;
    }
    documents::theme::set_host_colours(None);
    let (choice, saved) = STATE.with(|s| s.borrow().as_ref().map_or((Choice::System, None), |v| (v.settings.theme, v.settings.window)));
    let dark = win_theme::resolve(choice);
    documents::theme::set_dark(dark);
    win_theme::title_bar(hwnd, dark);
    let visible = IsWindowVisible(hwnd).as_bool();
    let style = WS_OVERLAPPEDWINDOW.0 | if visible { WS_VISIBLE.0 } else { 0 };
    SetWindowLongPtrW(hwnd, GWL_STYLE, style as isize);
    // Its own title bar again: the frame change below applies it.
    super::caption::set(hwnd, super::caption::possible(), false);
    host_corners(hwnd, qlite::host_frame::Corners::Round);
    STATE.with(|s| {
        if let Some(v) = s.borrow_mut().as_mut() {
            if !v.bench {
                v.shown.preview_mut().set_pinned(Some(false));
            }
        }
    });
    let flags = SWP_NOACTIVATE | SWP_FRAMECHANGED;
    match BEFORE_HOST.with(|b| b.take()) {
        // Where it was before the host moved it.
        Some(r) => {
            let _ = SetWindowPos(hwnd, HWND_TOPMOST, r.left, r.top, r.right - r.left, r.bottom - r.top, flags);
        }
        // Opened hosted: where an ordinary Preview would open.
        None => {
            let at = placement::initial_rect(saved);
            let _ = SetWindowPos(hwnd, HWND_TOPMOST, at.x, at.y, at.width, at.height, flags);
        }
    }
}

/// Windows 11 corners (attribute 33) and no coloured border (34); older Windows ignores both.
unsafe fn host_corners(hwnd: HWND, corners: qlite::host_frame::Corners) {
    use qlite::host_frame::Corners;
    use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWINDOWATTRIBUTE};
    let pref: u32 = match corners {
        Corners::Round => 2,
        Corners::Small => 3,
        Corners::Square => 1,
    };
    let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(33), (&pref as *const u32).cast(), 4);
    let border: u32 = if hosted() || corners != Corners::Round { 0xFFFF_FFFE } else { 0xFFFF_FFFF };
    let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(34), (&border as *const u32).cast(), 4);
}

/// Tells the host the Preview now shows its file in the frame (`ready=` in the spec), once
/// Windows has composed that frame, so it is on screen when the host hands over.
fn host_ready() {
    let Some(name) = HOSTED.with(|h| h.borrow().as_ref().and_then(|s| s.ready.clone())) else { return };
    // Waits for the next composition pass (one refresh at most).
    let _ = unsafe { windows::Win32::Graphics::Dwm::DwmFlush() };
    set_host_event(&name);
    trace("host ready");
}

/// Tells the host the Preview closed (`closed=` in the spec), so it can animate back.
fn host_closed() {
    let Some(name) = HOSTED.with(|h| h.borrow().as_ref().and_then(|s| s.closed.clone())) else { return };
    set_host_event(&name);
    trace("host closed");
}

fn set_host_event(name: &str) {
    let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    unsafe {
        use windows::Win32::System::Threading::{OpenEventW, SetEvent, EVENT_MODIFY_STATE};
        if let Ok(event) = OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(wide.as_ptr())) {
            let _ = SetEvent(event);
            let _ = windows::Win32::Foundation::CloseHandle(event);
        }
    }
}

pub fn run(args: ViewerArgs, settings: Settings) {
    let start = start_time();
    set_trace(args.trace);
    trace(&format!("start {}", args.file.display()));

    // Held until exit, so the Helper and later Viewers know a Preview is open or opening.
    let (mutex, another) = win_instance::claim(handover::VIEWER_MUTEX);
    if handover::viewer_start(another, args.bench) == handover::ViewerStart::HandOver {
        if let Some(hwnd) = win_instance::viewer_window() {
            if let Some(spec) = &args.host {
                win_instance::send(hwnd, handover::HOST, Some(Path::new(spec)));
            }
            let how = if args.toggle { handover::How::Toggle } else { handover::How::Show };
            let delivered = super::container::deliver(hwnd, how, &args.file);
            if delivered == super::container::Delivered::Answered(win_instance::Answer::Yes) {
                return;
            }
        }
        // The other Viewer is still starting or is going away, or (from inside the
        // AppContainer) couldn't be given the file: show our own window.
    }

    // The Preview takes no text input. Without this, creating the first window loads the
    // text services framework (MSCTF) and IME, a large part of the load-to-paint gap.
    unsafe {
        let _ = ImmDisableIME(u32::MAX);
    }
    set_date_locale();
    // Window creation pays one-time costs (theme and DWM DLLs, the shell font) that do not
    // depend on the document: pay them on a second thread while the document opens.
    std::thread::spawn(|| unsafe { warm_up() });

    PREVIEW_KEY.store(settings.preview_key.pack(), std::sync::atomic::Ordering::Relaxed);
    // Before the document opens: a picture blends its see-through pixels onto the surround.
    documents::theme::set_dark(win_theme::resolve(settings.theme));
    let mut ctx = settings.open_context(args.pdfium.clone());
    // Threads, this window and Windows.
    ctx.host = super::platform::host();
    let opening = Instant::now();
    // After a failed Viewer, a card says so rather than trying the file again.
    // Only the AppContainer may open files and it couldn't start: a card says why, the file
    // is never read.
    // A Viewer started some other way than by the Helper (a double-click on qlite.exe with a
    // file, a file manager calling it) is never contained: in strict mode it refuses too.
    let refused = args.refused.clone().or_else(|| {
        (settings.container_only && !args.bench && !super::container::active())
            .then(|| "this preview was started outside it, not by qlite's tray process".to_string())
    });
    let shown = match &refused {
        Some(why) => ShownFile::refused(&args.file, ctx, why),
        None => ShownFile::open(&args.file, ctx, args.failed),
    };
    // Where copies out of it come from, should this Viewer copy them itself.
    super::copy_out::note_shown(std::process::id(), &args.file);
    trace(&format!("loaded {}", shown.preview().document().kind()));
    log_open(false, &shown, opening, args.failed);
    let title = shown.window_title();
    let mut shown = shown;
    if let Some(key) = shown.preview().document().view_key() {
        shown.preview_mut().set_mode(settings.view_mode(key));
        shown.preview_mut().set_page_wheel(settings.wheel_turns_pages(key));
    }
    shown.preview_mut().set_thumbnails(settings.thumbnails);
    if args.bench {
        // A bench run cannot be pinned: no Pin button.
        shown.preview_mut().set_pinned(None);
    } else if refused.is_none() && settings.shield {
        // The shield, if asked for: in the AppContainer or not, and why (a refusal card
        // opened nothing).
        shown.preview_mut().set_protection(Some(protection()));
    }
    let window = settings.window;
    let host = args.host.as_deref().map(HostSpec::parse);
    let user_theme = settings.theme;
    STATE.with(|s| {
        *s.borrow_mut() = Some(Viewer {
            shown,
            gdi: Gdi::new(),
            start,
            bench: args.bench,
            bench_scroll: args.bench_scroll,
            swapped_at: None,
            hidden: false,
            mutex,
            watch: None,
            settings,
        })
    });

    unsafe { run_window(&title, window, host, user_theme) };

    // The window is gone: the next Space may start a fresh Viewer right away.
    if let Some(m) = STATE.with(|s| s.borrow_mut().as_mut().and_then(|v| v.mutex.take())) {
        win_instance::release(m);
    }
    // Audio and video are stopped and let go here, while Media Foundation's threads still
    // run. Left to the process exit, the player's teardown ran after Windows had ended those
    // threads: the Viewer never finished exiting, kept playing with no window, and held
    // qlite.exe and the Viewer mutex.
    let stop = STATE.with(|s| s.borrow().as_ref().is_some_and(|v| v.shown.preview().document().stop_before_exit()));
    if stop {
        // If letting the player go ever hangs, the process ends anyway.
        std::thread::spawn(|| {
            std::thread::sleep(MEDIA_EXIT_LIMIT);
            end_now();
        });
        drop(STATE.with(|s| s.borrow_mut().take()));
        // Dropping the player only starts its close; let it finish before ending.
        super::media::wait_closed();
    }
    // Every document is let go here (an email deletes the attachment copies it wrote), then
    // the process ends without the DLLs' own exit work. On a Citrix host that work took over
    // three seconds after the window closed, and until the process was gone the Helper took
    // the Preview for still open: the next Space "closed" it and nothing appeared. The debug
    // log is written unbuffered, and window placement was sent to the Helper on WM_DESTROY.
    drop(STATE.with(|s| s.borrow_mut().take()));
    end_now();
}

/// How long a media Viewer may take to stop its player once its window has closed.
const MEDIA_EXIT_LIMIT: std::time::Duration = std::time::Duration::from_secs(2);

/// Ends this Viewer at once, skipping the DLLs' exit work.
fn end_now() {
    unsafe {
        let _ = windows::Win32::System::Threading::TerminateProcess(GetCurrentProcess(), 0);
    }
}

/// Debug mode: a document has opened, in a new Viewer or swapped into this one.
/// How this Viewer is protected, for its shield.
fn protection() -> qlite::documents::shield::Protection {
    use qlite::documents::shield::Protection;
    let why = qlite::launch::given().outside.clone().unwrap_or_default();
    if super::container::active() {
        Protection::Contained
    } else if super::sandbox::active() {
        Protection::LockedDown(why)
    } else {
        Protection::Open(why)
    }
}

fn log_open(swap: bool, shown: &ShownFile, opening: Instant, failed: bool) {
    debug::emit(|| {
        let (path, doc) = (shown.path(), shown.preview().document());
        let meta = qlite::documents::file_access::metadata(path).ok();
        Event::Open {
            swap,
            file: path,
            size: meta.as_ref().map(|m| m.len()),
            folder: meta.as_ref().is_some_and(|m| m.is_dir()),
            kind: doc.kind(),
            failed,
            open_ms: opening.elapsed().as_secs_f64() * 1000.0,
        }
    });
}

unsafe fn set_title(hwnd: HWND) {
    STATE.with(|s| {
        if let Some(v) = s.borrow_mut().as_mut() {
            let (name, open) = (v.shown.title().to_string(), !v.bench && super::open_file::offered(v.shown.path()));
            v.shown.preview_mut().set_title(&name, open);
        }
    });
    let Some(title) = STATE.with(|s| s.borrow().as_ref().map(|v| v.shown.window_title())) else { return };
    let wide: Vec<u16> = title.encode_utf16().chain(Some(0)).collect();
    let _ = SetWindowTextW(hwnd, PCWSTR(wide.as_ptr()));
}

/// A path handed to this Preview: [`SHOW_PATH`] shows it; [`handover::TOGGLE_PATH`] closes the
/// Preview if it shows that path already; [`handover::SWITCH_PATH`] shows it only if the
/// Preview is open. Nonzero if taken.
unsafe fn path_message(hwnd: HWND, tag: usize, path: &Path) -> LRESULT {
    match tag {
        handover::TOGGLE_PATH => {
            let same = STATE.with(|s| s.borrow().as_ref().is_some_and(|v| !v.hidden && same_path(v.shown.path(), path)));
            if same {
                // Closing: the frame stays as it was, and the host hears `closed`.
                PENDING_HOST.with(|p| p.borrow_mut().take());
                close_on_preview_key(hwnd);
                LRESULT(1)
            } else {
                host_for_next_show(hwnd);
                LRESULT(swap_to(hwnd, path) as isize)
            }
        }
        handover::SWITCH_PATH => {
            let open = STATE.with(|s| s.borrow().as_ref().is_some_and(|v| !v.hidden));
            if open {
                // Switching keeps the frame unless the switch brings a new spec.
                if PENDING_HOST.with(|p| p.borrow().is_some()) {
                    host_for_next_show(hwnd);
                }
                LRESULT(swap_to(hwnd, path) as isize)
            } else {
                PENDING_HOST.with(|p| p.borrow_mut().take());
                LRESULT(1)
            }
        }
        _ => {
            host_for_next_show(hwnd);
            LRESULT(swap_to(hwnd, path) as isize)
        }
    }
}

/// Shows another file in this Preview (handed over by the Helper or a second Viewer). A pinned
/// window keeps its file and answers false.
fn swap_to(hwnd: HWND, path: &Path) -> bool {
    trace(&format!("swap {}", path.display()));
    let mut was_hidden = false;
    let swapped = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let Some(v) = s.as_mut() else { return false };
        let opening = Instant::now();
        if !v.shown.swap(path) {
            return false;
        }
        super::copy_out::note_shown(std::process::id(), path);
        was_hidden = std::mem::take(&mut v.hidden);
        if hosted() {
            // The host owns the frame: no Pin button inside it.
            v.shown.preview_mut().set_pinned(None);
        }
        if let Some(key) = v.shown.preview().document().view_key() {
            // As last saved: a change in a pinned window or the settings window is sent here.
            v.shown.preview_mut().set_mode(v.settings.view_mode(key));
            v.shown.preview_mut().set_page_wheel(v.settings.wheel_turns_pages(key));
        }
        log_open(true, &v.shown, opening, false);
        v.swapped_at = Some(opening);
        true
    });
    if swapped {
        unsafe {
            set_title(hwnd);
            // The live Preview stays above pinned windows, even one clicked since it opened.
            raise(hwnd);
            let _ = InvalidateRect(hwnd, None, false);
            if was_hidden {
                // Back from lingering: shown without activation, first frame drawn at once.
                let _ = KillTimer(hwnd, LINGER_TIMER);
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                let _ = UpdateWindow(hwnd);
            }
            if hosted() {
                let _ = UpdateWindow(hwnd);
                host_ready();
            }
        }
    }
    swapped
}

/// The thumbnail strip's width and the title bar's height: a client point less these is the
/// content's point (the Preview's points).
fn offsets() -> (i32, i32) {
    STATE.with(|s| s.borrow().as_ref().map_or((0, 0), |v| (v.shown.preview().strip_width(), v.shown.preview().caption_height())))
}

/// The title bar's height.
fn bar_height() -> i32 {
    offsets().1
}

/// Client point (`x`, `y`) in the content's coordinates.
fn to_content(x: i32, y: i32) -> (i32, i32) {
    let (dx, dy) = offsets();
    (x - dx, y - dy)
}

/// A client point from a mouse message's `lparam`, in the content's coordinates.
fn content_point(lparam: LPARAM) -> (i32, i32) {
    to_content((lparam.0 & 0xFFFF) as i16 as i32, ((lparam.0 >> 16) & 0xFFFF) as i16 as i32)
}

/// F or a click on the Fill / Fit toggle: saves the choice the Preview just made, for the
/// next Preview of that kind (this window and pinned ones keep what they show).
fn save_view_change() {
    let change = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let v = s.as_mut().filter(|v| !v.bench)?;
        let (key, mode) = v.shown.preview_mut().take_view_change()?;
        // The next file handed to this window opens the same way.
        v.settings.set_view_mode(key, mode);
        Some((key, mode))
    });
    let Some((key, mode)) = change else { return };
    trace(&format!("view {key} = {}", mode.name()));
    super::settings_save::save(Change::View(key, mode));
}

/// Saves a volume set on the media preview's slider or speaker, once the mouse button is up
/// (a drag along the slider is one save). The next file this window opens plays as loud.
fn save_volume_change() {
    let volume = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let v = s.as_mut().filter(|v| !v.bench)?;
        let volume = v.shown.take_volume()?;
        v.settings.volume = volume;
        Some(volume)
    });
    let Some(volume) = volume else { return };
    trace(&format!("volume = {volume}"));
    super::settings_save::save(Change::Volume(volume));
}

/// The title bar's Open: the file in its default app. The live Preview closes, as the app
/// opens under this topmost window; a pinned one stays, as the user asked it to.
fn open_in_app(hwnd: HWND) {
    let Some((path, pinned)) = STATE.with(|s| s.borrow().as_ref().map(|v| (v.shown.path().to_path_buf(), v.shown.pinned()))) else { return };
    if super::open_file::ask(hwnd, &path) && !pinned {
        unsafe { dismiss(hwnd) };
    }
}

/// A wheel turn with the cursor (screen point `lparam`) over the thumbnail strip scrolls the
/// strip. False when the cursor is elsewhere.
fn wheel_strip(hwnd: HWND, notches: i32, lparam: LPARAM) -> bool {
    let mut pt = windows::Win32::Foundation::POINT { x: (lparam.0 & 0xFFFF) as i16 as i32, y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32 };
    unsafe {
        let _ = ScreenToClient(hwnd, &mut pt);
    }
    let (x, y) = to_content(pt.x, pt.y);
    let (over, moved) = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let Some(v) = s.as_mut() else { return (false, false) };
        let p = v.shown.preview_mut();
        if p.over_strip(x, y) { (true, p.wheel_strip(notches)) } else { (false, false) }
    });
    if moved {
        unsafe {
            let _ = InvalidateRect(hwnd, None, false);
        }
    }
    over
}

/// T: shows or hides the page thumbnails, and saves that for the next Preview.
fn toggle_thumbnails(hwnd: HWND) {
    let on = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let v = s.as_mut()?;
        let on = v.shown.preview_mut().toggle_thumbnails()?;
        v.settings.thumbnails = on;
        Some((on, v.bench))
    });
    let Some((on, bench)) = on else { return };
    if !bench {
        super::settings_save::save(Change::Thumbnails(on));
    }
    unsafe {
        let _ = InvalidateRect(hwnd, None, false);
    }
}

/// F: switches between Fill and Fit.
fn toggle_view(hwnd: HWND) {
    if STATE.with(|s| s.borrow_mut().as_mut().is_some_and(|v| v.shown.preview_mut().toggle_view())) {
        save_view_change();
        unsafe {
            let _ = InvalidateRect(hwnd, None, false);
        }
    }
}

/// The mouse moved with no button down, or left the window (-1, -1): lights the toggle
/// while the mouse is over it.
fn hover(hwnd: HWND, x: i32, y: i32) {
    if STATE.with(|s| s.borrow_mut().as_mut().is_some_and(|v| v.shown.preview_mut().hover(x, y))) {
        unsafe {
            let _ = InvalidateRect(hwnd, None, false);
        }
    }
}

/// To the top of the topmost band, without taking the focus.
/// Windows paths compare without regard to case.
fn same_path(a: &Path, b: &Path) -> bool {
    a.as_os_str().to_string_lossy().to_lowercase() == b.as_os_str().to_string_lossy().to_lowercase()
}

/// Space or the preview key: closes the Preview. A pinned window stays open; Esc or the close
/// box close it.
unsafe fn close_on_preview_key(hwnd: HWND) {
    if STATE.with(|s| s.borrow().as_ref().is_none_or(|v| v.shown.closes_on_space())) {
        dismiss(hwnd);
    }
}

/// The live Preview closes. Its Viewer does not exit at once: it hides, lets go of the document
/// and gives its pages back, and waits [`handover::LINGER_MS`] for the next file, which the
/// Helper then hands over to it (no process start). Pinned windows, audio and video (the
/// player must be fully stopped), bench runs and a Viewer already hidden end as before.
unsafe fn dismiss(hwnd: HWND) {
    // Already hidden (the Helper's Esc came after the window's own): nothing to do.
    if STATE.with(|s| s.borrow().as_ref().is_some_and(|v| v.hidden)) {
        return;
    }
    let lingers = STATE.with(|s| {
        s.borrow().as_ref().is_some_and(|v| {
            !v.bench && v.shown.lingers() && !v.shown.preview().document().stop_before_exit()
        })
    });
    if !lingers {
        let _ = DestroyWindow(hwnd);
        return;
    }
    // Placement is remembered as it would be on exit (saved below).
    let keep = STATE.with(|s| {
        s.borrow_mut().as_mut().is_some_and(|v| {
            let keep = v.shown.remembers_place() && !hosted();
            v.shown.retire();
            v.hidden = true;
            keep
        })
    });
    let _ = ShowWindow(hwnd, SW_HIDE);
    host_closed();
    // The next file may come from Explorer: an ordinary Preview again.
    leave_host(hwnd);
    let _ = EmptyWorkingSet(GetCurrentProcess());
    let _ = SetTimer(hwnd, LINGER_TIMER, handover::LINGER_MS, None);
    debug::emit(|| Event::Retired);
    // The Helper may not know: the close can come from this window's own key.
    if let Some(helper) = win_instance::helper_window() {
        win_instance::send(helper, handover::RETIRED, None);
    }
    // Last, and with the state free: while the Helper is told, a file it hands over can arrive
    // here and be shown.
    if keep {
        placement::save(hwnd);
    }
    trace("retired");
}

unsafe fn raise(hwnd: HWND) {
    let _ = SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
}

/// Opens the file on show again, keeping the scroll position and zoom (F5, or a pinned
/// window's file was saved).
fn reload(hwnd: HWND) {
    STATE.with(|s| {
        if let Some(v) = s.borrow_mut().as_mut() {
            trace(&format!("reload {}", v.shown.path().display()));
            let opening = Instant::now();
            // An editor may have replaced the file: a contained Viewer's handle on it points at
            // the old one, so file access reaches for the new one.
            qlite::documents::file_access::refresh(v.shown.path());
            v.shown.reload();
            log_open(true, &v.shown, opening, false);
        }
    });
    unsafe {
        let _ = InvalidateRect(hwnd, None, false);
    }
}

/// "Show all" on a preview that stopped at a cap: the file opens again with every part, kept
/// where it was. A document that reads its rest on a thread (a sheet) shows its first rows
/// straight away; one that doesn't holds the window for as long as reading it takes.
fn show_all(hwnd: HWND) {
    STATE.with(|s| {
        if let Some(v) = s.borrow_mut().as_mut() {
            trace(&format!("show all {}", v.shown.path().display()));
            let opening = Instant::now();
            qlite::documents::file_access::refresh(v.shown.path());
            v.shown.show_all();
            log_open(true, &v.shown, opening, false);
        }
    });
    unsafe {
        let _ = InvalidateRect(hwnd, None, false);
    }
}

/// P or the window menu's Pin: pins the live Preview, or unpins a pinned one.
fn toggle_pin(hwnd: HWND) {
    // A hosted Preview belongs to its host's frame.
    if hosted() {
        return;
    }
    let (pinned, bench) = STATE.with(|s| s.borrow().as_ref().map_or((false, true), |v| (v.shown.pinned(), v.bench)));
    if bench {
        return;
    }
    if pinned {
        unpin(hwnd);
    } else {
        pin(hwnd);
    }
}

fn pin(hwnd: HWND) {
    let others = win_instance::pinned_windows().len();
    let pinned = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let v = s.as_mut()?;
        let opening = Instant::now();
        let outcome = v.shown.pin(others);
        if outcome == (Pin::Pinned { reloaded: true }) {
            log_open(true, &v.shown, opening, false);
        }
        Some(outcome)
    });
    let Some(Pin::Pinned { .. }) = pinned else {
        if pinned == Some(Pin::Refused) {
            if let Some(helper) = win_instance::helper_window() {
                win_instance::send(helper, PIN_REFUSED, None);
            }
        }
        return;
    };
    win_instance::set_pinned(hwnd, true);
    let path = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let v = s.as_mut()?;
        // The next Viewer claims the mutex afresh and opens its own window.
        if let Some(m) = v.mutex.take() {
            win_instance::release(m);
        }
        Some(v.shown.path().to_path_buf())
    });
    let Some(path) = path else { return };
    if let Some(helper) = win_instance::helper_window() {
        win_instance::send(helper, PINNED, None);
    }
    let watch = Watch::start(hwnd, &path);
    STATE.with(|s| {
        if let Some(v) = s.borrow_mut().as_mut() {
            v.watch = watch;
        }
    });
    unsafe {
        set_title(hwnd);
        check_pin_item(hwnd, true);
        // The Pin button now says Pinned (and the document may have been reopened as a copy).
        let _ = InvalidateRect(hwnd, None, false);
    }
}

fn unpin(hwnd: HWND) {
    let live_open = win_instance::held(VIEWER_MUTEX);
    let what = STATE.with(|s| s.borrow_mut().as_mut().map_or(Unpin::Close, |v| v.shown.unpin(live_open)));
    if what == Unpin::Close {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        return;
    }
    let (mutex, another) = win_instance::claim(VIEWER_MUTEX);
    if another {
        // A Viewer started in the meantime: it is the live Preview, so this one closes.
        if let Some(m) = mutex {
            win_instance::release(m);
        }
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        return;
    }
    win_instance::set_pinned(hwnd, false);
    let path = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let v = s.as_mut()?;
        v.mutex = mutex;
        if let Some(w) = v.watch.take() {
            w.stop();
        }
        Some(v.shown.path().to_path_buf())
    });
    let Some(path) = path else { return };
    if let Some(helper) = win_instance::helper_window() {
        win_instance::send(helper, UNPINNED, Some(&path));
    }
    unsafe {
        let _ = KillTimer(hwnd, RELOAD_TIMER);
        set_title(hwnd);
        check_pin_item(hwnd, false);
        let _ = InvalidateRect(hwnd, None, false);
        raise(hwnd);
    }
}

/// Adds Pin to the window menu (right-click the title bar, or Alt+Space).
unsafe fn add_pin_item(hwnd: HWND) {
    let menu = GetSystemMenu(hwnd, false);
    if menu.0.is_null() {
        return;
    }
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(menu, MF_STRING, IDM_PIN, w!("Pin\tP"));
}

unsafe fn check_pin_item(hwnd: HWND, checked: bool) {
    let menu = GetSystemMenu(hwnd, false);
    if !menu.0.is_null() {
        let flag = if checked { MF_CHECKED } else { MF_UNCHECKED };
        CheckMenuItem(menu, IDM_PIN as u32, (MF_BYCOMMAND | flag).0);
    }
}

/// Creates and destroys a hidden window and measures text in the UI font, so the main
/// thread's real window and first paint find the DLLs loaded and the font cached.
unsafe fn warm_up() {
    trace("warm-up begin");
    let hinst: HINSTANCE = GetModuleHandleW(None).map(Into::into).unwrap_or_default();
    let class = w!("qlite_warmup");
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(warm_up_proc),
        hInstance: hinst,
        lpszClassName: class,
        ..Default::default()
    };
    RegisterClassExW(&wc);
    if let Ok(hwnd) =
        CreateWindowExW(WINDOW_EX_STYLE(0), class, w!(""), WS_OVERLAPPEDWINDOW, 0, 0, 100, 100, None, None, hinst, None)
    {
        let _ = DestroyWindow(hwnd);
    }
    let mdc = CreateCompatibleDC(None);
    let font = CreateFontW(
        -15,
        0,
        0,
        0,
        FW_NORMAL.0 as i32,
        0,
        0,
        0,
        DEFAULT_CHARSET.0 as u32,
        OUT_DEFAULT_PRECIS.0 as u32,
        CLIP_DEFAULT_PRECIS.0 as u32,
        CLEARTYPE_QUALITY.0 as u32,
        0,
        w!("Segoe UI"),
    );
    let old = SelectObject(mdc, font);
    let mut size = windows::Win32::Foundation::SIZE::default();
    let sample: Vec<u16> = "Ag".encode_utf16().collect();
    let _ = GetTextExtentPoint32W(mdc, &sample, &mut size);
    SelectObject(mdc, old);
    let _ = DeleteObject(font);
    let _ = DeleteDC(mdc);
    trace("warm-up done");
}

extern "system" fn warm_up_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

unsafe fn run_window(title: &str, saved: Option<WindowRect>, host: Option<HostSpec>, user_theme: Choice) {
    let hinst: HINSTANCE = GetModuleHandleW(None).map(Into::into).unwrap_or_default();
    let class_name: Vec<u16> = VIEWER_WINDOW_CLASS.encode_utf16().chain(Some(0)).collect();
    let class = PCWSTR(class_name.as_ptr());
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(wndproc),
        hInstance: hinst,
        hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
        lpszClassName: class,
        // Double-clicks select a word.
        style: CS_DBLCLKS,
        ..Default::default()
    };
    RegisterClassExW(&wc);

    let wide: Vec<u16> = title.encode_utf16().chain(Some(0)).collect();
    // Its own title bar, unless it opens in a host's frame (set before the window exists:
    // creating it already asks for the frame).
    super::caption::start(host.is_none() && super::caption::possible());
    // Stepped off any pinned window sitting where the Preview would open.
    let at = placement::off_pinned(placement::initial_rect(saved), &win_instance::pinned_windows());
    let Ok(hwnd) = CreateWindowExW(
        // Topmost: the Viewer is started from the background (the Helper) and shown without
        // activation, so Windows would otherwise put it behind the Explorer window that has
        // the focus. A Preview is short-lived and closes on Space/Esc.
        WS_EX_TOPMOST,
        class,
        PCWSTR(wide.as_ptr()),
        // Not WS_VISIBLE: show and paint in one step below rather than waiting for WM_PAINT
        // to come off the queue after everything else.
        WS_OVERLAPPEDWINDOW,
        at.x,
        at.y,
        at.width,
        at.height,
        None,
        None,
        hinst,
        None,
    ) else {
        return;
    };
    // Title bar to match, before the window is first shown.
    win_theme::title_bar(hwnd, documents::theme::is_dark());
    // Windows works out the frame once more with the window's own title bar: before this,
    // the frame it was created with still had Windows' title bar.
    if super::caption::on() {
        super::caption::set(hwnd, true, true);
    }
    set_title(hwnd);
    if let Some(spec) = host {
        apply_host(hwnd, spec, user_theme);
    }
    // Pictures decoded off the paint path repaint this window when they are ready.
    super::platform::set_wake_window(hwnd);
    // The window exists: a Helper waiting to hand over a file can do it now.
    win_instance::signal_ready();
    trace("window created");
    let scale = placement::scale_of(hwnd);
    let slop = GetSystemMetrics(SM_CXDRAG).max(GetSystemMetrics(SM_CYDRAG));
    STATE.with(|s| {
        if let Some(v) = s.borrow_mut().as_mut() {
            v.shown.preview_mut().set_scale(scale);
            v.shown.preview_mut().set_drag_slop(slop);
        }
    });
    // Shown without activation: Explorer keeps the keyboard, so Space/Esc and (later) the
    // arrow keys still go there. Clicking the Preview gives it focus as usual.
    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    // And raised to the top of the topmost band, still without taking the focus.
    raise(hwnd);
    // Sends WM_PAINT straight to wndproc: the first frame is drawn before the loop starts.
    let _ = UpdateWindow(hwnd);
    host_ready();
    // The icon after the first frame, so loading it never delays the first pixel.
    set_icons(hwnd);
    add_pin_item(hwnd);

    let mut msg = MSG::default();
    while GetMessageW(&mut msg, None, 0, 0).as_bool() {
        let _ = TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
}

/// The app icon on the title bar, taskbar and Alt+Tab, at the window's DPI. Windows keeps
/// the handles until the process ends, which is when a Viewer's window closes.
unsafe fn set_icons(hwnd: HWND) {
    let dpi = GetDpiForWindow(hwnd);
    for (which, px) in [(ICON_SMALL, super::icon::small_px(dpi)), (ICON_BIG, super::icon::big_px(dpi))] {
        if let Some(h) = super::icon::load(px) {
            SendMessageW(hwnd, WM_SETICON, WPARAM(which as usize), LPARAM(h.0 as isize));
        }
    }
}

/// Mouse message key state (MK_*; their feature module is not enabled).
const MK_LBUTTON: usize = 0x0001;
const MK_SHIFT: usize = 0x0004;
const MK_CONTROL: usize = 0x0008;
const MK_MBUTTON: usize = 0x0010;

/// Ctrl+C: puts the selected cells on the clipboard as text. The text exists only for the
/// copy; nothing is kept in the Viewer afterwards.
fn copy(hwnd: HWND) {
    let Some(text) = STATE.with(|s| s.borrow_mut().as_mut().and_then(|v| v.shown.preview_mut().copy(&v.gdi))) else { return };
    put_on_clipboard(hwnd, &text);
}

/// Puts `text` on the clipboard, owned by `hwnd`.
pub(super) fn put_on_clipboard(hwnd: HWND, text: &str) {
    if !clipboard(hwnd, text) && super::container::active() {
        // A Viewer in an AppContainer may not write the clipboard: the Helper does it.
        if let Some(helper) = win_instance::helper_window() {
            win_instance::send(helper, handover::COPY_TEXT, Some(Path::new(text)));
        }
    }
}

/// Puts `text` on the clipboard as this window's; false if the clipboard can't be opened.
pub(super) fn clipboard(hwnd: HWND, text: &str) -> bool {
    let wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
    unsafe {
        use windows::Win32::{
            Foundation::{GlobalFree, HANDLE, HGLOBAL},
            System::{DataExchange::*, Memory::*, Ole::CF_UNICODETEXT},
        };
        let Ok(mem) = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2) else { return false };
        let ptr = GlobalLock(mem) as *mut u16;
        if ptr.is_null() {
            let _ = GlobalFree(mem);
            return false;
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
        let _ = GlobalUnlock(mem);
        if OpenClipboard(hwnd).is_err() {
            let _ = GlobalFree(mem);
            return false;
        }
        let _ = EmptyClipboard();
        // On success the clipboard owns the memory; otherwise it is ours to free.
        if SetClipboardData(CF_UNICODETEXT.0 as u32, HANDLE(mem.0)).is_err() {
            let _ = GlobalFree(HGLOBAL(mem.0));
        }
        let _ = CloseClipboard();
    }
    true
}

/// Enter, Left and Right for audio and video: play or pause, and jump back or forward.
/// False for other documents.
fn media_key(hwnd: HWND, key: qlite::documents::media::PlayKey) -> bool {
    let took = STATE.with(|s| s.borrow_mut().as_mut().is_some_and(|v| v.shown.preview_mut().document_mut().media_key(key)));
    if took {
        unsafe {
            let _ = InvalidateRect(hwnd, None, false);
        }
    }
    took
}

fn navigate(hwnd: HWND, nav: Nav) {
    STATE.with(|s| {
        if let Some(v) = s.borrow_mut().as_mut() {
            v.shown.preview_mut().navigate(nav);
        }
    });
    unsafe {
        let _ = InvalidateRect(hwnd, None, false);
    }
}

/// Ctrl+wheel: zoom around the cursor at client point (`x`, `y`); paint clamps the scroll.
fn zoom(hwnd: HWND, notches: i32, x: i32, y: i32) {
    STATE.with(|s| {
        if let Some(v) = s.borrow_mut().as_mut() {
            v.shown.preview_mut().zoom_wheel(notches, x, y);
        }
    });
    unsafe {
        let _ = InvalidateRect(hwnd, None, false);
    }
}

/// A click on a sheet tab switches to that sheet, scrolled to its top-left corner; anywhere
/// else the document decides (an email's attachment name scrolls to that attachment, a grid
/// selects the cell, or with `shift` extends the selection to it).
fn click(hwnd: HWND, x: i32, y: i32, shift: bool) {
    let repaint = STATE.with(|s| s.borrow_mut().as_mut().is_some_and(|v| v.shown.preview_mut().press(x, y, shift, &v.gdi)));
    pressed(hwnd, repaint);
}

/// After a press in the Preview, with or without Ctrl: saves a Fill/Fit choice it made, opens
/// the file again if it was on "Show all", or repaints if the press asked for it.
fn pressed(hwnd: HWND, repaint: bool) {
    save_view_change();
    if STATE.with(|s| s.borrow_mut().as_mut().is_some_and(|v| v.shown.preview_mut().take_show_all())) {
        show_all(hwnd);
        return;
    }
    if repaint {
        unsafe {
            let _ = InvalidateRect(hwnd, None, false);
        }
    }
}

/// The mouse at content point (`x`, `y`) with the button down: the selection follows it. Past
/// the top or bottom edge, the window scrolls towards it, faster the further out it is, and
/// keeps scrolling on a timer while the mouse stays there.
fn drag(hwnd: HWND, x: i32, y: i32) {
    unsafe {
        let mut client = RECT::default();
        let _ = GetClientRect(hwnd, &mut client);
        let bottom = client.bottom - bar_height();
        let over = if y < 0 { y } else if y >= bottom { y - bottom + 1 } else { 0 };
        let (repaint, scrolls) = STATE.with(|s| {
            let mut s = s.borrow_mut();
            let Some(v) = s.as_mut() else { return (false, false) };
            let p = v.shown.preview_mut();
            let scrolls = over != 0 && !p.panning() && p.selects() != Kind::Nothing;
            if scrolls {
                v.shown.preview_mut().scroll_by(over.clamp(-200, 200));
            }
            (v.shown.preview_mut().drag(x, y, &v.gdi) || scrolls, scrolls)
        });
        if scrolls {
            SetTimer(hwnd, AUTOSCROLL_TIMER, AUTOSCROLL_MS, None);
        } else {
            let _ = KillTimer(hwnd, AUTOSCROLL_TIMER);
        }
        if repaint {
            let _ = InvalidateRect(hwnd, None, false);
        }
    }
}

/// Shows the mouse as the Preview says for where it is now: I-beam over text, open hand where a
/// drag (or any Ctrl+drag) moves the content, closed hand while it does. Shown again when the
/// mouse moves, so pressing Ctrl alone changes it at the next move.
fn set_pointer(hwnd: HWND) {
    unsafe {
        let mut pt = windows::Win32::Foundation::POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = ScreenToClient(hwnd, &mut pt);
        (pt.x, pt.y) = to_content(pt.x, pt.y);
        let pointer = STATE.with(|s| {
            let mut s = s.borrow_mut();
            let v = s.as_mut()?;
            // Asked of the keyboard as a whole: Explorer usually has the focus.
            let ctrl = GetAsyncKeyState(VK_CONTROL.0 as i32) < 0;
            Some(v.shown.preview_mut().pointer(pt.x, pt.y, ctrl, &v.gdi))
        });
        let cursor = match pointer.unwrap_or(Pointer::Arrow) {
            Pointer::Arrow => LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            Pointer::Text => LoadCursorW(None, IDC_IBEAM).unwrap_or_default(),
            Pointer::Hand => super::cursor::open_hand(),
            Pointer::Grab => super::cursor::closed_hand(),
        };
        SetCursor(cursor);
    }
}

/// Draws in the theme the Viewer's choice means now (Windows' app mode for "system"), title
/// bar included. Repaints only if that changed.
fn apply_theme(hwnd: HWND) {
    let Some(choice) = STATE.with(|s| s.borrow().as_ref().map(|v| v.settings.theme)) else { return };
    // A hosted Preview keeps the host's theme; closing it goes back to the user's.
    if hosted() {
        return;
    }
    let dark = win_theme::resolve(choice);
    if dark == documents::theme::is_dark() {
        return;
    }
    documents::theme::set_dark(dark);
    win_theme::title_bar(hwnd, dark);
    unsafe {
        let _ = InvalidateRect(hwnd, None, false);
    }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        // With its own title bar, minimize, maximize and close are the window's to run.
        if let Some(r) = super::caption::input(hwnd, msg, wparam, lparam) {
            return r;
        }
        match msg {
            WM_NCCALCSIZE => super::caption::calc_size(hwnd, wparam, lparam).unwrap_or_else(|| DefWindowProcW(hwnd, msg, wparam, lparam)),
            WM_NCHITTEST => {
                let (dx, dy) = offsets();
                let on_button = |x: i32, y: i32| STATE.with(|s| s.borrow().as_ref().is_some_and(|v| v.shown.preview().over_title_button(x - dx, y - dy)));
                super::caption::hit_test(hwnd, lparam, on_button).unwrap_or_else(|| DefWindowProcW(hwnd, msg, wparam, lparam))
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                paint(hwnd);
                LRESULT(0)
            }
            WM_SIZE => {
                // Maximizing changes the title bar's height.
                let _ = InvalidateRect(hwnd, None, false);
                LRESULT(0)
            }
            WM_KEYDOWN => {
                use qlite::hotkey::Action;
                match key_action(VIRTUAL_KEY(wparam.0 as u16)) {
                    Some(Action::PreviewKey) => close_on_preview_key(hwnd),
                    Some(Action::Close) => dismiss(hwnd),
                    Some(Action::SelectAll) => {
                        if STATE.with(|s| s.borrow_mut().as_mut().is_some_and(|v| v.shown.preview_mut().select_all())) {
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    }
                    Some(Action::Copy) => copy(hwnd),
                    Some(Action::Pin) => toggle_pin(hwnd),
                    Some(Action::ToggleView) => toggle_view(hwnd),
                    Some(Action::ToggleThumbnails) => toggle_thumbnails(hwnd),
                    Some(Action::Reload) => reload(hwnd),
                    Some(Action::Play(key)) => {
                        media_key(hwnd, key);
                    }
                    Some(Action::Move { play, nav }) => {
                        if !play.is_some_and(|key| media_key(hwnd, key)) {
                            navigate(hwnd, nav);
                        }
                    }
                    None => {}
                }
                LRESULT(0)
            }
            // An Alt+ preview key arrives as a system key.
            WM_SYSKEYDOWN if key_action(VIRTUAL_KEY(wparam.0 as u16)) == Some(qlite::hotkey::Action::PreviewKey) => {
                close_on_preview_key(hwnd);
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                let (x, y) = content_point(lparam);
                // The Pin button: the same as P.
                if STATE.with(|s| s.borrow().as_ref().is_some_and(|v| v.shown.preview().over_pin(x, y))) {
                    toggle_pin(hwnd);
                    return LRESULT(0);
                }
                // Open, in the title bar.
                if STATE.with(|s| s.borrow().as_ref().is_some_and(|v| v.shown.preview().over_open(x, y))) {
                    open_in_app(hwnd);
                    return LRESULT(0);
                }
                // Keep getting the mouse while the button is down, so a drag can leave the window.
                SetCapture(hwnd);
                if wparam.0 & MK_CONTROL != 0 {
                    // Ctrl+drag moves the content, even over text and cells.
                    let repaint = STATE.with(|s| s.borrow_mut().as_mut().is_some_and(|v| v.shown.preview_mut().ctrl_press(x, y, &v.gdi)));
                    pressed(hwnd, repaint);
                } else {
                    click(hwnd, x, y, wparam.0 & MK_SHIFT != 0);
                }
                set_pointer(hwnd);
                LRESULT(0)
            }
            // The middle button moves the content in any Preview, over text and cells too.
            WM_MBUTTONDOWN => {
                let (x, y) = content_point(lparam);
                SetCapture(hwnd);
                STATE.with(|s| {
                    if let Some(v) = s.borrow_mut().as_mut() {
                        v.shown.preview_mut().pan_press(x, y);
                    }
                });
                set_pointer(hwnd);
                LRESULT(0)
            }
            WM_LBUTTONDBLCLK => {
                let (x, y) = content_point(lparam);
                if STATE.with(|s| s.borrow_mut().as_mut().is_some_and(|v| v.shown.preview_mut().double_click(x, y, &v.gdi))) {
                    let _ = InvalidateRect(hwnd, None, false);
                }
                save_view_change();
                LRESULT(0)
            }
            WM_MOUSEMOVE if wparam.0 & (MK_LBUTTON | MK_MBUTTON) != 0 && GetCapture() == hwnd => {
                let (x, y) = content_point(lparam);
                drag(hwnd, x, y);
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let (x, y) = content_point(lparam);
                // Ask for WM_MOUSELEAVE, to dim the toggle when the mouse leaves the window.
                let mut track =
                    TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                let _ = TrackMouseEvent(&mut track);
                hover(hwnd, x, y);
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                hover(hwnd, -1, -1);
                LRESULT(0)
            }
            WM_TIMER if wparam.0 == MEDIA_TIMER => {
                let _ = KillTimer(hwnd, MEDIA_TIMER);
                let _ = InvalidateRect(hwnd, None, false);
                LRESULT(0)
            }
            WM_TIMER if wparam.0 == AUTOSCROLL_TIMER => {
                let mut pt = windows::Win32::Foundation::POINT::default();
                if GetCapture() == hwnd && GetCursorPos(&mut pt).is_ok() && ScreenToClient(hwnd, &mut pt).as_bool() {
                    let (x, y) = to_content(pt.x, pt.y);
                    drag(hwnd, x, y);
                } else {
                    let _ = KillTimer(hwnd, AUTOSCROLL_TIMER);
                }
                LRESULT(0)
            }
            WM_LBUTTONUP | WM_MBUTTONUP => {
                let _ = KillTimer(hwnd, AUTOSCROLL_TIMER);
                let _ = ReleaseCapture();
                LRESULT(0)
            }
            // The button went up, or something else took the mouse: a pan ends either way.
            WM_CAPTURECHANGED => {
                STATE.with(|s| {
                    if let Some(v) = s.borrow_mut().as_mut() {
                        v.shown.preview_mut().release();
                    }
                });
                save_volume_change();
                set_pointer(hwnd);
                LRESULT(0)
            }
            WM_SETCURSOR if (lparam.0 & 0xFFFF) as u32 == HTCLIENT => {
                set_pointer(hwnd);
                LRESULT(1)
            }
            // Windows sends the wheel to the window under the cursor, so this scrolls the
            // Preview while Explorer keeps the focus.
            // A touchpad sends part notches, so they add up in `WHEEL` until a whole one.
            WM_MOUSEWHEEL => {
                let delta = ((wparam.0 >> 16) as i16) as i32;
                let what = if wparam.0 & MK_SHIFT != 0 {
                    WheelUse::Sideways
                } else if wparam.0 & MK_CONTROL != 0 {
                    WheelUse::Zoom
                } else {
                    WheelUse::Scroll
                };
                let notches = WHEEL.with(|w| w.borrow_mut().add(what, delta));
                if notches == 0 {
                } else if what == WheelUse::Sideways {
                    // Shift+wheel scrolls sideways: away from the user goes left.
                    navigate(hwnd, Nav::WheelSideways(-notches));
                } else if what == WheelUse::Zoom {
                    // The cursor position comes in screen coordinates.
                    let mut pt = windows::Win32::Foundation::POINT {
                        x: (lparam.0 & 0xFFFF) as i16 as i32,
                        y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
                    };
                    let _ = ScreenToClient(hwnd, &mut pt);
                    let (x, y) = to_content(pt.x, pt.y);
                    zoom(hwnd, notches, x, y);
                } else if !wheel_strip(hwnd, notches, lparam) {
                    navigate(hwnd, Nav::Wheel(notches));
                }
                LRESULT(0)
            }
            // A tilt wheel or a touchpad's sideways swipe: positive is to the right.
            WM_MOUSEHWHEEL => {
                // Same tally as Shift+wheel, but positive is right here and left there.
                let delta = ((wparam.0 >> 16) as i16) as i32;
                let notches = -WHEEL.with(|w| w.borrow_mut().add(WheelUse::Sideways, -delta));
                if notches != 0 {
                    navigate(hwnd, Nav::WheelSideways(notches));
                }
                LRESULT(0)
            }
            WM_COPYDATA => {
                match win_instance::received(lparam) {
                    // A pinned window keeps its file: it never takes a hand-over.
                    Some((tag @ (SHOW_PATH | handover::TOGGLE_PATH | handover::SWITCH_PATH), Some(path))) => path_message(hwnd, tag, &path),
                    // A path message with its file, for a Viewer in an AppContainer.
                    Some((handover::GIVEN_PATH, Some(data))) => match handover::parse_given_path(&data.to_string_lossy()) {
                        Some((how, value, path)) if super::container::take(value, &path) => path_message(hwnd, how.tag(), &path),
                        _ => LRESULT(handover::FILE_REFUSED as isize),
                    },
                    // The Helper finished a "Copy to...".
                    Some((handover::COPY_DONE, Some(data))) => LRESULT(super::copy_out::finished(&data.to_string_lossy()) as isize),
                    // The user answered the Helper's "Load the pictures?" box for this Preview.
                    Some((handover::SERVERS_ANSWERED, Some(data))) => {
                        let Some((ask, yes)) = handover::parse_servers_answer(&data.to_string_lossy()) else { return LRESULT(0) };
                        let mine = STATE.with(|s| {
                            let mut s = s.borrow_mut();
                            s.as_mut().is_some_and(|v| v.shown.preview_mut().document_mut().servers_answered(ask, yes))
                        });
                        if mine {
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                        LRESULT(mine as isize)
                    }
                    // Kept for the path message that follows it (see `host_for_next_show`).
                    Some((handover::HOST, Some(spec))) => {
                        let spec = spec.to_string_lossy();
                        let parsed = (spec.len() <= qlite::host_frame::MAX_SPEC).then(|| HostSpec::parse(&spec));
                        PENDING_HOST.with(|p| *p.borrow_mut() = parsed);
                        LRESULT(1)
                    }
                    Some((RAISE_IF_SHOWING, Some(path))) => {
                        let mine = STATE.with(|s| s.borrow().as_ref().is_some_and(|v| v.shown.shows_pinned(&path)));
                        if mine {
                            raise(hwnd);
                            let _ = FlashWindow(hwnd, true);
                        }
                        LRESULT(mine as isize)
                    }
                    Some((THEME, Some(name))) => {
                        let choice = name.to_str().and_then(Choice::from_name);
                        if let Some(choice) = choice {
                            STATE.with(|s| {
                                if let Some(v) = s.borrow_mut().as_mut() {
                                    v.settings.theme = choice;
                                }
                            });
                            apply_theme(hwnd);
                        }
                        LRESULT(choice.is_some() as isize)
                    }
                    Some((PREVIEW_KEY_CHANGED, Some(name))) => {
                        let key = name.to_str().and_then(|n| qlite::hotkey::Hotkey::parse(n).ok());
                        if let Some(key) = key {
                            PREVIEW_KEY.store(key.pack(), std::sync::atomic::Ordering::Relaxed);
                        }
                        LRESULT(key.is_some() as isize)
                    }
                    // Only a known Fill/Fit choice or page-wheel switch is taken. A Fill/Fit
                    // choice applies from the next file handed over; the wheel switch at once,
                    // as it moves nothing on screen.
                    Some((VIEW, Some(data))) => match data.to_str().and_then(handover::parse_push) {
                        Some(pushed) => {
                            STATE.with(|s| {
                                if let Some(v) = s.borrow_mut().as_mut() {
                                    match pushed {
                                        handover::Pushed::View(key, mode) => v.settings.set_view_mode(key, mode),
                                        handover::Pushed::PageWheel(key, on) => {
                                            v.settings.set_wheel_turns_pages(key, on);
                                            if v.shown.preview().document().view_key() == Some(key) {
                                                v.shown.preview_mut().set_page_wheel(on);
                                            }
                                        }
                                    }
                                }
                            });
                            LRESULT(1)
                        }
                        None => LRESULT(0),
                    },
                    _ => LRESULT(0),
                }
            }
            // Windows switched between light and dark apps: follow it if set to.
            WM_SETTINGCHANGE if win_theme::is_color_change(lparam) => {
                apply_theme(hwnd);
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_SYSCOMMAND if wparam.0 & 0xFFF0 == IDM_PIN => {
                toggle_pin(hwnd);
                LRESULT(0)
            }
            WM_FILE_CHANGED => {
                // Saves come as bursts of writes: reload once they settle.
                if STATE.with(|s| s.borrow().as_ref().is_some_and(|v| v.shown.reloads_on_change())) {
                    SetTimer(hwnd, RELOAD_TIMER, RELOAD_SETTLE_MS, None);
                }
                LRESULT(0)
            }
            WM_CLOSE => {
                dismiss(hwnd);
                LRESULT(0)
            }
            WM_TIMER if wparam.0 == LINGER_TIMER => {
                let _ = KillTimer(hwnd, LINGER_TIMER);
                if STATE.with(|s| s.borrow().as_ref().is_none_or(|v| v.hidden)) {
                    // Nothing came: the Viewer ends as a closed one always did.
                    let _ = DestroyWindow(hwnd);
                }
                LRESULT(0)
            }
            WM_TIMER if wparam.0 == RELOAD_TIMER => {
                let _ = KillTimer(hwnd, RELOAD_TIMER);
                reload(hwnd);
                LRESULT(0)
            }
            // A pinned window sits beside the user's work: when they leave it, hand its pages
            // back to Windows. They come back as it is scrolled.
            WM_ACTIVATE if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE => {
                if STATE.with(|s| s.borrow().as_ref().is_some_and(|v| v.shown.trims_when_inactive())) {
                    let _ = EmptyWorkingSet(GetCurrentProcess());
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_DPICHANGED => {
                let scale = placement::dpi_changed(hwnd, wparam.0, lparam);
                STATE.with(|s| {
                    if let Some(v) = s.borrow_mut().as_mut() {
                        v.shown.preview_mut().set_scale(scale);
                    }
                });
                let _ = InvalidateRect(hwnd, None, false);
                LRESULT(0)
            }
            WM_DESTROY => {
                // A hosted Preview that ends instead of lingering (audio, video) closes here.
                host_closed();
                debug::emit(|| Event::Exit {
                    previews: STATE.with(|s| s.borrow().as_ref().map_or(0, |v| v.shown.previews())),
                });
                // Only the live Preview's place is remembered; a pinned window's isn't.
                let keep = !hosted() && STATE.with(|s| s.borrow().as_ref().is_some_and(|v| !v.bench && v.shown.remembers_place()));
                if keep {
                    placement::save(hwnd);
                }
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

unsafe fn paint(hwnd: HWND) {
    trace("paint begin");
    let mut ps = PAINTSTRUCT::default();
    let hdc = BeginPaint(hwnd, &mut ps);
    let mut rc = RECT::default();
    let _ = GetClientRect(hwnd, &mut rc);

    STATE.with(|s| {
        let mut s = s.borrow_mut();
        let Some(v) = s.as_mut() else { return };
        let painting = Instant::now();
        let caption = super::caption::on().then(|| super::caption::metrics(hwnd));
        v.shown.preview_mut().set_caption(caption);
        let (mut frame, kind) = v.shown.preview_mut().paint(rc.right - rc.left, rc.bottom - rc.top, &v.gdi);
        let bar = v.shown.preview().caption_height();
        frame.shift(v.shown.preview().strip_width(), bar);
        // More to load near the view (an email's attachments): paint again once input is handled.
        if v.shown.preview().document().busy() || v.shown.preview().thumbs_pending() {
            let _ = InvalidateRect(hwnd, None, false);
        }
        if let Some(ms) = v.shown.preview().document().repaint_after().or(v.shown.preview().thumbs_wait()) {
            SetTimer(hwnd, MEDIA_TIMER, ms, None);
        }
        trace("view done");
        let viewed = Instant::now();
        let ps_stats = super::paint::paint_buffered(hdc, &v.gdi, &frame, rc);
        trace("draw done");
        debug::emit(|| {
            let since = match (kind, v.swapped_at.take()) {
                (PaintKind::First, _) => Some(v.start),
                (PaintKind::AfterSwap, at) => at,
                (PaintKind::Repeat, _) => None,
            };
            let vp = v.shown.preview().viewport();
            Event::Paint {
                kind,
                view_ms: (viewed - painting).as_secs_f64() * 1000.0,
                draw_ms: viewed.elapsed().as_secs_f64() * 1000.0,
                items: frame.items.len(),
                texts: ps_stats.texts,
                text_ms: ps_stats.text_ms,
                fill_ms: ps_stats.fill_ms,
                bitmap_ms: ps_stats.bitmap_ms,
                new_fonts: ps_stats.fonts_created,
                width: vp.width,
                height: vp.height,
                scroll_y: vp.scroll_y,
                zoom: vp.zoom,
                scale: vp.scale,
                since_ms: since.map_or(0.0, |at| at.elapsed().as_secs_f64() * 1000.0),
            }
        });

        // Time-to-first-pixel: measured once, after the first complete paint.
        if kind == PaintKind::First {
            let ttfp_ms = v.start.elapsed().as_secs_f64() * 1000.0;
            if v.bench {
                trace("report");
                report(v.shown.title(), ttfp_ms);
                if v.bench_scroll {
                    trace("scroll");
                    let vp = v.shown.preview().viewport();
                    let times = qlite::bench::scroll_script(v.shown.preview_mut().document_mut(), vp, &v.gdi);
                    report_scroll(v.shown.title(), times);
                }
                let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
    });
    let _ = EndPaint(hwnd, &ps);
}

fn report_scroll(title: &str, t: qlite::bench::ScrollTimes) {
    let m = debug::metrics();
    let line = qlite::bench::ScrollRun {
        file: title.to_string(),
        end_ms: t.end_ms,
        page_up_ms: t.page_up_ms,
        end_views: t.end_views,
        peak_ws_mb: m.peak_working_set as f64 / 1_048_576.0,
        private_mb: m.private as f64 / 1_048_576.0,
    }
    .csv_row();
    if let Ok(mut f) = super::trust::open_checked(&super::own_path("qlite-bench-scroll.csv"), super::trust::How::Append, super::trust::Whose::Anyone) {
        let _ = f.write_all(line.as_bytes());
    }
}

fn report(title: &str, ttfp_ms: f64) {
    let m = debug::metrics();
    let (peak_ws, private) = (m.peak_working_set, m.private);
    let line = Run {
        file: title.to_string(),
        ttfp_ms,
        peak_ws_mb: peak_ws as f64 / 1_048_576.0,
        private_mb: private as f64 / 1_048_576.0,
    }
    .csv_row();
    if let Ok(mut f) = super::trust::open_checked(&super::own_path("qlite-bench.csv"), super::trust::How::Append, super::trust::Whose::Anyone) {
        let _ = f.write_all(line.as_bytes());
    }
}

/// Gives sheets the user's short date, which Excel uses for its built-in date formats.
fn set_date_locale() {
    use windows::Win32::Globalization::{GetLocaleInfoEx, LOCALE_SSHORTDATE};
    let mut buf = [0u16; 80];
    let n = unsafe { GetLocaleInfoEx(windows::core::PCWSTR::null(), LOCALE_SSHORTDATE, Some(&mut buf)) };
    if n > 1 {
        documents::sheet::set_date_locale(&String::from_utf16_lossy(&buf[..n as usize - 1]));
    }
}
