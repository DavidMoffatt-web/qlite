//! Light and dark: which one the Preview is drawn in, and the colours that change with it.
//!
//! Documents fall into three groups:
//!
//! - **Plain content** (text, code, CSV, Markdown, calendar and contact cards, a sheet with no
//!   styling of its own) is drawn in the light colours, and its [`Document::themed`] says so.
//!   In dark mode [`view_themed`] passes its frame through [`ink`], which swaps each of those
//!   light colours for its dark partner from one fixed table. Colours not in the table (a
//!   picture, an author's own colour) are left alone.
//! - **Authored pages** (PDF, Word, PowerPoint, a styled workbook, an email's HTML body) keep
//!   the author's colours in both modes: white paper stays white.
//! - **The surround** behind pages and pictures, the folder list and the File card ask for
//!   their colours here ([`surround`]), dark grey in dark mode and light grey in light mode.
//!
//! The mode is per thread, set by the window before it paints ([`set_dark`]); tests that
//! never set it see light mode.
//!
//! [`Document::themed`]: super::Document::themed

use std::cell::Cell;

use super::{Color, Document, Frame, Item, Measure, Viewport};

thread_local! {
    static DARK: Cell<bool> = const { Cell::new(false) };
}

/// The user's choice in the settings file and the tray menu.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Choice {
    /// Light or dark as Windows' app mode says, following it when it changes.
    #[default]
    System,
    Light,
    Dark,
}

impl Choice {
    pub const ALL: [Choice; 3] = [Choice::System, Choice::Light, Choice::Dark];

    /// The name in the settings file.
    pub fn name(self) -> &'static str {
        match self {
            Choice::System => "system",
            Choice::Light => "light",
            Choice::Dark => "dark",
        }
    }

    pub fn from_name(s: &str) -> Option<Choice> {
        Choice::ALL.into_iter().find(|c| c.name() == s)
    }

    /// A small number for window messages; [`from_code`](Self::from_code) reads it back.
    pub fn code(self) -> usize {
        self as usize
    }

    pub fn from_code(code: usize) -> Option<Choice> {
        Choice::ALL.get(code).copied()
    }

    /// Whether to draw dark, given whether Windows' apps are in dark mode now.
    pub fn is_dark(self, system_dark: bool) -> bool {
        match self {
            Choice::System => system_dark,
            Choice::Light => false,
            Choice::Dark => true,
        }
    }
}

/// Whether this thread draws in dark mode.
pub fn is_dark() -> bool {
    DARK.with(Cell::get)
}

/// Switches this thread's mode. The window repaints after; frames are built on every paint,
/// so nothing else needs telling.
pub fn set_dark(dark: bool) {
    DARK.with(|d| d.set(dark));
}

/// Colours of the surround and of the views drawn straight on it (folder list, File card,
/// page label, an attachment that can't be shown).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Surround {
    pub bg: Color,
    /// Headings and the page label.
    pub title: Color,
    /// Body text.
    pub text: Color,
    /// Secondary text (sizes, dates, reasons).
    pub soft: Color,
    pub dim: Color,
}

const DARK_SURROUND: Surround = Surround {
    bg: Color::hex(0x303030),
    title: Color::WHITE,
    text: Color::hex(0xE0E0E0),
    soft: Color::hex(0xCCCCCC),
    dim: Color::hex(0xA0A0A0),
};

const LIGHT_SURROUND: Surround = Surround {
    bg: Color::hex(0xE9E9E9),
    title: Color::hex(0x1A1A1A),
    text: Color::hex(0x202020),
    soft: Color::hex(0x444444),
    dim: Color::hex(0x6A6A6A),
};

/// The surround's colours in this thread's mode.
pub fn surround() -> Surround {
    if is_dark() {
        DARK_SURROUND
    } else {
        LIGHT_SURROUND
    }
}

/// Light colour -> its dark partner, for plain content. Every colour a themed document draws
/// in light mode is here; a test renders each themed format and checks.
pub const INK: &[(u32, u32)] = &[
    // Paper and text.
    (0xFFFFFF, 0x1E1E1E),
    (0x202020, 0xD4D4D4),
    (0x000000, 0xD4D4D4),
    (0x6A6A6A, 0x9E9E9E),
    (0x707070, 0xA6A6A6),
    (0x606060, 0xA6A6A6),
    // Bands, panels and lines.
    (0xE6E6E6, 0x181818),
    (0xF4F4F4, 0x252526),
    (0xE4E4E4, 0x1B1B1C),
    (0xEEEEEE, 0x2B2B2B),
    (0xE2E2E2, 0x3A3A3A),
    (0xF2F2F2, 0x2D2D2D),
    (0xD0D0D0, 0x3A3A3A),
    (0xC8C8C8, 0x3C3C3C),
    (0xB8B8B8, 0x505050),
    (0xA0A0A0, 0x5A5A5A),
    (0x9A9A9A, 0x666666),
    // Grid selection and tabs.
    (0xCCE4F7, 0x264F78),
    (0xD2D2D2, 0x454545),
    (0x217346, 0x4CAF73),
    (0x1E6B35, 0x6FCF97),
    // Markdown.
    (0x0969DA, 0x4493F8),
    (0x0563C1, 0x4493F8),
    (0x59636E, 0x9198A1),
    (0x953800, 0xFFA657),
    (0xF6F8FA, 0x2D2D2D),
    // The yellow "only the first rows" band.
    (0xFFF4CE, 0x3D3415),
    (0x5A4A00, 0xE8D48A),
];

/// `c`'s dark partner, or `c` itself if it has none.
pub fn dark_of(c: Color) -> Color {
    let v = (c.r as u32) << 16 | (c.g as u32) << 8 | c.b as u32;
    INK.iter().find(|(light, _)| *light == v).map_or(c, |&(_, dark)| Color::hex(dark))
}

/// `c`'s dark partner in dark mode; `c` in light mode.
pub fn shade(c: Color) -> Color {
    if is_dark() {
        dark_of(c)
    } else {
        c
    }
}

/// In dark mode, swaps the light colours of `items` for their dark partners. Pictures and
/// colours with no partner are left as they are. Does nothing in light mode.
pub fn ink_items(items: &mut [Item]) {
    if !is_dark() {
        return;
    }
    for item in items {
        match item {
            Item::Fill { color, .. } => *color = dark_of(*color),
            Item::Text { style, .. } => style.color = dark_of(style.color),
            Item::Bitmap { .. } | Item::Shape { .. } => {}
        }
    }
}

/// [`ink_items`] for a whole frame, background included.
pub fn ink(frame: &mut Frame) {
    if !is_dark() {
        return;
    }
    frame.background = dark_of(frame.background);
    ink_items(&mut frame.items);
}

/// `doc`'s frame for `vp`, inked if the document is plain content (see the module docs).
/// Containers that show documents (the window, an email's attachments) go through this.
pub fn view_themed(doc: &mut dyn Document, vp: &Viewport, m: &dyn Measure) -> Frame {
    let mut f = doc.view(vp, m);
    if doc.themed() {
        ink(&mut f);
    }
    f
}
