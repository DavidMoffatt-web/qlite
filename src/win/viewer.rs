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
    fs::OpenOptions,
    io::Write,
    path::Path,
    time::Instant,
};

use qlite::{
    bench::Run,
    cli::ViewerArgs,
    documents::{self, select::Kind, theme::Choice, Nav},
    preview::PaintKind,
    shown::{Pin, ShownFile},
    settings::WindowRect,
    handover::{self, Unpin, PINNED, PIN_REFUSED, RAISE_IF_SHOWING, SHOW_PATH, THEME, UNPINNED, VIEWER_MUTEX, VIEWER_WINDOW_CLASS},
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
    debug, instance as win_instance, log_path,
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
    /// The Viewer mutex, held while this is the live Preview and released while pinned.
    mutex: Option<HANDLE>,
    /// While pinned: the watch on the file, for reloading it when it is saved.
    watch: Option<Watch>,
    /// Light, dark or as Windows is, from the settings file and then the tray menu.
    theme: Choice,
}

/// The window menu's Pin item (a system command id: below 0xF000, low four bits clear).
const IDM_PIN: usize = 0x0010;
/// Timer that lets a burst of writes settle before a pinned window reloads.
const RELOAD_TIMER: usize = 1;
/// Ticks while a text drag is held past the window's top or bottom edge, scrolling it.
const AUTOSCROLL_TIMER: usize = 2;
const AUTOSCROLL_MS: u32 = 30;
const RELOAD_SETTLE_MS: u32 = 300;
/// Repaints an audio preview's clock while it plays (see `Document::repaint_after`).
const MEDIA_TIMER: usize = 3;
/// Sent once the mouse leaves the window, after a `TrackMouseEvent` (in Win32::UI::Controls,
/// a feature this crate does not otherwise need).
const WM_MOUSELEAVE: u32 = 0x02A3;

/// The preview key from the settings file: it closes the Preview as Space does.
static PREVIEW_KEY: std::sync::OnceLock<qlite::hotkey::Hotkey> = std::sync::OnceLock::new();

/// Whether this key press is the settings file's preview key (Space always closes too).
unsafe fn is_preview_key(vk: VIRTUAL_KEY) -> bool {
    let Some(key) = PREVIEW_KEY.get() else { return false };
    let down = |k: VIRTUAL_KEY| GetKeyState(k.0 as i32) < 0;
    let held = qlite::helper::Modifiers {
        ctrl: down(VK_CONTROL),
        shift: down(VK_SHIFT),
        alt: down(VK_MENU),
        win: down(VK_LWIN) || down(VK_RWIN),
    };
    !key.is_plain_space() && key.matches(vk.0, held)
}

thread_local! {
    static STATE: RefCell<Option<Viewer>> = const { RefCell::new(None) };
}

