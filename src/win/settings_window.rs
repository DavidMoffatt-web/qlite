//! The settings window (`qlite.exe --settings`, the tray's "Settings"): plain Win32 controls
//! over the settings file, which stays the one source of truth.
//!
//! It runs as a short-lived process of its own, so the resident Helper's memory is the same
//! whether or not anyone ever opens it. It reads the file, shows it in four tabs, and on OK
//! or Apply writes only the values the user changed, in place (`qlite::settings::save_edits`),
//! keeping every comment and line the user wrote. Then it asks the Helper to read the file
//! again (`qlite::handover::RELOAD_SETTINGS`), so nothing needs a restart.
//!
//! The themed look comes from Common Controls 6, which this window alone turns on through
//! an activation context (the manifest is resource 2, see assets/qlite.rc) and loads
//! comctl32 at run time: the Helper and the Viewers never load it.

use std::{cell::RefCell, path::PathBuf};

use qlite::documents::{theme::Choice, ViewMode};
use qlite::file_managers::{self, spec, FileManager};
use qlite::handover::RELOAD_SETTINGS;
use qlite::helper::{startup_command, Modifiers, ISSUES_URL};
use qlite::hotkey::Hotkey;
use qlite::settings::{Settings, TYPES};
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
            Input::KeyboardAndMouse::{EnableWindow, GetKeyState, SetFocus, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT, VK_TAB},
            WindowsAndMessaging::*,
        },
    },
};

use super::{instance, theme, tray};

/// `ACTCTX_FLAG_RESOURCE_NAME_VALID | ACTCTX_FLAG_HMODULE_VALID` (winbase.h).
const ACTCTX_FROM_RESOURCE: u32 = 0x008 | 0x080;

const CLASS: PCWSTR = w!("qlite_settings");
const PAGE_CLASS: PCWSTR = w!("qlite_settings_page");

/// The window's client size, in 96-DPI pixels.
const CLIENT_W: i32 = 500;
const CLIENT_H: i32 = 560;

// Control ids.
const ID_TAB: i32 = 100;
const ID_KEYBOX: i32 = 110;
const ID_KEYRESET: i32 = 111;
const ID_THEME: i32 = 120; // .. +3
const ID_VIEW: i32 = 130; // .. +4
const ID_STARTUP: i32 = 140;
const ID_TYPE: i32 = 200; // .. +20
const ID_ALL: i32 = 230;
const ID_NONE: i32 = 231;
const ID_AUTOPLAY: i32 = 232;
const ID_APP: i32 = 240; // .. +3
const ID_SPACE: i32 = 245;
const ID_ROWS: i32 = 250;
const ID_COLS: i32 = 251;
const ID_SANDBOX: i32 = 252;
const ID_DEBUG: i32 = 254;
const ID_OPENLOG: i32 = 255;
const ID_FORGET: i32 = 258;
const ID_OPENFILE: i32 = 260;
// Notes the window rewrites. Ids of their own, apart from every range above (the key box's
// note once shared 210 with the Pictures box, so Pictures read as unticked).
const ID_KEYNOTE: i32 = 900;
const ID_SANDBOXNOTE: i32 = 901;
const ID_DEBUGNOTE: i32 = 902;
const ID_OK: i32 = 1; // IDOK: Enter
const ID_CANCEL: i32 = 2; // IDCANCEL: Esc
const ID_APPLY: i32 = 262;

const TABS: [&str; 4] = ["General", "File types", "File managers", "Advanced"];

/// What each `[types]` name is called here, in the order shown (two columns, across).
const TYPE_LABELS: [(&str, &str); 20] = [
    ("pdf", "PDF"),
    ("docx", "Word (docx)"),
    ("sheet", "Spreadsheets (xlsx, xls, ods)"),
    ("doc", "Word 97-2003 (doc)"),
    ("csv", "CSV and TSV"),
    ("rtf", "Rich text (rtf)"),
    ("text", "Text, logs, code, JSON, XML"),
    ("odt", "OpenDocument text"),
    ("markdown", "Markdown, formatted"),
    ("pptx", "PowerPoint (pptx)"),
    ("image", "Pictures, incl. HEIC and TIFF"),
    ("ppt", "PowerPoint 97-2003"),
    ("mail", "Emails (msg, eml)"),
    ("zip", "Zip contents"),
    ("ics", "Calendar invites"),
    ("vcf", "Contact cards"),
    ("audio", "Audio (mp3, m4a, flac, wav)"),
    ("video", "Video (mp4, mov, mkv, wmv)"),
    ("folder", "Folders"),
    ("other", "Anything else (File card)"),
];

