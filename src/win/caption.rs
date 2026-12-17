//! The Preview draws its own title bar, so its buttons can sit beside minimize, maximize and
//! close (see `qlite::documents::title_bar`), which it draws and runs too.
//!
//! The window keeps Windows' frame on the sides and bottom (resizing, the shadow); only the
//! title bar's space becomes client area (WM_NCCALCSIZE). WM_NCHITTEST says which of its
//! points drag the window, resize it from the top, press one of the Preview's buttons, or are
//! minimize, maximize or close (HTMINBUTTON, HTMAXBUTTON, HTCLOSE). Those answers are what
//! Windows keys its own help off: the button's tooltip, and Windows 11's snap layouts over
//! maximize. Lighting the buttons under the mouse and pressing them is done here, the same
//! way whether the window is normal, maximized or snapped. Windows Terminal works this way.
//!
//! Off when the Preview sits in another program's frame (hosted, no title bar at all), when
//! desktop composition is off, and in high contrast (then Windows draws a plain title bar and
//! the Preview's buttons stay over the content, as before).

use std::cell::Cell;

use qlite::documents::title_bar::{Caption, SYS_BUTTON_W};
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::{
        Dwm::{DwmExtendFrameIntoClientArea, DwmIsCompositionEnabled},
        Gdi::{InvalidateRect, ScreenToClient},
    },
    UI::{
        Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW},
        Controls::MARGINS,
        Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT},
        HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi},
        WindowsAndMessaging::*,
    },
};

thread_local! {
    /// Whether this thread's Preview draws its own title bar.
    static ON: Cell<bool> = const { Cell::new(false) };
    /// The caption button under the mouse (0 minimize, 1 maximize, 2 close).
    static HOT: Cell<Option<u8>> = const { Cell::new(None) };
    /// The caption button held down (the window has the mouse captured meanwhile).
    static PRESSED: Cell<Option<u8>> = const { Cell::new(None) };
    /// Whether the window is the active one.
    static ACTIVE: Cell<bool> = const { Cell::new(true) };
}

/// Mouse and activation messages for minimize, maximize and close: `Some` for one handled
/// here, which goes no further; `None` lets the window handle it as usual.
///
/// A press on a button captures the mouse; the button acts on release, and only if the mouse
/// is still on it, as Windows' buttons do. Mouse moves over a button still reach
/// DefWindowProc, which shows the button's tooltip and, over maximize on Windows 11, the snap
/// layouts.
pub unsafe fn input(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    if !on() {
        return None;
    }
    let pressed = PRESSED.with(Cell::get);
    match msg {
        WM_NCMOUSEMOVE => {
            let b = button_of(wparam);
            if pressed.is_none() {
                set_hot(hwnd, b);
            }
            if b.is_some() {
                track_leave(hwnd);
            }
            None
        }
        WM_NCMOUSELEAVE if pressed.is_none() => {
            set_hot(hwnd, None);
            None
        }
        WM_MOUSEMOVE if pressed.is_some() => {
            set_hot(hwnd, button_at(hwnd, lparam));
            Some(LRESULT(0))
        }
        WM_MOUSEMOVE => {
            set_hot(hwnd, None);
            None
        }
        WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK => {
            let b = button_of(wparam)?;
            PRESSED.with(|p| p.set(Some(b)));
            HOT.with(|h| h.set(Some(b)));
            SetCapture(hwnd);
            let _ = InvalidateRect(hwnd, None, false);
            Some(LRESULT(0))
        }
        // A release on a button that wasn't pressed there: nothing, as on Windows' own.
        WM_NCLBUTTONUP => button_of(wparam).map(|_| LRESULT(0)),
        WM_LBUTTONUP if pressed.is_some() => {
            PRESSED.with(|p| p.set(None));
            let under = button_at(hwnd, lparam);
            let _ = ReleaseCapture();
            if let Some(b) = under.filter(|&b| Some(b) == pressed) {
                let _ = PostMessageW(hwnd, WM_SYSCOMMAND, WPARAM(command(b, maximized(hwnd)) as usize), LPARAM(0));
            }
            set_hot(hwnd, under);
            let _ = InvalidateRect(hwnd, None, false);
            Some(LRESULT(0))
        }
        WM_CAPTURECHANGED => {
            if PRESSED.with(|p| p.take()).is_some() {
                let _ = InvalidateRect(hwnd, None, false);
            }
            None
        }
        WM_NCACTIVATE => {
            let active = wparam.0 != 0;
            if ACTIVE.with(|a| a.replace(active)) != active {
                let _ = InvalidateRect(hwnd, None, false);
            }
            None
        }
        _ => None,
    }
}

/// The caption button a hit-test code names, if any.
fn button_of(wparam: WPARAM) -> Option<u8> {
    match wparam.0 as u32 {
        HTMINBUTTON => Some(0),
        HTMAXBUTTON => Some(1),
        HTCLOSE => Some(2),
        _ => None,
    }
}

