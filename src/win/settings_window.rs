//! The settings window (`qlite.exe --settings`, the tray's "Settings"): plain Win32 controls
//! over the settings file, which stays the one source of truth.
//!
//! It runs as a short-lived process of its own, so the resident Helper's memory is the same
//! whether or not anyone ever opens it. It reads the file, shows it in five tabs, and on OK
//! or Apply writes only the values the user changed, in place (`qlite::settings::save_edits`),
//! keeping every comment and line the user wrote. Then it asks the Helper to read the file
//! again (`qlite::handover::RELOAD_SETTINGS`), so nothing needs a restart.
//!
//! `qlite.exe --admin-settings` ([`run_admin`]) is the same window over the administrator's
//! file, `%ProgramData%\qlite\settings.toml`, opened elevated from the administrator's window.
//! There a key the file doesn't set is each user's choice: its checkbox shows the third
//! (filled) state, its list "Users choose", its number box nothing. Each tab has a "Lock this
//! tab" box for `[admin] lock`. Saving writes only what changed (`AdminFile::edits_from`), and
//! every user's running qlite reads the file again by itself (`admin_watch.rs`).
//!
//! The themed look comes from Common Controls 6, which this window alone turns on through
//! an activation context (the manifest is resource 2, see assets/qlite.rc) and loads
//! comctl32 at run time: the Helper and the Viewers never load it.

use qlite::cut::Cut;
use std::path::PathBuf;

use qlite::ui_cell::UiCell;
use qlite::documents::{theme::Choice, ViewMode};
use qlite::file_managers::{self, spec, FileManager};
use qlite::handover::RELOAD_SETTINGS;
use qlite::helper::{startup_command, Modifiers, ISSUES_URL};
use qlite::hotkey::Hotkey;
use qlite::lang::{self, t};
use qlite::{phrase, tf};
use qlite::settings::{AdminFile, PressMode, Settings, PAGE_WHEELS, SWITCHES};
use qlite::update::offer::{self, Offer, Updater};
use qlite::update::{self as upd, Channel, Version};
use windows::{
    core::{w, PCWSTR},
    Win32::{
        Foundation::{BOOL, COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Gdi::{
            CreateFontIndirectW, DeleteObject, GetMonitorInfoW, GetSysColorBrush, MonitorFromPoint, SetBkMode, SetTextColor,
            InvalidateRect, MapWindowPoints, RedrawWindow, RDW_ALLCHILDREN, RDW_ERASE, RDW_INVALIDATE, COLOR_WINDOW, HDC, HFONT, MONITORINFO, MONITOR_DEFAULTTONEAREST, TRANSPARENT,
        },
        System::{
            ApplicationInstallationAndServicing::{ActivateActCtx, CreateActCtxW, ACTCTXW},
            LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW},
        },
        UI::{
            Controls::{INITCOMMONCONTROLSEX, ICC_STANDARD_CLASSES, ICC_TAB_CLASSES, NMHDR, TCIF_TEXT, TCITEMW, TCM_ADJUSTRECT, TCM_GETCURSEL, TCM_INSERTITEMW, TCM_SETCURSEL, TCN_SELCHANGE},
            HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow, SystemParametersInfoForDpi},
            Input::KeyboardAndMouse::{EnableWindow, IsWindowEnabled, GetKeyState, SetFocus, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT, VK_TAB},
            WindowsAndMessaging::*,
        },
    },
};

use super::{instance, theme, tray, update};

/// `ACTCTX_FLAG_RESOURCE_NAME_VALID | ACTCTX_FLAG_HMODULE_VALID` (winbase.h).
const ACTCTX_FROM_RESOURCE: u32 = 0x008 | 0x080;

const CLASS: PCWSTR = w!("qlite_settings");
/// The administrator's window has a class of its own, so neither brings the other forward.
const ADMIN_CLASS: PCWSTR = w!("qlite_admin_settings");
const PAGE_CLASS: PCWSTR = w!("qlite_settings_page");

/// The window's client size, in 96-DPI pixels.
const CLIENT_W: i32 = 500;
const CLIENT_H: i32 = 630;

/// Room for the type checkboxes' ids, for types still to come.
const TYPE_IDS: usize = 60;
const _: () = assert!(SWITCHES.len() <= TYPE_IDS, "room for every type's checkbox id");

// Control ids.
qlite::distinct! { i32;
    const ID_TAB = 100;
    const ID_KEYBOX = 110;
    const ID_KEYRESET = 111;
    /// Administrator's window: the preview key back to each user's choice.
    const ID_KEYFREE = 112;
    const ID_THEME[3] = 120;
    const ID_VIEW[4] = 130;
    /// "Wheel turns pages", one per [`PAGE_WHEELS`] key.
    const ID_WHEEL[3] = 135;
    const ID_STARTUP = 140;
    // The type checkboxes have a range of their own, roomy enough for types still to come.
    const ID_TYPE[TYPE_IDS] = 300;
    const ID_ALL = 230;
    const ID_NONE = 231;
    const ID_AUTOPLAY = 232;
    /// Administrator's window: every type back to each user's choice.
    const ID_FREEALL = 233;
    const ID_APP[5] = 240;
    const ID_SPACE = 245;
    const ID_PRESS = 263;
    const ID_ROWS = 250;
    const ID_COLS = 251;
    const ID_SANDBOX = 252;
    const ID_CONTAINERONLY = 253;
    const ID_SHIELD = 259;
    const ID_THUMBS = 261;
    const ID_LANGUAGE = 264;
    const ID_WRAP = 265;
    const ID_HASH = 256;
    const ID_VIRUSTOTAL = 257;
    const ID_DEBUG = 254;
    const ID_OPENLOG = 255;
    const ID_FORGET = 258;
    const ID_OPENFILE = 260;
    const ID_UPDCHECK = 270;
    const ID_CHECKNOW = 271;
    const ID_UPDATENOW = 272;
    const ID_NOTES = 273;
    const ID_LICENCES = 274;
    const ID_FOREVERYONE = 275;
    const ID_CHANNEL = 276;
    const ID_FEEDBACK = 277;
    /// The "Get:" label beside the channel list, hidden with it.
    const ID_CHANNELLABEL = 278;
    // Notes the window rewrites. Ids of their own, apart from every range above (the key box's
    // note once shared 210 with the Pictures box, so Pictures read as unticked).
    const ID_KEYNOTE = 900;
    const ID_SANDBOXNOTE = 901;
    const ID_DEBUGNOTE = 902;
    const ID_UPDSTATUS = 903;
    const ID_UPDNOTE = 904;
    const ID_NETNOTE = 905;
    const ID_EVERYONENOTE = 907;
    const ID_WINDOWPOS = 906;
    /// One note per tab (General to Advanced): `+ page`.
    const ID_ADMINNOTE[TABS.len()] = 910;
    /// Administrator's window: the "Lock this tab" box, for the tab showing.
    const ID_LOCK = 930;
    const ID_OK = 1; // IDOK: Enter
    const ID_CANCEL = 2; // IDCANCEL: Esc
    const ID_APPLY = 262;
}

const TABS: [&str; 5] = [phrase!("General"), phrase!("File types"), phrase!("File managers"), phrase!("Advanced"), phrase!("About")];
const ADMIN_TABS: [&str; 5] = ["General", "File types", "File managers", "Advanced", "Updates"];

/// A checkbox's third state (`BST_INDETERMINATE`): in the administrator's window, users choose.
const FREE: usize = 2;
const USERS_CHOOSE: &str = "Users choose";
const FOLLOW_WINDOWS: &str = phrase!("Follow Windows");

// Messages from the update threads (`super::update`), each carrying a boxed value.
qlite::distinct! { u32;
    /// A `Result<Version, String>`: the newest published version.
    const WM_CHECKED = WM_APP + 1;
    /// A `String`: what Update now is doing.
    const WM_UPDATE_STATUS = WM_APP + 2;
    /// An `update::Outcome`.
    const WM_UPDATED = WM_APP + 3;
    /// Apply changed the language: show the window in it (see [`relabel`]).
    const WM_RELABEL = WM_APP + 4;
}

/// What each `[types]` name is called here, in the order shown (two columns, across).
/// What a press of the preview key does, in the order the General tab's list shows it.
const PRESS_LABELS: [(PressMode, &str); 3] = [
    (PressMode::Auto, phrase!("Automatic: tap to open, hold to peek")),
    (PressMode::Tap, phrase!("Tap to open, tap again to close")),
    (PressMode::Hold, phrase!("Hold to open, let go to close")),
];

/// The update channels, in the order the About tab's list shows them.
const CHANNEL_LABELS: [(Channel, &str); 3] =
    [(Channel::Stable, phrase!("Stable releases")), (Channel::Beta, phrase!("Beta builds too")), (Channel::Test, phrase!("Test builds too (newest, least tried)"))];

const VIEW_LABELS: [(&str, &str); 4] = [("pdf", phrase!("PDFs")), ("pptx", "PowerPoint"), ("tiff", phrase!("TIFF scans, faxes")), ("image", phrase!("Pictures"))];

/// The opt-in file managers, in the order their checkboxes (from [`ID_APP`]) are listed.
fn opt_in_apps() -> impl Iterator<Item = FileManager> {
    file_managers::ALL.iter().copied().filter(|m| spec(*m).setting.is_some())
}

const ADMIN_NOTE: &str = phrase!("Some settings are set by your administrator.");
const ALL_ADMIN_NOTE: &str = phrase!("These settings are set by your administrator.");

const KEY_HINT: &str = phrase!("Click the box, then press a key such as Ctrl+Space or F3.");
const KEY_LISTENING: &str = phrase!("Press the key or combination you want (Tab leaves the box).");

#[derive(Clone, Copy, PartialEq, Eq)]
enum Ink {
    Normal,
    Note,
    Error,
}

/// One control and where it goes, in 96-DPI pixels inside its parent.
struct Placed {
    hwnd: HWND,
    rect: (i32, i32, i32, i32),
}

struct State {
    path: Option<PathBuf>,
    /// What the controls started from (as read at open, then as last applied). OK and Apply
    /// save only what differs from it, so a value the file gained meanwhile (a placement a
    /// Preview saved, a theme picked from the tray) is never written back over.
    saved: Settings,
    startup_saved: bool,
    /// The administrator starts qlite for everyone (HKLM `Run`) and this user has no entry of
    /// their own: the box shows ticked and greyed, and Apply never writes a user entry.
    everyone_starts: bool,
    /// The key in the key box.
    key: Hotkey,
    /// Debug mode as the user set it; shown ticked regardless while a file manager is on.
    debug: bool,
    /// The window placement to keep (None once "Forget" is pressed).
    window: Option<qlite::settings::WindowRect>,
    main: HWND,
    tab: HWND,
    pages: [HWND; 5],
    placed: Vec<Placed>,
    inks: Vec<(HWND, Ink)>,
    font: HFONT,
    dpi: u32,
    /// Filling the controls: their change notices aren't edits.
    loading: bool,
    about: About,
    /// The keys the administrator's file sets: their controls are greyed, and never saved.
    locked: Vec<(&'static str, &'static str)>,
    /// Their controls: (control id, page).
    locked_ids: Vec<(i32, usize)>,
    /// The administrator's window: what it edits instead of the user's file.
    admin: Option<Admin>,
}