const VIEW_LABELS: [(&str, &str); 4] = [("pdf", "PDFs"), ("pptx", "PowerPoint"), ("tiff", "TIFF scans, faxes"), ("image", "Pictures")];

/// The opt-in file managers, in the order their checkboxes (from [`ID_APP`]) are listed.
fn opt_in_apps() -> impl Iterator<Item = FileManager> {
    file_managers::ALL.iter().copied().filter(|m| spec(*m).setting.is_some())
}

const KEY_HINT: &str = "Click the box, then press a key such as Ctrl+Space or F3.";
const KEY_LISTENING: &str = "Press the key or combination you want (Tab leaves the box).";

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
    /// The key in the key box.
    key: Hotkey,
    /// Debug mode as the user set it; shown ticked regardless while a file manager is on.
    debug: bool,
    /// The window placement to keep (None once "Forget" is pressed).
    window: Option<qlite::settings::WindowRect>,
    main: HWND,
    tab: HWND,
    pages: [HWND; 4],
    placed: Vec<Placed>,
    inks: Vec<(HWND, Ink)>,
    font: HFONT,
    dpi: u32,
    /// Filling the controls: their change notices aren't edits.
    loading: bool,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
    static KEYBOX_PROC: RefCell<Option<WNDPROC>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.borrow_mut().as_mut().map(f))
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