/// What caption button `b` does.
fn command(b: u8, maximized: bool) -> u32 {
    match b {
        0 => SC_MINIMIZE,
        1 if maximized => SC_RESTORE,
        1 => SC_MAXIMIZE,
        _ => SC_CLOSE,
    }
}

/// The caption button at client point `lparam` (a captured mouse message), if any.
unsafe fn button_at(hwnd: HWND, lparam: LPARAM) -> Option<u8> {
    let (x, y) = ((lparam.0 & 0xFFFF) as i16 as i32, ((lparam.0 >> 16) & 0xFFFF) as i16 as i32);
    let c = metrics(hwnd);
    if y < 0 || y >= c.height {
        return None;
    }
    system_button(x - (client_right(hwnd) - c.reserve), c.reserve).and_then(button_of_ht)
}

fn button_of_ht(ht: u32) -> Option<u8> {
    button_of(WPARAM(ht as usize))
}

unsafe fn set_hot(hwnd: HWND, hot: Option<u8>) {
    if HOT.with(|h| h.replace(hot)) != hot {
        let _ = InvalidateRect(hwnd, None, false);
    }
}

/// WM_NCMOUSELEAVE once the mouse leaves the button, for anywhere.
unsafe fn track_leave(hwnd: HWND) {
    let mut t = TRACKMOUSEEVENT {
        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: TME_LEAVE | TME_NONCLIENT,
        hwndTrack: hwnd,
        dwHoverTime: 0,
    };
    let _ = TrackMouseEvent(&mut t);
}

/// Whether Windows 11 runs here (build 22000 on), for its look of the caption buttons.
fn win11() -> bool {
    thread_local! {
        static WIN11: bool = super::theme::build() >= 22000;
    }
    WIN11.with(|w| *w)
}

/// Whether a Preview can draw its own title bar here: desktop composition is on (always, from
/// Windows 8 on, Citrix and Remote Desktop sessions included) and high contrast is off (its
/// colours are the user's, for Windows' own title bar to show).
pub fn possible() -> bool {
    unsafe { DwmIsCompositionEnabled().is_ok_and(|on| on.as_bool()) && !high_contrast() }
}

unsafe fn high_contrast() -> bool {
    let mut hc = HIGHCONTRASTW { cbSize: std::mem::size_of::<HIGHCONTRASTW>() as u32, ..Default::default() };
    SystemParametersInfoW(SPI_GETHIGHCONTRAST, hc.cbSize, Some((&mut hc as *mut HIGHCONTRASTW).cast()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)).is_ok() && hc.dwFlags.contains(HCF_HIGHCONTRASTON)
}

pub fn on() -> bool {
    ON.with(Cell::get)
}

/// Before the window exists: it is created with its own title bar (or not).
pub fn start(on: bool) {
    ON.with(|o| o.set(on));
}

/// Turns the window's own title bar on or off (hosting, leaving the host). The frame is
/// recalculated: the caller's SetWindowPos with SWP_FRAMECHANGED does it, or this does.
pub unsafe fn set(hwnd: HWND, on: bool, recalc: bool) {
    ON.with(|o| o.set(on));
    HOT.with(|h| h.set(None));
    PRESSED.with(|p| p.set(None));
    // Nothing of Windows' frame is drawn over the client area: the bar is all the window's.
    let _ = DwmExtendFrameIntoClientArea(hwnd, &MARGINS::default());
    if recalc {
        let flags = SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
        let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0, flags);
    }
}

/// The frame's thickness above the client area that Windows would give a sizable window
/// (resize border plus padding), at the window's DPI.
unsafe fn frame_y(dpi: u32) -> i32 {
    GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi)
}

fn client_right(hwnd: HWND) -> i32 {
    let mut client = RECT::default();
    let _ = unsafe { GetClientRect(hwnd, &mut client) };
    client.right
}

fn maximized(hwnd: HWND) -> bool {
    unsafe { IsZoomed(hwnd).as_bool() }
}

/// The strip's height, the room minimize, maximize and close take at its right end, in client
/// pixels, and their state.
pub unsafe fn metrics(hwnd: HWND) -> Caption {
    let dpi = GetDpiForWindow(hwnd).max(96);
    let caption = GetSystemMetricsForDpi(SM_CYCAPTION, dpi);
    // Not maximized, the client area starts at the window's top edge, so the strip also takes
    // the resize border's place, as Windows' own title bar does. Maximized, that border is off
    // the screen and the client area starts below it.
    let height = if maximized(hwnd) { caption } else { caption + frame_y(dpi) };
    Caption {
        height,
        reserve: 3 * reserve_one(dpi),
        hot: HOT.with(Cell::get),
        pressed: PRESSED.with(Cell::get),
        maximized: maximized(hwnd),
        active: ACTIVE.with(Cell::get),
        win11: win11(),
    }
}