/// The administrator's window's state.
struct Admin {
    /// The file as read at open (then as last saved): saving writes only what differs.
    before: AdminFile,
    /// The key box shows "Users choose".
    key_free: bool,
    /// Each tab's "Lock this tab" as it was filled: one left as it was keeps whatever that
    /// tab's sections were (a hand-written file may lock only some of them).
    lock_shown: [bool; 5],
    /// Each tab's "Lock this tab" now.
    lock_now: [bool; 5],
    /// The tab showing.
    page: usize,
}

fn is_admin() -> bool {
    with(|s| s.admin.is_some()).unwrap_or(false)
}

/// The About tab's state: what the update jobs have found and are doing.
struct About {
    /// The newest published version, once a check has found it.
    latest: Option<Version>,
    busy: Busy,
    /// Who updates this copy, and whether it checks at all.
    offer: Offer,
    /// Update now found qlite's folder or name not one it can replace.
    cant_update: bool,
    /// The version this window's qlite was just updated from, until the open-time check
    /// has reported.
    updated_from: Option<Version>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Busy {
    Idle,
    Checking,
    Updating,
    /// Updated: this window still runs the old version, so it offers nothing more.
    Done,
}

thread_local! {
    static STATE: UiCell<State> = const { UiCell::empty() };
    static KEYBOX_PROC: UiCell<WNDPROC> = const { UiCell::empty() };
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.borrow_mut().as_mut().map(f))
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// `updated_from`: `--updated-from`, set when an update just started this window.
pub fn run(updated_from: Option<&str>) {
    // It arrives on a command line: anything but a version is ignored.
    let updated_from = updated_from.and_then(Version::parse);
    unsafe {
        // After an update the old version's window is still closing (it hears the outcome
        // after this process starts): give it a moment rather than bring it forward.
        if updated_from.is_some() {
            for _ in 0..50 {
                if FindWindowW(CLASS, PCWSTR::null()).map_or(true, |w| w.0.is_null()) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        }
        // One settings window: a second "Settings" brings the open one forward.
        if let Ok(open) = FindWindowW(CLASS, PCWSTR::null()) {
            if !open.0.is_null() {
                let _ = ShowWindow(open, SW_RESTORE);
                let _ = SetForegroundWindow(open);
                return;
            }
        }
        let hinst: HINSTANCE = GetModuleHandleW(None).map(Into::into).unwrap_or_default();
        common_controls(hinst);
        register(hinst, CLASS);

        let path = qlite::settings::default_path();
        let loaded = super::load_settings();
        let (saved, locked) = (loaded.settings, loaded.locked);
        let checks_off = locked.contains(&("updates", "check")) && !saved.update_check;
        let startup_saved = tray::startup_on();
        let everyone_starts = !startup_saved && tray::machine_startup().is_some();
        let check_on_open = saved.update_check;
        // Asked once, as the window opens.
        let offer = update::this_copy(checks_off).offer();

        let Some((main, dpi)) = open_main(hinst, CLASS, PCWSTR(wide(t("qlite settings")).as_ptr()), saved.theme) else { return };

        let state = State {
            admin: None,
            path,
            key: saved.preview_key,
            debug: saved.debug,
            window: saved.window,
            saved,
            startup_saved,
            everyone_starts,
            main,
            tab: HWND::default(),
            pages: [HWND::default(); 5],
            placed: Vec::new(),
            inks: Vec::new(),
            font: HFONT::default(),
            dpi,
            loading: true,
            about: About { latest: None, busy: Busy::Idle, offer, cant_update: false, updated_from: None },
            locked_ids: lock_ids(&locked),
            locked,
        };
        STATE.with(|s| *s.borrow_mut() = Some(state));
        build(hinst);
        fill();
        layout();
        show_page(0);
        if updated_from.is_some() {
            select_tab(4);
        }
        about_start(check_on_open, updated_from);
        let _ = ShowWindow(main, SW_SHOW);
        let _ = SetForegroundWindow(main);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            // Tab and Shift+Tab between controls, Enter for OK and Esc for Cancel.
            if IsDialogMessageW(main, &msg).as_bool() {
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        with(|s| {
            let _ = DeleteObject(s.font);
        });
    }
}

/// Creates the main window, centred on the monitor under the pointer (where the tray menu
/// was), sized for its DPI. Returns it and that DPI.
unsafe fn open_main(hinst: HINSTANCE, class: PCWSTR, title: PCWSTR, choice: Choice) -> Option<(HWND, u32)> {
        // Centred on the monitor under the pointer (where the tray menu was).
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST), &mut mi);
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
        let Ok(main) = CreateWindowExW(
            WS_EX_CONTROLPARENT,
            class,
            title,
            style,
            mi.rcWork.left,
            mi.rcWork.top,
            100,
            100,
            None,
            None,
            hinst,
            None,
        ) else {
            return None;
        };
        let dpi = GetDpiForWindow(main).max(96);
        let mut r = RECT { left: 0, top: 0, right: scale(CLIENT_W, dpi), bottom: scale(CLIENT_H, dpi) };
        let _ = AdjustWindowRectExForDpi(&mut r, style, false, WS_EX_CONTROLPARENT, dpi);
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let x = (mi.rcWork.left + mi.rcWork.right - w) / 2;
        let y = (mi.rcWork.top + mi.rcWork.bottom - h) / 2;
        let _ = SetWindowPos(main, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
        theme::title_bar(main, theme::resolve(choice));
    Some((main, dpi))
}

/// Turns on Common Controls 6 for this process and registers the tab control. Failing that
/// (it never should), the window still works with the plain controls.
#[expect(clippy::disallowed_methods, reason = "the activation context picks this DLL's version, from Windows' own store")]
pub(super) unsafe fn common_controls(hinst: HINSTANCE) {
    let ctx = ACTCTXW {
        cbSize: std::mem::size_of::<ACTCTXW>() as u32,
        dwFlags: ACTCTX_FROM_RESOURCE,
        lpResourceName: PCWSTR(2 as *const u16),
        hModule: hinst.into(),
        ..Default::default()
    };
    if let Ok(handle) = CreateActCtxW(&ctx) {
        let mut cookie = 0usize;
        let _ = ActivateActCtx(handle, &mut cookie);
    }
    let Ok(comctl) = LoadLibraryW(w!("comctl32.dll")) else { return };
    let Some(init) = GetProcAddress(comctl, windows::core::s!("InitCommonControlsEx")) else { return };
    let init: unsafe extern "system" fn(*const INITCOMMONCONTROLSEX) -> BOOL = std::mem::transmute(init);
    let icc = INITCOMMONCONTROLSEX {
        dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
        dwICC: ICC_TAB_CLASSES | ICC_STANDARD_CLASSES,
    };
    let _ = init(&icc);
}

unsafe fn register(hinst: HINSTANCE, class: PCWSTR) {
    let dpi = windows::Win32::UI::HiDpi::GetDpiForSystem();
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(main_proc),
        hInstance: hinst,
        hIcon: super::icon::load(super::icon::big_px(dpi)).unwrap_or_default(),
        hIconSm: super::icon::load(super::icon::small_px(dpi)).unwrap_or_default(),
        hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
        hbrBackground: GetSysColorBrush(COLOR_WINDOW),
        lpszClassName: class,
        ..Default::default()
    };
    RegisterClassExW(&wc);
    let page = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(page_proc),
        hInstance: hinst,
        hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
        hbrBackground: GetSysColorBrush(COLOR_WINDOW),
        lpszClassName: PAGE_CLASS,
        ..Default::default()
    };
    RegisterClassExW(&page);
}

fn scale(v: i32, dpi: u32) -> i32 {
    (v as i64 * dpi as i64 / 96) as i32
}

/// Creates a control and records where it goes; [`layout`] puts it there.
unsafe fn add(parent: HWND, class: PCWSTR, text: &str, style: u32, ex: WINDOW_EX_STYLE, id: i32, rect: (i32, i32, i32, i32), ink: Ink) -> HWND {
    let text = wide(text);
    let hinst: HINSTANCE = GetModuleHandleW(None).map(Into::into).unwrap_or_default();
    let hwnd = CreateWindowExW(
        ex,
        class,
        PCWSTR(text.as_ptr()),
        WINDOW_STYLE(style) | WS_CHILD | WS_VISIBLE,
        0,
        0,
        0,
        0,
        parent,
        HMENU(id as isize as *mut _),
        hinst,
        None,
    )
    .unwrap_or_default();
    with(|s| {
        s.placed.push(Placed { hwnd, rect });
        if ink != Ink::Normal {
            s.inks.push((hwnd, ink));
        }
    });
    hwnd
}

const BTN: PCWSTR = w!("BUTTON");
const STATIC: PCWSTR = w!("STATIC");
const EDIT: PCWSTR = w!("EDIT");
const COMBO: PCWSTR = w!("COMBOBOX");

unsafe fn label(p: HWND, text: &str, rect: (i32, i32, i32, i32)) -> HWND {
    add(p, STATIC, text, 0, WINDOW_EX_STYLE(0), -1, rect, Ink::Normal)
}
unsafe fn note(p: HWND, id: i32, text: &str, rect: (i32, i32, i32, i32)) -> HWND {
    add(p, STATIC, text, 0, WINDOW_EX_STYLE(0), id, rect, Ink::Note)
}
unsafe fn group(p: HWND, text: &str, rect: (i32, i32, i32, i32)) -> HWND {
    add(p, BTN, text, BS_GROUPBOX as u32, WINDOW_EX_STYLE(0), -1, rect, Ink::Normal)
}
/// A setting's checkbox; in the administrator's window it has a third state, users choose.
unsafe fn check(p: HWND, id: i32, text: &str, rect: (i32, i32, i32, i32)) -> HWND {
    let style = if is_admin() { BS_AUTO3STATE } else { BS_AUTOCHECKBOX };
    add(p, BTN, text, style as u32 | WS_TABSTOP.0, WINDOW_EX_STYLE(0), id, rect, Ink::Normal)
}
unsafe fn button(p: HWND, id: i32, text: &str, rect: (i32, i32, i32, i32)) -> HWND {
    add(p, BTN, text, BS_PUSHBUTTON as u32 | WS_TABSTOP.0, WINDOW_EX_STYLE(0), id, rect, Ink::Normal)
}

/// Adds a line to a drop-down list.
unsafe fn add_item(combo: HWND, text: &str) {
    let text = wide(text);
    SendMessageW(combo, CB_ADDSTRING, WPARAM(0), LPARAM(text.as_ptr() as isize));
}

