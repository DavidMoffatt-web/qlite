//! The administrator's window for a shared copy (`qlite.exe --admin-window`): the same update
//! as `qlite.exe --admin-update`, with buttons; "Start qlite for every user"; and "Settings for
//! everyone...", which opens the settings window over the administrator's file
//! (`--admin-settings`, elevated like this window). The About tab of a shared copy starts it
//! elevated for an administrator (one UAC prompt), and an elevated plain start of a shared copy
//! opens it instead of a tray process.
//!
//! The run itself is `admin_update::act` on a thread of its own: it checks the release against
//! its SHA256SUMS.txt, renames the old files aside (one previous version kept), puts them back
//! if anything fails, and adds a line to the update log. Each line it says lands in the window
//! as a message carrying a boxed `String`.
//!
//! "Start qlite for everyone" sets or removes the machine's startup entry (the value `qlite`
//! under HKLM `...\CurrentVersion\Run`), so every user's qlite starts at sign-in. Nothing here touches a running Helper: every user's
//! qlite sees qlite.exe change and moves over once its Previews close (`self_watch.rs`). This
//! process reads and writes no one's settings; the settings window it opens writes only the
//! administrator's file, which every user's qlite follows (`admin_watch.rs`).

use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
};

use qlite::cli::AdminUpdate;
use qlite::settings::AdminFileState;
use qlite::update::{self, admin_words::Place};
use windows::{
    core::{w, PCWSTR},
    Win32::{
        Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Gdi::{CreateFontIndirectW, DeleteObject, GetSysColorBrush, SetBkMode, SetTextColor, COLOR_WINDOW, HDC, HFONT, TRANSPARENT},
        System::{
            Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED},
            LibraryLoader::GetModuleHandleW,
        },
        UI::{
            Controls::{EM_REPLACESEL, EM_SETSEL},
            HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow, SystemParametersInfoForDpi},
            Input::KeyboardAndMouse::EnableWindow,
            Shell::{Common::COMDLG_FILTERSPEC, FileOpenDialog, IFileOpenDialog, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, SIGDN_FILESYSPATH},
            WindowsAndMessaging::*,
        },
    },
};

use super::admin_update::{self, Say};
use super::pane::Machine;

const CLASS: PCWSTR = w!("qlite_admin_update");
const TITLE: &str = "qlite administrator";

/// The client size, in 96-DPI pixels.
const CLIENT_W: i32 = 560;
const CLIENT_H: i32 = 680;

const ID_GITHUB: i32 = 101;
const ID_ZIP: i32 = 102;
const ID_ROLLBACK: i32 = 103;
const ID_LOG: i32 = 104;
const ID_NOTE: i32 = 105;
const ID_USERS: i32 = 106;
const ID_SETTINGS: i32 = 108;
const ID_TESTSTATUS: i32 = 110;
const ID_TESTCHANNEL: i32 = 111;
const ID_TESTUPDATE: i32 = 112;
const ID_TESTROLLBACK: i32 = 113;
const ID_TESTUSERS: i32 = 114;
const ID_TESTSAVE: i32 = 115;
const ID_ADMINSTATUS: i32 = 116;
/// The test copy's channels, in the list's order.
const TEST_CHANNELS: [(update::Channel, &str); 2] = [(update::Channel::Beta, "Beta builds"), (update::Channel::Test, "Test builds (newest)")];
const ID_EVERYONE: i32 = 107;
const ID_OUTLOOK: i32 = 117;
/// The timer that looks again at who runs qlite.
const USERS_TIMER: usize = 1;
const USERS_EVERY_MS: u32 = 2000;
const ID_CLOSE: i32 = 2; // IDCANCEL: Esc

/// A `String`: one line the run said.
const WM_LINE: u32 = WM_APP + 1;
/// The run ended; wparam is its exit code.
const WM_DONE: u32 = WM_APP + 2;

/// A control and where it goes, in 96-DPI pixels.
type Placed = (HWND, (i32, i32, i32, i32));

thread_local! {
    static PLACED: RefCell<Vec<Placed>> = const { RefCell::new(Vec::new()) };
    static FONT: Cell<HFONT> = const { Cell::new(HFONT(std::ptr::null_mut())) };
    /// What the settings-for-everyone line last said, so a change is told once in the log.
    static ADMIN_STATUS: RefCell<String> = const { RefCell::new(String::new()) };
}
/// An update or rollback is running.
static BUSY: AtomicBool = AtomicBool::new(false);
/// An update or rollback has run in this window: users still on the renamed-aside files are
/// waiting to move over.
static SWAPPED: AtomicBool = AtomicBool::new(false);

/// The run under way is the test copy's.
static TEST_RUN: AtomicBool = AtomicBool::new(false);