pub fn run(args: ViewerArgs) {
    let start = start_time();
    set_trace(args.trace);
    trace(&format!("start {}", args.file.display()));

    // Held until exit, so the Helper and later Viewers know a Preview is open or opening.
    let (mutex, another) = win_instance::claim(handover::VIEWER_MUTEX);
    if handover::viewer_start(another, args.bench) == handover::ViewerStart::HandOver {
        if let Some(hwnd) = win_instance::viewer_window() {
            let tag = if args.toggle { handover::TOGGLE_PATH } else { SHOW_PATH };
            if win_instance::send(hwnd, tag, Some(&args.file)) {
                return;
            }
        }
        // The other Viewer is still starting or is going away: show our own window.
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

    // Read fresh for every Preview, so edits to the file apply to the next one.
    let settings = super::load_settings().settings;
    let _ = PREVIEW_KEY.set(settings.preview_key);
    // Before the document opens: a picture blends its see-through pixels onto the surround.
    documents::theme::set_dark(win_theme::resolve(settings.theme));
    let ctx = settings.open_context(args.pdfium.clone());
    let opening = Instant::now();
    // After a failed Viewer, a card says so rather than trying the file again.
    let shown = ShownFile::open(&args.file, ctx, args.failed);
    trace(&format!("loaded {}", shown.preview().document().kind()));
    log_open(false, &shown, opening, args.failed);
    let title = shown.window_title();
    let mut shown = shown;
    if let Some(key) = shown.preview().document().view_key() {
        shown.preview_mut().set_mode(settings.view_mode(key));
    }
    STATE.with(|s| {
        *s.borrow_mut() = Some(Viewer {
            shown,
            gdi: Gdi::new(),
            start,
            bench: args.bench,
            bench_scroll: args.bench_scroll,
            swapped_at: None,
            mutex,
            watch: None,
            theme: settings.theme,
        })
    });

    unsafe { run_window(&title, settings.window) };

    // Audio and video are stopped and let go here, while Media Foundation's threads still
    // run. Left to the process exit, the player's teardown ran after Windows had ended those
    // threads: the Viewer never finished exiting, kept playing with no window, and held
    // qlite.exe and the Viewer mutex. Other documents are left for the exit to free, which
    // is quicker.
    let media = STATE.with(|s| s.borrow().as_ref().is_some_and(|v| matches!(v.shown.preview().document().kind(), "audio" | "video")));
    if media {
        // If letting the player go ever hangs, the process ends anyway.
        std::thread::spawn(|| {
            std::thread::sleep(MEDIA_EXIT_LIMIT);
            end_now();
        });
        drop(STATE.with(|s| s.borrow_mut().take()));
        // Nothing is left to do, and the DLLs' own exit work (Media Foundation's included) is
        // the part that hung: end here without it. The debug log is written unbuffered.
        end_now();
    }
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
fn log_open(swap: bool, shown: &ShownFile, opening: Instant, failed: bool) {
    debug::emit(|| {
        let (path, doc) = (shown.path(), shown.preview().document());
        let meta = std::fs::metadata(path).ok();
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
    let Some(title) = STATE.with(|s| s.borrow().as_ref().map(|v| v.shown.window_title())) else { return };
    let wide: Vec<u16> = title.encode_utf16().chain(Some(0)).collect();
    let _ = SetWindowTextW(hwnd, PCWSTR(wide.as_ptr()));
}

/// Shows another file in this Preview (handed over by the Helper or a second Viewer). A pinned
/// window keeps its file and answers false.
fn swap_to(hwnd: HWND, path: &Path) -> bool {
    trace(&format!("swap {}", path.display()));
    let swapped = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let Some(v) = s.as_mut() else { return false };
        let opening = Instant::now();
        if !v.shown.swap(path) {
            return false;
        }
        if let Some(key) = v.shown.preview().document().view_key() {
            // Read again: a pinned window may have changed the choice since this opened.
            v.shown.preview_mut().set_mode(super::load_settings().settings.view_mode(key));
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
        }
    }
    swapped
}

/// F or a click on the Fill / Fit toggle: saves the choice the Preview just made, for the
/// next Preview of that kind (this window and pinned ones keep what they show).
fn save_view_change() {
    let change = STATE.with(|s| s.borrow_mut().as_mut().filter(|v| !v.bench).and_then(|v| v.shown.preview_mut().take_view_change()));
    let Some((key, mode)) = change else { return };
    trace(&format!("view {key} = {}", mode.name()));
    super::settings_save::save(qlite::settings::Change::View(key, mode));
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
        let _ = DestroyWindow(hwnd);
    }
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
            v.shown.reload();
            log_open(true, &v.shown, opening, false);
        }
    });
    unsafe {
        let _ = InvalidateRect(hwnd, None, false);
    }
}