/// Every control, on its page. Sizes are 96-DPI pixels; pages are about 470 x 470.
unsafe fn build(hinst: HINSTANCE) {
    let main = with(|s| s.main).unwrap_or_default();
    let tab = add(main, w!("SysTabControl32"), "", WS_TABSTOP.0 | WS_CLIPSIBLINGS.0, WINDOW_EX_STYLE(0), ID_TAB, (10, 10, CLIENT_W - 20, CLIENT_H - 64), Ink::Normal);
    let admin = is_admin();
    for (i, name) in (if admin { ADMIN_TABS } else { TABS }).iter().enumerate() {
        let mut text = wide(t(name));
        let item = TCITEMW { mask: TCIF_TEXT, pszText: windows::core::PWSTR(text.as_mut_ptr()), ..Default::default() };
        SendMessageW(tab, TCM_INSERTITEMW, WPARAM(i), LPARAM(&item as *const _ as isize));
    }
    let mut pages = [HWND::default(); 5];
    for page in pages.iter_mut() {
        // No WS_CLIPCHILDREN: a group box is see-through, and a page that skipped painting
        // under it would leave the last tab's controls showing inside it.
        *page = CreateWindowExW(WS_EX_CONTROLPARENT, PAGE_CLASS, PCWSTR::null(), WS_CHILD, 0, 0, 0, 0, main, None, hinst, None)
            .unwrap_or_default();
    }
    with(|s| {
        s.tab = tab;
        s.pages = pages;
    });
    let [general, types, apps, advanced, about] = pages;

    // General.
    group(general, t("Preview key"), (8, 6, 452, 116));
    label(general, t("Opens and closes:"), (22, 34, 110, 20));
    let keybox = add(general, EDIT, "", (ES_CENTER | ES_AUTOHSCROLL) as u32 | WS_TABSTOP.0, WS_EX_CLIENTEDGE, ID_KEYBOX, (136, 30, 180, 24), Ink::Normal);
    let old = SetWindowLongPtrW(keybox, GWLP_WNDPROC, keybox_proc as *const () as isize);
    KEYBOX_PROC.with(|p| *p.borrow_mut() = Some(std::mem::transmute::<isize, WNDPROC>(old)));
    button(general, ID_KEYRESET, t("Use Space"), (326, 29, 100, 26));
    if admin {
        button(general, ID_KEYFREE, USERS_CHOOSE, (326, 62, 100, 26));
        note(general, ID_KEYNOTE, t(KEY_HINT), (136, 62, 182, 30));
    } else {
        note(general, ID_KEYNOTE, t(KEY_HINT), (136, 62, 316, 30));
    }
    label(general, t("When pressed:"), (22, 96, 110, 20));
    let press = add(general, COMBO, "", CBS_DROPDOWNLIST as u32 | WS_TABSTOP.0 | WS_VSCROLL.0, WINDOW_EX_STYLE(0), ID_PRESS, (136, 92, 290, 200), Ink::Normal);
    for (_, name) in PRESS_LABELS {
        add_item(press, t(name));
    }
    if admin {
        add_item(press, USERS_CHOOSE);
    }
    group(general, t("Colours"), (8, 130, 452, 56));
    let themes: &[&str] = if admin { &[FOLLOW_WINDOWS, "Light", "Dark", USERS_CHOOSE] } else { &[FOLLOW_WINDOWS, phrase!("Light"), phrase!("Dark")] };
    let step = if admin { 108 } else { 140 };
    for (i, name) in themes.iter().enumerate() {
        let first = if i == 0 { WS_GROUP.0 } else { 0 };
        add(general, BTN, t(name), BS_AUTORADIOBUTTON as u32 | WS_TABSTOP.0 | first, WINDOW_EX_STYLE(0), ID_THEME + i as i32, (22 + i as i32 * step, 154, step - 6, 22), Ink::Normal);
    }
    group(general, t("How previews open"), (8, 194, 452, 222));
    for (i, (key, name)) in VIEW_LABELS.iter().enumerate() {
        let y = 220 + i as i32 * 32;
        label(general, t(name), (22, y + 3, 124, 20));
        let combo = add(general, COMBO, "", CBS_DROPDOWNLIST as u32 | WS_TABSTOP.0 | WS_VSCROLL.0 | if i == 0 { WS_GROUP.0 } else { 0 }, WINDOW_EX_STYLE(0), ID_VIEW + i as i32, (150, y, 172, 200), Ink::Normal);
        let modes = [phrase!("Fill (window width)"), phrase!("Fit (whole page in view)"), USERS_CHOOSE];
        for text in modes.into_iter().take(if admin { 3 } else { 2 }) {
            add_item(combo, t(text));
        }
        // Documents with pages: a wheel notch can go to the next page instead.
        if let Some(w) = PAGE_WHEELS.iter().position(|k| k == key) {
            check(general, ID_WHEEL + w as i32, t("Wheel turns pages"), (332, y + 2, 124, 22));
        }
    }
    note(general, -1, t("F, or the Fill / Fit button in a Preview, also changes Fill / Fit."), (22, 346, 420, 20));
    check(general, ID_THUMBS, t("Page thumbnails beside PDFs and slides (T hides or shows them)"), (22, 366, 430, 22));
    check(general, ID_WRAP, t("Wrap long lines in text and code (W switches it)"), (22, 388, 430, 22));
    if admin {
        // Starting for everyone is the administrator's window's own box.
    } else if super::package::packaged() {
        // A Store install starts through its startup task, switched in Windows' Settings.
        button(general, ID_STARTUP, t("Start with Windows..."), (10, 420, 180, 28));
    } else {
        check(general, ID_STARTUP, t("Start qlite with Windows"), (10, 423, 300, 22));
    }

    label(general, t("Language:"), (10, 455, 134, 20));
    let languages = add(general, COMBO, "", CBS_DROPDOWNLIST as u32 | WS_TABSTOP.0 | WS_VSCROLL.0, WINDOW_EX_STYLE(0), ID_LANGUAGE, (150, 451, 280, 240), Ink::Normal);
    for choice in lang::Choice::all() {
        add_item(languages, &language_label(choice));
    }
    if admin {
        add_item(languages, USERS_CHOOSE);
    }

    // File types. Rows of 22 px keep the buttons and the autoplay box on the page with 16 rows.
    const ROW: i32 = 22;
    label(types, t("Untick a type to leave it alone: Space on that kind of file then does nothing."), (10, 8, 450, 20));
    for (i, kind) in SWITCHES.iter().enumerate() {
        let (col, row) = (i as i32 % 2, i as i32 / 2);
        check(types, ID_TYPE + i as i32, t(kind.label), (14 + col * 226, 36 + row * ROW, 220, 20));
    }
    let below = 36 + (SWITCHES.len() as i32 + 1) / 2 * ROW + 8;
    button(types, ID_ALL, t("Tick all"), (14, below, 96, 28));
    button(types, ID_NONE, t("Untick all"), (118, below, 96, 28));
    if admin {
        button(types, ID_FREEALL, "Users choose all", (222, below, 130, 28));
    }
    check(types, ID_AUTOPLAY, t("Start audio and video playing as soon as they open"), (14, below + 38, 440, 22));

    // File managers.
    let warning = tf!(
        "Experimental: not yet tested with these apps. Turning one on also turns on debug logging. \
         If something goes wrong, please open an issue at {address}.",
        address = ISSUES_URL.trim_start_matches("https://")
    );
    label(apps, &warning, (10, 8, 450, 48));
    let count = opt_in_apps().count() as i32;
    debug_assert!(ID_APP + count <= ID_SPACE, "room for every app's checkbox id");
    let group_h = 28 + count * 56;
    group(apps, t("Space in other file managers"), (8, 64, 452, group_h));
    for (i, m) in opt_in_apps().enumerate() {
        let y = 90 + i as i32 * 56;
        check(apps, ID_APP + i as i32, t(spec(m).label), (22, y, 420, 22));
        note(apps, -1, t(spec(m).note), (40, y + 24, 410, 30));
    }
    let keepers: Vec<&str> = opt_in_apps().filter(|m| spec(*m).keeps_space).map(|m| spec(m).name).collect();
    let space_y = 64 + group_h + 12;
    check(apps, ID_SPACE, &tf!("Let Space reach {apps} too", apps = keepers.join(t(" or "))), (10, space_y, 440, 22));
    note(apps, -1, t("Off keeps their own side panel or preview from opening next to qlite's."), (28, space_y + 24, 420, 30));

    // Advanced.
    group(advanced, t("Spreadsheets and CSV"), (8, 6, 452, 64));
    label(advanced, t("Show at most"), (22, 36, 84, 20));
    add(advanced, EDIT, "", (ES_NUMBER | ES_RIGHT) as u32 | WS_TABSTOP.0, WS_EX_CLIENTEDGE, ID_ROWS, (108, 32, 80, 24), Ink::Normal);
    label(advanced, t("rows and"), (196, 36, 60, 20));
    add(advanced, EDIT, "", (ES_NUMBER | ES_RIGHT) as u32 | WS_TABSTOP.0, WS_EX_CLIENTEDGE, ID_COLS, (258, 32, 60, 24), Ink::Normal);
    label(advanced, t("columns"), (326, 36, 80, 20));
    if admin {
        note(advanced, -1, "Empty: users choose.", (22, 56, 300, 14));
    }
    group(advanced, t("Safety"), (8, 80, 452, 142));
    check(advanced, ID_SANDBOX, t("Lock each Preview down before it opens a file (recommended)"), (22, 104, 430, 22));
    note(advanced, ID_SANDBOXNOTE, "", (40, 128, 410, 44));
    check(advanced, ID_CONTAINERONLY, t("Only open files in the AppContainer sandbox (refuse if it can't start)"), (22, 172, 430, 22));
    check(advanced, ID_SHIELD, t("Show a shield in each Preview's title bar: protected or not"), (22, 196, 430, 22));
    group(advanced, t("Troubleshooting"), (8, 232, 452, 128));
    check(advanced, ID_DEBUG, t("Debug logging"), (22, 258, 200, 22));
    note(advanced, ID_DEBUGNOTE, "", (40, 284, 270, 30));
    // Each user's own: their log and where their Preview opens.
    if !admin {
        button(advanced, ID_OPENLOG, t("Open debug log"), (318, 256, 128, 28));
        add(advanced, STATIC, "", 0, WINDOW_EX_STYLE(0), ID_WINDOWPOS, (22, 324, 290, 20), Ink::Normal); // filled by refresh()
        button(advanced, ID_FORGET, t("Forget"), (318, 320, 128, 28));
    }
    group(advanced, t("Programs and installers"), (8, 368, 452, 112));
    check(advanced, ID_HASH, t("Work out each program's SHA-256 (uses some CPU)"), (22, 392, 430, 22));
    check(advanced, ID_VIRUSTOTAL, t("Add a link to look the hash up on VirusTotal"), (40, 416, 410, 22));
    note(advanced, -1, t("The link opens VirusTotal's page in your browser. qlite sends nothing itself."), (58, 440, 392, 34));

    if admin {
        // Updates: only the two settings. Updating is the administrator's window's job.
        group(about, t("Updates"), (8, 6, 452, 100));
        check(about, ID_UPDCHECK, t("Check for updates when Settings opens"), (22, 30, 420, 22));
        label(about, t("Get:"), (22, 65, 40, 20));
        let channel = add(about, COMBO, "", CBS_DROPDOWNLIST as u32 | WS_TABSTOP.0 | WS_VSCROLL.0, WINDOW_EX_STYLE(0), ID_CHANNEL, (66, 61, 280, 200), Ink::Normal);
        for name in CHANNEL_LABELS.iter().map(|(_, n)| *n).chain(Some(USERS_CHOOSE)) {
            add_item(channel, name);
        }
        note(about, -1, "With update checks off for everyone, qlite makes no network requests at all; you update it from the administrator's window.", (22, 116, 430, 40));
        note(
            about,
            -1,
            "Lock this tab, at the bottom of each tab, takes the whole tab out of users' hands: what you set applies, what you leave to users takes qlite's default, and their own values are ignored.",
            (22, 166, 430, 58),
        );
    } else {
        // About.
        group(about, t("Updates"), (8, 6, 452, 240));
        label(about, &tf!("Installed version: {version}", version = upd::CURRENT), (22, 34, 420, 20));
        note(about, ID_UPDSTATUS, "", (22, 58, 424, 54));
        button(about, ID_CHECKNOW, t("Check now"), (22, 118, 110, 28));
        button(about, ID_UPDATENOW, t("Update now"), (142, 118, 120, 28));
        note(about, ID_UPDNOTE, t("Open previews will close."), (22, 152, 424, 20));
        check(about, ID_UPDCHECK, t("Check for updates when Settings opens"), (22, 180, 420, 22));
        add(about, STATIC, t("Get:"), 0, WINDOW_EX_STYLE(0), ID_CHANNELLABEL, (22, 211, 40, 20), Ink::Normal);
        let channel = add(about, COMBO, "", CBS_DROPDOWNLIST as u32 | WS_TABSTOP.0 | WS_VSCROLL.0, WINDOW_EX_STYLE(0), ID_CHANNEL, (66, 207, 280, 200), Ink::Normal);
        for (_, name) in CHANNEL_LABELS {
            add_item(channel, t(name));
        }
        group(about, t("More"), (8, 254, 452, 128));
        button(about, ID_NOTES, t("Release notes"), (22, 280, 130, 28));
        button(about, ID_LICENCES, t("Licences"), (162, 280, 130, 28));
        // Beta and test builds ask for word on how they do.
        if Version::current().is_some_and(Version::is_pre) {
            button(about, ID_FEEDBACK, t("Send feedback"), (302, 280, 144, 28));
        }
        // An administrator on a shared copy: in Update now's place (Check now's too, when checks
        // are off), since a user's own update can't change a shared folder.
        if let Some(offer) = with(|s| s.about.offer).filter(|o| o.updater == Updater::ThisAdministrator) {
            let x = if offer.checks { 142 } else { 22 };
            let b = button(about, ID_FOREVERYONE, t("Administer for everyone..."), (x, 118, 190, 28));
            // The UAC shield on the button (BCM_SETSHIELD): it asks for administrator rights.
            SendMessageW(b, 0x160C, WPARAM(0), LPARAM(1));
            note(about, ID_EVERYONENOTE, t("Updates, settings and test builds for every user here. Settings closes."), (22, 152, 424, 20));
        }
        note(
            about,
            ID_NETNOTE,
            t("The only time qlite uses the network is the check above: a plain request to github.com when Settings opens, or when you press Check now. Untick it to switch that off."),
            (22, 316, 424, 58),
        );

        for page in 0..4 {
            note([general, types, apps, advanced][page], ID_ADMINNOTE + page as i32, "", (10, 480, 440, 20));
        }
    }

    // Along the bottom.
    let y = CLIENT_H - 44;
    if admin {
        // One box for the tab showing: [`show_page`] sets it from that tab's state.
        add(main, BTN, "Lock this tab for users", BS_AUTOCHECKBOX as u32 | WS_TABSTOP.0, WINDOW_EX_STYLE(0), ID_LOCK, (14, y + 4, 196, 22), Ink::Normal);
    } else {
        button(main, ID_OPENFILE, t("Open settings file"), (10, y, 140, 30));
    }
    add(main, BTN, t("OK"), BS_DEFPUSHBUTTON as u32 | WS_TABSTOP.0, WINDOW_EX_STYLE(0), ID_OK, (CLIENT_W - 286, y, 88, 30), Ink::Normal);
    button(main, ID_CANCEL, t("Cancel"), (CLIENT_W - 190, y, 88, 30));
    button(main, ID_APPLY, t("Apply"), (CLIENT_W - 94, y, 84, 30));
    let _ = keybox;
}

