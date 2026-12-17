//! The Preview's own title bar: the strip at the top of the window where Windows' title bar
//! would be, drawn by qlite so its buttons can sit beside minimize, maximize and close. Left to
//! right: the page counter and the file's name, then the shield, Open, Fill / Fit and Pin, then
//! minimize, maximize and close, drawn here too, as the running Windows draws its own.
//!
//! Platform-free. The strip lies just above the content, at window rows `-height..0` in the
//! content's coordinates, so the Preview hit-tests and draws it with the content's points and
//! the window moves the whole frame down by `height` before painting it.
//!
//! Buttons are glyphs from Segoe MDL2 Assets ([`Family::Icons`]), the icon font Windows has
//! had since Windows 10 and draws its own title bar buttons with. Nothing to load.

use super::shield::{cross_points, shield_rows, wrap, Protection};
use super::{theme, Align, Color, Family, Frame, Measure, Rect, TextStyle, ViewMode, Viewport};

// Metrics at 96 dpi (the strip does not zoom with the content).
const BUTTON_W: i32 = 40;
/// Glyph size: as Windows draws its caption buttons' glyphs, a little larger.
const GLYPH: i32 = 14;
const FONT: i32 = 12;
const TITLE_PAD: i32 = 12;
/// Between the page counter and the name.
const COUNTER_GAP: i32 = 10;
const SHIELD_W: i32 = 12;
const SHIELD_H: i32 = 14;
const HINT_PAD: i32 = 6;
const HINT_W: i32 = 340;
/// The least room the name keeps before buttons are dropped, so the strip stays draggable.
const MIN_DRAG: i32 = 48;

// Segoe MDL2 Assets code points.
const PIN: &str = "\u{E718}";
const SYS_MIN: &str = "\u{E921}";
const SYS_MAX: &str = "\u{E922}";
const SYS_RESTORE: &str = "\u{E923}";
const SYS_CLOSE: &str = "\u{E8BB}";
/// Windows' caption glyphs are 10 px at 100%.
const SYS_GLYPH: i32 = 10;
/// Windows' caption buttons are 46 px wide at 100%, on Windows 10 and 11.
pub const SYS_BUTTON_W: i32 = 46;
const PINNED: &str = "\u{E840}";
const OPEN: &str = "\u{E8A7}";
const FIT_PAGE: &str = "\u{E9A6}";
const FILL_WIDTH: &str = "\u{E740}";

const SAFE: Color = Color::hex(0x3FA45B);
const UNSAFE: Color = Color::hex(0x8A8A8A);
const CROSS: Color = Color::hex(0xE5484D);
const HINT: [Color; 3] = [Color::hex(0x6A6A6A), Color::hex(0x202020), Color::hex(0xE8E8E8)];

pub const OPEN_HINT: &str = "Open in its default app";
pub const PIN_HINT: &str = "Keep this preview open (P)";
pub const UNPIN_HINT: &str = "Unpin (P)";
pub const FILL_HINT: &str = "Fill: as wide as the window. Click for Fit (F)";
pub const FIT_HINT: &str = "Fit: the whole page in view. Click for Fill (F)";

/// The strip's size and the state of minimize, maximize and close, from the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Caption {
    pub height: i32,
    /// The width of minimize, maximize and close together, at the strip's right end.
    pub reserve: i32,
    /// The caption button under the mouse (0 minimize, 1 maximize, 2 close).
    pub hot: Option<u8>,
    /// The caption button held down; lit as pressed while the mouse is on it (`hot`).
    pub pressed: Option<u8>,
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

/// Where caption button `i` (0 minimize, 1 maximize, 2 close) lies in the `reserve` pixels at
/// the right of a bar `width` wide: its left edge and width.
pub fn system_button_span(i: u8, width: i32, reserve: i32) -> (i32, i32) {
    let start = width - reserve;
    let a = start + reserve * i32::from(i) / 3;
    let b = start + reserve * (i32::from(i) + 1) / 3;
    (a, b - a)
}