pub fn run() {
    unsafe {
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
        register(hinst);

        let path = qlite::settings::default_path();
        let saved = super::load_settings().settings;
        let startup_saved = tray::startup_on();

        // Centred on the monitor under the pointer (where the tray menu was).
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST), &mut mi);
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
        let Ok(main) = CreateWindowExW(
            WS_EX_CONTROLPARENT,
            CLASS,
            w!("qlite settings"),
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
            return;
        };
        let dpi = GetDpiForWindow(main).max(96);
        let mut r = RECT { left: 0, top: 0, right: scale(CLIENT_W, dpi), bottom: scale(CLIENT_H, dpi) };
        let _ = AdjustWindowRectExForDpi(&mut r, style, false, WS_EX_CONTROLPARENT, dpi);
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let x = (mi.rcWork.left + mi.rcWork.right - w) / 2;
        let y = (mi.rcWork.top + mi.rcWork.bottom - h) / 2;
        let _ = SetWindowPos(main, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
        theme::title_bar(main, theme::resolve(saved.theme));

        let state = State {
            path,
            key: saved.preview_key,
            debug: saved.debug,
            window: saved.window,
            saved,
            startup_saved,
            main,
            tab: HWND::default(),
            pages: [HWND::default(); 4],
            placed: Vec::new(),
            inks: Vec::new(),
            font: HFONT::default(),
            dpi,
            loading: true,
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

/// Turns on Common Controls 6 for this process and registers the tab control. Failing that
/// (it never should), the window still works with the plain controls.
unsafe fn common_controls(hinst: HINSTANCE) {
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

unsafe fn register(hinst: HINSTANCE) {
    let dpi = windows::Win32::UI::HiDpi::GetDpiForSystem();
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(main_proc),
        hInstance: hinst,
        hIcon: super::icon::load(super::icon::big_px(dpi)).unwrap_or_default(),
        hIconSm: super::icon::load(super::icon::small_px(dpi)).unwrap_or_default(),
        hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
        hbrBackground: GetSysColorBrush(COLOR_WINDOW),
        lpszClassName: CLASS,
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
unsafe fn check(p: HWND, id: i32, text: &str, rect: (i32, i32, i32, i32)) -> HWND {
    add(p, BTN, text, BS_AUTOCHECKBOX as u32 | WS_TABSTOP.0, WINDOW_EX_STYLE(0), id, rect, Ink::Normal)
}
unsafe fn button(p: HWND, id: i32, text: &str, rect: (i32, i32, i32, i32)) -> HWND {
    add(p, BTN, text, BS_PUSHBUTTON as u32 | WS_TABSTOP.0, WINDOW_EX_STYLE(0), id, rect, Ink::Normal)
}

/// Every control, on its page. Sizes are 96-DPI pixels; pages are about 470 x 470.
unsafe fn build(hinst: HINSTANCE) {
    let main = with(|s| s.main).unwrap_or_default();
    let tab = add(main, w!("SysTabControl32"), "", WS_TABSTOP.0 | WS_CLIPSIBLINGS.0, WINDOW_EX_STYLE(0), ID_TAB, (10, 10, CLIENT_W - 20, CLIENT_H - 64), Ink::Normal);
    for (i, name) in TABS.iter().enumerate() {
        let mut text = wide(name);
        let item = TCITEMW { mask: TCIF_TEXT, pszText: windows::core::PWSTR(text.as_mut_ptr()), ..Default::default() };
        SendMessageW(tab, TCM_INSERTITEMW, WPARAM(i), LPARAM(&item as *const _ as isize));
    }
    let mut pages = [HWND::default(); 4];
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
    let [general, types, apps, advanced] = pages;

    // General.
    group(general, "Preview key", (8, 6, 452, 92));
    label(general, "Opens and closes:", (22, 34, 110, 20));
    let keybox = add(general, EDIT, "", (ES_CENTER | ES_AUTOHSCROLL) as u32 | WS_TABSTOP.0, WS_EX_CLIENTEDGE, ID_KEYBOX, (136, 30, 180, 24), Ink::Normal);
    let old = SetWindowLongPtrW(keybox, GWLP_WNDPROC, keybox_proc as *const () as isize);
    KEYBOX_PROC.with(|p| *p.borrow_mut() = Some(std::mem::transmute::<isize, WNDPROC>(old)));
    button(general, ID_KEYRESET, "Use Space", (326, 29, 100, 26));
    note(general, ID_KEYNOTE, KEY_HINT, (136, 62, 316, 30));
    group(general, "Colours", (8, 106, 452, 56));
    for (i, name) in ["Follow Windows", "Light", "Dark"].iter().enumerate() {
        let first = if i == 0 { WS_GROUP.0 } else { 0 };
        add(general, BTN, name, BS_AUTORADIOBUTTON as u32 | WS_TABSTOP.0 | first, WINDOW_EX_STYLE(0), ID_THEME + i as i32, (22 + i as i32 * 140, 130, 130, 22), Ink::Normal);
    }
    group(general, "How previews open", (8, 170, 452, 176));
    for (i, (_, name)) in VIEW_LABELS.iter().enumerate() {
        let y = 196 + i as i32 * 32;
        label(general, name, (22, y + 3, 130, 20));
        let combo = add(general, COMBO, "", CBS_DROPDOWNLIST as u32 | WS_TABSTOP.0 | WS_VSCROLL.0 | if i == 0 { WS_GROUP.0 } else { 0 }, WINDOW_EX_STYLE(0), ID_VIEW + i as i32, (160, y, 230, 200), Ink::Normal);
        for text in ["Fill (window width)", "Fit (whole page in view)"] {
            let t = wide(text);
            SendMessageW(combo, CB_ADDSTRING, WPARAM(0), LPARAM(t.as_ptr() as isize));
        }
    }
    note(general, -1, "F, or the Fill / Fit button in a Preview, also changes these.", (22, 322, 420, 20));
    check(general, ID_STARTUP, "Start qlite with Windows", (10, 360, 300, 22));

    // File types.
    label(types, "Untick a type to leave it alone: Space on that kind of file then does nothing.", (10, 8, 450, 20));
    for (i, (_, name)) in TYPE_LABELS.iter().enumerate() {
        let (col, row) = (i as i32 % 2, i as i32 / 2);
        check(types, ID_TYPE + i as i32, name, (14 + col * 226, 38 + row * 28, 220, 22));
    }
    button(types, ID_ALL, "Tick all", (14, 330, 96, 28));
    button(types, ID_NONE, "Untick all", (118, 330, 96, 28));
    check(types, ID_AUTOPLAY, "Start audio and video playing as soon as they open", (14, 368, 440, 22));

    // File managers.
    let warning = format!(
        "Experimental: not yet tested with these apps. Turning one on also turns on debug logging. \
         If something goes wrong, please open an issue at {}.",
        ISSUES_URL.trim_start_matches("https://")
    );
    label(apps, &warning, (10, 8, 450, 48));
    let count = opt_in_apps().count() as i32;
    debug_assert!(ID_APP + count <= ID_SPACE, "room for every app's checkbox id");
    let group_h = 28 + count * 56;
    group(apps, "Space in other file managers", (8, 64, 452, group_h));
    for (i, m) in opt_in_apps().enumerate() {
        let y = 90 + i as i32 * 56;
        check(apps, ID_APP + i as i32, spec(m).label, (22, y, 420, 22));
        note(apps, -1, spec(m).note, (40, y + 24, 410, 30));
    }
    let keepers: Vec<&str> = opt_in_apps().filter(|m| spec(*m).keeps_space).map(|m| spec(m).name).collect();
    let space_y = 64 + group_h + 12;
    check(apps, ID_SPACE, &format!("Let Space reach {} too", keepers.join(" or ")), (10, space_y, 440, 22));
    note(apps, -1, "Off keeps their own side panel or preview from opening next to qlite's.", (28, space_y + 24, 420, 30));

    // Advanced.
    group(advanced, "Spreadsheets and CSV", (8, 6, 452, 64));
    label(advanced, "Show at most", (22, 36, 84, 20));
    add(advanced, EDIT, "", (ES_NUMBER | ES_RIGHT) as u32 | WS_TABSTOP.0, WS_EX_CLIENTEDGE, ID_ROWS, (108, 32, 80, 24), Ink::Normal);
    label(advanced, "rows and", (196, 36, 60, 20));
    add(advanced, EDIT, "", (ES_NUMBER | ES_RIGHT) as u32 | WS_TABSTOP.0, WS_EX_CLIENTEDGE, ID_COLS, (258, 32, 60, 24), Ink::Normal);
    label(advanced, "columns", (326, 36, 80, 20));
    group(advanced, "Safety", (8, 80, 452, 80));
    check(advanced, ID_SANDBOX, "Lock each Preview down before it opens a file (recommended)", (22, 104, 430, 22));
    note(advanced, ID_SANDBOXNOTE, "", (40, 128, 410, 30));
    group(advanced, "Troubleshooting", (8, 170, 452, 128));
    check(advanced, ID_DEBUG, "Debug logging", (22, 196, 200, 22));
    button(advanced, ID_OPENLOG, "Open debug log", (318, 194, 128, 28));
    note(advanced, ID_DEBUGNOTE, "", (40, 222, 270, 30));
    label(advanced, "", (22, 262, 290, 20)); // filled by refresh()
    button(advanced, ID_FORGET, "Forget", (318, 258, 128, 28));

    // Along the bottom.
    let y = CLIENT_H - 44;
    button(main, ID_OPENFILE, "Open settings file", (10, y, 140, 30));
    add(main, BTN, "OK", BS_DEFPUSHBUTTON as u32 | WS_TABSTOP.0, WINDOW_EX_STYLE(0), ID_OK, (CLIENT_W - 286, y, 88, 30), Ink::Normal);
    button(main, ID_CANCEL, "Cancel", (CLIENT_W - 190, y, 88, 30));
    button(main, ID_APPLY, "Apply", (CLIENT_W - 94, y, 84, 30));
    let _ = keybox;
}

/// The "Preview window position" line: the last label added to the Advanced page.
fn window_label() -> HWND {
    with(|s| {
        let page = s.pages[3];
        s.placed.iter().rev().find(|p| unsafe { GetParent(p.hwnd).ok() == Some(page) } && ctrl_id(p.hwnd) == -1).map(|p| p.hwnd)
    })
    .flatten()
    .unwrap_or_default()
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

fn enable(id: i32, on: bool) {
    unsafe {
        let _ = EnableWindow(item(id), on);
    }
}

/// Puts the settings into the controls.
fn fill() {
    let Some((saved, startup, key, debug, window)) = with(|s| {
        s.loading = true;
        (s.saved.clone(), s.startup_saved, s.key, s.debug, s.window)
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
    set_check(ID_STARTUP, startup);
    for (i, (name, _)) in TYPE_LABELS.iter().enumerate() {
        set_check(ID_TYPE + i as i32, !saved.disabled.contains(*name));
    }
    for (i, m) in opt_in_apps().enumerate() {
        set_check(ID_APP + i as i32, saved.apps.on(m));
    }
    set_check(ID_SPACE, saved.space_to_app);
    set_check(ID_AUTOPLAY, saved.autoplay);
    set_text(item(ID_ROWS), &saved.max_rows.to_string());
    set_text(item(ID_COLS), &saved.max_cols.to_string());
    set_check(ID_SANDBOX, saved.sandbox);
    set_check(ID_DEBUG, debug);
    let _ = window;
    refresh();
    enable(ID_APPLY, false);
    with(|s| s.loading = false);
}

/// The parts that follow other controls: debug mode while a file manager is on, the Space
/// switch, the sandbox and window notes.
fn refresh() {
    let any_app = opt_in_apps().enumerate().any(|(i, _)| checked(ID_APP + i as i32));
    let copy_path = opt_in_apps().enumerate().any(|(i, m)| spec(m).keeps_space && checked(ID_APP + i as i32));
    let debug = with(|s| s.debug).unwrap_or(false);
    set_check(ID_DEBUG, debug || any_app);
    enable(ID_DEBUG, !any_app);
    set_text(
        item(ID_DEBUGNOTE),
        if any_app { "On while a file manager under File managers is on." } else { "Logs timings, memory and key presses to qlite-debug.log." },
    );
    enable(ID_SPACE, copy_path);
    let sandbox = checked(ID_SANDBOX);
    set_text(
        item(ID_SANDBOXNOTE),
        if sandbox {
            "Previews can read files but not change them, load add-ins or read the clipboard."
        } else {
            "Off: only for remote-desktop add-ins that must load into every program."
        },
    );
    with(|s| {
        if let Some(ink) = s.inks.iter_mut().find(|(h, _)| ctrl_id(*h) == ID_SANDBOXNOTE) {
            ink.1 = if sandbox { Ink::Note } else { Ink::Error };
        }
    });
    let kept = with(|s| s.window.is_some()).unwrap_or(false);
    set_text(window_label(), if kept { "Preview window position: remembered" } else { "Preview window position: beside Explorer" });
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
        return Err((3, "Rows and columns need to be whole numbers above 0."));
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
    // Only the types shown here change; any other name the file knows stays as it was.
    for (i, (name, _)) in TYPE_LABELS.iter().enumerate() {
        if checked(ID_TYPE + i as i32) {
            s.disabled.remove(*name);
        } else {
            s.disabled.insert(name.to_string());
        }
    }
    debug_assert!(TYPE_LABELS.iter().all(|(n, _)| TYPES.contains(n)));
    for (i, m) in opt_in_apps().enumerate() {
        s.apps.set(m, checked(ID_APP + i as i32));
    }
    s.space_to_app = checked(ID_SPACE);
    s.autoplay = checked(ID_AUTOPLAY);
    s.sandbox = checked(ID_SANDBOX);
    Ok((s, checked(ID_STARTUP)))
}

/// Saves what changed and tells the Helper. False if nothing could be saved (the user was
/// told why), so OK keeps the window open.
fn apply() -> bool {
    let main = with(|s| s.main).unwrap_or_default();
    let (new, startup) = match gather() {
        Ok(v) => v,
        Err((page, why)) => {
            select_tab(page);
            message(main, why);
            return false;
        }
    };
    let Some((path, startup_was, before)) = with(|s| (s.path.clone(), s.startup_saved, s.saved.clone())) else { return false };
    if let Some(path) = &path {
        let edits = qlite::settings::edits(&before, &new);
        if let Err(e) = super::settings_save::locked(|| qlite::settings::save_edits(path, &edits)) {
            message(main, &format!("qlite couldn't save {}:\n{e}", path.display()));
            return false;
        }
    }
    if startup != startup_was {
        let exe = std::env::current_exe().unwrap_or_default();
        tray::set_startup(startup.then(|| startup_command(&exe)).as_deref());
    }
    if let Some(helper) = instance::helper_window() {
        instance::send(helper, RELOAD_SETTINGS, None);
    }
    theme::title_bar(main, theme::resolve(new.theme));
    // The controls are the new starting point. The placement is whatever the file says now
    // (a Preview may have saved one meanwhile), so the Forget button follows it.
    let now = super::load_settings().settings;
    with(|s| {
        s.window = now.window;
        s.saved = Settings { window: now.window, ..new };
        s.startup_saved = startup;
    });
    refresh();
    enable(ID_APPLY, false);
    true
}

fn message(owner: HWND, text: &str) {
    let t = wide(text);
    unsafe {
        MessageBoxW(owner, PCWSTR(t.as_ptr()), w!("qlite settings"), MB_OK | MB_ICONWARNING);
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
    unsafe {
        for (n, page) in pages.iter().enumerate() {
            let _ = ShowWindow(*page, if n == i { SW_SHOW } else { SW_HIDE });
        }
        let _ = RedrawWindow(pages[i.min(3)], None, None, RDW_ERASE | RDW_INVALIDATE | RDW_ALLCHILDREN);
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
    match id {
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
                message(hwnd, "There's no debug log yet. Tick Debug logging, press Apply, then preview a few files.");
            }
        }
        ID_KEYRESET => {
            with(|s| s.key = Hotkey::default());
            set_text(item(ID_KEYBOX), &Hotkey::default().label());
            key_note(KEY_HINT, false);
            changed();
        }
        ID_ALL | ID_NONE => {
            for i in 0..TYPE_LABELS.len() as i32 {
                set_check(ID_TYPE + i, id == ID_ALL);
            }
            changed();
        }
        ID_DEBUG if code == BN_CLICKED => {
            with(|s| s.debug = !s.debug);
            changed();
        }
        ID_FORGET => {
            with(|s| s.window = None);
            changed();
        }
        ID_ROWS | ID_COLS if code == EN_CHANGE => changed(),
        _ if (ID_VIEW..ID_VIEW + 4).contains(&id) && code == CBN_SELCHANGE => changed(),
        _ if code == BN_CLICKED && id != ID_TAB && id >= ID_THEME => changed(),
        _ => {}
    }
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
                    with(|s| s.key = key);
                    set_text(hwnd, &key.label());
                    key_note(KEY_LISTENING, false);
                    changed();
                }
                Err(why) => {
                    let key = with(|s| s.key).unwrap_or_default();
                    set_text(hwnd, &key.label());
                    let mut why = why;
                    if let Some(first) = why.get(..1) {
                        why = first.to_uppercase() + &why[1..];
                    }
                    key_note(&format!("{why}. Pick another."), true);
                }
            }
            LRESULT(0)
        }
        WM_KEYUP | WM_SYSKEYUP => {
            // Modifiers let go without a key: show the chosen key again. Eating the Alt
            // release also keeps it from opening the window menu.
            let key = with(|s| s.key).unwrap_or_default();
            if is_mod {
                set_text(hwnd, &key.label());
            }
            LRESULT(0)
        }
        WM_CHAR | WM_SYSCHAR | WM_PASTE | WM_CUT | WM_CLEAR | WM_CONTEXTMENU => LRESULT(0),
        WM_SETFOCUS => {
            let r = pass();
            unsafe {
                let _ = HideCaret(hwnd);
            }
            key_note(KEY_LISTENING, false);
            r
        }
        WM_KILLFOCUS => {
            let key = with(|s| s.key).unwrap_or_default();
            set_text(hwnd, &key.label());
            key_note(KEY_HINT, false);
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
