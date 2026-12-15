//! The Helper's tray icon and its menu (Pause, Start with Windows, Settings, Exit), the
//! tray notices, the per-user startup entry and the QuickLook check. Win32 plumbing only:
//! what each menu item means is decided in `qlite::helper`.

use std::{
    path::Path,
    process::Command,
    sync::{
        atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering},
        OnceLock,
    },
};

use qlite::documents::theme::Choice;
use qlite::helper::{Event, TrayCommand, STARTUP_ENTRY_NAME};
use windows::{
    core::{w, PCWSTR},
    Win32::{
        Foundation::{CloseHandle, HWND, LPARAM, LRESULT, POINT, WPARAM},
        System::{
            Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS},
            LibraryLoader::GetModuleHandleW,
            Registry::{RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, REG_SZ, RRF_RT_REG_SZ},
            RemoteDesktop::ProcessIdToSessionId,
            Threading::GetCurrentProcessId,
        },
        UI::{HiDpi::GetDpiForSystem, Shell::*, WindowsAndMessaging::*},
    },
};

/// Startup entries: values under this key run at sign-in, under HKCU for one user and under
/// HKLM for everyone.
const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const WM_TRAY: u32 = WM_APP + 1;
const ICON_ID: u32 = 1;
const CMD_PAUSE: usize = 1;
const CMD_STARTUP: usize = 2;
const CMD_SETTINGS: usize = 3;
const CMD_EXIT: usize = 4;
const CMD_DEBUG_LOG: usize = 5;
/// Theme submenu: `CMD_THEME + Choice::code()`.
const CMD_THEME: usize = 10;

/// The tray window (an HWND as isize, so other threads can reach it).
static WINDOW: AtomicIsize = AtomicIsize::new(0);
static PAUSED: AtomicBool = AtomicBool::new(false);
/// The theme choice, as [`Choice::code`].
static THEME: AtomicUsize = AtomicUsize::new(0);
static SEND: OnceLock<fn(Event)> = OnceLock::new();
static TASKBAR_CREATED: OnceLock<u32> = OnceLock::new();
/// The tray's HICON (as isize), loaded for the current system DPI.
static ICON: AtomicIsize = AtomicIsize::new(0);

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn window() -> HWND {
    HWND(WINDOW.load(Ordering::Relaxed) as *mut _)
}

/// Copies `s` into a fixed UTF-16 field, cut to fit with a terminating 0.
fn fill(field: &mut [u16], s: &str) {
    let n = field.len() - 1;
    for (dst, src) in field.iter_mut().zip(s.encode_utf16().take(n).chain(std::iter::repeat(0))) {
        *dst = src;
    }
}

fn icon_data() -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window(),
        uID: ICON_ID,
        ..Default::default()
    }
}

/// Creates the hidden tray window and adds the icon. Call on the thread that runs the
/// message loop; menu picks are passed to `send`.
pub fn create(send: fn(Event)) {
    let _ = SEND.set(send);
    unsafe {
        let _ = TASKBAR_CREATED.set(RegisterWindowMessageW(w!("TaskbarCreated")));
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let class = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: w!("qlite_tray"),
            ..Default::default()
        };
        RegisterClassW(&class);
        // A plain hidden window, not message-only: only top-level windows hear TaskbarCreated.
        let Ok(hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("qlite_tray"),
            w!("qlite"),
            WINDOW_STYLE::default(),
            0,
            0,
            0,
            0,
            None,
            None,
            hinst,
            None,
        ) else {
            return;
        };
        WINDOW.store(hwnd.0 as isize, Ordering::Relaxed);
    }
    add_icon();
}

/// The app icon at the tray's size for the system DPI (the taskbar draws tray icons at the
/// primary display's scaling), replacing any earlier one. Falls back to the stock icon.
fn load_icon() -> HICON {
    let px = super::icon::small_px(unsafe { GetDpiForSystem() });
    let Some(new) = super::icon::load(px) else {
        return unsafe { LoadIconW(None, IDI_APPLICATION).unwrap_or_default() };
    };
    let old = ICON.swap(new.0 as isize, Ordering::Relaxed);
    if old != 0 {
        unsafe {
            let _ = DestroyIcon(HICON(old as *mut _));
        }
    }
    new
}

fn add_icon() {
    let mut nid = icon_data();
    nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    nid.uCallbackMessage = WM_TRAY;
    nid.hIcon = load_icon();
    fill(&mut nid.szTip, tip());
    unsafe {
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);
    }
}

fn tip() -> &'static str {
    match (PAUSED.load(Ordering::Relaxed), super::debug::on()) {
        (true, false) => "qlite (paused)",
        (true, true) => "qlite (paused, debug log on)",
        (false, false) => "qlite: Space previews the selected file",
        (false, true) => "qlite: Space previews the selected file (debug log on)",
    }
}