/// One of the strip's buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Shield,
    Open,
    View,
    Pin,
}

/// What the strip shows this time.
pub struct Content<'a> {
    pub title: &'a str,
    /// (page at the top, pages) for a stack of pages.
    pub page: Option<(usize, usize)>,
    /// How the document is sized, for one with Fill / Fit.
    pub view: Option<ViewMode>,
    /// Whether the window is pinned, or `None` for no Pin button.
    pub pinned: Option<bool>,
    pub protection: Option<&'a Protection>,
    pub open: bool,
    pub hover: Option<Button>,
}

/// Where the strip and its buttons were drawn, in content coordinates, for hit-testing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TitleBar {
    height: i32,
    buttons: Vec<(Button, Rect)>,
}

impl TitleBar {
    /// Lays the strip out across the window, from content column `left` (0, or less with page
    /// thumbnails left of the content) to the content's right edge, and draws it at the end
    /// of `f`.
    pub fn draw(f: &mut Frame, vp: &Viewport, left: i32, caption: Caption, c: &Content, measure: &dyn Measure) -> TitleBar {
        let ui = vp.zoomed(1.0);
        let h = caption.height;
        if h <= 0 {
            return TitleBar::default();
        }
        let s = theme::surround();
        f.fill(Rect::new(left, -h, vp.width - left, h), s.bg);
        // Buttons from the right, as many as fit.
        let wanted = [
            (Button::Pin, c.pinned.is_some()),
            (Button::View, c.view.is_some()),
            (Button::Open, c.open),
            (Button::Shield, c.protection.is_some()),
        ];
        let bw = ui.px(BUTTON_W);
        let mut right = vp.width - caption.reserve;
        let mut buttons = Vec::new();
        for (b, on) in wanted {
            if on && right - bw >= left + ui.px(MIN_DRAG) {
                right -= bw;
                buttons.push((b, Rect::new(right, -h, bw, h)));
            }
        }
        // The title, clipped where the buttons start.
        let style = TextStyle::sized(ui.px(FONT)).colored(s.title);
        let line = measure.line_height(&style);
        let ty = -h + (h - line) / 2;
        let mut x = left + ui.px(TITLE_PAD);
        if let Some((page, pages)) = c.page {
            let counter = format!("{} / {}", page + 1, pages);
            let w = measure.text_width(&counter, &style);
            if x + w < right {
                f.text(Rect::new(x, ty, w + 1, line), counter, style.colored(s.soft));
                x += w + ui.px(COUNTER_GAP);
            }
        }
        if x < right - ui.px(TITLE_PAD) {
            f.text(Rect::new(x, ty, right - ui.px(TITLE_PAD) - x, line), c.title, style);
        }
        for i in 0..3 {
            draw_system_button(f, &ui, i, caption, vp.width);
        }
        let bar = TitleBar { height: h, buttons };
        for &(b, r) in &bar.buttons {
            bar.draw_button(f, &ui, b, r, c);
        }
        if let Some((b, r)) = c.hover.and_then(|b| bar.rect(b).map(|r| (b, r))) {
            if let Some(hint) = hint(b, c) {
                draw_hint(f, &ui, r, &hint, measure);
            }
        }
        bar
    }

