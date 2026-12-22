//! Minimize, maximize and close, which qlite draws and runs itself on the Preview's own title
//! bar: where they are, how they look, and what the mouse does to them. Platform-free: the
//! window (`win/caption.rs`) turns its messages into an [`Event`], carries out the
//! [`Reaction`], and answers Windows' hit tests from [`Caption::area`].

use super::{theme, Align, Color, Family, Frame, Rect, TextStyle, Viewport};
use CaptionButton::{Close, Maximize, Minimize};

// Segoe MDL2 Assets / Segoe Fluent Icons code points.
const MIN: &str = "\u{E921}";
const MAX: &str = "\u{E922}";
const RESTORE: &str = "\u{E923}";
const CLOSE: &str = "\u{E8BB}";
/// Windows' caption glyphs are 10 px at 100%.
const GLYPH: i32 = 10;
/// Windows' caption buttons are 46 px wide at 100%, on Windows 10 and 11.
const BUTTON_W: i32 = 46;

/// One of the three, left to right.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptionButton {
    Minimize,
    /// Restores a maximized window.
    Maximize,
    Close,
}

impl CaptionButton {
    pub const ALL: [CaptionButton; 3] = [Minimize, Maximize, Close];
}

/// The strip's size and the state of minimize, maximize and close, from the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Caption {
    pub height: i32,
    /// The width of minimize, maximize and close together, at the strip's right end.
    pub reserve: i32,
    /// The caption button under the mouse.
    pub hot: Option<CaptionButton>,
    /// The caption button held down; lit as pressed while the mouse is on it (`hot`).
    pub pressed: Option<CaptionButton>,
    /// Whether the window is maximized (the middle button restores).
    pub maximized: bool,
    /// Whether the window is the active one: inactive, the glyphs are grey.
    pub active: bool,
    /// Windows 11's look for the caption buttons, else Windows 10's.
    pub win11: bool,
}

impl Default for Caption {
    fn default() -> Self {
        Caption { height: 0, reserve: 0, hot: None, pressed: None, maximized: false, active: true, win11: true }
    }
}

/// What a point on the strip is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Area {
    /// The window's top edge and its corners, which resize it.
    TopLeft,
    Top,
    TopRight,
    Caption(CaptionButton),
    /// One of the Preview's own buttons.
    Own,
    /// Anywhere else: drags the window.
    Drag,
}

impl Caption {
    /// The room the three take at `dpi`.
    pub fn reserve_at(dpi: u32) -> i32 {
        3 * ((BUTTON_W * dpi as i32 + 48) / 96)
    }

    /// Where button `b` lies in a bar `width` wide: its left edge and width.
    fn span(&self, b: CaptionButton, width: i32) -> (i32, i32) {
        let edge = |i: i32| width - self.reserve + self.reserve * i / 3;
        let i = b as i32;
        (edge(i), edge(i + 1) - edge(i))
    }

    /// The button at (`x`, `y`) from the window's top left corner, in a bar `width` wide.
    pub fn button_at(&self, x: i32, y: i32, width: i32) -> Option<CaptionButton> {
        if y < 0 || y >= self.height {
            return None;
        }
        CaptionButton::ALL.into_iter().find(|&b| {
            let (left, w) = self.span(b, width);
            x >= left && x < left + w
        })
    }

    /// What the point (`x`, `y`) is, or `None` below the strip. `edge`: how far down the top
    /// edge resizes, and how wide its corners are (it doesn't, maximized). `own` says whether a
    /// point is on one of the Preview's own buttons.
    pub fn area(&self, x: i32, y: i32, width: i32, edge: (i32, i32), own: impl FnOnce() -> bool) -> Option<Area> {
        let (depth, corner) = edge;
        if y >= self.height {
            return None;
        }
        Some(if !self.maximized && y < depth {
            match x {
                x if x < corner => Area::TopLeft,
                x if x >= width - corner => Area::TopRight,
                _ => Area::Top,
            }
        } else if let Some(b) = self.button_at(x, y, width) {
            Area::Caption(b)
        } else if own() {
            Area::Own
        } else {
            Area::Drag
        })
    }

