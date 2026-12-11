//! The administrator's "Update qlite for everyone" window (`qlite.exe --admin-window`): the
//! same update as `qlite.exe --admin-update`, with buttons. The About tab of a shared copy
//! starts it elevated for an administrator (one UAC prompt), and an elevated plain start of a
//! shared copy opens it instead of a tray process.
//!
//! The run itself is `admin_update::act` on a thread of its own: it checks the release against
//! its SHA256SUMS.txt, renames the old files aside (one previous version kept), puts them back
//! if anything fails, and adds a line to the update log. Each line it says lands in the window
//! as a message carrying a boxed `String`. Nothing here touches a running Helper: every user's
//! qlite sees qlite.exe change and moves over once its Previews close (`self_watch.rs`). This
//! process reads and writes no one's settings.

use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
};

use qlite::cli::AdminUpdate;
use qlite::update;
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

const CLASS: PCWSTR = w!("qlite_admin_update");
const TITLE: &str = "Update qlite for everyone";

/// The client size, in 96-DPI pixels.
const CLIENT_W: i32 = 560;
const CLIENT_H: i32 = 420;

const ID_GITHUB: i32 = 101;
const ID_ZIP: i32 = 102;
const ID_ROLLBACK: i32 = 103;
const ID_LOG: i32 = 104;
const ID_NOTE: i32 = 105;
const ID_USERS: i32 = 106;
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
}
/// An update or rollback is running.
static BUSY: AtomicBool = AtomicBool::new(false);
/// An update or rollback has run in this window: users still on the renamed-aside files are
/// waiting to move over.
static SWAPPED: AtomicBool = AtomicBool::new(false);

fn busy() -> bool {
    BUSY.load(Ordering::Relaxed)
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn scale(v: i32, dpi: u32) -> i32 {
    (v as i64 * dpi as i64 / 96) as i32
}

/// This copy's folder, if it is a `qlite.exe`.
fn folder() -> Option<PathBuf> {
    update::run::copy_dir(&std::env::current_exe().ok()?).map(std::path::Path::to_path_buf)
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
        let dir = folder().map_or_else(|| "?".to_string(), |d| d.display().to_string());
        let shared = folder().and_then(|d| super::trust::shared_folder(&d));
        say(main, &format!("qlite {} is installed in {dir}.", update::CURRENT));
        if !super::trust::elevated() {
            say(main, "This window isn't running as administrator, so it can't change that folder. Close it and open qlite.exe with Run as administrator.");
        } else if shared == Some(false) {
            say(main, "Note: users can change this folder themselves, so it isn't a shared copy. Each user's own Update now works here too.");
        }
        show_users(main);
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
    add(
        main,
        w!("STATIC"),
        "Installs a release for every user of this computer. Each user's qlite moves over to it by itself once their previews close; nobody has to sign out. Your own open previews close first.",
        0,
        WINDOW_EX_STYLE(0),
        ID_NOTE,
        (14, 12, 532, 52),
    );
    let push = (BS_PUSHBUTTON as u32) | WS_TABSTOP.0;
    add(main, btn, "Update from GitHub", (BS_DEFPUSHBUTTON as u32) | WS_TABSTOP.0, WINDOW_EX_STYLE(0), ID_GITHUB, (14, 70, 170, 30));
    add(main, btn, "Install from zip...", push, WINDOW_EX_STYLE(0), ID_ZIP, (194, 70, 170, 30));
    add(main, btn, "Roll back", push, WINDOW_EX_STYLE(0), ID_ROLLBACK, (374, 70, 172, 30));
    let log = (ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL) as u32 | WS_VSCROLL.0 | WS_TABSTOP.0;
    add(main, w!("STATIC"), "", 0, WINDOW_EX_STYLE(0), ID_USERS, (14, 110, 532, 36));
    add(main, w!("EDIT"), "", log, WS_EX_CLIENTEDGE, ID_LOG, (14, 152, 532, 212));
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
    }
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

    fn window(&self) -> bool {
        true
    }
}

/// Starts an update (or rollback) on a thread of its own.
fn start(main: HWND, args: AdminUpdate) {
    if BUSY.swap(true, Ordering::Relaxed) {
        return;
    }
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
        ID_GITHUB => start(main, AdminUpdate { zip: None, rollback: false }),
        ID_ZIP => {
            if let Some(zip) = pick_zip(main) {
                start(main, AdminUpdate { zip: Some(zip), rollback: false });
            }
        }
        ID_ROLLBACK => start(main, AdminUpdate { zip: None, rollback: true }),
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
                if (wparam.0 >> 16) as u32 == BN_CLICKED {
                    command(hwnd, (wparam.0 & 0xffff) as i32);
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
                    SWAPPED.store(true, Ordering::Relaxed);
                }
                show_users(hwnd);
                let code = wparam.0 as i32;
                if code != update::exit::OK {
                    say(hwnd, &format!("Stopped with code {code} (the same codes as --admin-update)."));
                }
                refresh(hwnd);
                LRESULT(0)
            }
            WM_TIMER if wparam.0 == USERS_TIMER => {
                show_users(hwnd);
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
/// the version an update replaced. Only an elevated window can see other users' processes.
fn running_users(dir: &std::path::Path) -> Vec<update::Running> {
    use windows::Win32::{
        Foundation::CloseHandle,
        System::{
            Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS},
            RemoteDesktop::ProcessIdToSessionId,
            Threading::{GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION},
        },
    };
    // (session, on old files)
    let mut seen: Vec<(u32, bool)> = Vec::new();
    unsafe {
        let me = GetCurrentProcessId();
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return Vec::new() };
        let mut entry = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snap, &mut entry).is_ok();
        while more {
            let name = String::from_utf16_lossy(&entry.szExeFile[..entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(0)]);
            let pid = entry.th32ProcessID;
            if pid != me && name.to_ascii_lowercase().starts_with("qlite") {
                if let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
                    let mut buf = [0u16; 1024];
                    let mut len = buf.len() as u32;
                    let path = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, windows::core::PWSTR(buf.as_mut_ptr()), &mut len)
                        .ok()
                        .map(|()| PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])));
                    let _ = CloseHandle(process);
                    let mut session = 0u32;
                    if let Some(path) = path.filter(|p| p.parent().is_some_and(|d| update::run::same_folder(d, dir))) {
                        if ProcessIdToSessionId(pid, &mut session).is_ok() {
                            let old = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("old"));
                            match seen.iter_mut().find(|(s, _)| *s == session) {
                                Some(entry) => entry.1 |= old,
                                None => seen.push((session, old)),
                            }
                        }
                    }
                }
            }
            more = Process32NextW(snap, &mut entry).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    let mut users: Vec<update::Running> = seen.into_iter().map(|(session, on_old)| update::Running { user: session_user(session), on_old }).collect();
    users.sort_by(|a, b| a.user.to_lowercase().cmp(&b.user.to_lowercase()));
    users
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