    fn draw_button(&self, f: &mut Frame, ui: &Viewport, b: Button, r: Rect, c: &Content) {
        let s = theme::surround();
        let dark = theme::is_dark();
        if c.hover == Some(b) {
            f.fill(r, if dark { Color::hex(0x3D3D3D) } else { Color::hex(0xD6D6D6) });
        }
        let accent = if dark { Color::hex(0x4CC2FF) } else { Color::hex(0x0067C0) };
        let glyph = |f: &mut Frame, text: &str, color: Color| {
            let style = TextStyle { family: Family::Icons, align: Align::Center, ..TextStyle::sized(ui.px(GLYPH)) }.colored(color);
            let y = r.y + (r.h - ui.px(GLYPH)) / 2;
            f.text(Rect::new(r.x, y, r.w, ui.px(GLYPH) + ui.px(2)), text, style);
        };
        match b {
            Button::Pin if c.pinned == Some(true) => glyph(f, PINNED, accent),
            Button::Pin => glyph(f, PIN, s.text),
            Button::Open => glyph(f, OPEN, s.text),
            Button::View => glyph(f, if c.view == Some(ViewMode::Fit) { FIT_PAGE } else { FILL_WIDTH }, s.text),
            Button::Shield => {
                let Some(p) = c.protection else { return };
                let (sw, sh) = (ui.px(SHIELD_W), ui.px(SHIELD_H));
                let (sx, sy) = (r.x + (r.w - sw) / 2, r.y + (r.h - sh) / 2);
                let color = if p.protected() { SAFE } else { UNSAFE };
                for (dy, inset) in shield_rows(sw, sh) {
                    f.fill(Rect::new(sx + inset, sy + dy, sw - 2 * inset, 1), color);
                }
                if !p.protected() {
                    let t = ui.px(1).max(2);
                    for (x, y) in cross_points(sw, sh) {
                        f.fill(Rect::new(sx + x - t / 2, sy + y - t / 2, t, t), CROSS);
                    }
                }
            }
        }
    }

    fn rect(&self, b: Button) -> Option<Rect> {
        self.buttons.iter().find(|(x, _)| *x == b).map(|(_, r)| *r)
    }

    /// The strip's height (0 when there is none).
    pub fn height(&self) -> i32 {
        self.height
    }

    /// The button under content point (`x`, `y`), if any.
    pub fn hit(&self, x: i32, y: i32) -> Option<Button> {
        self.buttons.iter().find(|(_, r)| x >= r.x && x < r.right() && y >= r.y && y < r.bottom()).map(|(b, _)| *b)
    }

    /// True if content point (`x`, `y`) is on the strip (a button or not).
    pub fn on_strip(&self, y: i32) -> bool {
        self.height > 0 && y < 0 && y >= -self.height
    }
}

/// Caption button `i` (0 minimize, 1 maximize, 2 close), as the running Windows draws it:
/// lit grey (close red) under the mouse, another shade while held, its glyph grey while the
/// window is inactive.
fn draw_system_button(f: &mut Frame, ui: &Viewport, i: u8, caption: Caption, width: i32) {
    let (x, w) = system_button_span(i, width, caption.reserve);
    let r = Rect::new(x, -caption.height, w, caption.height);
    let (bg, ink) = system_button_colors(i, caption, theme::surround().bg, theme::is_dark());
    if let Some(bg) = bg {
        f.fill(r, bg);
    }
    let glyph = match i {
        0 => SYS_MIN,
        1 if caption.maximized => SYS_RESTORE,
        1 => SYS_MAX,
        _ => SYS_CLOSE,
    };
    let size = ui.px(SYS_GLYPH);
    let family = if caption.win11 { Family::FluentIcons } else { Family::Icons };
    let style = TextStyle { family, align: Align::Center, ..TextStyle::sized(size) }.colored(ink);
    f.text(Rect::new(r.x, r.y + (r.h - size) / 2, r.w, size + ui.px(2)), glyph, style);
}

/// `ink` laid over `bg` at `alpha` (0 to 255), as Windows lays its translucent fills.
fn over(bg: Color, ink: Color, alpha: u32) -> Color {
    let mix = |b: u8, i: u8| ((u32::from(b) * (255 - alpha) + u32::from(i) * alpha + 127) / 255) as u8;
    Color { r: mix(bg.r, ink.r), g: mix(bg.g, ink.g), b: mix(bg.b, ink.b) }
}