    /// Draws the three at the right end of a bar `width` wide.
    pub fn draw(&self, f: &mut Frame, ui: &Viewport, width: i32) {
        for b in CaptionButton::ALL {
            draw_button(f, ui, b, *self, width);
        }
    }
}

/// What the mouse and Windows have done to the three.
///
/// A window starts inactive: a Preview is shown without taking the focus, and Windows only
/// says so when that changes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Buttons {
    /// The one under the mouse.
    pub hot: Option<CaptionButton>,
    /// The one held down (the window has the mouse captured meanwhile).
    pub pressed: Option<CaptionButton>,
    /// Whether the window is the active one.
    pub active: bool,
}

/// Something that happened, with the button it happened on, if any.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// The mouse moved over the title bar.
    Over(Option<CaptionButton>),
    /// It left the title bar.
    Left,
    /// It moved over the content, or anywhere while captured.
    Moved(Option<CaptionButton>),
    /// The left button went down (a double-click's second press too) on the title bar.
    Down(Option<CaptionButton>),
    /// It came up on the title bar, with nothing held.
    UpOver(Option<CaptionButton>),
    /// It came up over the content, or anywhere while captured.
    Up(Option<CaptionButton>),
    /// The mouse capture was lost.
    CaptureLost,
    /// The window became the active one, or stopped being it.
    Active(bool),
}

/// What the window does about an [`Event`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reaction {
    /// It goes no further; else the window handles it as usual too (Windows' tooltips and
    /// snap layouts hang off the moves).
    pub handled: bool,
    /// Ask to be told when the mouse leaves the title bar.
    pub track_leave: bool,
    /// Capture the mouse (`true`) or let it go.
    pub capture: Option<bool>,
    /// The button that was pressed and let go: do what it does.
    pub act: Option<CaptionButton>,
}

impl Buttons {
    /// A press captures the mouse; the button acts on release, and only if the mouse is still
    /// on it, as Windows' own do.
    pub fn on(&mut self, event: Event) -> Reaction {
        let mut r = Reaction::default();
        match event {
            Event::Over(b) => {
                if self.pressed.is_none() {
                    self.hot = b;
                }
                r.track_leave = b.is_some();
            }
            Event::Left if self.pressed.is_none() => self.hot = None,
            Event::Left => {}
            Event::Moved(b) if self.pressed.is_some() => {
                self.hot = b;
                r.handled = true;
            }
            Event::Moved(_) => self.hot = None,
            Event::Down(Some(b)) => {
                self.pressed = Some(b);
                self.hot = Some(b);
                r = Reaction { handled: true, capture: Some(true), ..r };
            }
            Event::Down(None) => {}
            // It wasn't pressed there: nothing, as on Windows' own.
            Event::UpOver(b) => r.handled = b.is_some(),
            Event::Up(b) => {
                if let Some(held) = self.pressed.take() {
                    self.hot = b;
                    r = Reaction { handled: true, capture: Some(false), act: b.filter(|&b| b == held), ..r };
                }
            }
            Event::CaptureLost => self.pressed = None,
            Event::Active(active) => self.active = active,
        }
        r
    }
}

/// Caption button `b`, as the running Windows draws it:
/// lit grey (close red) under the mouse, another shade while held, its glyph grey while the
/// window is inactive.
fn draw_button(f: &mut Frame, ui: &Viewport, b: CaptionButton, caption: Caption, width: i32) {
    let (x, w) = caption.span(b, width);
    let r = Rect::new(x, -caption.height, w, caption.height);
    let (bg, ink) = colors(b, caption, theme::surround().bg, theme::is_dark());
    if let Some(bg) = bg {
        f.fill(r, bg);
    }
    let glyph = match b {
        Minimize => MIN,
        Maximize if caption.maximized => RESTORE,
        Maximize => MAX,
        Close => CLOSE,
    };
    let size = ui.px(GLYPH);
    let family = if caption.win11 { Family::FluentIcons } else { Family::Icons };
    let style = TextStyle { family, align: Align::Center, ..TextStyle::sized(size) }.colored(ink);
    f.text(Rect::new(r.x, r.y + (r.h - size) / 2, r.w, size + ui.px(2)), glyph, style);
}