fn press_index(mode: PressMode) -> usize {
    PRESS_LABELS.iter().position(|(m, _)| *m == mode).unwrap_or(0)
}

fn language_index(choice: lang::Choice) -> usize {
    lang::Choice::all().position(|c| c == choice).unwrap_or(0)
}

/// A language as the list shows it: by its own name, so it can be found from any other.
fn language_label(choice: lang::Choice) -> String {
    match choice {
        lang::Choice::System => t(FOLLOW_WINDOWS).to_string(),
        lang::Choice::English => "English".to_string(),
        lang::Choice::Of(i) if lang::LANGUAGES[i].draft => tf!("{language} (draft)", language = lang::LANGUAGES[i].name),
        lang::Choice::Of(i) => lang::LANGUAGES[i].name.to_string(),
    }
}

/// The "Preview window position" line: the last label added to the Advanced page.
fn window_label() -> HWND {
    item(ID_WINDOWPOS)
}

fn ctrl_id(hwnd: HWND) -> i32 {
    unsafe { GetDlgCtrlID(hwnd) }
}

/// The control with id `id`, on whichever page (or the window itself) holds it.
fn item(id: i32) -> HWND {
    with(|s| s.placed.iter().find(|p| ctrl_id(p.hwnd) == id).map(|p| p.hwnd)).flatten().unwrap_or_default()
}

fn set_check(id: i32, on: bool) {
    unsafe {
        SendMessageW(item(id), BM_SETCHECK, WPARAM(if on { 1 } else { 0 }), LPARAM(0));
    }
}

fn checked(id: i32) -> bool {
    unsafe { SendMessageW(item(id), BM_GETCHECK, WPARAM(0), LPARAM(0)).0 == 1 }
}

/// A three-state box: `Some(on)` for everyone, None when users choose.
fn set_tri(id: i32, value: Option<bool>) {
    let state = value.map_or(FREE, usize::from);
    unsafe {
        SendMessageW(item(id), BM_SETCHECK, WPARAM(state), LPARAM(0));
    }
}

fn tri(id: i32) -> Option<bool> {
    match unsafe { SendMessageW(item(id), BM_GETCHECK, WPARAM(0), LPARAM(0)).0 } as usize {
        FREE => None,
        state => Some(state == 1),
    }
}

fn selection(id: i32) -> usize {
    usize::try_from(unsafe { SendMessageW(item(id), CB_GETCURSEL, WPARAM(0), LPARAM(0)).0 }).unwrap_or(0)
}

fn select(id: i32, i: usize) {
    unsafe {
        SendMessageW(item(id), CB_SETCURSEL, WPARAM(i), LPARAM(0));
    }
}

fn set_text(hwnd: HWND, text: &str) {
    let t = wide(text);
    unsafe {
        let _ = SetWindowTextW(hwnd, PCWSTR(t.as_ptr()));
    }
}