/// Caption button `i`'s fill (none at rest) and glyph colour on a bar of colour `bar`. The
/// values are Windows' own: Windows 11 lays a faint grey over the bar and uses red #C42B1C for
/// close; Windows 10 a stronger grey and red #E81123.
fn system_button_colors(i: u8, c: Caption, bar: Color, dark: bool) -> (Option<Color>, Color) {
    let hot = c.hot == Some(i) && c.pressed.is_none_or(|p| p == i);
    let pressed = hot && c.pressed == Some(i);
    let text = if dark { Color::WHITE } else { Color::BLACK };
    let ink = if c.active { over(bar, text, if c.win11 { 228 } else { 255 }) } else { over(bar, text, if c.win11 { 92 } else { 102 }) };
    if !hot {
        return (None, ink);
    }
    if i == 2 {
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

/// What the hint under button `b` says, or `None` for none.
fn hint(b: Button, c: &Content) -> Option<String> {
    Some(match b {
        Button::Pin if c.pinned == Some(true) => UNPIN_HINT.to_string(),
        Button::Pin => PIN_HINT.to_string(),
        Button::Open => OPEN_HINT.to_string(),
        Button::View if c.view == Some(ViewMode::Fit) => FIT_HINT.to_string(),
        Button::View => FILL_HINT.to_string(),
        Button::Shield => c.protection?.hint(),
    })
}

/// The hint box just under button `r` (at the top of the content), right-aligned to it and
/// kept inside the window, wrapped to [`HINT_W`].
fn draw_hint(f: &mut Frame, ui: &Viewport, r: Rect, text: &str, measure: &dyn Measure) {
    let b = ui.px(1);
    let [edge, bg, ink] = HINT;
    let style = TextStyle::sized(ui.px(FONT)).colored(ink);
    let pad = ui.px(HINT_PAD);
    let max = ui.px(HINT_W).min(r.right() - ui.px(8) - 2 * pad).max(ui.px(80));
    let lines = wrap(text, max, &style, measure);
    let line_h = measure.line_height(&style);
    let w = lines.iter().map(|l| measure.text_width(l, &style)).max().unwrap_or(0) + 2 * pad;
    let h = line_h * lines.len() as i32 + pad;
    let x = (r.right() - w).max(ui.px(8));
    let y = r.bottom() + ui.px(4);
    f.fill(Rect::new(x - b, y - b, w + 2 * b, h + 2 * b), edge);
    f.fill(Rect::new(x, y, w, h), bg);
    for (i, line) in lines.into_iter().enumerate() {
        f.text(Rect::new(x + pad, y + pad / 2 + i as i32 * line_h, w - 2 * pad, line_h), line, style);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn system_buttons_split_the_reserve() {
        assert_eq!(super::system_button_span(0, 1000, 138), (862, 46));
        assert_eq!(super::system_button_span(1, 1000, 138), (908, 46));
        assert_eq!(super::system_button_span(2, 1000, 138), (954, 46));
    }

    use super::*;
    use crate::documents::{FixedMeasure, Size, Steps};

    fn caption(win11: bool) -> Caption {
        Caption { height: 32, reserve: 138, win11, ..Default::default() }
    }

    #[test]
    fn caption_buttons_light_as_windows_does() {
        let white = Color::WHITE;
        let c = Caption { hot: Some(2), ..caption(true) };
        assert_eq!(system_button_colors(2, c, white, false), (Some(Color::hex(0xC42B1C)), Color::WHITE), "Windows 11 close");
        let c = Caption { hot: Some(2), ..caption(false) };
        assert_eq!(system_button_colors(2, c, white, false), (Some(Color::hex(0xE81123)), Color::WHITE), "Windows 10 close");
        let c = Caption { hot: Some(0), ..caption(false) };
        assert_eq!(system_button_colors(0, c, white, false).0, Some(Color::hex(0xE5E5E5)), "Windows 10 grey");
        assert_eq!(system_button_colors(1, c, white, false).0, None, "only the hot one lights");
        let pressed = Caption { pressed: Some(0), ..c };
        assert_eq!(system_button_colors(0, pressed, white, false).0, Some(Color::hex(0xCCCCCC)), "held darker");
        let off = Caption { hot: Some(1), pressed: Some(0), ..c };
        assert_eq!(system_button_colors(1, off, white, false).0, None, "dragged off a held button: nothing lights");
        assert_eq!(system_button_colors(0, off, white, false).0, None);
    }

    #[test]
    fn caption_glyphs_grey_when_inactive() {
        let active = system_button_colors(0, caption(false), Color::WHITE, false).1;
        let inactive = system_button_colors(0, Caption { active: false, ..caption(false) }, Color::WHITE, false).1;
        assert_eq!(active, Color::BLACK);
        assert_eq!(inactive, Color::hex(0x999999));
        let dark = system_button_colors(0, Caption { active: false, ..caption(false) }, Color::hex(0x202020), true).1;
        assert!(dark.r > 0x20 && dark.r < 0xC0, "dark inactive is a mid grey");
    }

    #[test]
    fn all_three_caption_buttons_are_drawn() {
        let p = Protection::Contained;
        let mut f = frame();
        let vp = Viewport::new(800, 600);
        TitleBar::draw(&mut f, &vp, 0, Caption { maximized: true, ..caption(true) }, &content(&p), &FixedMeasure);
        for g in [SYS_MIN, SYS_RESTORE, SYS_CLOSE] {
            assert!(f.texts().iter().any(|t| *t == g), "glyph {g:?}");
        }
    }

    fn frame() -> Frame {
        Frame::new(Color::BLACK, Size::default(), Steps::for_viewport(&Viewport::new(800, 600)))
    }

    fn content<'a>(p: &'a Protection) -> Content<'a> {
        Content { title: "report.pdf", page: Some((2, 12)), view: Some(ViewMode::Fill), pinned: Some(false), protection: Some(p), open: true, hover: None }
    }

    #[test]
    fn buttons_sit_left_of_windows_own_in_order() {
        let p = Protection::Contained;
        let mut f = frame();
        let vp = Viewport::new(800, 600);
        let bar = TitleBar::draw(&mut f, &vp, 0, caption(true), &content(&p), &FixedMeasure);
        let right = 800 - 138;
        assert_eq!(bar.hit(right - 1, -16), Some(Button::Pin));
        assert_eq!(bar.hit(right - 41, -16), Some(Button::View));
        assert_eq!(bar.hit(right - 81, -16), Some(Button::Open));
        assert_eq!(bar.hit(right - 121, -16), Some(Button::Shield));
        assert_eq!(bar.hit(right + 1, -16), None, "minimize, maximize and close are the window's");
        assert_eq!(bar.hit(right - 1, 1), None, "the content is not the strip");
        assert!(f.texts().iter().any(|t| *t == "3 / 12"));
        assert!(f.texts().iter().any(|t| *t == "report.pdf"));
    }

    #[test]
    fn a_narrow_window_drops_buttons_but_stays_draggable() {
        let p = Protection::Contained;
        let mut f = frame();
        let vp = Viewport::new(240, 600);
        let bar = TitleBar::draw(&mut f, &vp, 0, caption(true), &content(&p), &FixedMeasure);
        assert_eq!(bar.hit(101, -16), Some(Button::Pin));
        assert_eq!(bar.hit(61, -16), None);
    }

    #[test]
    fn hidden_buttons_take_no_room() {
        let mut f = frame();
        let vp = Viewport::new(800, 600);
        let c = Content { title: "a.txt", page: None, view: None, pinned: Some(true), protection: None, open: false, hover: Some(Button::Pin) };
        let bar = TitleBar::draw(&mut f, &vp, 0, caption(true), &c, &FixedMeasure);
        assert_eq!(bar.hit(800 - 138 - 41, -16), None);
        assert!(f.texts().iter().any(|t| *t == UNPIN_HINT), "the hint shows while hovered");
    }
}
