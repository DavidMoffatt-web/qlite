//! Hosted Previews: another program (a launcher such as Wisp) asks for the Preview inside a
//! frame of its own. The Preview then has no title bar or border, sits at the rectangle the
//! host gives, rounds its corners and draws its own parts (the surround, plain text, the
//! accent) in the host's colours. Pages with colours of their own (PDF, Word) keep them.
//!
//! The request is one string, `key=value` pairs split by `;`, given as
//! `qlite.exe --toggle <path> --host "<spec>"` (or after `--switch`):
//!
//! ```text
//! frame=120,80,900,640;corners=round;theme=dark;bg=#1C1B21;text=#F4F3F8;accent=#22D3EE;ready=Local\wisp-preview-ready
//! ```
//!
//! - `frame=x,y,width,height`: screen pixels. Without it the Preview opens where it would.
//! - `corners=round|small|square`: Windows 11's corner styles (older Windows draws square).
//! - `theme=dark|light`: the base colours, before `bg`, `text` and `accent` replace some.
//! - `bg`, `text`, `accent`: `#RRGGBB`.
//! - `ready=<event name>`: a named event the Preview sets once it shows the file at the frame,
//!   so the host can end its own animation then. It is set after
//!   Windows has composed that frame, so it is on screen. The Preview runs at low integrity, so the
//!   host creates the event with a low mandatory label (SDDL `S:(ML;;NW;;;LW)`).
//!
//! - `closed=<event name>`: a named event the Preview sets when it closes (Esc, Space, the
//!   close box, `--close`, or a toggle on the same file) or leaves the frame for a file from
//!   somewhere else, so the host can animate back. Set once each time. Same rules as `ready`.
//!
//! Both events are set and never reset by qlite: create them auto-reset, or reset them
//! before each request.
//!
//! Unknown keys are ignored, so a host can send more than this version reads. A value that
//! doesn't parse leaves that key out.

use crate::documents::Color;

/// Windows 11's corner styles (`DWM_WINDOW_CORNER_PREFERENCE`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Corners {
    #[default]
    Round,
    Small,
    Square,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// The colours a host asked for. Each one left out keeps the theme's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HostColours {
    pub bg: Option<Color>,
    pub text: Option<Color>,
    pub accent: Option<Color>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HostSpec {
    pub frame: Option<Frame>,
    pub corners: Corners,
    /// None: the user's own theme.
    pub dark: Option<bool>,
    pub colours: HostColours,
    pub ready: Option<String>,
    pub closed: Option<String>,
}

/// Longest spec read, so a hand-over message stays small.
pub const MAX_SPEC: usize = 1024;

/// Largest frame side taken, in pixels (bigger than any screen today).
const MAX_SIDE: i32 = 32_000;

impl HostSpec {
    pub fn parse(spec: &str) -> HostSpec {
        let mut out = HostSpec::default();
        if spec.len() > MAX_SPEC {
            return out;
        }
        for pair in spec.split(';') {
            let Some((key, value)) = pair.split_once('=') else { continue };
            let value = value.trim();
            match key.trim() {
                "frame" => out.frame = parse_frame(value),
                "corners" => {
                    out.corners = match value {
                        "small" => Corners::Small,
                        "square" => Corners::Square,
                        _ => Corners::Round,
                    }
                }
                "theme" => {
                    out.dark = match value {
                        "dark" => Some(true),
                        "light" => Some(false),
                        _ => None,
                    }
                }
                "bg" => out.colours.bg = parse_colour(value),
                "text" => out.colours.text = parse_colour(value),
                "accent" => out.colours.accent = parse_colour(value),
                // Only names in this session's namespace: the event is the host's own.
                "ready" if valid_event_name(value) => out.ready = Some(value.to_string()),
                "closed" if valid_event_name(value) => out.closed = Some(value.to_string()),
                _ => {}
            }
        }
        out
    }
}

fn parse_frame(value: &str) -> Option<Frame> {
    let mut parts = value.split(',').map(|p| p.trim().parse::<i32>().ok());
    let (x, y, width, height) = (parts.next()??, parts.next()??, parts.next()??, parts.next()??);
    if parts.next().is_some() || width <= 0 || height <= 0 || width > MAX_SIDE || height > MAX_SIDE {
        return None;
    }
    if x.unsigned_abs() > MAX_SIDE as u32 || y.unsigned_abs() > MAX_SIDE as u32 {
        return None;
    }
    Some(Frame { x, y, width, height })
}

fn parse_colour(value: &str) -> Option<Color> {
    let hex = value.strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(hex, 16).ok().map(Color::hex)
}

fn valid_event_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("Local\\") else { return false };
    !rest.is_empty() && rest.len() <= 200 && rest.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
}

/// `a` moved `t` (0 to 1) of the way to `b`: secondary text from the host's text and background.
pub fn mix(a: Color, b: Color, t: f32) -> Color {
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round().clamp(0.0, 255.0) as u8;
    Color { r: m(a.r, b.r), g: m(a.g, b.g), b: m(a.b, b.b) }
}