fn text_of(hwnd: HWND) -> String {
    let mut buf = [0u16; 64];
    let n = unsafe { GetWindowTextW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// Enables or disables a control; one the administrator's file sets stays disabled.
fn enable(id: i32, on: bool) {
    let locked = with(|s| s.locked_ids.iter().any(|(i, _)| *i == id)).unwrap_or(false);
    unsafe {
        let _ = EnableWindow(item(id), on && !locked);
    }
    // Update now follows whether there is something to apply.
    if id == ID_APPLY {
        about_refresh();
    }
}

/// Whether there are changes not yet applied (Apply is enabled). Update now restarts qlite and
/// closes this window, so it waits until they are applied or cancelled.
fn unapplied() -> bool {
    unsafe { IsWindowEnabled(item(ID_APPLY)).as_bool() }
}

/// The controls whose setting the administrator's file sets, with the page each is on.
fn lock_ids(locked: &[(&str, &str)]) -> Vec<(i32, usize)> {
    setting_controls().into_iter().filter(|(_, _, s, k)| locked.contains(&(*s, *k))).map(|(id, page, _, _)| (id, page)).collect()
}

/// Every control that shows a setting: its id, its page, and the setting's section and key.
fn setting_controls() -> Vec<(i32, usize, &'static str, &'static str)> {
    let mut all: Vec<(i32, usize, &str, &str)> = vec![(ID_KEYBOX, 0, "keys", "preview"), (ID_KEYRESET, 0, "keys", "preview"), (ID_PRESS, 0, "keys", "press")];
    all.extend((0..3).map(|i| (ID_THEME + i, 0, "view", "theme")));
    all.extend(VIEW_LABELS.iter().enumerate().map(|(i, (k, _))| (ID_VIEW + i as i32, 0, "view", *k)));
    all.extend(PAGE_WHEELS.iter().enumerate().map(|(i, k)| (ID_WHEEL + i as i32, 0, "wheel_turns_pages", *k)));
    all.extend(SWITCHES.iter().enumerate().map(|(i, t)| (ID_TYPE + i as i32, 1, "types", t.name)));
    all.push((ID_THUMBS, 0, "view", "thumbnails"));
    all.push((ID_LANGUAGE, 0, "view", "language"));
    all.push((ID_WRAP, 0, "view", "wrap"));
    all.push((ID_AUTOPLAY, 1, "media", "autoplay"));
    all.extend(opt_in_apps().enumerate().filter_map(|(i, m)| spec(m).setting.map(|k| (ID_APP + i as i32, 2, "apps", k))));
    all.extend([
        (ID_SPACE, 2, "apps", "space_to_app"),
        (ID_ROWS, 3, "sheet", "max_rows"),
        (ID_COLS, 3, "sheet", "max_cols"),
        (ID_SANDBOX, 3, "security", "sandbox"),
        (ID_CONTAINERONLY, 3, "security", "container_only"),
        (ID_SHIELD, 3, "security", "shield"),
        (ID_HASH, 3, "program", "hash"),
        (ID_VIRUSTOTAL, 3, "program", "virustotal"),
        (ID_DEBUG, 3, "debug", "enabled"),
        (ID_UPDCHECK, 4, "updates", "check"),
        (ID_CHANNEL, 4, "updates", "channel"),
    ]);
    all
}

/// Greys the controls the administrator's file sets, and says so on each tab that has one.
fn apply_locks() {
    let Some(ids) = with(|s| s.locked_ids.clone()) else { return };
    for (id, _) in &ids {
        enable(*id, false);
    }
    // Tick all and Untick all have nothing left to do when every type is the administrator's.
    if (0..SWITCHES.len() as i32).all(|i| ids.iter().any(|(id, _)| *id == ID_TYPE + i)) {
        unsafe {
            let _ = EnableWindow(item(ID_ALL), false);
            let _ = EnableWindow(item(ID_NONE), false);
        }
    }
    let all = setting_controls();
    for page in 0..4 {
        let on_page = |p: &usize| *p == page;
        let (mine, every) = (ids.iter().filter(|(_, p)| on_page(p)).count(), all.iter().filter(|(_, p, _, _)| on_page(p)).count());
        if mine > 0 {
            set_text(item(ID_ADMINNOTE + page as i32), t(if mine == every { ALL_ADMIN_NOTE } else { ADMIN_NOTE }));
        }
    }
}

/// Puts the settings into the controls.
fn fill() {
    if is_admin() {
        admin_fill();
        return;
    }
    let Some((saved, startup, everyone, key, debug, window)) = with(|s| {
        s.loading = true;
        (s.saved.clone(), s.startup_saved, s.everyone_starts, s.key, s.debug, s.window)
    }) else {
        return;
    };
    set_text(item(ID_KEYBOX), &key.label());
    for (i, c) in [Choice::System, Choice::Light, Choice::Dark].iter().enumerate() {
        set_check(ID_THEME + i as i32, saved.theme == *c);
    }
    for (i, (key, _)) in VIEW_LABELS.iter().enumerate() {
        let sel = if saved.view_mode(key) == ViewMode::Fill { 0 } else { 1 };
        unsafe {
            SendMessageW(item(ID_VIEW + i as i32), CB_SETCURSEL, WPARAM(sel), LPARAM(0));
        }
    }
    for (i, key) in PAGE_WHEELS.iter().enumerate() {
        set_check(ID_WHEEL + i as i32, saved.wheel_turns_pages(key));
    }
    select(ID_LANGUAGE, language_index(saved.language));
    set_check(ID_STARTUP, startup || everyone);
    if everyone && !super::package::packaged() {
        set_text(item(ID_STARTUP), t("Start qlite with Windows (on for everyone)"));
    }
    for (i, t) in SWITCHES.iter().enumerate() {
        set_check(ID_TYPE + i as i32, saved.types.is_on(t.name));
    }
    for (i, m) in opt_in_apps().enumerate() {
        set_check(ID_APP + i as i32, saved.apps.on(m));
    }
    select(ID_PRESS, press_index(saved.press));
    set_check(ID_SPACE, saved.space_to_app);
    set_check(ID_AUTOPLAY, saved.autoplay);
    set_check(ID_THUMBS, saved.thumbnails);
    set_check(ID_WRAP, saved.wrap);
    set_text(item(ID_ROWS), &saved.max_rows.to_string());
    set_text(item(ID_COLS), &saved.max_cols.to_string());
    set_check(ID_SANDBOX, saved.sandbox);
    set_check(ID_CONTAINERONLY, saved.container_only);
    set_check(ID_SHIELD, saved.shield);
    set_check(ID_HASH, saved.program_hash);
    set_check(ID_VIRUSTOTAL, saved.virustotal);
    set_check(ID_DEBUG, debug);
    set_check(ID_UPDCHECK, saved.update_check);
    let sel = CHANNEL_LABELS.iter().position(|(c, _)| *c == saved.update_channel).unwrap_or(0);
    unsafe {
        SendMessageW(item(ID_CHANNEL), CB_SETCURSEL, WPARAM(sel), LPARAM(0));
    }
    let _ = window;
    refresh();
    apply_locks();
    if everyone {
        enable(ID_STARTUP, false);
    }
    enable(ID_APPLY, false);
    with(|s| s.loading = false);
}

/// The parts that follow other controls: debug mode while a file manager is on, the Space
/// switch, the sandbox and window notes.
fn refresh() {
    if is_admin() {
        admin_refresh();
        return;
    }
    let any_app = opt_in_apps().enumerate().any(|(i, _)| checked(ID_APP + i as i32));
    let copy_path = opt_in_apps().enumerate().any(|(i, m)| spec(m).keeps_space && checked(ID_APP + i as i32));
    let debug = with(|s| s.debug).unwrap_or(false);
    set_check(ID_DEBUG, debug || any_app);
    enable(ID_DEBUG, !any_app);
    set_text(
        item(ID_DEBUGNOTE),
        if any_app { t("On while a file manager under File managers is on.") } else { t("Logs timings, memory and key presses to qlite-debug.log.") },
    );
    enable(ID_SPACE, copy_path);
    enable(ID_VIRUSTOTAL, checked(ID_HASH));
    let sandbox = checked(ID_SANDBOX);
    let only = checked(ID_CONTAINERONLY);
    // Whether a Viewer could start in the AppContainer from this copy (its files' rights;
    // the Helper finds other reasons when it tries, and logs them).
    let blocked = super::container::settings_check();
    let container = with(|s| s.saved.container).unwrap_or(true);
    let (text, good) = match (sandbox || only, container || only, blocked) {
        (_, _, Some(why)) if only => (tf!("Files won't open: {why}", why), false),
        (false, _, _) => (t("Off: only for remote-desktop add-ins that must load into every program.").to_string(), false),
        (true, false, _) => (t("Previews are locked down but outside the AppContainer: it is turned off in the settings file.").to_string(), false),
        (true, true, Some(why)) => (tf!("Previews are locked down but outside the AppContainer: {why}", why), false),
        (true, true, None) => (t("Previews run in the AppContainer sandbox (the green shield): they can read only the file they show.").to_string(), true),
    };
    set_text(item(ID_SANDBOXNOTE), &text);
    with(|s| {
        if let Some(ink) = s.inks.iter_mut().find(|(h, _)| ctrl_id(*h) == ID_SANDBOXNOTE) {
            ink.1 = if good { Ink::Note } else { Ink::Error };
        }
    });
    let kept = with(|s| s.window.is_some()).unwrap_or(false);
    set_text(window_label(), if kept { t("Preview window position: remembered") } else { t("Preview window position: beside Explorer") });
    enable(ID_FORGET, kept);
    unsafe {
        let _ = InvalidateRect(item(ID_SANDBOXNOTE), None, true);
    }
}

fn changed() {
    if with(|s| s.loading).unwrap_or(true) {
        return;
    }
    refresh();
    enable(ID_APPLY, true);
}

fn key_note(text: &str, error: bool) {
    let note = item(ID_KEYNOTE);
    set_text(note, text);
    with(|s| {
        if let Some(ink) = s.inks.iter_mut().find(|(h, _)| *h == note) {
            ink.1 = if error { Ink::Error } else { Ink::Note };
        }
    });
    unsafe {
        let _ = InvalidateRect(note, None, true);
    }
}

/// The settings as the controls show them. Err names the problem (and the tab it is on).
fn gather() -> Result<(Settings, bool), (usize, &'static str)> {
    let rows = text_of(item(ID_ROWS)).trim().parse::<usize>().ok().filter(|&n| n > 0);
    let cols = text_of(item(ID_COLS)).trim().parse::<usize>().ok().filter(|&n| n > 0);
    let (Some(max_rows), Some(max_cols)) = (rows, cols) else {
        return Err((3, t("Rows and columns need to be whole numbers above 0.")));
    };
    let mut s = with(|st| {
        let mut s = st.saved.clone();
        s.preview_key = st.key;
        s.debug = st.debug;
        s.window = st.window;
        s
    })
    .ok_or((0, ""))?;
    s.max_rows = max_rows;
    s.max_cols = max_cols;
    s.theme = [Choice::System, Choice::Light, Choice::Dark].into_iter().enumerate().find(|(i, _)| checked(ID_THEME + *i as i32)).map_or(s.theme, |(_, c)| c);
    for (i, (key, _)) in VIEW_LABELS.iter().enumerate() {
        let sel = unsafe { SendMessageW(item(ID_VIEW + i as i32), CB_GETCURSEL, WPARAM(0), LPARAM(0)).0 };
        s.set_view_mode(key, if sel == 1 { ViewMode::Fit } else { ViewMode::Fill });
    }
    for (i, key) in PAGE_WHEELS.iter().enumerate() {
        s.set_wheel_turns_pages(key, checked(ID_WHEEL + i as i32));
    }
    for (i, t) in SWITCHES.iter().enumerate() {
        s.types.set(t.name, checked(ID_TYPE + i as i32));
    }
    for (i, m) in opt_in_apps().enumerate() {
        s.apps.set(m, checked(ID_APP + i as i32));
    }
    s.language = lang::Choice::all().nth(selection(ID_LANGUAGE)).unwrap_or(s.language);
    s.press = PRESS_LABELS.get(selection(ID_PRESS)).map_or(s.press, |(m, _)| *m);
    s.space_to_app = checked(ID_SPACE);
    s.autoplay = checked(ID_AUTOPLAY);
    s.thumbnails = checked(ID_THUMBS);
    s.wrap = checked(ID_WRAP);
    s.sandbox = checked(ID_SANDBOX);
    s.container_only = checked(ID_CONTAINERONLY);
    s.shield = checked(ID_SHIELD);
    s.program_hash = checked(ID_HASH);
    s.virustotal = checked(ID_VIRUSTOTAL);
    s.update_check = checked(ID_UPDCHECK);
    s.update_channel = shown_channel();
    // Ticked for everyone by the administrator is not an entry of this user's own.
    let everyone = with(|s| s.everyone_starts).unwrap_or(false);
    Ok((s, checked(ID_STARTUP) && !everyone))
}

/// Saves what changed and tells the Helper. False if nothing could be saved (the user was
/// told why), so OK keeps the window open.
fn apply() -> bool {
    if is_admin() {
        return admin_apply();
    }
    let main = with(|s| s.main).unwrap_or_default();
    let (new, startup) = match gather() {
        Ok(v) => v,
        Err((page, why)) => {
            select_tab(page);
            message(main, why);
            return false;
        }
    };
    let Some((path, startup_was, before, locked)) = with(|s| (s.path.clone(), s.startup_saved, s.saved.clone(), s.locked.clone())) else { return false };
    if let Some(path) = &path {
        // Never the administrator's values: those aren't the user's to write.
        let edits = qlite::settings::unlocked(qlite::settings::edits(&before, &new), &locked);
        if let Err(e) = super::settings_save::locked(|| qlite::settings::save_edits(path, &edits)) {
            message(main, &tf!("qlite couldn't save {file}:\n{error}", file = path.display(), error = e));
            return false;
        }
    }
    if startup != startup_was && !super::package::packaged() {
        let exe = std::env::current_exe().unwrap_or_default();
        tray::set_startup(startup.then(|| startup_command(&exe)).as_deref());
    }
    if let Some(helper) = instance::helper_window() {
        instance::send(helper, RELOAD_SETTINGS, None);
    }
    theme::title_bar(main, theme::resolve(new.theme));
    // The controls are the new starting point. The placement is whatever the file says now
    // (a Preview may have saved one meanwhile), so the Forget button follows it.
    let was = lang::in_use();
    let now = super::load_settings().settings;
    if lang::in_use() != was {
        // Posted: the Apply button that brought us here is one of the controls replaced.
        unsafe {
            let _ = PostMessageW(main, WM_RELABEL, WPARAM(0), LPARAM(0));
        }
    }
    with(|s| {
        s.window = now.window;
        s.saved = Settings { window: now.window, ..new };
        s.startup_saved = startup;
    });
    refresh();
    enable(ID_APPLY, false);
    true
}

/// Makes every control again, in the language now in use, on the tab that was showing.
fn relabel() {
    let Some((main, tab, pages, placed)) = with(|s| {
        s.inks.clear();
        (s.main, s.tab, s.pages, std::mem::take(&mut s.placed))
    }) else {
        return;
    };
    unsafe {
        let page = SendMessageW(tab, TCM_GETCURSEL, WPARAM(0), LPARAM(0)).0.max(0) as usize;
        // The key box writes its note as it loses the focus: nothing may still have it.
        let _ = SetFocus(main);
        for hwnd in pages.into_iter().chain(placed.iter().filter(|p| GetParent(p.hwnd).is_ok_and(|w| w == main)).map(|p| p.hwnd)) {
            let _ = DestroyWindow(hwnd);
        }
        set_text(main, t("qlite settings"));
        build(GetModuleHandleW(None).map(Into::into).unwrap_or_default());
        fill();
        layout();
        select_tab(page);
        let _ = SetFocus(item(ID_OK));
        let _ = RedrawWindow(main, None, None, RDW_ERASE | RDW_INVALIDATE | RDW_ALLCHILDREN);
    }
    // The update line, from what is known now.
    match with(|s| (s.about.busy, s.about.latest, s.about.cant_update)) {
        Some((Busy::Checking, ..)) => {
            about_status(t("Checking for updates..."), false);
            about_refresh();
        }
        Some((_, Some(latest), cant)) => {
            let (text, error) = upd::checked_text(&Ok(latest), None, cant);
            about_status(&text, error);
            about_refresh();
        }
        _ => about_start(false, None),
    }
}

fn message(owner: HWND, text: &str) {
    let text = wide(text);
    unsafe {
        MessageBoxW(owner, PCWSTR(text.as_ptr()), PCWSTR(wide(t("qlite settings")).as_ptr()), MB_OK | MB_ICONWARNING);
    }
}

fn select_tab(i: usize) {
    let tab = with(|s| s.tab).unwrap_or_default();
    unsafe {
        SendMessageW(tab, TCM_SETCURSEL, WPARAM(i), LPARAM(0));
    }
    show_page(i);
}

fn show_page(i: usize) {
    let Some(pages) = with(|s| s.pages) else { return };
    if let Some(locked) = with(|s| {
        s.admin.as_mut().map(|a| {
            a.page = i.min(4);
            a.lock_now[a.page]
        })
    })
    .flatten()
    {
        set_check(ID_LOCK, locked);
    }
    unsafe {
        for (n, page) in pages.iter().enumerate() {
            let _ = ShowWindow(*page, if n == i { SW_SHOW } else { SW_HIDE });
        }
        let _ = RedrawWindow(pages[i.min(4)], None, None, RDW_ERASE | RDW_INVALIDATE | RDW_ALLCHILDREN);
    }
}

/// Places every control for the window's DPI, in the font Windows uses for dialogs there.
fn layout() {
    let Some((main, tab, pages, dpi)) = with(|s| (s.main, s.tab, s.pages, s.dpi)) else { return };
    unsafe {
        let mut ncm = NONCLIENTMETRICSW { cbSize: std::mem::size_of::<NONCLIENTMETRICSW>() as u32, ..Default::default() };
        let font = if SystemParametersInfoForDpi(SPI_GETNONCLIENTMETRICS.0, ncm.cbSize, Some(&mut ncm as *mut _ as *mut _), 0, dpi).is_ok() {
            CreateFontIndirectW(&ncm.lfMessageFont)
        } else {
            HFONT::default()
        };
        let placed: Vec<(HWND, (i32, i32, i32, i32))> = with(|s| s.placed.iter().map(|p| (p.hwnd, p.rect)).collect()).unwrap_or_default();
        for (hwnd, (x, y, w, h)) in placed {
            let _ = SetWindowPos(hwnd, None, scale(x, dpi), scale(y, dpi), scale(w, dpi), scale(h, dpi), SWP_NOZORDER | SWP_NOACTIVATE);
            SendMessageW(hwnd, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(0));
        }
        // The pages fill the tab control's display area.
        let mut r = RECT::default();
        let _ = GetWindowRect(tab, &mut r);
        let _ = MapWindowPoints(None, main, std::slice::from_raw_parts_mut(&mut r as *mut RECT as *mut POINT, 2));
        SendMessageW(tab, TCM_ADJUSTRECT, WPARAM(0), LPARAM(&mut r as *mut RECT as isize));
        for page in pages {
            let _ = SetWindowPos(page, HWND_TOP, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOACTIVATE);
        }
        let old = with(|s| std::mem::replace(&mut s.font, font)).unwrap_or_default();
        if !old.is_invalid() {
            let _ = DeleteObject(old);
        }
    }
}

/// Page windows only hold controls; what the controls report goes to the main window.
extern "system" fn page_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_COMMAND | WM_CTLCOLORSTATIC | WM_CTLCOLORBTN => SendMessageW(GetParent(hwnd).unwrap_or_default(), msg, wparam, lparam),
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

extern "system" fn main_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_COMMAND => {
                let (id, code) = ((wparam.0 & 0xffff) as i32, (wparam.0 >> 16) as u32);
                command(hwnd, id, code);
                LRESULT(0)
            }
            WM_NOTIFY => {
                let hdr = &*(lparam.0 as *const NMHDR);
                if hdr.idFrom == ID_TAB as usize && hdr.code == TCN_SELCHANGE {
                    let i = SendMessageW(hdr.hwndFrom, TCM_GETCURSEL, WPARAM(0), LPARAM(0)).0;
                    show_page(i.max(0) as usize);
                }
                LRESULT(0)
            }
            WM_CTLCOLORSTATIC | WM_CTLCOLORBTN => {
                let (dc, ctl) = (HDC(wparam.0 as *mut _), HWND(lparam.0 as *mut _));
                let ink = with(|s| s.inks.iter().find(|(h, _)| *h == ctl).map(|(_, i)| *i)).flatten();
                match ink {
                    Some(Ink::Note) => {
                        SetTextColor(dc, COLORREF(0x005c5c5c));
                    }
                    Some(Ink::Error) => {
                        SetTextColor(dc, COLORREF(0x002c26a4));
                    }
                    _ => {}
                }
                SetBkMode(dc, TRANSPARENT);
                LRESULT(GetSysColorBrush(COLOR_WINDOW).0 as isize)
            }
            WM_CHECKED => {
                about_checked(*Box::from_raw(lparam.0 as *mut Result<Version, String>));
                LRESULT(0)
            }
            WM_UPDATE_STATUS => {
                about_status(&Box::from_raw(lparam.0 as *mut String), false);
                LRESULT(0)
            }
            WM_UPDATED => {
                about_updated(*Box::from_raw(lparam.0 as *mut update::Outcome), hwnd);
                LRESULT(0)
            }
            WM_RELABEL => {
                // Not while an update runs or after one: its last line would be lost.
                if with(|s| matches!(s.about.busy, Busy::Idle | Busy::Checking)).unwrap_or(false) {
                    relabel();
                }
                LRESULT(0)
            }
            WM_DPICHANGED => {
                with(|s| s.dpi = (wparam.0 & 0xffff) as u32);
                let r = &*(lparam.0 as *const RECT);
                let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                layout();
                LRESULT(0)
            }
            WM_SETTINGCHANGE if theme::is_color_change(lparam) => {
                let choice = with(|s| s.saved.theme).unwrap_or(Choice::System);
                theme::title_bar(hwnd, theme::resolve(choice));
                LRESULT(0)
            }
            // Not while qlite's files are being replaced.
            WM_CLOSE if updating() => LRESULT(0),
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

fn command(hwnd: HWND, id: i32, code: u32) {
    if updating() && matches!(id, ID_OK | ID_CANCEL | ID_APPLY) {
        return;
    }
    match id {
        ID_CHECKNOW => about_check(),
        ID_UPDATENOW => about_update(),
        ID_NOTES => {
            let url = with(|s| s.about.latest).flatten().map_or_else(|| upd::LATEST_URL.to_string(), Version::release_page);
            update::open_url(&url);
        }
        ID_LICENCES => update::open_url(upd::LICENCES_URL),
        ID_FEEDBACK => update::open_url(&upd::feedback_url()),
        // A new channel asks again at once, so the line says what that channel offers.
        ID_CHANNEL if code == CBN_SELCHANGE => {
            changed();
            if !with(|s| s.loading || s.about.busy != Busy::Idle || s.admin.is_some()).unwrap_or(true) {
                about_check();
            }
        }
        // The update window takes over: this window belongs to the version it replaces, so it
        // closes (unless it holds changes not yet applied) rather than go on showing it.
        ID_FOREVERYONE => {
            if super::admin_window::start_elevated(hwnd) && !unapplied() {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
            }
        }
        ID_OK => {
            if apply() {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
            }
        }
        ID_CANCEL => unsafe {
            let _ = DestroyWindow(hwnd);
        },
        ID_APPLY => {
            apply();
        }
        ID_OPENFILE => {
            if let Some(path) = with(|s| s.path.clone()).flatten() {
                tray::open_in_notepad(&path);
            }
        }
        ID_OPENLOG => {
            let log = super::log_path("qlite-debug.log");
            if log.is_file() {
                tray::open_in_notepad(&log);
            } else {
                message(hwnd, t("There's no debug log yet. Tick Debug logging, press Apply, then preview a few files."));
            }
        }
        ID_KEYFREE => {
            with(|s| {
                if let Some(a) = s.admin.as_mut() {
                    a.key_free = true;
                }
            });
            set_text(item(ID_KEYBOX), USERS_CHOOSE);
            changed();
        }
        ID_LOCK if code == BN_CLICKED => {
            let on = checked(ID_LOCK);
            with(|s| {
                if let Some(a) = s.admin.as_mut() {
                    a.lock_now[a.page] = on;
                }
            });
            changed();
        }
        ID_FREEALL => {
            for i in 0..SWITCHES.len() as i32 {
                set_tri(ID_TYPE + i, None);
            }
            changed();
        }
        ID_KEYRESET => {
            with(|s| {
                s.key = Hotkey::default();
                if let Some(a) = s.admin.as_mut() {
                    a.key_free = false;
                }
            });
            set_text(item(ID_KEYBOX), &Hotkey::default().label());
            key_note(t(KEY_HINT), false);
            changed();
        }
        ID_ALL | ID_NONE => {
            for i in 0..SWITCHES.len() as i32 {
                if unsafe { IsWindowEnabled(item(ID_TYPE + i)).as_bool() } {
                    set_check(ID_TYPE + i, id == ID_ALL);
                }
            }
            changed();
        }
        ID_STARTUP if super::package::packaged() => super::package::open_startup_settings(),
        ID_DEBUG if code == BN_CLICKED => {
            with(|s| s.debug = !s.debug);
            changed();
        }
        ID_FORGET => {
            with(|s| s.window = None);
            changed();
        }
        ID_ROWS | ID_COLS if code == EN_CHANGE => changed(),
        _ if ((ID_VIEW..ID_VIEW + 4).contains(&id) || id == ID_LANGUAGE || id == ID_PRESS) && code == CBN_SELCHANGE => changed(),
        _ if code == BN_CLICKED && id != ID_TAB && id >= ID_THEME => changed(),
        _ => {}
    }
}

fn updating() -> bool {
    with(|s| s.about.busy == Busy::Updating).unwrap_or(false)
}

fn show(id: i32, on: bool) {
    unsafe {
        let _ = ShowWindow(item(id), if on { SW_SHOW } else { SW_HIDE });
    }
}

/// The update status line.
fn about_status(text: &str, error: bool) {
    let note = item(ID_UPDSTATUS);
    set_text(note, text);
    with(|s| {
        if let Some(ink) = s.inks.iter_mut().find(|(h, _)| *h == note) {
            ink.1 = if error { Ink::Error } else { Ink::Note };
        }
    });
    unsafe {
        let _ = InvalidateRect(note, None, true);
    }
}

/// The update buttons, from what the checks and the update have found.
fn about_refresh() {
    if is_admin() {
        return;
    }
    let Some((latest, busy, offer, cant)) = with(|s| (s.about.latest, s.about.busy, s.about.offer, s.about.cant_update)) else { return };
    for id in [ID_CHECKNOW, ID_UPDCHECK, ID_CHANNEL, ID_CHANNELLABEL] {
        show(id, offer.checks);
    }
    let update_now = offer.update_now(latest.is_some_and(upd::is_newer), cant);
    // In Update now's place for a user who can't update a shared copy.
    let ask = offer.checks && offer.updater == Updater::AnAdministrator;
    show(ID_UPDATENOW, update_now);
    show(ID_UPDNOTE, update_now || ask);
    let idle = busy == Busy::Idle;
    let pending = unapplied();
    let note = match () {
        () if ask => t(offer::ASK),
        () if pending => t("Apply or cancel your changes first."),
        () => t("Open previews will close."),
    };
    set_text(item(ID_UPDNOTE), note);
    enable(ID_CHECKNOW, idle);
    enable(ID_UPDATENOW, idle && !pending);
    enable(ID_UPDCHECK, busy != Busy::Updating);
    enable(ID_CHANNEL, busy != Busy::Updating);
}

/// The channel the About tab's list shows (saved or not): what Check now asks about.
fn shown_channel() -> Channel {
    let sel = unsafe { SendMessageW(item(ID_CHANNEL), CB_GETCURSEL, WPARAM(0), LPARAM(0)).0 };
    usize::try_from(sel).ok().and_then(|i| CHANNEL_LABELS.get(i)).map_or(Channel::Stable, |(c, _)| *c)
}

/// Sets the About tab up when the window opens, checking at once if the setting says to.
fn about_start(check_on_open: bool, updated_from: Option<Version>) {
    let Some(offer) = with(|s| s.about.offer) else { return };
    if let Some(line) = offer.standing() {
        about_status(t(line), false);
        let network = if offer.updater == Updater::Store {
            t("This copy never uses the network. The Microsoft Store updates it.")
        } else {
            t("Your administrator has turned update checks off, so qlite doesn't use the network.")
        };
        set_text(item(ID_NETNOTE), network);
        about_refresh();
    } else if check_on_open {
        with(|s| s.about.updated_from = updated_from);
        about_check();
    } else if let Some(from) = updated_from {
        about_status(&upd::updated_text(from), false);
        about_refresh();
    } else {
        about_status(t("Not checked. Press Check now to look for a newer version."), false);
        about_refresh();
    }
}

/// Whether this copy checks for updates.
fn checks() -> bool {
    with(|s| s.about.offer.checks).unwrap_or(false)
}

fn about_check() {
    if !checks() {
        return;
    }
    let Some(main) = with(|s| {
        s.about.busy = Busy::Checking;
        s.main
    }) else {
        return;
    };
    about_status(t("Checking for updates..."), false);
    about_refresh();
    update::spawn_check(main, WM_CHECKED, shown_channel());
}

fn about_checked(result: Result<Version, String>) {
    let (cant, updated) = with(|s| {
        s.about.busy = Busy::Idle;
        if let Ok(v) = &result {
            s.about.latest = Some(*v);
        }
        (s.about.cant_update, s.about.updated_from.take())
    })
    .unwrap_or((false, None));
    let (text, error) = upd::checked_text(&result, updated, cant);
    about_status(&text, error);
    about_refresh();
}

fn about_update() {
    if !checks() {
        return;
    }
    let Some((main, latest)) = with(|s| (s.main, s.about.latest)) else { return };
    let Some(version) = latest.filter(|v| upd::is_newer(*v)) else { return };
    with(|s| s.about.busy = Busy::Updating);
    about_status(t("Starting the update..."), false);
    about_refresh();
    // The new Helper starts with the flag this window got from the old one.
    let debug = qlite::cli::debug_flag(&std::env::args().skip(1).collect::<Vec<_>>());
    update::spawn_install(main, version, debug, WM_UPDATE_STATUS, WM_UPDATED);
}

fn about_updated(outcome: update::Outcome, main: HWND) {
    use update::Outcome::*;
    let latest = with(|s| s.about.latest).flatten();
    let (busy, text, error) = match outcome {
        Restarted => {
            // The new Helper is up; this window belongs to the old version.
            unsafe {
                let _ = DestroyWindow(main);
            }
            return;
        }
        NoHelper => (Busy::Done, t("Updated. The new version starts the next time you run qlite.exe.").to_string(), false),
        HelperStuck => (Busy::Done, t("Updated, but the old qlite didn't close. Choose Exit in its tray menu, then run qlite.exe again.").to_string(), true),
        OtherCopy => (Busy::Done, t("Updated this copy. The qlite that's running is from another folder, so it keeps its own version.").to_string(), false),
        Nothing(text) => (Busy::Idle, text, false),
        CantUpdateHere => {
            with(|s| s.about.cant_update = true);
            let from = latest.map_or_else(|| upd::LATEST_URL.trim_start_matches("https://").to_string(), upd::release_text);
            (Busy::Idle, tf!("Can't update here. Download it from {address}", address = from), true)
        }
        Failed(why) => (Busy::Idle, tf!("The update didn't finish: {why}", why), true),
    };
    with(|s| s.about.busy = busy);
    about_status(&text, error);
    about_refresh();
}

fn held_mods() -> Modifiers {
    let down = |vk: u16| unsafe { GetKeyState(vk as i32) } < 0;
    Modifiers {
        ctrl: down(VK_CONTROL.0),
        shift: down(VK_SHIFT.0),
        alt: down(VK_MENU.0),
        win: down(VK_LWIN.0) || down(VK_RWIN.0),
    }
}

/// The key box: takes the next key press (with its modifiers) as the preview key instead
/// of typing it. Tab still moves on, so the window stays keyboard-friendly.
/// What the key box shows when no key is being pressed.
fn key_label() -> String {
    match with(|s| (s.key, s.admin.as_ref().is_some_and(|a| a.key_free))) {
        Some((_, true)) => USERS_CHOOSE.to_string(),
        Some((key, false)) => key.label(),
        None => Hotkey::default().label(),
    }
}

extern "system" fn keybox_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let original = KEYBOX_PROC.with(|p| *p.borrow()).flatten();
    let pass = || unsafe { CallWindowProcW(original, hwnd, msg, wparam, lparam) };
    let vk = wparam.0 as u16;
    let is_mod = [VK_CONTROL.0, VK_SHIFT.0, VK_MENU.0, VK_LWIN.0, VK_RWIN.0, 0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5].contains(&vk);
    match msg {
        WM_GETDLGCODE => {
            // Every key but Tab comes here, Enter and Esc included.
            let m = lparam.0 as *const MSG;
            if !m.is_null() && unsafe { (*m).message == WM_KEYDOWN && (*m).wParam.0 as u16 == VK_TAB.0 } && !held_mods().ctrl {
                return LRESULT(0);
            }
            LRESULT((DLGC_WANTALLKEYS | DLGC_WANTCHARS) as isize)
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let mods = held_mods();
            if is_mod {
                let mut parts: Vec<&str> = Vec::new();
                for (on, n) in [(mods.ctrl, "Ctrl"), (mods.shift, "Shift"), (mods.alt, "Alt"), (mods.win, "Win")] {
                    if on {
                        parts.push(n);
                    }
                }
                set_text(hwnd, &format!("{} + …", parts.join(" + ")));
                return LRESULT(0);
            }
            match Hotkey::from_press(vk, mods) {
                Ok(key) => {
                    with(|s| {
                        s.key = key;
                        if let Some(a) = s.admin.as_mut() {
                            a.key_free = false;
                        }
                    });
                    set_text(hwnd, &key.label());
                    key_note(t(KEY_LISTENING), false);
                    changed();
                }
                Err(why) => {
                    set_text(hwnd, &key_label());
                    let mut why = why;
                    if let Some(first) = why.get(..1) {
                        why = first.to_uppercase() + why.cut(1..);
                    }
                    key_note(&tf!("{why}. Pick another.", why), true);
                }
            }
            LRESULT(0)
        }
        WM_KEYUP | WM_SYSKEYUP => {
            // Modifiers let go without a key: show the chosen key again. Eating the Alt
            // release also keeps it from opening the window menu.
            if is_mod {
                set_text(hwnd, &key_label());
            }
            LRESULT(0)
        }
        WM_CHAR | WM_SYSCHAR | WM_PASTE | WM_CUT | WM_CLEAR | WM_CONTEXTMENU => LRESULT(0),
        WM_SETFOCUS => {
            let r = pass();
            unsafe {
                let _ = HideCaret(hwnd);
            }
            key_note(t(KEY_LISTENING), false);
            r
        }
        WM_KILLFOCUS => {
            set_text(hwnd, &key_label());
            key_note(t(KEY_HINT), false);
            pass()
        }
        WM_LBUTTONDOWN => {
            unsafe {
                let _ = SetFocus(hwnd);
            }
            LRESULT(0)
        }
        _ => pass(),
    }
}

/// The settings window over the administrator's file (`qlite.exe --admin-settings`), opened
/// elevated from the administrator's window.
pub fn run_admin() {
    unsafe {
        if let Ok(open) = FindWindowW(ADMIN_CLASS, PCWSTR::null()) {
            if !open.0.is_null() {
                let _ = ShowWindow(open, SW_RESTORE);
                let _ = SetForegroundWindow(open);
                return;
            }
        }
        let Some(path) = qlite::settings::admin_path() else { return };
        if !super::trust::elevated() {
            message(HWND::default(), "Settings for everyone can only be changed as administrator. Open qlite.exe with Run as administrator.");
            return;
        }
        // The file as every user's qlite reads it; one an administrator doesn't own can't be
        // built on, since users ignore it.
        let text = match super::trust::read_admin_file() {
            qlite::settings::AdminFileState::Missing => String::new(),
            qlite::settings::AdminFileState::Honoured(text) => text,
            qlite::settings::AdminFileState::Ignored(why) => {
                message(HWND::default(), &not_honoured(&path, &why));
                return;
            }
        };
        let before = AdminFile::read(&text);

        let hinst: HINSTANCE = GetModuleHandleW(None).map(Into::into).unwrap_or_default();
        common_controls(hinst);
        register(hinst, ADMIN_CLASS);
        let saved = before.settings.clone();
        let Some((main, dpi)) = open_main(hinst, ADMIN_CLASS, w!("qlite settings for everyone"), saved.theme) else { return };
        let state = State {
            path: Some(path),
            key: saved.preview_key,
            debug: saved.debug,
            window: None,
            saved,
            startup_saved: false,
            everyone_starts: false,
            main,
            tab: HWND::default(),
            pages: [HWND::default(); 5],
            placed: Vec::new(),
            inks: Vec::new(),
            font: HFONT::default(),
            dpi,
            loading: true,
            about: About { latest: None, busy: Busy::Idle, offer: Offer { updater: Updater::User, checks: false }, cant_update: false, updated_from: None },
            locked_ids: Vec::new(),
            locked: Vec::new(),
            admin: Some(Admin { before, key_free: false, lock_shown: [false; 5], lock_now: [false; 5], page: 0 }),
        };
        STATE.with(|s| *s.borrow_mut() = Some(state));
        build(hinst);
        fill();
        layout();
        show_page(0);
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
        with(|s| {
            let _ = DeleteObject(s.font);
        });
    }
}

fn not_honoured(path: &std::path::Path, why: &qlite::settings::Ignored) -> String {
    format!("qlite ignores {} because {}, so settings saved there would reach no one.\n\n{}", path.display(), why.reason(), why.fix())
}

/// The tab each setting's section is on, by the controls that show it.
fn page_sections(page: usize) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for (_, p, section, _) in setting_controls() {
        if p == page && !out.contains(&section) {
            out.push(section);
        }
    }
    out
}