fn busy() -> bool {
    BUSY.load(Ordering::Relaxed)
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn scale(v: i32, dpi: u32) -> i32 {
    (v as i64 * dpi as i64 / 96) as i32
}

/// The main copy's folder: this one's, or the one beside it when this is the test copy.
fn folder() -> Option<PathBuf> {
    update::run::copy_dir(&std::env::current_exe().ok()?).map(|d| qlite::test_copy::main_of(d, qlite::test_copy::has_exe))
}

/// The test copy's folder (there or not).
fn test_folder() -> Option<PathBuf> {
    folder().map(|d| qlite::test_copy::test_of(&d, qlite::test_copy::has_exe))
}

/// Said when this copy's folder is one users can change themselves.
const NOT_LOCKED: &str = "Install qlite in a folder only administrators can change, such as Program Files, to turn on Start for every user, classic Outlook's previews and the test copy.";

/// Whether this copy's folder is one only administrators can change (see
/// `trust::admin_only_folder`): the startup entry for every user points into it.
fn locked() -> bool {
    folder().is_some_and(|d| super::trust::admin_only_folder(&d))
}

/// Whether the test copy may be installed or updated: this copy's folder is locked, and so is
/// the test copy's if it is already there.
fn test_allowed(locked: bool) -> bool {
    locked && test_folder().is_some_and(|t| !t.exists() || super::trust::admin_only_folder(&t))
}

/// Whether the previous version is there to go back to.
fn has_previous() -> bool {
    folder().is_some_and(|d| d.join("qlite.exe.old").is_file())
}

pub fn run() {
    unsafe {
        // One such window: a second start brings the open one forward.
        if let Ok(open) = FindWindowW(CLASS, PCWSTR::null()) {
            if !open.0.is_null() {
                let _ = ShowWindow(open, SW_RESTORE);
                let _ = SetForegroundWindow(open);
                return;
            }
        }
        let hinst: HINSTANCE = GetModuleHandleW(None).map(Into::into).unwrap_or_default();
        super::settings_window::common_controls(hinst);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let dpi_sys = windows::Win32::UI::HiDpi::GetDpiForSystem();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(proc_),
            hInstance: hinst,
            hIcon: super::icon::load(super::icon::big_px(dpi_sys)).unwrap_or_default(),
            hIconSm: super::icon::load(super::icon::small_px(dpi_sys)).unwrap_or_default(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: GetSysColorBrush(COLOR_WINDOW),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
        let title = wide(TITLE);
        let Ok(main) = CreateWindowExW(WS_EX_CONTROLPARENT, CLASS, PCWSTR(title.as_ptr()), style, CW_USEDEFAULT, CW_USEDEFAULT, 100, 100, None, None, hinst, None) else {
            return;
        };
        let dpi = GetDpiForWindow(main).max(96);
        let mut r = RECT { left: 0, top: 0, right: scale(CLIENT_W, dpi), bottom: scale(CLIENT_H, dpi) };
        let _ = AdjustWindowRectExForDpi(&mut r, style, false, WS_EX_CONTROLPARENT, dpi);
        let _ = SetWindowPos(main, None, 0, 0, r.right - r.left, r.bottom - r.top, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
        super::theme::title_bar(main, super::theme::resolve(qlite::documents::theme::Choice::System));

        build(main, hinst);
        layout(main, dpi);
        refresh(main);
        // The main copy's own version: this window may be the test copy's.
        let main_dir = folder();
        let version = main_dir.as_ref().and_then(|d| admin_update::file_version(&d.join("qlite.exe"))).map_or_else(|| "?".to_string(), |v| v.to_string());
        let dir = main_dir.map_or_else(|| "?".to_string(), |d| d.display().to_string());
        say(main, &format!("qlite {version} is installed in {dir}."));
        if !super::trust::elevated() {
            say(main, "This window isn't running as administrator, so it can't change that folder. Close it and open qlite.exe with Run as administrator.");
        } else if !locked() {
            say(main, NOT_LOCKED);
        }
        say_everyone(main);
        say_outlook(main);
        show_users(main);
        fill_test(main);
        SetTimer(main, USERS_TIMER, USERS_EVERY_MS, None);
        let _ = ShowWindow(main, SW_SHOW);
        let _ = SetForegroundWindow(main);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if IsDialogMessageW(main, &msg).as_bool() {
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = DeleteObject(FONT.with(Cell::get));
    }
}

unsafe fn add(main: HWND, class: PCWSTR, text: &str, style: u32, ex: WINDOW_EX_STYLE, id: i32, rect: (i32, i32, i32, i32)) -> HWND {
    let text = wide(text);
    let hinst: HINSTANCE = GetModuleHandleW(None).map(Into::into).unwrap_or_default();
    let hwnd = CreateWindowExW(ex, class, PCWSTR(text.as_ptr()), WINDOW_STYLE(style) | WS_CHILD | WS_VISIBLE, 0, 0, 0, 0, main, HMENU(id as isize as *mut _), hinst, None)
        .unwrap_or_default();
    PLACED.with(|p| p.borrow_mut().push((hwnd, rect)));
    hwnd
}

unsafe fn build(main: HWND, _hinst: HINSTANCE) {
    let btn = w!("BUTTON");
    let heading = |text: &str, y: i32| add(main, w!("STATIC"), text, 0, WINDOW_EX_STYLE(0), -1, (14, y, 532, 20));
    let note = |text: &str, rect| add(main, w!("STATIC"), text, 0, WINDOW_EX_STYLE(0), ID_NOTE, rect);
    let push = (BS_PUSHBUTTON as u32) | WS_TABSTOP.0;

    heading("Update qlite for everyone", 12);
    note(
        "Installs a release for every user of this computer. Each user's qlite moves over to it by itself once their previews close; nobody has to sign out. Your own open previews close first.",
        (14, 34, 532, 52),
    );
    add(main, btn, "Update from GitHub", (BS_DEFPUSHBUTTON as u32) | WS_TABSTOP.0, WINDOW_EX_STYLE(0), ID_GITHUB, (14, 90, 170, 30));
    add(main, btn, "Install from zip...", push, WINDOW_EX_STYLE(0), ID_ZIP, (194, 90, 170, 30));
    add(main, btn, "Roll back", push, WINDOW_EX_STYLE(0), ID_ROLLBACK, (374, 90, 172, 30));
    add(main, w!("STATIC"), "", 0, WINDOW_EX_STYLE(0), ID_USERS, (14, 128, 532, 36));

    heading("Every user of this computer", 176);
    add(main, btn, "Start qlite for every user when they sign in", (BS_AUTOCHECKBOX as u32) | WS_TABSTOP.0, WINDOW_EX_STYLE(0), ID_EVERYONE, (14, 198, 532, 22));
    add(main, btn, "Let classic Outlook use qlite's previews (each user still turns them on)", (BS_AUTOCHECKBOX as u32) | WS_TABSTOP.0, WINDOW_EX_STYLE(0), ID_OUTLOOK, (14, 222, 532, 22));
    add(main, btn, "Settings for everyone...", push, WINDOW_EX_STYLE(0), ID_SETTINGS, (14, 252, 190, 30));
    note(
        "File types, file managers, the sandbox, update checks: set them for every user, or lock whole tabs. Signed-in users get the change within seconds.",
        (214, 248, 332, 52),
    );

    add(main, w!("STATIC"), "", 0, WINDOW_EX_STYLE(0), ID_ADMINSTATUS, (14, 304, 532, 36));
    heading("Test builds for some users", 344);
    add(main, w!("STATIC"), "", 0, WINDOW_EX_STYLE(0), ID_TESTSTATUS, (14, 366, 532, 36));
    add(main, w!("STATIC"), "Get:", 0, WINDOW_EX_STYLE(0), -1, (14, 411, 34, 20));
    let channel = add(main, w!("COMBOBOX"), "", CBS_DROPDOWNLIST as u32 | WS_TABSTOP.0 | WS_VSCROLL.0, WINDOW_EX_STYLE(0), ID_TESTCHANNEL, (50, 406, 172, 200));
    for (_, name) in TEST_CHANNELS {
        let t = wide(name);
        SendMessageW(channel, CB_ADDSTRING, WPARAM(0), LPARAM(t.as_ptr() as isize));
    }
    add(main, btn, "Install or update test copy", push, WINDOW_EX_STYLE(0), ID_TESTUPDATE, (232, 404, 180, 30));
    add(main, btn, "Roll back test copy", push, WINDOW_EX_STYLE(0), ID_TESTROLLBACK, (420, 404, 126, 30));
    add(main, w!("STATIC"), "Test users:", 0, WINDOW_EX_STYLE(0), -1, (14, 449, 80, 20));
    add(main, w!("EDIT"), "", ES_AUTOHSCROLL as u32 | WS_TABSTOP.0, WS_EX_CLIENTEDGE, ID_TESTUSERS, (96, 445, 352, 24));
    add(main, btn, "Save", push, WINDOW_EX_STYLE(0), ID_TESTSAVE, (456, 443, 90, 28));
    note(
        "Names as Windows shows them (alice, or DOMAIN\\alice), separated by commas. Listed users move to the test copy within seconds once their previews close; take a name off to move them back.",
        (96, 474, 450, 46),
    );

    let log = (ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL) as u32 | WS_VSCROLL.0 | WS_TABSTOP.0;
    add(main, w!("EDIT"), "", log, WS_EX_CLIENTEDGE, ID_LOG, (14, 526, 532, 100));
    add(main, btn, "Close", push, WINDOW_EX_STYLE(0), ID_CLOSE, (CLIENT_W - 104, CLIENT_H - 44, 90, 30));
}

unsafe fn layout(_main: HWND, dpi: u32) {
    let mut ncm = NONCLIENTMETRICSW { cbSize: std::mem::size_of::<NONCLIENTMETRICSW>() as u32, ..Default::default() };
    let font = if SystemParametersInfoForDpi(SPI_GETNONCLIENTMETRICS.0, ncm.cbSize, Some(std::ptr::from_mut(&mut ncm).cast()), 0, dpi).is_ok() {
        CreateFontIndirectW(&ncm.lfMessageFont)
    } else {
        HFONT::default()
    };
    for (hwnd, (x, y, w, h)) in PLACED.with(|p| p.borrow().clone()) {
        let _ = SetWindowPos(hwnd, None, scale(x, dpi), scale(y, dpi), scale(w, dpi), scale(h, dpi), SWP_NOZORDER | SWP_NOACTIVATE);
        SendMessageW(hwnd, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(0));
    }
    let old = FONT.with(|f| f.replace(font));
    if !old.is_invalid() {
        let _ = DeleteObject(old);
    }
}

fn item(main: HWND, id: i32) -> HWND {
    unsafe { GetDlgItem(main, id).unwrap_or_default() }
}

/// The buttons, from whether a run is going and whether there is a version to go back to.
fn refresh(main: HWND) {
    unsafe {
        let idle = !busy() && super::trust::elevated();
        for id in [ID_GITHUB, ID_ZIP] {
            let _ = EnableWindow(item(main, id), idle);
        }
        let _ = EnableWindow(item(main, ID_ROLLBACK), idle && has_previous());
        let _ = EnableWindow(item(main, ID_CLOSE), !busy());
        let locked = locked();
        let on = super::tray::machine_startup().is_some();
        // Turning the entry on needs a locked folder; turning it off is always possible.
        let _ = EnableWindow(item(main, ID_EVERYONE), super::trust::elevated() && (locked || on));
        let _ = EnableWindow(item(main, ID_SETTINGS), super::trust::elevated());
        let test_there = test_folder().is_some_and(|d| d.join("qlite.exe").is_file());
        let test_ok = test_allowed(locked);
        let _ = EnableWindow(item(main, ID_TESTUPDATE), idle && test_ok);
        let _ = EnableWindow(item(main, ID_TESTROLLBACK), idle && test_ok && test_there && test_folder().is_some_and(|d| d.join("qlite.exe.old").is_file()));
        for id in [ID_TESTCHANNEL, ID_TESTUSERS, ID_TESTSAVE] {
            let _ = EnableWindow(item(main, id), super::trust::elevated());
        }
        SendMessageW(item(main, ID_EVERYONE), BM_SETCHECK, WPARAM(usize::from(on)), LPARAM(0));
        let outlook = super::pane::machine() != Machine::No;
        let _ = EnableWindow(item(main, ID_OUTLOOK), super::trust::elevated() && (locked || outlook));
        SendMessageW(item(main, ID_OUTLOOK), BM_SETCHECK, WPARAM(usize::from(outlook)), LPARAM(0));
    }
}

/// The machine's startup entry for this copy: its folder's qlite.exe, quoted, as the Helper.
fn everyone_command() -> Option<String> {
    Some(qlite::helper::startup_command(&folder()?.join("qlite.exe")))
}

/// Says what the machine's startup entry does now, if there is one.
fn say_everyone(main: HWND) {
    let Some(command) = super::tray::machine_startup() else { return };
    let ours = folder().map(|d| d.join("qlite.exe"));
    match qlite::helper::startup_program(&command) {
        Some(p) if ours.is_some_and(|o| same_exe(&p, &o)) => {
            say(main, "qlite starts for every user when they sign in.");
        }
        _ => say(main, &format!("The machine's startup entry runs {command}, not this copy. Untick and tick the box to point it here.")),
    }
}

/// Whether `a` and `b` name the same qlite.exe (Windows paths ignore case).
fn same_exe(a: &std::path::Path, b: &std::path::Path) -> bool {
    let name = |p: &std::path::Path| p.file_name().map(|n| n.to_string_lossy().to_lowercase());
    name(a) == name(b) && matches!((a.parent(), b.parent()), (Some(x), Some(y)) if update::run::same_folder(x, y))
}

/// Turns the machine's startup entry on (pointing at this copy) or off.
fn toggle_everyone(main: HWND) {
    let on = super::tray::machine_startup().is_none();
    if on && !locked() {
        say(main, NOT_LOCKED);
        refresh(main);
        return;
    }
    let result = if on { everyone_command().map_or(Ok(()), |c| super::tray::set_machine_startup(Some(&c))) } else { super::tray::set_machine_startup(None) };
    match result {
        Ok(()) if on => say(main, "qlite now starts for every user at their next sign-in. Users already signed in keep the qlite they have."),
        Ok(()) => say(main, "qlite no longer starts for everyone. Users who ticked Start with Windows in their own tray menu still get it."),
        Err(e) => say(main, &format!("Couldn't change the startup entry: {}", e.message())),
    }
    refresh(main);
}

/// Says how classic Outlook's previews are set up, if they are and something is off.
fn say_outlook(main: HWND) {
    const AGAIN: &str = "Untick and tick \"Let classic Outlook use qlite's previews\"";
    let ours = folder().map(|d| d.join("qlite.exe"));
    match (super::pane::machine(), super::pane::machine_command()) {
        (Machine::No, _) => {}
        (Machine::Some, _) => say(main, &format!("Classic Outlook is set up for some of the file types this qlite reads. {AGAIN} to add the rest.")),
        (Machine::All, Some(c)) if !ours.is_some_and(|o| qlite::helper::startup_program(&c).is_some_and(|p| same_exe(&p, &o))) => {
            say(main, &format!("Classic Outlook's previews start {c}, not this copy. {AGAIN} to point it here."));
        }
        (Machine::All, _) => say(main, "Classic Outlook can use qlite's previews, for users who turn them on."),
    }
}

/// Sets classic Outlook up for every user, starting this copy, or takes that out again.
fn toggle_outlook(main: HWND) {
    let on = super::pane::machine() == Machine::No;
    if on && !locked() {
        say(main, NOT_LOCKED);
        refresh(main);
        return;
    }
    let Some(exe) = folder().map(|d| d.join("qlite.exe")) else { return };
    let result = if on { super::pane::set_machine(&exe) } else { super::pane::clear_machine() };
    match result {
        Ok(()) => {
            say(
                main,
                if on {
                    "Classic Outlook can now use qlite's previews. Each user turns them on under Settings > File managers, then restarts Outlook."
                } else {
                    "Classic Outlook no longer uses qlite's previews. Users who had them on get their earlier previewers back."
                },
            );
            // Every running qlite looks again at once.
            if let Err(why) = touch_admin_file() {
                say(main, &format!("Signed-in users follow when their qlite next starts. {why}"));
            }
        }
        Err(e) => say(main, &format!("Couldn't change classic Outlook's previews: {}", e.message())),
    }
    refresh(main);
}

/// Opens the settings window over the administrator's file, as a process of its own (elevated,
/// as this one is), so this window's memory stays as small as it is.
fn open_settings(main: HWND) {
    let Ok(exe) = std::env::current_exe() else { return };
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("--admin-settings");
    if qlite::cli::debug_flag(&std::env::args().skip(1).collect::<Vec<_>>()) {
        cmd.arg("--debug");
    }
    let spawned = {
        let _spawning = super::low_spawn::spawn_lock();
        cmd.spawn()
    };
    if let Err(e) = spawned {
        say(main, &format!("Couldn't open the settings window: {e}"));
    }
}

/// Says whether every user's qlite follows the administrator's file, and if it is ignored,
/// why and how to fix it (in the log box, once per change).
fn show_admin_status(main: HWND, file: &AdminFileState) {
    let status = file.status();
    if ADMIN_STATUS.with(|s| s.replace(status.clone())) == status {
        return;
    }
    let text = wide(&status);
    unsafe {
        let _ = SetWindowTextW(item(main, ID_ADMINSTATUS), PCWSTR(text.as_ptr()));
    }
    if let AdminFileState::Ignored(why) = file {
        say(main, &format!("Every user's qlite ignores the settings for everyone because {}. {}", why.reason(), why.fix()));
    }
}

/// Fills the test section from the administrator's file: the channel and the users.
fn fill_test(main: HWND) {
    let file = super::trust::read_admin_file();
    show_admin_status(main, &file);
    let admin = file.text().unwrap_or_default();
    let channel = qlite::test_copy::channel(admin);
    let sel = TEST_CHANNELS.iter().position(|(c, _)| *c == channel).unwrap_or(0);
    let users = wide(&qlite::test_copy::users(admin).join(", "));
    unsafe {
        SendMessageW(item(main, ID_TESTCHANNEL), CB_SETCURSEL, WPARAM(sel), LPARAM(0));
        let _ = SetWindowTextW(item(main, ID_TESTUSERS), PCWSTR(users.as_ptr()));
    }
    show_test(main);
}

/// The test copy's line: its version and folder, and who runs it now.
fn show_test(main: HWND) {
    let Some(dir) = test_folder() else { return };
    let exe = dir.join("qlite.exe");
    let text = if exe.is_file() {
        let version = admin_update::file_version(&exe).map_or_else(|| "?".to_string(), |v| v.to_string());
        let users: Vec<String> = running_users(&dir).into_iter().map(|u| u.user).collect();
        let running = if users.is_empty() { "Nobody is running it right now.".to_string() } else { format!("Running for: {}.", users.join(", ")) };
        format!("Test copy: qlite {version} in {}. {running}", dir.display())
    } else {
        format!("No test copy yet. Install makes one in {} from this copy, then updates it.", dir.display())
    };
    let text = wide(&text);
    unsafe {
        let _ = SetWindowTextW(item(main, ID_TESTSTATUS), PCWSTR(text.as_ptr()));
    }
}

fn save_test_users(main: HWND) {
    let edit = item(main, ID_TESTUSERS);
    let mut buf = vec![0u16; 4096];
    let n = unsafe { GetWindowTextW(edit, &mut buf) };
    let names = qlite::test_copy::parse_names(&String::from_utf16_lossy(&buf[..n.max(0) as usize]));
    let change = if names.is_empty() {
        qlite::settings::Edit::Remove { section: "admin", key: "test_users" }
    } else {
        qlite::settings::Edit::Set { section: "admin", key: "test_users", value: qlite::test_copy::users_value(&names) }
    };
    match save_admin_file(&[change]) {
        Ok(()) if names.is_empty() => say(main, "No test users now: anyone on the test copy moves back once their previews close."),
        Ok(()) => say(main, &format!("Test users: {}. They move to the test copy once their previews close.", names.join(", "))),
        Err(why) => say(main, &why),
    }
    fill_test(main);
}

/// After the test copy is made or changed: writes the test users list again, unchanged, so
/// every user's qlite looks at it now. A listed user's qlite only moves when it starts or the
/// administrator's file changes, and a list saved before the test copy existed had nowhere to
/// move them to.
fn nudge_test_users(main: HWND) {
    let AdminFileState::Honoured(admin) = super::trust::read_admin_file() else { return };
    let names = qlite::test_copy::users(&admin);
    if names.is_empty() {
        return;
    }
    let change = qlite::settings::Edit::Set { section: "admin", key: "test_users", value: qlite::test_copy::users_value(&names) };
    match save_admin_file(&[change]) {
        Ok(()) => say(main, &format!("Test users ({}) move to the test copy once their previews close.", names.join(", "))),
        Err(why) => say(main, &why),
    }
}

fn save_test_channel(main: HWND) {
    let sel = unsafe { SendMessageW(item(main, ID_TESTCHANNEL), CB_GETCURSEL, WPARAM(0), LPARAM(0)).0 };
    let Some((channel, name)) = usize::try_from(sel).ok().and_then(|i| TEST_CHANNELS.get(i)) else { return };
    let change = qlite::settings::Edit::Set { section: "admin", key: "test_channel", value: format!("\"{}\"", channel.name()) };
    match save_admin_file(&[change]) {
        Ok(()) => say(main, &format!("Install or update test copy now takes {}.", name.to_lowercase())),
        Err(why) => say(main, &why),
    }
}

/// Makes `edits` in the administrator's file (`%ProgramData%\qlite\settings.toml`), first
/// making its folder, owned by the Administrators group, if it isn't there. Err says why not.
pub fn save_admin_file(edits: &[qlite::settings::Edit]) -> Result<(), String> {
    if edits.is_empty() {
        return Ok(());
    }
    put_admin_file(edits)
}

/// Writes the administrator's file again as it is (making an empty one if there is none), which
/// has every user's running qlite look again at what an administrator set up.
fn touch_admin_file() -> Result<(), String> {
    put_admin_file(&[])
}

fn put_admin_file(edits: &[qlite::settings::Edit]) -> Result<(), String> {
    let path = qlite::settings::admin_path().ok_or("There is no ProgramData folder.")?;
    let (dir, state) = super::trust::admin_folder();
    match (dir, state) {
        (Some(dir), update::FolderState::Missing) => super::trust::make_admin_folder(&dir).map_err(|e| format!("Couldn't make {}: {e}", dir.display()))?,
        (_, update::FolderState::Trusted) => {}
        _ => {
            return Err(format!(
                "{} isn't owned by this computer's Administrators group, so qlite ignores it. In Explorer: Properties > Security > Advanced on that folder, change the owner to Administrators and tick \"Replace owner on subcontainers and objects\".",
                path.parent().map_or_else(String::new, |p| p.display().to_string())
            ))
        }
    }
    write_admin_file(&path, edits).map_err(|e| format!("Couldn't save {}: {e}", path.display()))?;
    if let AdminFileState::Ignored(why) = super::trust::read_admin_file() {
        return Err(format!("Saved {}, but every user's qlite ignores it because {}. {}", path.display(), why.reason(), why.fix()));
    }
    Ok(())
}

/// Writes the administrator's file through handles checked once open (`trust::open_checked`):
/// it is read only if an administrator owns it and it is no link, and the new text goes to
/// `settings.toml.new`, likewise checked, before it is renamed over. Users may be able to add
/// files to this folder (one made before qlite made it closed), so a link or a file planted
/// under either name is refused, never written through.
fn write_admin_file(path: &std::path::Path, edits: &[qlite::settings::Edit]) -> Result<(), String> {
    use super::trust::{open_checked, How, Refused, Whose};
    use std::io::Write;
    let current = match super::trust::read_admin_file() {
        AdminFileState::Missing => None,
        AdminFileState::Honoured(text) => Some(text),
        AdminFileState::Ignored(why) => return Err(format!("not writing it: {}", why.reason())),
    };
    let text = qlite::settings::admin_text(current.as_deref(), edits);
    let mut temp = path.as_os_str().to_owned();
    temp.push(".new");
    let temp = PathBuf::from(temp);
    {
        let mut file = match open_checked(&temp, How::Replace, Whose::Admin) {
            Ok(f) => f,
            Err(Refused::Io(e)) => return Err(e.to_string()),
            Err(refused) => return Err(format!("not writing {}: {}", temp.display(), refused.reason())),
        };
        file.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
    }
    std::fs::rename(&temp, path).map_err(|e| e.to_string())
}

/// Adds `text` as a line at the end of the log box.
fn say(main: HWND, text: &str) {
    let log = item(main, ID_LOG);
    unsafe {
        let len = GetWindowTextLengthW(log);
        SendMessageW(log, EM_SETSEL, WPARAM(len as usize), LPARAM(len as isize));
        let line = wide(&format!("{}{text}", if len > 0 { "\r\n" } else { "" }));
        SendMessageW(log, EM_REPLACESEL, WPARAM(0), LPARAM(line.as_ptr() as isize));
    }
}

/// The run's lines, sent to the window from the run's thread.
struct ToWindow(isize);

impl Say for ToWindow {
    fn line(&self, text: &str) {
        let raw = Box::into_raw(Box::new(text.to_string()));
        unsafe {
            if PostMessageW(HWND(self.0 as *mut _), WM_LINE, WPARAM(0), LPARAM(raw as isize)).is_err() {
                drop(Box::from_raw(raw));
            }
        }
    }

    fn place(&self) -> Place {
        Place::Window
    }
}

/// Starts an update (or rollback) on a thread of its own.
fn start(main: HWND, args: AdminUpdate) {
    if BUSY.swap(true, Ordering::Relaxed) {
        return;
    }
    TEST_RUN.store(args.test, Ordering::Relaxed);
    refresh(main);
    say(main, "");
    let hwnd = main.0 as isize;
    std::thread::spawn(move || {
        let code = admin_update::act(&ToWindow(hwnd), &args);
        unsafe {
            let _ = PostMessageW(HWND(hwnd as *mut _), WM_DONE, WPARAM(code as usize), LPARAM(0));
        }
    });
}

/// Asks for a release zip; its SHA256SUMS.txt must be beside it.
fn pick_zip(main: HWND) -> Option<PathBuf> {
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let types = [COMDLG_FILTERSPEC { pszName: w!("qlite release (*.zip)"), pszSpec: w!("*.zip") }];
        let _ = dialog.SetFileTypes(&types);
        let _ = dialog.SetTitle(w!("Pick the qlite release zip (with its SHA256SUMS.txt beside it)"));
        if let Ok(options) = dialog.GetOptions() {
            let _ = dialog.SetOptions(options | FOS_FILEMUSTEXIST | FOS_FORCEFILESYSTEM);
        }
        dialog.Show(main).ok()?;
        let item = dialog.GetResult().ok()?;
        let name = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = name.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(name.0 as *const _));
        path
    }
}

fn command(main: HWND, id: i32) {
    match id {
        ID_GITHUB => start(main, AdminUpdate { zip: None, rollback: false, test: false }),
        ID_ZIP => {
            if let Some(zip) = pick_zip(main) {
                start(main, AdminUpdate { zip: Some(zip), rollback: false, test: false });
            }
        }
        ID_ROLLBACK => start(main, AdminUpdate { zip: None, rollback: true, test: false }),
        ID_EVERYONE => toggle_everyone(main),
        ID_OUTLOOK => toggle_outlook(main),
        ID_SETTINGS => open_settings(main),
        ID_TESTUPDATE => start(main, AdminUpdate { zip: None, rollback: false, test: true }),
        ID_TESTROLLBACK => start(main, AdminUpdate { zip: None, rollback: true, test: true }),
        ID_TESTSAVE => save_test_users(main),
        ID_CLOSE if !busy() => unsafe {
            let _ = DestroyWindow(main);
        },
        _ => {}
    }
}

extern "system" fn proc_(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_COMMAND => {
                let (id, code) = ((wparam.0 & 0xffff) as i32, (wparam.0 >> 16) as u32);
                if code == BN_CLICKED {
                    command(hwnd, id);
                } else if id == ID_TESTCHANNEL && code == CBN_SELCHANGE {
                    save_test_channel(hwnd);
                }
                LRESULT(0)
            }
            WM_LINE => {
                let text = Box::from_raw(lparam.0 as *mut String);
                say(hwnd, &text);
                LRESULT(0)
            }
            WM_DONE => {
                BUSY.store(false, Ordering::Relaxed);
                if (wparam.0 as i32) == update::exit::OK {
                    if TEST_RUN.load(Ordering::Relaxed) {
                        nudge_test_users(hwnd);
                    } else {
                        SWAPPED.store(true, Ordering::Relaxed);
                    }
                }
                show_users(hwnd);
                show_test(hwnd);
                let code = wparam.0 as i32;
                if code != update::exit::OK {
                    say(hwnd, &format!("Stopped with code {code} (the same codes as --admin-update)."));
                }
                refresh(hwnd);
                LRESULT(0)
            }
            WM_TIMER if wparam.0 == USERS_TIMER => {
                show_users(hwnd);
                show_test(hwnd);
                // Settings for everyone is saved by a window of its own.
                show_admin_status(hwnd, &super::trust::read_admin_file());
                LRESULT(0)
            }
            WM_CTLCOLORSTATIC => {
                let dc = HDC(wparam.0 as *mut _);
                // The intro note in grey; the read-only log keeps its own look.
                if GetDlgCtrlID(HWND(lparam.0 as *mut _)) == ID_NOTE {
                    SetTextColor(dc, COLORREF(0x005c5c5c));
                    SetBkMode(dc, TRANSPARENT);
                    return LRESULT(GetSysColorBrush(COLOR_WINDOW).0 as isize);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_DPICHANGED => {
                let r = &*(lparam.0 as *const RECT);
                let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                layout(hwnd, (wparam.0 & 0xffff) as u32);
                LRESULT(0)
            }
            // Not while qlite's files are being replaced.
            WM_CLOSE if busy() => LRESULT(0),
            WM_CLOSE => {
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

/// Starts this window elevated (Windows asks for consent first), from `owner`, the About tab.
/// False if it didn't start (the prompt was declined).
pub fn start_elevated(owner: HWND) -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let exe = wide(&exe.display().to_string());
    let mut args = String::from("--admin-window");
    if qlite::cli::debug_flag(&std::env::args().skip(1).collect::<Vec<_>>()) {
        args.push_str(" --debug");
    }
    let args = wide(&args);
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let r = windows::Win32::UI::Shell::ShellExecuteW(owner, w!("runas"), PCWSTR(exe.as_ptr()), PCWSTR(args.as_ptr()), PCWSTR::null(), SW_SHOWNORMAL);
        r.0 as isize > 32
    }
}

/// Says who runs qlite from this folder now, and after an update who has moved over.
fn show_users(main: HWND) {
    let Some(dir) = folder() else { return };
    let users = running_users(&dir);
    let swapped = SWAPPED.load(Ordering::Relaxed) || users.iter().any(|u| u.on_old);
    let text = wide(&update::running_text(&users, swapped));
    unsafe {
        let _ = SetWindowTextW(item(main, ID_USERS), PCWSTR(text.as_ptr()));
    }
}

/// One entry per signed-in session running qlite from `dir` (its tray, previews or settings
/// window), by the session's user name. A process whose file has been renamed to `.old` runs
/// the version an update replaced.
///
/// The list comes from the Terminal Services process list, which names every session's
/// processes. A process's file is read from its handle where Windows gives one; another
/// standard user's process gives none even to an elevated window (its access list names only
/// that user and SYSTEM), so its file is then read by process id, which needs no handle.
fn running_users(dir: &std::path::Path) -> Vec<update::Running> {
    use windows::Win32::{
        Foundation::CloseHandle,
        System::{
            RemoteDesktop::{WTSEnumerateProcessesW, WTSFreeMemory, WTS_CURRENT_SERVER_HANDLE, WTS_PROCESS_INFOW},
            Threading::{GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION},
        },
    };
    let device = |drive: &str| {
        let mut buf = [0u16; 512];
        let n = unsafe { windows::Win32::Storage::FileSystem::QueryDosDeviceW(PCWSTR(wide(drive).as_ptr()), Some(&mut buf)) } as usize;
        // The first of the NUL-separated names is the current one.
        let first = buf[..n.min(buf.len())].split(|&c| c == 0).next().unwrap_or(&[]);
        (!first.is_empty()).then(|| String::from_utf16_lossy(first))
    };
    let nt_dir = update::run::nt_folder(dir, device);
    // (session, on old files)
    let mut seen: Vec<(u32, bool)> = Vec::new();
    unsafe {
        let me = GetCurrentProcessId();
        let mut list: *mut WTS_PROCESS_INFOW = std::ptr::null_mut();
        let mut count = 0u32;
        if WTSEnumerateProcessesW(WTS_CURRENT_SERVER_HANDLE, 0, 1, &mut list, &mut count).is_err() || list.is_null() {
            return Vec::new();
        }
        for p in std::slice::from_raw_parts(list, count as usize) {
            let name = if p.pProcessName.is_null() { String::new() } else { p.pProcessName.to_string().unwrap_or_default() };
            if p.ProcessId == me || !name.to_ascii_lowercase().starts_with("qlite") {
                continue;
            }
            let path = match OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, p.ProcessId) {
                Ok(process) => {
                    let mut buf = [0u16; 1024];
                    let mut len = buf.len() as u32;
                    let path = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, windows::core::PWSTR(buf.as_mut_ptr()), &mut len)
                        .ok()
                        .map(|()| (PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])), false));
                    let _ = CloseHandle(process);
                    path
                }
                Err(_) => image_by_id(p.ProcessId).map(|p| (PathBuf::from(p), true)),
            };
            let Some((path, nt)) = path else { continue };
            let ours = path.parent().is_some_and(|folder| match (nt, &nt_dir) {
                (false, _) => update::run::same_folder(folder, dir),
                (true, Some(kernel)) => update::run::same_folder(folder, std::path::Path::new(kernel)),
                (true, None) => false,
            });
            if !ours {
                continue;
            }
            let old = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("old"));
            match seen.iter_mut().find(|(s, _)| *s == p.SessionId) {
                Some(entry) => entry.1 |= old,
                None => seen.push((p.SessionId, old)),
            }
        }
        WTSFreeMemory(list.cast());
    }
    let mut users: Vec<update::Running> = seen.into_iter().map(|(session, on_old)| update::Running { user: session_user(session), on_old }).collect();
    users.sort_by(|a, b| a.user.to_lowercase().cmp(&b.user.to_lowercase()));
    users
}

