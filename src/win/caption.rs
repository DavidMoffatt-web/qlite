//! The Preview draws its own title bar, so its buttons can sit beside Windows' minimize,
//! maximize and close (see `qlite::documents::title_bar`).
//!
//! The window keeps Windows' frame: the side and bottom edges, the shadow, and the three
//! caption buttons, which the Desktop Window Manager still draws and handles (Windows 11's
//! snap layouts too). Only the title bar's space becomes client area (WM_NCCALCSIZE), the
//! frame is extended over it so the caption buttons stay (DwmExtendFrameIntoClientArea), and
//! WM_NCHITTEST says which of its points drag the window, resize it from the top, or press
//! one of the Preview's buttons. The approach of Microsoft's "Custom Window Frame Using DWM".
//!
//! Off when the Preview sits in another program's frame (hosted, no title bar at all) and when
//! desktop composition is off (then Windows draws a plain title bar and its buttons stay over
//! the content, as before).

use std::cell::Cell;

use qlite::documents::{title_bar::Caption, Color};
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::{
        Dwm::{DwmDefWindowProc, DwmSetWindowAttribute, DWMWINDOWATTRIBUTE, DwmExtendFrameIntoClientArea, DwmGetWindowAttribute, DwmIsCompositionEnabled, DWMWA_CAPTION_BUTTON_BOUNDS},
        Gdi::ScreenToClient,
    },
    UI::{
        Controls::MARGINS,
        Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT},
        HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi},
        WindowsAndMessaging::*,
    },
};

thread_local! {
    /// Whether this thread's Preview draws its own title bar.
    static ON: Cell<bool> = const { Cell::new(false) };
    /// The frame extension last asked for, so a resize that keeps it costs no DWM call.
    static EXTENDED: Cell<i32> = const { Cell::new(-1) };
    /// The caption colour last asked for and whether Windows took it.
    static TINT: Cell<Option<(u32, bool)>> = const { Cell::new(None) };
    /// Windows' button under the mouse that the window lights itself (see `hover`).
    static HOT: Cell<Option<u8>> = const { Cell::new(None) };
}

/// Follows the mouse over Windows' buttons where the DWM left them to the window (maximized):
/// it lights none then, so the window draws the lit one itself. Every message passes here;
/// none is consumed.
pub unsafe fn hover(hwnd: HWND, msg: u32, wparam: WPARAM) {
    if !on() {
        return;
    }
    let hot = match msg {
        WM_NCMOUSEMOVE => match wparam.0 as u32 {
            HTMINBUTTON => Some(0),
            HTMAXBUTTON => Some(1),
            HTCLOSE => Some(2),
            _ => None,
        },
        WM_NCMOUSELEAVE | WM_MOUSEMOVE | 0x02A3 /* WM_MOUSELEAVE */ => None,
        _ => return,
    };
    if hot.is_some() {
        // WM_NCMOUSELEAVE when the mouse leaves the button for anywhere.
        let mut t = TRACKMOUSEEVENT {
            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE | TME_NONCLIENT,
            hwndTrack: hwnd,
            dwHoverTime: 0,
        };
        let _ = TrackMouseEvent(&mut t);
    }
    if HOT.with(|h| h.replace(hot)) != hot {
        let _ = windows::Win32::Graphics::Gdi::InvalidateRect(hwnd, None, false);
    }
}

/// Asks Windows to paint its frame behind the caption buttons in `bar`, the bar's colour, so
/// the bar and the buttons read as one (DWMWA_CAPTION_COLOR, Windows 11). Where Windows can't
/// (Windows 10), returns the colour it paints there instead, for the bar to take.
pub unsafe fn tint(hwnd: HWND, bar: Color, dark: bool) -> Option<Color> {
    let colorref = u32::from(bar.r) | u32::from(bar.g) << 8 | u32::from(bar.b) << 16;
    let took = match TINT.with(Cell::get) {
        Some((c, took)) if c == colorref => took,
        _ => {
            let took = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(35), (&colorref as *const u32).cast(), 4).is_ok();
            TINT.with(|t| t.set(Some((colorref, took))));
            took
        }
    };
    // Windows 10's own title bar: white, or near-black in dark mode.
    (!took).then(|| if dark { Color::hex(0x202020) } else { Color::hex(0xFFFFFF) })
}

/// Whether a Preview can draw its own title bar here: desktop composition is on (always, from
/// Windows 8 on, Citrix and Remote Desktop sessions included).
pub fn possible() -> bool {
    unsafe { DwmIsCompositionEnabled().is_ok_and(|on| on.as_bool()) }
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
    EXTENDED.with(|e| e.set(-1));
    TINT.with(|t| t.set(None));
    HOT.with(|h| h.set(None));
    if !on {
        let _ = DwmExtendFrameIntoClientArea(hwnd, &MARGINS::default());
    }
    if recalc {
        let flags = SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
        let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0, flags);
    }
    extend(hwnd);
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