/// `ink` laid over `bg` at `alpha` (0 to 255), as Windows lays its translucent fills.
fn over(bg: Color, ink: Color, alpha: u32) -> Color {
    let mix = |b: u8, i: u8| ((u32::from(b) * (255 - alpha) + u32::from(i) * alpha + 127) / 255) as u8;
    Color { r: mix(bg.r, ink.r), g: mix(bg.g, ink.g), b: mix(bg.b, ink.b) }
}

/// Caption button `b`'s fill (none at rest) and glyph colour on a bar of colour `bar`. The
/// values are Windows' own: Windows 11 lays a faint grey over the bar and uses red #C42B1C for
/// close; Windows 10 a stronger grey and red #E81123.
fn colors(b: CaptionButton, c: Caption, bar: Color, dark: bool) -> (Option<Color>, Color) {
    let hot = c.hot == Some(b) && c.pressed.is_none_or(|p| p == b);
    let pressed = hot && c.pressed == Some(b);
    let text = if dark { Color::WHITE } else { Color::BLACK };
    let ink = if c.active { over(bar, text, if c.win11 { 228 } else { 255 }) } else { over(bar, text, if c.win11 { 92 } else { 102 }) };
    if !hot {
        return (None, ink);
    }
    if b == Close {
        return if c.win11 {
            let red = Color::hex(0xC42B1C);
            (Some(if pressed { over(bar, red, 230) } else { red }), Color::WHITE)
        } else if pressed {
            (Some(Color::hex(0xF1707A)), Color::WHITE)
        } else {
            (Some(Color::hex(0xE81123)), Color::WHITE)
        };
    }
    let alpha = match (c.win11, pressed) {
        (true, false) => 23,
        (true, true) => 15,
        (false, false) => 26,
        (false, true) => 51,
    };
    (Some(over(bar, text, alpha)), over(bar, text, if c.win11 { 228 } else { 255 }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::documents::{Size, Steps};

    const W: i32 = 1000;

    fn caption(win11: bool) -> Caption {
        Caption { height: 32, reserve: 138, win11, ..Default::default() }
    }

    #[test]
    fn caption_buttons_light_as_windows_does() {
        let white = Color::WHITE;
        let c = Caption { hot: Some(Close), ..caption(true) };
        assert_eq!(colors(Close, c, white, false), (Some(Color::hex(0xC42B1C)), Color::WHITE), "Windows 11 close");
        let c = Caption { hot: Some(Close), ..caption(false) };
        assert_eq!(colors(Close, c, white, false), (Some(Color::hex(0xE81123)), Color::WHITE), "Windows 10 close");
        let c = Caption { hot: Some(Minimize), ..caption(false) };
        assert_eq!(colors(Minimize, c, white, false).0, Some(Color::hex(0xE5E5E5)), "Windows 10 grey");
        assert_eq!(colors(Maximize, c, white, false).0, None, "only the hot one lights");
        let pressed = Caption { pressed: Some(Minimize), ..c };
        assert_eq!(colors(Minimize, pressed, white, false).0, Some(Color::hex(0xCCCCCC)), "held darker");
        let off = Caption { hot: Some(Maximize), pressed: Some(Minimize), ..c };
        assert_eq!(colors(Maximize, off, white, false).0, None, "dragged off a held button: nothing lights");
        assert_eq!(colors(Minimize, off, white, false).0, None);
    }

    #[test]
    fn caption_glyphs_grey_when_inactive() {
        let active = colors(Minimize, caption(false), Color::WHITE, false).1;
        let inactive = colors(Minimize, Caption { active: false, ..caption(false) }, Color::WHITE, false).1;
        assert_eq!(active, Color::BLACK);
        assert_eq!(inactive, Color::hex(0x999999));
        let dark = colors(Minimize, Caption { active: false, ..caption(false) }, Color::hex(0x202020), true).1;
        assert!(dark.r > 0x20 && dark.r < 0xC0, "dark inactive is a mid grey");
    }

    #[test]
    fn all_three_are_drawn() {
        let vp = Viewport::new(800, 600);
        let mut f = Frame::new(Color::BLACK, Size::default(), Steps::for_viewport(&vp));
        Caption { maximized: true, ..caption(true) }.draw(&mut f, &vp, 800);
        for g in [MIN, RESTORE, CLOSE] {
            assert!(f.texts().iter().any(|t| *t == g), "glyph {g:?}");
        }
    }

    #[test]
    fn they_are_windows_width_at_each_scale() {
        assert_eq!([96, 120, 144, 192].map(Caption::reserve_at), [3 * 46, 3 * 58, 3 * 69, 3 * 92]);
    }

    #[test]
    fn each_is_hit_where_it_is_drawn() {
        let c = caption(true);
        assert_eq!(CaptionButton::ALL.map(|b| c.span(b, W)), [(862, 46), (908, 46), (954, 46)]);
        let at = |x| c.button_at(x, 10, W);
        assert_eq!([861, 862, 907, 908, 954, 999, 1000].map(at), [None, Some(Minimize), Some(Minimize), Some(Maximize), Some(Close), Some(Close), None]);
        assert_eq!((c.button_at(999, -1, W), c.button_at(999, 32, W)), (None, None), "above and below the strip");
        assert_eq!(Caption { reserve: 0, ..c }.button_at(999, 10, W), None);
    }

    #[test]
    fn the_top_edge_resizes_unless_maximized() {
        let area = |c: Caption, x, y| c.area(x, y, W, (8, 16), || x == 700);
        let c = caption(true);
        assert_eq!([0, 500, 700, 990].map(|x| area(c, x, 7)), [Area::TopLeft, Area::Top, Area::Top, Area::TopRight].map(Some));
        assert_eq!([0, 700, 990].map(|x| area(c, x, 8)), [Area::Drag, Area::Own, Area::Caption(Close)].map(Some));
        assert_eq!(area(c, 990, 32), None, "the content");
        let max = Caption { maximized: true, ..c };
        assert_eq!(area(max, 999, 0), Some(Area::Caption(Close)), "a throw into the corner closes");
    }

    #[test]
    fn a_click_acts_on_release() {
        let mut b = Buttons::default();
        assert!(b.on(Event::Over(Some(Close))).track_leave);
        assert_eq!(b.hot, Some(Close));
        assert_eq!(b.on(Event::Down(Some(Close))), Reaction { handled: true, capture: Some(true), ..Default::default() });
        assert_eq!(b.on(Event::Up(Some(Close))), Reaction { handled: true, capture: Some(false), act: Some(Close), ..Default::default() });
        assert_eq!((b.hot, b.pressed), (Some(Close), None));
    }

    #[test]
    fn letting_go_off_the_button_does_nothing() {
        for off in [None, Some(Maximize)] {
            let mut b = Buttons::default();
            b.on(Event::Down(Some(Close)));
            assert!(b.on(Event::Moved(off)).handled);
            assert_eq!((b.hot, b.pressed), (off, Some(Close)));
            assert_eq!(b.on(Event::Up(off)).act, None);
        }
        let mut b = Buttons::default();
        b.on(Event::Down(Some(Close)));
        b.on(Event::Moved(None));
        b.on(Event::Moved(Some(Close)));
        assert_eq!(b.on(Event::Up(Some(Close))).act, Some(Close), "dragged off and back");
    }

    #[test]
    fn losing_the_capture_drops_the_press() {
        let mut b = Buttons::default();
        b.on(Event::Down(Some(Close)));
        b.on(Event::CaptureLost);
        assert_eq!(b.pressed, None);
        assert_eq!(b.on(Event::Up(Some(Close))), Reaction::default(), "the release is the content's");
    }

    #[test]
    fn the_light_goes_out_when_the_mouse_leaves() {
        for leave in [Event::Left, Event::Moved(None), Event::Over(None)] {
            let mut b = Buttons::default();
            b.on(Event::Over(Some(Minimize)));
            assert!(!b.on(leave).handled);
            assert_eq!(b.hot, None);
        }
    }

    #[test]
    fn a_window_is_inactive_until_windows_says_otherwise() {
        let mut b = Buttons::default();
        assert!(!b.active, "a Preview opens without the focus");
        assert!(!b.on(Event::Active(true)).handled);
        assert!(b.active);
        b.on(Event::Active(false));
        assert!(!b.active);
    }
}