/// Shows the pause state on the icon's tooltip and the menu's check mark.
pub fn set_paused(paused: bool) {
    PAUSED.store(paused, Ordering::Relaxed);
    let mut nid = icon_data();
    nid.uFlags = NIF_TIP;
    fill(&mut nid.szTip, tip());
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

/// A tray notice (balloon / toast). Never waits on the user.
pub fn notify(text: &str) {
    let mut nid = icon_data();
    nid.uFlags = NIF_INFO;
    nid.dwInfoFlags = NIIF_INFO;
    fill(&mut nid.szInfoTitle, "qlite");
    fill(&mut nid.szInfo, text);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

/// Shows `choice` as the checked Theme item, and draws this process's menus to match.
pub fn set_theme(choice: Choice) {
    THEME.store(choice.code(), Ordering::Relaxed);
    super::theme::menus(choice);
}

/// Removes the icon and ends the message loop, so the Helper exits.
pub fn quit() {
    unsafe {
        let _ = PostMessageW(window(), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
}

/// Whether the per-user startup entry exists.
pub fn startup_on() -> bool {
    let name = wide(STARTUP_ENTRY_NAME);
    unsafe {
        RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, PCWSTR(name.as_ptr()), RRF_RT_REG_SZ, None, None, None).is_ok()
    }
}

/// Writes the startup entry with `command`, or removes it.
pub fn set_startup(command: Option<&str>) {
    let _ = write_entry(HKEY_CURRENT_USER, command);
}

/// The command of the machine-wide startup entry (HKLM `Run`, value `qlite`), which starts
/// qlite for every user at sign-in, if an administrator set one. Any user can read it.
pub fn machine_startup() -> Option<String> {
    let name = wide(STARTUP_ENTRY_NAME);
    let mut buf = [0u16; 1024];
    let mut bytes = (buf.len() * 2) as u32;
    unsafe {
        RegGetValueW(HKEY_LOCAL_MACHINE, RUN_KEY, PCWSTR(name.as_ptr()), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr().cast()), Some(&mut bytes)).ok().ok()?;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..len]))
}

/// Writes the machine-wide startup entry with `command`, or removes it. Needs an elevated
/// administrator; the error is Windows' own (access denied otherwise).
pub fn set_machine_startup(command: Option<&str>) -> windows::core::Result<()> {
    write_entry(HKEY_LOCAL_MACHINE, command)
}

/// Sets or deletes the `qlite` value under `root`'s `Run` key. Only that one value: nothing
/// else in the key is read or changed.
fn write_entry(root: HKEY, command: Option<&str>) -> windows::core::Result<()> {
    let name = wide(STARTUP_ENTRY_NAME);
    unsafe {
        match command {
            Some(cmd) => {
                let data = wide(cmd);
                RegSetKeyValueW(root, RUN_KEY, PCWSTR(name.as_ptr()), REG_SZ.0, Some(data.as_ptr().cast()), (data.len() * 2) as u32).ok()
            }
            None => match RegDeleteKeyValueW(root, RUN_KEY, PCWSTR(name.as_ptr())) {
                // Already gone is what was asked for.
                e if e == windows::Win32::Foundation::ERROR_FILE_NOT_FOUND => Ok(()),
                e => e.ok(),
            },
        }
    }
}

/// Opens a file of qlite's in Notepad: the settings file (the settings window's "Open settings
/// file") or the debug log.
pub fn open_in_notepad(path: &Path) {
    // Full path: a bare name is looked up next to qlite.exe first, where a planted notepad.exe
    // would run instead.
    let windir = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    let notepad = Path::new(&windir).join("System32").join("notepad.exe");
    let _spawning = super::low_spawn::spawn_lock();
    let _ = Command::new(notepad).arg(super::package::real_path(path)).spawn();
}

/// Whether QuickLook is running in this session (other users' copies on a Shared host don't
/// react to our Space, so they don't count).
pub fn quicklook_running() -> bool {
    unsafe {
        let mut ours = 0u32;
        if ProcessIdToSessionId(GetCurrentProcessId(), &mut ours).is_err() {
            return false;
        }
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return false };
        let mut entry = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut found = false;
        let mut more = Process32FirstW(snap, &mut entry).is_ok();
        while more && !found {
            let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
            if name.eq_ignore_ascii_case("QuickLook.exe") {
                let mut session = 0u32;
                found = ProcessIdToSessionId(entry.th32ProcessID, &mut session).is_ok() && session == ours;
            }
            more = Process32NextW(snap, &mut entry).is_ok();
        }
        let _ = CloseHandle(snap);
        found
    }
}