/// P or the window menu's Pin: pins the live Preview, or unpins a pinned one.
fn toggle_pin(hwnd: HWND) {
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
    let Some(Pin::Pinned { reloaded }) = pinned else {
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
        if reloaded {
            let _ = InvalidateRect(hwnd, None, false);
        }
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

unsafe fn run_window(title: &str, saved: Option<WindowRect>) {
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
    // Pictures decoded off the paint path repaint this window when they are ready.
    super::platform::set_wake_window(hwnd);
    // The window exists: a Helper waiting to hand over a file can do it now.
    win_instance::signal_ready();
    trace("window created");
    let scale = placement::scale_of(hwnd);
    STATE.with(|s| {
        if let Some(v) = s.borrow_mut().as_mut() {
            v.shown.preview_mut().set_scale(scale);
        }
    });
    // Shown without activation: Explorer keeps the keyboard, so Space/Esc and (later) the
    // arrow keys still go there. Clicking the Preview gives it focus as usual.
    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    // And raised to the top of the topmost band, still without taking the focus.
    raise(hwnd);
    // Sends WM_PAINT straight to wndproc: the first frame is drawn before the loop starts.
    let _ = UpdateWindow(hwnd);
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

/// Ctrl+C: puts the selected cells on the clipboard as text. The text exists only for the
/// copy; nothing is kept in the Viewer afterwards.
fn copy(hwnd: HWND) {
    let Some(text) = STATE.with(|s| s.borrow_mut().as_mut().and_then(|v| v.shown.preview_mut().copy(&v.gdi))) else { return };
    let wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
    drop(text);
    unsafe {
        use windows::Win32::{
            Foundation::{GlobalFree, HANDLE, HGLOBAL},
            System::{DataExchange::*, Memory::*, Ole::CF_UNICODETEXT},
        };
        let Ok(mem) = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2) else { return };
        let ptr = GlobalLock(mem) as *mut u16;
        if ptr.is_null() {
            let _ = GlobalFree(mem);
            return;
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
        let _ = GlobalUnlock(mem);
        if OpenClipboard(hwnd).is_err() {
            let _ = GlobalFree(mem);
            return;
        }
        let _ = EmptyClipboard();
        // On success the clipboard owns the memory; otherwise it is ours to free.
        if SetClipboardData(CF_UNICODETEXT.0 as u32, HANDLE(mem.0)).is_err() {
            let _ = GlobalFree(HGLOBAL(mem.0));
        }
        let _ = CloseClipboard();
    }
}

fn key_nav(vk: VIRTUAL_KEY) -> Option<Nav> {
    Some(match vk {
        VK_UP => Nav::LineUp,
        VK_DOWN => Nav::LineDown,
        VK_LEFT => Nav::LineLeft,
        VK_RIGHT => Nav::LineRight,
        VK_PRIOR => Nav::PageUp,
        VK_NEXT => Nav::PageDown,
        VK_HOME => Nav::Home,
        VK_END => Nav::End,
        _ => return None,
    })
}

/// Enter, Left and Right for audio and video: play or pause, and jump back or forward.
/// False for other keys and other documents.
fn media_key(hwnd: HWND, vk: VIRTUAL_KEY) -> bool {
    use qlite::documents::media::PlayKey;
    let key = match vk {
        VK_RETURN => PlayKey::Toggle,
        VK_LEFT => PlayKey::Back,
        VK_RIGHT => PlayKey::Forward,
        _ => return false,
    };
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
    let switched = STATE.with(|s| s.borrow_mut().as_mut().is_some_and(|v| v.shown.preview_mut().press(x, y, shift, &v.gdi)));
    save_view_change();
    if switched {
        unsafe {
            let _ = InvalidateRect(hwnd, None, false);
        }
    }
}

/// The mouse at client point (`x`, `y`) with the button down: the selection follows it. Past
/// the top or bottom edge, the window scrolls towards it, faster the further out it is, and
/// keeps scrolling on a timer while the mouse stays there.
fn drag(hwnd: HWND, x: i32, y: i32) {
    unsafe {
        let mut client = RECT::default();
        let _ = GetClientRect(hwnd, &mut client);
        let over = if y < 0 { y } else if y >= client.bottom { y - client.bottom + 1 } else { 0 };
        let (repaint, scrolls) = STATE.with(|s| {
            let mut s = s.borrow_mut();
            let Some(v) = s.as_mut() else { return (false, false) };
            let scrolls = over != 0 && v.shown.preview_mut().selects() != Kind::Nothing;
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

/// Draws in the theme the Viewer's choice means now (Windows' app mode for "system"), title
/// bar included. Repaints only if that changed.
fn apply_theme(hwnd: HWND) {
    let Some(choice) = STATE.with(|s| s.borrow().as_ref().map(|v| v.theme)) else { return };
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
        match msg {
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                paint(hwnd);
                LRESULT(0)
            }
            WM_SIZE => {
                let _ = InvalidateRect(hwnd, None, false);
                LRESULT(0)
            }
            WM_KEYDOWN => {
                let vk = VIRTUAL_KEY(wparam.0 as u16);
                let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
                if is_preview_key(vk) {
                    close_on_preview_key(hwnd);
                } else if ctrl && vk == VK_A {
                    if STATE.with(|s| s.borrow_mut().as_mut().is_some_and(|v| v.shown.preview_mut().select_all())) {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                } else if ctrl && (vk == VK_C || vk == VK_INSERT) {
                    copy(hwnd);
                } else if vk == VK_ESCAPE {
                    let _ = DestroyWindow(hwnd);
                } else if vk == VK_SPACE {
                    close_on_preview_key(hwnd);
                } else if vk == VK_P && !ctrl {
                    toggle_pin(hwnd);
                } else if vk == VK_F && !ctrl {
                    toggle_view(hwnd);
                } else if vk == VK_F5 {
                    reload(hwnd);
                } else if media_key(hwnd, vk) {
                } else if let Some(nav) = key_nav(vk) {
                    navigate(hwnd, nav);
                }
                LRESULT(0)
            }
            // An Alt+ preview key arrives as a system key.
            WM_SYSKEYDOWN if is_preview_key(VIRTUAL_KEY(wparam.0 as u16)) => {
                close_on_preview_key(hwnd);
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                let (x, y) = ((lparam.0 & 0xFFFF) as i16 as i32, ((lparam.0 >> 16) & 0xFFFF) as i16 as i32);
                // Keep getting the mouse while the button is down, so a drag can leave the window.
                SetCapture(hwnd);
                click(hwnd, x, y, wparam.0 & MK_SHIFT != 0);
                LRESULT(0)
            }
            WM_LBUTTONDBLCLK => {
                let (x, y) = ((lparam.0 & 0xFFFF) as i16 as i32, ((lparam.0 >> 16) & 0xFFFF) as i16 as i32);
                if STATE.with(|s| s.borrow_mut().as_mut().is_some_and(|v| v.shown.preview_mut().double_click(x, y, &v.gdi))) {
                    let _ = InvalidateRect(hwnd, None, false);
                }
                save_view_change();
                LRESULT(0)
            }
            WM_MOUSEMOVE if wparam.0 & MK_LBUTTON != 0 && GetCapture() == hwnd => {
                let (x, y) = ((lparam.0 & 0xFFFF) as i16 as i32, ((lparam.0 >> 16) & 0xFFFF) as i16 as i32);
                drag(hwnd, x, y);
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let (x, y) = ((lparam.0 & 0xFFFF) as i16 as i32, ((lparam.0 >> 16) & 0xFFFF) as i16 as i32);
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
                    drag(hwnd, pt.x, pt.y);
                } else {
                    let _ = KillTimer(hwnd, AUTOSCROLL_TIMER);
                }
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let _ = KillTimer(hwnd, AUTOSCROLL_TIMER);
                let _ = ReleaseCapture();
                LRESULT(0)
            }
            WM_SETCURSOR if (lparam.0 & 0xFFFF) as u32 == HTCLIENT => {
                let mut pt = windows::Win32::Foundation::POINT::default();
                let _ = GetCursorPos(&mut pt);
                let _ = ScreenToClient(hwnd, &mut pt);
                let text = STATE.with(|s| {
                    s.borrow_mut().as_mut().is_some_and(|v| {
                        let p = v.shown.preview_mut();
                        !p.over_toggle(pt.x, pt.y) && p.selects() == Kind::Text
                    })
                });
                SetCursor(LoadCursorW(None, if text { IDC_IBEAM } else { IDC_ARROW }).unwrap_or_default());
                LRESULT(1)
            }
            // Windows sends the wheel to the window under the cursor, so this scrolls the
            // Preview while Explorer keeps the focus.
            WM_MOUSEWHEEL => {
                let notches = ((wparam.0 >> 16) as i16) as i32 / 120;
                if notches == 0 {
                } else if wparam.0 & MK_CONTROL != 0 {
                    // The cursor position comes in screen coordinates.
                    let mut pt = windows::Win32::Foundation::POINT {
                        x: (lparam.0 & 0xFFFF) as i16 as i32,
                        y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
                    };
                    let _ = ScreenToClient(hwnd, &mut pt);
                    zoom(hwnd, notches, pt.x, pt.y);
                } else {
                    navigate(hwnd, Nav::Wheel(notches));
                }
                LRESULT(0)
            }
            WM_COPYDATA => {
                match win_instance::received(lparam) {
                    // A pinned window keeps its file: it never takes a hand-over.
                    Some((SHOW_PATH, Some(path))) => LRESULT(swap_to(hwnd, &path) as isize),
                    Some((handover::TOGGLE_PATH, Some(path))) => {
                        let same = STATE.with(|s| s.borrow().as_ref().is_some_and(|v| same_path(v.shown.path(), &path)));
                        if same {
                            close_on_preview_key(hwnd);
                            LRESULT(1)
                        } else {
                            LRESULT(swap_to(hwnd, &path) as isize)
                        }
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
                                    v.theme = choice;
                                }
                            });
                            apply_theme(hwnd);
                        }
                        LRESULT(choice.is_some() as isize)
                    }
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
                debug::emit(|| Event::Exit {
                    previews: STATE.with(|s| s.borrow().as_ref().map_or(0, |v| v.shown.previews())),
                });
                // Only the live Preview's place is remembered; a pinned window's isn't.
                let keep = STATE.with(|s| s.borrow().as_ref().is_some_and(|v| !v.bench && v.shown.remembers_place()));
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
        let (frame, kind) = v.shown.preview_mut().paint(rc.right - rc.left, rc.bottom - rc.top, &v.gdi);
        // More to load near the view (an email's attachments): paint again once input is handled.
        if v.shown.preview().document().busy() {
            let _ = InvalidateRect(hwnd, None, false);
        }
        if let Some(ms) = v.shown.preview().document().repaint_after() {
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
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(log_path("qlite-bench-scroll.csv")) {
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
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(log_path("qlite-bench.csv")) {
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