/// The keys this window shows: what it sets or frees. Every other key in the file stays.
fn shown_keys() -> Vec<(&'static str, &'static str)> {
    let mut out: Vec<(&'static str, &'static str)> = Vec::new();
    for (_, _, section, key) in setting_controls() {
        if !out.contains(&(section, key)) {
            out.push((section, key));
        }
    }
    out
}

fn admin_fill() {
    let Some(before) = with(|s| {
        s.loading = true;
        s.admin.as_ref().map(|a| a.before.clone())
    })
    .flatten() else {
        return;
    };
    let v = &before.settings;
    let on = |section: &str, key: &str, value: bool| before.sets(section, key).then_some(value);
    with(|s| {
        if let Some(a) = s.admin.as_mut() {
            a.key_free = !before.sets("keys", "preview");
        }
    });
    set_text(item(ID_KEYBOX), &key_label());
    let theme = if before.sets("view", "theme") { [Choice::System, Choice::Light, Choice::Dark].iter().position(|c| *c == v.theme).unwrap_or(0) } else { 3 };
    for i in 0..4 {
        set_check(ID_THEME + i as i32, i == theme);
    }
    for (i, (key, _)) in VIEW_LABELS.iter().enumerate() {
        let sel = match (before.sets("view", key), v.view_mode(key)) {
            (false, _) => 2,
            (true, ViewMode::Fill) => 0,
            (true, _) => 1,
        };
        select(ID_VIEW + i as i32, sel);
    }
    for (i, key) in PAGE_WHEELS.iter().enumerate() {
        set_tri(ID_WHEEL + i as i32, on("wheel_turns_pages", key, v.wheel_turns_pages(key)));
    }
    for (i, t) in SWITCHES.iter().enumerate() {
        set_tri(ID_TYPE + i as i32, on("types", t.name, v.types.is_on(t.name)));
    }
    for (i, m) in opt_in_apps().enumerate() {
        if let Some(key) = spec(m).setting {
            set_tri(ID_APP + i as i32, on("apps", key, v.apps.on(m)));
        }
    }
    select(ID_LANGUAGE, if before.sets("view", "language") { language_index(v.language) } else { lang::Choice::all().count() });
    select(ID_PRESS, if before.sets("keys", "press") { press_index(v.press) } else { PRESS_LABELS.len() });
    set_tri(ID_SPACE, on("apps", "space_to_app", v.space_to_app));
    set_tri(ID_AUTOPLAY, on("media", "autoplay", v.autoplay));
    set_tri(ID_THUMBS, on("view", "thumbnails", v.thumbnails));
    set_tri(ID_WRAP, on("view", "wrap", v.wrap));
    set_text(item(ID_ROWS), &if before.sets("sheet", "max_rows") { v.max_rows.to_string() } else { String::new() });
    set_text(item(ID_COLS), &if before.sets("sheet", "max_cols") { v.max_cols.to_string() } else { String::new() });
    set_tri(ID_SANDBOX, on("security", "sandbox", v.sandbox));
    set_tri(ID_CONTAINERONLY, on("security", "container_only", v.container_only));
    set_tri(ID_SHIELD, on("security", "shield", v.shield));
    set_tri(ID_HASH, on("program", "hash", v.program_hash));
    set_tri(ID_VIRUSTOTAL, on("program", "virustotal", v.virustotal));
    set_tri(ID_DEBUG, on("debug", "enabled", v.debug));
    set_tri(ID_UPDCHECK, on("updates", "check", v.update_check));
    let channel = if before.sets("updates", "channel") { CHANNEL_LABELS.iter().position(|(c, _)| *c == v.update_channel).unwrap_or(0) } else { CHANNEL_LABELS.len() };
    select(ID_CHANNEL, channel);
    let mut shown = [false; 5];
    for (page, slot) in shown.iter_mut().enumerate() {
        let sections = page_sections(page);
        *slot = !sections.is_empty() && sections.iter().all(|s| before.locks.contains(s));
    }
    let page = with(|s| {
        s.admin.as_mut().map(|a| {
            a.lock_shown = shown;
            a.lock_now = shown;
            a.page
        })
    })
    .flatten()
    .unwrap_or(0);
    set_check(ID_LOCK, shown[page]);
    refresh();
    enable(ID_APPLY, false);
    with(|s| s.loading = false);
}