/// The file process `pid` runs, as the kernel names it (`\Device\HarddiskVolume3\...`), read
/// by process id (SystemProcessIdInformation), which works where opening the process doesn't.
fn image_by_id(pid: u32) -> Option<String> {
    use windows::Wdk::System::SystemInformation::{NtQuerySystemInformation, SYSTEM_INFORMATION_CLASS};
    use windows::Win32::Foundation::UNICODE_STRING;
    #[repr(C)]
    struct ProcessIdInformation {
        process_id: usize,
        image_name: UNICODE_STRING,
    }
    const SYSTEM_PROCESS_ID_INFORMATION: SYSTEM_INFORMATION_CLASS = SYSTEM_INFORMATION_CLASS(88);
    let mut buf = [0u16; 1024];
    let mut info = ProcessIdInformation {
        process_id: pid as usize,
        image_name: UNICODE_STRING { Length: 0, MaximumLength: (buf.len() * 2) as u16, Buffer: windows::core::PWSTR(buf.as_mut_ptr()) },
    };
    let status = unsafe { NtQuerySystemInformation(SYSTEM_PROCESS_ID_INFORMATION, std::ptr::from_mut(&mut info).cast(), std::mem::size_of::<ProcessIdInformation>() as u32, std::ptr::null_mut()) };
    let len = usize::from(info.image_name.Length) / 2;
    (status.is_ok() && len > 0 && len <= buf.len()).then(|| String::from_utf16_lossy(&buf[..len]))
}

/// The user signed in to `session`, or "session N" if Windows won't say.
fn session_user(session: u32) -> String {
    use windows::Win32::System::RemoteDesktop::{WTSFreeMemory, WTSQuerySessionInformationW, WTSUserName, WTS_CURRENT_SERVER_HANDLE};
    unsafe {
        let mut buf = windows::core::PWSTR::null();
        let mut len = 0u32;
        if WTSQuerySessionInformationW(WTS_CURRENT_SERVER_HANDLE, session, WTSUserName, &mut buf, &mut len).is_ok() && !buf.is_null() {
            let name = buf.to_string().unwrap_or_default();
            WTSFreeMemory(buf.0.cast());
            if !name.is_empty() {
                return name;
            }
        }
    }
    format!("session {session}")
}
