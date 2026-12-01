//! Win32 side of the Preview's placement: gathers the facts for `qlite::placement::place`
//! (Explorer's window, the monitors and their DPI), saves where the Preview was left, and
//! follows DPI changes. Every decision is in `qlite::placement`.

use qlite::{
    placement::{cascade, place, Monitor, CASCADE_STEP},
    settings::{self, WindowRect},
};
use windows::Win32::{
    Foundation::{BOOL, HWND, LPARAM, RECT, TRUE},
    Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO},
    UI::{
        HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI},
        WindowsAndMessaging::*,
    },
};

/// Windows a Preview opens beside: Explorer, and the Open/Save dialog (`#32770`) when Space
/// was pressed in one. The desktop is not one: it has no window to sit beside.
const EXPLORER_CLASSES: &[&str] = &["CabinetWClass", "ExploreWClass", "#32770"];

fn rect_of(r: RECT) -> WindowRect {
    WindowRect { x: r.left, y: r.top, width: r.right - r.left, height: r.bottom - r.top }
}

/// `at`, stepped down and right off any of these pinned windows sitting on the same spot.
pub fn off_pinned(at: WindowRect, pinned: &[HWND]) -> WindowRect {
    if pinned.is_empty() {
        return at;
    }
    let rects: Vec<WindowRect> = pinned
        .iter()
        .filter_map(|&h| {
            let mut r = RECT::default();
            unsafe { GetWindowRect(h, &mut r) }.ok().map(|_| rect_of(r))
        })
        .collect();
    let scale = unsafe { monitors() }
        .into_iter()
        .find(|m| at.x >= m.area.x && at.x < m.area.x + m.area.width && at.y >= m.area.y && at.y < m.area.y + m.area.height)
        .map_or(1.0, |m| m.scale);
    cascade(at, &rects, (CASCADE_STEP as f32 * scale).round() as i32)
}

/// Where a new Preview window goes, from its saved placement and the screen as it is now.
pub fn initial_rect(saved: Option<WindowRect>) -> WindowRect {
    unsafe { place(saved, explorer_rect(), &monitors()) }
}

/// The Explorer window the user pressed Space in: the foreground window when the Viewer
/// starts (the Preview never takes the focus from it).
unsafe fn explorer_rect() -> Option<WindowRect> {
    let fg = GetForegroundWindow();
    if fg.0.is_null() || IsIconic(fg).as_bool() {
        return None;
    }
    let mut buf = [0u16; 64];
    let n = GetClassNameW(fg, &mut buf) as usize;
    let class = String::from_utf16_lossy(&buf[..n]);
    if !EXPLORER_CLASSES.contains(&class.as_str()) {
        return None;
    }
    let mut r = RECT::default();
    GetWindowRect(fg, &mut r).ok()?;
    Some(rect_of(r))
}

/// Every monitor, the primary first.
unsafe fn monitors() -> Vec<Monitor> {
    unsafe extern "system" fn each(m: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        let out = &mut *(data.0 as *mut Vec<(bool, Monitor)>);
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(m, &mut info).as_bool() {
            let (mut dx, mut dy) = (96u32, 96u32);
            let _ = GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
            let primary = info.dwFlags & MONITORINFOF_PRIMARY != 0;
            out.push((
                primary,
                Monitor { area: rect_of(info.rcMonitor), work: rect_of(info.rcWork), scale: dx as f32 / 96.0 },
            ));
        }
        TRUE
    }
    let mut found: Vec<(bool, Monitor)> = Vec::new();
    let _ = EnumDisplayMonitors(HDC::default(), None, Some(each), LPARAM(&mut found as *mut _ as isize));
    found.sort_by_key(|(primary, _)| !primary);
    found.into_iter().map(|(_, m)| m).collect()
}

/// Monitor DPI / 96 for the window's current monitor.
pub fn scale_of(hwnd: HWND) -> f32 {
    match unsafe { GetDpiForWindow(hwnd) } {
        0 => 1.0,
        dpi => dpi as f32 / 96.0,
    }
}

/// WM_DPICHANGED: take the size Windows suggests for the new monitor; returns the new scale.
pub fn dpi_changed(hwnd: HWND, wparam: usize, lparam: LPARAM) -> f32 {
    unsafe {
        let r = &*(lparam.0 as *const RECT);
        let _ = SetWindowPos(
            hwnd,
            None,
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
    (wparam & 0xffff) as f32 / 96.0
}

/// Records where the Preview is now, so the next one reopens there. A minimised or
/// maximised Preview saves its normal (restored) rectangle.
pub fn save(hwnd: HWND) {
    let Some(path) = settings::default_path() else { return };
    unsafe {
        let mut r = RECT::default();
        if IsIconic(hwnd).as_bool() || IsZoomed(hwnd).as_bool() {
            let mut wp = WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
            if GetWindowPlacement(hwnd, &mut wp).is_err() {
                return;
            }
            // Workspace coordinates; equal to screen coordinates unless the taskbar is on the
            // top or left of the primary monitor, which is close enough to reopen nearby.
            r = wp.rcNormalPosition;
        } else if GetWindowRect(hwnd, &mut r).is_err() {
            return;
        }
        if super::sandbox::active() {
            // A sandboxed Viewer can't write the settings file: the Helper does it.
            super::instance::ask_helper_to_save(qlite::handover::SAVE_WINDOW, &qlite::handover::window_message(rect_of(r)));
        } else {
            let _ = settings::save_window(&path, rect_of(r));
        }
    }
}