fn admin_refresh() {
    let (text, ink) = match tri(ID_SANDBOX) {
        Some(true) => ("On for everyone: previews can read files but not change them.", Ink::Note),
        Some(false) => ("Off for everyone: only for remote-desktop add-ins that must load into every program.", Ink::Error),
        None => ("Each user chooses (on unless they turn it off).", Ink::Note),
    };
    set_text(item(ID_SANDBOXNOTE), text);
    set_text(item(ID_DEBUGNOTE), "Each user's log goes to their own %LOCALAPPDATA%\\qlite.");
    with(|s| {
        if let Some(i) = s.inks.iter_mut().find(|(h, _)| ctrl_id(*h) == ID_SANDBOXNOTE) {
            i.1 = ink;
        }
    });
    unsafe {
        let _ = InvalidateRect(item(ID_SANDBOXNOTE), None, true);
    }
}

/// The file as the controls show it. Err names the problem (and the tab it is on).
fn admin_gather() -> Result<AdminFile, (usize, &'static str)> {
    let (before, key, key_free, lock_shown, lock_now) =
        with(|s| s.admin.as_ref().map(|a| (a.before.clone(), s.key, a.key_free, a.lock_shown, a.lock_now))).flatten().ok_or((0, ""))?;
    let mut s = before.settings.clone();
    let shown = shown_keys();
    // Keys this window doesn't show stay as the file has them.
    let mut set: Vec<(&'static str, &'static str)> = before.set.iter().copied().filter(|k| !shown.contains(k)).collect();
    let mut take = |key: (&'static str, &'static str), value: bool| {
        if !set.contains(&key) && value {
            set.push(key);
        }
    };
    if !key_free {
        s.preview_key = key;
        take(("keys", "preview"), true);
    }
    if let Some(i) = (0..3).find(|i| checked(ID_THEME + i)) {
        s.theme = [Choice::System, Choice::Light, Choice::Dark][i as usize];
        take(("view", "theme"), true);
    }
    for (i, (key, _)) in VIEW_LABELS.iter().enumerate() {
        match selection(ID_VIEW + i as i32) {
            2 => {}
            sel => {
                s.set_view_mode(key, if sel == 1 { ViewMode::Fit } else { ViewMode::Fill });
                take(("view", key), true);
            }
        }
    }
    for (i, key) in PAGE_WHEELS.iter().enumerate() {
        if let Some(on) = tri(ID_WHEEL + i as i32) {
            s.set_wheel_turns_pages(key, on);
            take(("wheel_turns_pages", key), true);
        }
    }
    for (i, t) in SWITCHES.iter().enumerate() {
        if let Some(on) = tri(ID_TYPE + i as i32) {
            s.types.set(t.name, on);
            take(("types", t.name), true);
        }
    }
    for (i, m) in opt_in_apps().enumerate() {
        if let (Some(on), Some(key)) = (tri(ID_APP + i as i32), spec(m).setting) {
            s.apps.set(m, on);
            take(("apps", key), true);
        }
    }
    if let Some(choice) = lang::Choice::all().nth(selection(ID_LANGUAGE)) {
        s.language = choice;
        take(("view", "language"), true);
    }
    if let Some((mode, _)) = PRESS_LABELS.get(selection(ID_PRESS)) {
        s.press = *mode;
        take(("keys", "press"), true);
    }
    let bools: [(i32, &'static str, &'static str, fn(&mut Settings, bool)); 11] = [
        (ID_SPACE, "apps", "space_to_app", |s, v| s.space_to_app = v),
        (ID_AUTOPLAY, "media", "autoplay", |s, v| s.autoplay = v),
        (ID_THUMBS, "view", "thumbnails", |s, v| s.thumbnails = v),
        (ID_WRAP, "view", "wrap", |s, v| s.wrap = v),
        (ID_SANDBOX, "security", "sandbox", |s, v| s.sandbox = v),
        (ID_CONTAINERONLY, "security", "container_only", |s, v| s.container_only = v),
        (ID_SHIELD, "security", "shield", |s, v| s.shield = v),
        (ID_HASH, "program", "hash", |s, v| s.program_hash = v),
        (ID_VIRUSTOTAL, "program", "virustotal", |s, v| s.virustotal = v),
        (ID_DEBUG, "debug", "enabled", |s, v| s.debug = v),
        (ID_UPDCHECK, "updates", "check", |s, v| s.update_check = v),
    ];
    for (id, section, key, put) in bools {
        if let Some(on) = tri(id) {
            put(&mut s, on);
            take((section, key), true);
        }
    }
    for (id, key) in [(ID_ROWS, "max_rows"), (ID_COLS, "max_cols")] {
        let text = text_of(item(id));
        if text.trim().is_empty() {
            continue;
        }
        let n = text.trim().parse::<usize>().ok().filter(|&n| n > 0).ok_or((3, "Rows and columns need to be whole numbers above 0, or empty for users to choose."))?;
        if key == "max_rows" {
            s.max_rows = n;
        } else {
            s.max_cols = n;
        }
        take(("sheet", key), true);
    }
    if let Some((c, _)) = CHANNEL_LABELS.get(selection(ID_CHANNEL)) {
        s.update_channel = *c;
        take(("updates", "channel"), true);
    }
    // Locks: a box left as it was filled keeps that tab's sections as the file had them.
    let mut locks: Vec<&'static str> = Vec::new();
    let all_pages: Vec<&'static str> = (0..5).flat_map(page_sections).collect();
    locks.extend(before.locks.iter().copied().filter(|l| !all_pages.contains(l)));
    for page in 0..5 {
        let sections = page_sections(page);
        let now = lock_now[page];
        if now == lock_shown[page] {
            locks.extend(sections.iter().copied().filter(|s| before.locks.contains(s)));
        } else if now {
            locks.extend(sections);
        }
    }
    Ok(AdminFile { settings: s, set, locks })
}

/// Saves what changed into the administrator's file, making its folder (owned by the
/// Administrators group) if need be. False if nothing could be saved (the administrator was
/// told why), so OK keeps the window open.
fn admin_apply() -> bool {
    let main = with(|s| s.main).unwrap_or_default();
    let after = match admin_gather() {
        Ok(a) => a,
        Err((page, why)) => {
            select_tab(page);
            message(main, why);
            return false;
        }
    };
    let Some(before) = with(|s| s.admin.as_ref().map(|a| a.before.clone())).flatten() else { return false };
    let edits = after.edits_from(&before);
    if !edits.is_empty() {
        if let Err(why) = super::admin_window::save_admin_file(&edits) {
            message(main, &why);
            return false;
        }
        // This session's qlite at once; every other user's follows the file by itself.
        if let Some(helper) = instance::helper_window() {
            instance::send(helper, RELOAD_SETTINGS, None);
        }
    }
    with(|s| {
        s.saved = after.settings.clone();
        if let Some(a) = s.admin.as_mut() {
            a.before = after;
        }
    });
    // Filled again from what was saved, so the lock boxes start over from the file.
    fill();
    true
}