/// One caption button's width at `dpi`.
fn reserve_one(dpi: u32) -> i32 {
    (SYS_BUTTON_W * dpi as i32 + 48) / 96
}

/// WM_NCCALCSIZE: the client area takes the title bar's place too. `None` when the window
/// keeps Windows' title bar.
pub unsafe fn calc_size(hwnd: HWND, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    if !on() {
        return None;
    }
    // With wparam TRUE (a frame change, a move or a resize) lparam points at
    // NCCALCSIZE_PARAMS, whose first rectangle becomes the client area. With FALSE (while the
    // window is being created) it points at that one rectangle alone.
    let rect: &mut RECT = if wparam.0 != 0 {
        // SAFETY: as Windows documents WM_NCCALCSIZE with wparam TRUE.
        &mut (*(lparam.0 as *mut NCCALCSIZE_PARAMS)).rgrc[0]
    } else {
        // SAFETY: as Windows documents WM_NCCALCSIZE with wparam FALSE.
        &mut *(lparam.0 as *mut RECT)
    };
    let top = rect.top;
    // Windows' own sides and bottom.
    let r = DefWindowProcW(hwnd, WM_NCCALCSIZE, wparam, lparam);
    rect.top = top;
    if maximized(hwnd) {
        // The window hangs past the screen by its frame: keep the strip on screen.
        rect.top += frame_y(GetDpiForWindow(hwnd).max(96));
    }
    Some(r)
}

/// WM_NCHITTEST: what the point at screen `lparam` is. `on_button(x, y)` says if a client
/// point is on one of the Preview's own buttons. `None` lets the window's usual answer stand.
pub unsafe fn hit_test(hwnd: HWND, lparam: LPARAM, on_button: impl Fn(i32, i32) -> bool) -> Option<LRESULT> {
    if !on() {
        return None;
    }
    // Windows' sides, bottom and corners.
    let hit = DefWindowProcW(hwnd, WM_NCHITTEST, WPARAM(0), lparam);
    if hit.0 as u32 != HTCLIENT {
        return Some(hit);
    }
    let mut pt = POINT { x: (lparam.0 & 0xFFFF) as i16 as i32, y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32 };
    let _ = ScreenToClient(hwnd, &mut pt);
    let c = metrics(hwnd);
    if pt.y >= c.height {
        return Some(hit);
    }
    let dpi = GetDpiForWindow(hwnd).max(96);
    if !maximized(hwnd) && pt.y < frame_y(dpi) {
        // The top edge resizes, as on a window with Windows' title bar.
        let mut client = RECT::default();
        let _ = GetClientRect(hwnd, &mut client);
        let corner = GetSystemMetricsForDpi(SM_CXSIZEFRAME, dpi) * 4;
        let ht = if pt.x < corner {
            HTTOPLEFT
        } else if pt.x >= client.right - corner {
            HTTOPRIGHT
        } else {
            HTTOP
        };
        return Some(LRESULT(ht as isize));
    }
    // Minimize, maximize and close.
    if let Some(ht) = system_button(pt.x - (client_right(hwnd) - c.reserve), c.reserve) {
        return Some(LRESULT(ht as isize));
    }
    if on_button(pt.x, pt.y) {
        return Some(hit);
    }
    Some(LRESULT(HTCAPTION as isize))
}

/// Which of the three caption buttons (minimize, maximize, close, left to right, sharing
/// `reserve` pixels) is `x` pixels into their run, if any.
fn system_button(x: i32, reserve: i32) -> Option<u32> {
    if reserve <= 0 || x < 0 || x >= reserve {
        return None;
    }
    Some([HTMINBUTTON, HTMAXBUTTON, HTCLOSE][(x * 3 / reserve).min(2) as usize])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_buttons_share_the_reserve() {
        assert_eq!(system_button(-1, 138), None);
        assert_eq!(system_button(0, 138), Some(HTMINBUTTON));
        assert_eq!(system_button(50, 138), Some(HTMAXBUTTON));
        assert_eq!(system_button(137, 138), Some(HTCLOSE));
        assert_eq!(system_button(138, 138), None);
        assert_eq!(system_button(5, 0), None);
    }

    #[test]
    fn buttons_are_windows_width_at_each_scale() {
        assert_eq!(reserve_one(96), 46);
        assert_eq!(reserve_one(144), 69);
        assert_eq!(reserve_one(192), 92);
        assert_eq!(reserve_one(120), 58);
    }

    #[test]
    fn each_button_does_what_windows_does() {
        assert_eq!(command(0, false), SC_MINIMIZE);
        assert_eq!(command(1, false), SC_MAXIMIZE);
        assert_eq!(command(1, true), SC_RESTORE);
        assert_eq!(command(2, true), SC_CLOSE);
        assert_eq!(button_of(WPARAM(HTCAPTION as usize)), None);
        assert_eq!(button_of(WPARAM(HTCLOSE as usize)), Some(2));
    }
}