/// The strip's height and the room Windows' buttons take at its right end, in client pixels.
pub unsafe fn metrics(hwnd: HWND) -> Caption {
    let dpi = GetDpiForWindow(hwnd).max(96);
    let caption = GetSystemMetricsForDpi(SM_CYCAPTION, dpi);
    // Not maximized, the client area starts at the window's top edge, so the strip also takes
    // the resize border's place, as Windows' own title bar does. Maximized, that border is off
    // the screen and the client area starts below it.
    let height = if maximized(hwnd) { caption } else { caption + frame_y(dpi) };
    let mut client = RECT::default();
    let _ = GetClientRect(hwnd, &mut client);
    let mut bounds = RECT::default();
    let size = std::mem::size_of::<RECT>() as u32;
    let reserve = if DwmGetWindowAttribute(hwnd, DWMWA_CAPTION_BUTTON_BOUNDS, (&mut bounds as *mut RECT).cast(), size).is_ok() && bounds.right > bounds.left {
        // The bounds are in window coordinates: the client area starts at the side border.
        let mut window = RECT::default();
        let _ = GetWindowRect(hwnd, &mut window);
        let mut origin = POINT::default();
        let _ = windows::Win32::Graphics::Gdi::ClientToScreen(hwnd, &mut origin);
        let left_in_client = bounds.left - (origin.x - window.left);
        (client.right - left_in_client).max(0)
    } else {
        3 * GetSystemMetricsForDpi(SM_CXSIZE, dpi)
    };
    Caption { height, reserve, frame: None, hot: HOT.with(Cell::get), maximized: maximized(hwnd) }
}

/// Extends the frame over the strip, so Windows draws its caption buttons there. Called after
/// a size change: maximizing changes the strip's height.
pub unsafe fn extend(hwnd: HWND) {
    if !on() {
        return;
    }
    let h = metrics(hwnd).height;
    if EXTENDED.with(|e| e.replace(h)) != h {
        let m = MARGINS { cyTopHeight: h, ..Default::default() };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &m);
    }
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

/// Every message goes past the DWM first while the window draws its own title bar: it
/// answers for the caption buttons (hover, press, Windows 11's snap layouts).
pub unsafe fn dwm_first(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    if !on() {
        return None;
    }
    let mut r = LRESULT(0);
    DwmDefWindowProc(hwnd, msg, wparam, lparam, &mut r).as_bool().then_some(r)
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
    // Windows' own buttons. The DWM answers for them first (dwm_first), but not reliably
    // while the window is maximized, where its idea of their place is off by the frame that
    // hangs past the screen: the point would read as caption and the close button not work.
    if let Some(ht) = system_button(pt.x - (client_right(hwnd) - c.reserve), c.reserve) {
        return Some(LRESULT(ht as isize));
    }
    if on_button(pt.x, pt.y) {
        return Some(hit);
    }
    Some(LRESULT(HTCAPTION as isize))
}

/// Which of Windows' three buttons (minimize, maximize, close, left to right, sharing `reserve`
/// pixels) is `x` pixels into their run, if any.
fn system_button(x: i32, reserve: i32) -> Option<u32> {
    if reserve <= 0 || x < 0 || x >= reserve {
        return None;
    }
    Some([HTMINBUTTON, HTMAXBUTTON, HTCLOSE][(x * 3 / reserve).min(2) as usize])
}

/// The press and release on one of Windows' buttons that the DWM left to the window (see
/// `hit_test`): the press is kept from Windows' classic button drawing, the release does
/// what the button does. `None` for every other message.
pub unsafe fn system_button_click(hwnd: HWND, msg: u32, wparam: WPARAM) -> Option<LRESULT> {
    if !on() {
        return None;
    }
    let command = match wparam.0 as u32 {
        HTMINBUTTON => SC_MINIMIZE,
        HTMAXBUTTON if maximized(hwnd) => SC_RESTORE,
        HTMAXBUTTON => SC_MAXIMIZE,
        HTCLOSE => SC_CLOSE,
        _ => return None,
    };
    match msg {
        WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK => Some(LRESULT(0)),
        WM_NCLBUTTONUP => {
            let _ = PostMessageW(hwnd, WM_SYSCOMMAND, WPARAM(command as usize), LPARAM(0));
            Some(LRESULT(0))
        }
        _ => None,
    }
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
}
