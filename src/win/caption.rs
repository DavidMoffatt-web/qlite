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

use qlite::documents::caption_buttons::{Area, Buttons, Caption, CaptionButton, Event};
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
    /// What the mouse and Windows have done to minimize, maximize and close.
    static BUTTONS: Cell<Buttons> = const { Cell::new(Buttons { hot: None, pressed: None, active: false }) };
}

/// Mouse and activation messages for minimize, maximize and close: `Some` for one handled
/// here, which goes no further; `None` lets the window handle it as usual. What they do is
/// `qlite::documents::caption_buttons`; this turns messages into its events and carries out
/// what it answers.
pub unsafe fn input(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    let event = match msg {
        // Followed with Windows' title bar or none too: the window may get its own later.
        WM_NCACTIVATE => Event::Active(wparam.0 != 0),
        _ if !on() => return None,
        WM_NCMOUSEMOVE => Event::Over(button_of(wparam)),
        WM_NCMOUSELEAVE => Event::Left,
        WM_MOUSEMOVE => Event::Moved(held_at(hwnd, lparam)),
        WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK => Event::Down(button_of(wparam)),
        WM_NCLBUTTONUP => Event::UpOver(button_of(wparam)),
        WM_LBUTTONUP => Event::Up(held_at(hwnd, lparam)),
        WM_CAPTURECHANGED => Event::CaptureLost,
        _ => return None,
    };
    let before = BUTTONS.with(Cell::get);
    let mut now = before;
    let reaction = now.on(event);
    // Before anything below: letting the capture go sends WM_CAPTURECHANGED here at once.
    BUTTONS.with(|b| b.set(now));
    if reaction.track_leave {
        track_leave(hwnd);
    }
    match reaction.capture {
        Some(true) => {
            SetCapture(hwnd);
        }
        Some(false) => {
            let _ = ReleaseCapture();
        }
        None => {}
    }
    if let Some(b) = reaction.act {
        let _ = PostMessageW(hwnd, WM_SYSCOMMAND, WPARAM(command(b, maximized(hwnd)) as usize), LPARAM(0));
    }
    if now != before && on() {
        let _ = InvalidateRect(hwnd, None, false);
    }
    reaction.handled.then_some(LRESULT(0))
}

/// The caption button a hit-test code names, if any.
fn button_of(wparam: WPARAM) -> Option<CaptionButton> {
    CaptionButton::ALL.into_iter().find(|&b| hit_code(b) as usize == wparam.0)
}

/// The hit-test code for caption button `b`: what Windows keys its tooltips and snap layouts
/// off.
fn hit_code(b: CaptionButton) -> u32 {
    match b {
        CaptionButton::Minimize => HTMINBUTTON,
        CaptionButton::Maximize => HTMAXBUTTON,
        CaptionButton::Close => HTCLOSE,
    }
}

/// What caption button `b` does.
fn command(b: CaptionButton, maximized: bool) -> u32 {
    match b {
        CaptionButton::Minimize => SC_MINIMIZE,
        CaptionButton::Maximize if maximized => SC_RESTORE,
        CaptionButton::Maximize => SC_MAXIMIZE,
        CaptionButton::Close => SC_CLOSE,
    }
}

/// While a caption button is held, the one at client point `lparam` (a captured mouse message),
/// if any. Not looked for otherwise: the content's mouse moves come here too.
unsafe fn held_at(hwnd: HWND, lparam: LPARAM) -> Option<CaptionButton> {
    BUTTONS.with(Cell::get).pressed?;
    let (x, y) = point(lparam);
    metrics(hwnd).button_at(x, y, client_right(hwnd))
}

/// The two signed coordinates in a mouse message's `lparam`.
fn point(lparam: LPARAM) -> (i32, i32) {
    ((lparam.0 & 0xFFFF) as i16 as i32, ((lparam.0 >> 16) & 0xFFFF) as i16 as i32)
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
    BUTTONS.with(|b| b.set(Buttons { active: b.get().active, ..Buttons::default() }));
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
    let buttons = BUTTONS.with(Cell::get);
    Caption {
        height,
        reserve: Caption::reserve_at(dpi),
        hot: buttons.hot,
        pressed: buttons.pressed,
        maximized: maximized(hwnd),
        active: buttons.active,
        win11: win11(),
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
    let (x, y) = point(lparam);
    let mut pt = POINT { x, y };
    let _ = ScreenToClient(hwnd, &mut pt);
    let dpi = GetDpiForWindow(hwnd).max(96);
    let edge = (frame_y(dpi), GetSystemMetricsForDpi(SM_CXSIZEFRAME, dpi) * 4);
    let code = match metrics(hwnd).area(pt.x, pt.y, client_right(hwnd), edge, || on_button(pt.x, pt.y)) {
        // The content, or one of the Preview's own buttons.
        None | Some(Area::Own) => return Some(hit),
        Some(Area::TopLeft) => HTTOPLEFT,
        Some(Area::Top) => HTTOP,
        Some(Area::TopRight) => HTTOPRIGHT,
        Some(Area::Caption(b)) => hit_code(b),
        Some(Area::Drag) => HTCAPTION,
    };
    Some(LRESULT(code as isize))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_button_does_what_windows_does() {
        use CaptionButton::*;
        assert_eq!(command(Minimize, false), SC_MINIMIZE);
        assert_eq!(command(Maximize, false), SC_MAXIMIZE);
        assert_eq!(command(Maximize, true), SC_RESTORE);
        assert_eq!(command(Close, true), SC_CLOSE);
        assert_eq!(button_of(WPARAM(HTCAPTION as usize)), None);
        assert_eq!(button_of(WPARAM(HTCLOSE as usize)), Some(Close));
    }
}