fn send(event: Event) {
    if let Some(send) = SEND.get() {
        super::debug::emit(|| qlite::debug::Event::Tray { what: &event });
        send(event);
    }
}

unsafe fn show_menu(hwnd: HWND) {
    let Ok(menu) = CreatePopupMenu() else { return };
    let checked = |on: bool| if on { MF_CHECKED } else { MF_UNCHECKED };
    let _ = AppendMenuW(menu, MF_STRING | checked(PAUSED.load(Ordering::Relaxed)), CMD_PAUSE, w!("Pause"));
    if super::package::packaged() {
        // The package's startup task is switched in Settings, which the item opens.
        let _ = AppendMenuW(menu, MF_STRING, CMD_STARTUP, w!("Start with Windows..."));
    } else {
        let mine = startup_on();
        if !mine && machine_startup().is_some() {
            // The administrator starts qlite for everyone; a user entry too would only start a
            // second Helper that exits again. A user who has one can still untick it.
            let _ = AppendMenuW(menu, MF_STRING | MF_CHECKED | MF_GRAYED, CMD_STARTUP, w!("Start with Windows (on for everyone)"));
        } else {
            let _ = AppendMenuW(menu, MF_STRING | checked(mine), CMD_STARTUP, w!("Start with Windows"));
        }
    }
    if let Ok(themes) = CreatePopupMenu() {
        let current = THEME.load(Ordering::Relaxed);
        for (choice, label) in [(Choice::System, w!("Follow system")), (Choice::Light, w!("Light")), (Choice::Dark, w!("Dark"))] {
            let _ = AppendMenuW(themes, MF_STRING, CMD_THEME + choice.code(), label);
        }
        // Radio dots rather than ticks: one of the three is always on.
        let _ = CheckMenuRadioItem(themes, CMD_THEME as u32, (CMD_THEME + 2) as u32, (CMD_THEME + current) as u32, MF_BYCOMMAND.0);
        // Destroyed with `menu`.
        let _ = AppendMenuW(menu, MF_POPUP, themes.0 as usize, w!("Theme"));
    }
    let _ = AppendMenuW(menu, MF_STRING, CMD_SETTINGS, w!("Settings"));
    if super::debug::on() {
        let _ = AppendMenuW(menu, MF_STRING, CMD_DEBUG_LOG, w!("Open debug log"));
    }
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(menu, MF_STRING, CMD_EXIT, w!("Exit"));
    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    // Without this the menu doesn't close when the user clicks elsewhere.
    let _ = SetForegroundWindow(hwnd);
    let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, pt.x, pt.y, 0, hwnd, None).0 as usize;
    let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
    let _ = DestroyMenu(menu);
    match cmd {
        CMD_PAUSE => send(Event::Tray(TrayCommand::Pause)),
        CMD_STARTUP if super::package::packaged() => super::package::open_startup_settings(),
        CMD_STARTUP => {
            if let Ok(exe) = std::env::current_exe() {
                send(Event::Tray(TrayCommand::StartWithWindows { on_now: startup_on(), exe }));
            }
        }
        CMD_SETTINGS => send(Event::Tray(TrayCommand::OpenSettings)),
        CMD_EXIT => send(Event::Tray(TrayCommand::Exit)),
        c if c >= CMD_THEME => {
            if let Some(choice) = Choice::from_code(c - CMD_THEME) {
                send(Event::Tray(TrayCommand::Theme(choice)));
            }
        }
        // Debug mode only; nothing for the Helper to decide.
        CMD_DEBUG_LOG => open_in_notepad(&super::log_path(qlite::debug::LOG_FILE)),
        _ => {}
    }
}

extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_TRAY => {
                if matches!(lparam.0 as u32, WM_RBUTTONUP | WM_LBUTTONUP | WM_CONTEXTMENU) {
                    show_menu(hwnd);
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                let _ = Shell_NotifyIconW(NIM_DELETE, &icon_data());
                PostQuitMessage(0);
                LRESULT(0)
            }
            // Display scaling changed: redraw the icon at the new size so it stays sharp.
            WM_DPICHANGED | WM_DISPLAYCHANGE => {
                let mut nid = icon_data();
                nid.uFlags = NIF_ICON;
                nid.hIcon = load_icon();
                let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            // Windows switched between light and dark apps: menus follow it next time.
            WM_SETTINGCHANGE if super::theme::is_color_change(lparam) => {
                super::theme::flush_menus();
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            // Explorer restarted: the taskbar forgot our icon.
            m if Some(&m) == TASKBAR_CREATED.get() => {
                add_icon();
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}
