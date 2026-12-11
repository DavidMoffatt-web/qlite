//! Light and dark: which one the Preview is drawn in, and the colours that change with it.
//!
//! Documents fall into three groups:
//!
//! - **Plain content** (text, code, CSV, Markdown, calendar and contact cards, a sheet with no
//!   styling of its own) is drawn with this thread's [`palette`]: each colour it uses is named
//!   by what it is for (paper, text, rule, selection...), and the palette gives its light or
//!   dark value. Pictures in it are blended on the palette's paper when they are decoded.
//!   Colours fixed when a file is parsed (Markdown links, card labels) come from the palette
//!   too, so those documents parse again when the mode changes.
//! - **Authored pages** (PDF, Word, PowerPoint, a styled workbook, an email's HTML body) keep
//!   the author's colours in both modes: they are drawn with [`Palette::LIGHT`], and white
//!   paper stays white.
//! - **The surround** behind pages and pictures, the folder list and the File card ask for
//!   their colours here ([`surround`]), dark grey in dark mode and light grey in light mode.
//!
//! The mode is per thread, set by the window before it paints ([`set_dark`]); tests that
//! never set it see light mode.

use std::cell::Cell;

use super::Color;
use crate::host_frame::{mix, HostColours};

thread_local! {
    static DARK: Cell<bool> = const { Cell::new(false) };
    static HOST: Cell<Option<HostColours>> = const { Cell::new(None) };
}

/// A hosted Preview's colours (see `crate::host_frame`), on top of light or dark; None again
/// when the Preview is no longer hosted.
pub fn set_host_colours(colours: Option<HostColours>) {
    HOST.with(|h| h.set(colours));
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
    let mut s = if is_dark() { DARK_SURROUND } else { LIGHT_SURROUND };
    if let Some(host) = HOST.with(Cell::get) {
        s.bg = host.bg.unwrap_or(s.bg);
        if let Some(text) = host.text {
            s.title = text;
            s.text = text;
            s.soft = mix(text, s.bg, 0.25);
            s.dim = mix(text, s.bg, 0.4);
        }
    }
    s
}

/// The colours plain content is drawn in, by what each one is for. [`palette`] gives this
/// thread's set; authored pages are drawn with [`Palette::LIGHT`] in both modes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    /// True for the dark set (syntax colours pick their own dark set from it).
    pub dark: bool,
    /// The page under the content, and what pictures with see-through parts are blended on.
    pub paper: Color,
    /// Body text.
    pub text: Color,
    /// Secondary text (card labels, the "only the first part" note).
    pub soft: Color,
    /// An email header's field labels.
    pub label: Color,
    /// A placeholder box's label.
    pub placeholder_text: Color,
    /// Behind an email's sections.
    pub band: Color,
    /// An email header and the tabs that are not picked.
    pub panel: Color,
    /// The tab strip.
    pub strip: Color,
    /// A grid's row and column headers.
    pub header: Color,
    /// An email header's attachment chips.
    pub chip: Color,
    /// Inside a placeholder box.
    pub placeholder_fill: Color,
    /// A picture still being decoded.
    pub loading: Color,
    /// Grid lines, and the rule under an email header.
    pub grid: Color,
    /// A horizontal rule in a document.
    pub rule: Color,
    /// Tab, chip and placeholder edges.
    pub edge: Color,
    /// Table borders.
    pub border: Color,
    /// The line along frozen panes.
    pub freeze: Color,
    /// Selected cells, their headers and their outline.
    pub selection: Color,
    pub selection_header: Color,
    pub selection_edge: Color,
    /// The name of the tab that is picked.
    pub accent: Color,
    /// Links, quotes and code in Markdown.
    pub link: Color,
    pub muted: Color,
    pub code: Color,
    pub code_bg: Color,
    /// A yellow note band ("only the first rows are shown") and its text.
    pub note_bg: Color,
    pub note_text: Color,
}

impl Palette {
    pub const LIGHT: Palette = Palette {
        dark: false,
        paper: Color::WHITE,
        text: Color::hex(0x202020),
        soft: Color::hex(0x6A6A6A),
        label: Color::hex(0x707070),
        placeholder_text: Color::hex(0x606060),
        band: Color::hex(0xE6E6E6),
        panel: Color::hex(0xF4F4F4),
        strip: Color::hex(0xE4E4E4),
        header: Color::hex(0xEEEEEE),
        chip: Color::hex(0xE2E2E2),
        placeholder_fill: Color::hex(0xF2F2F2),
        loading: Color::hex(0xF0F0F0),
        grid: Color::hex(0xD0D0D0),
        rule: Color::hex(0xC8C8C8),
        edge: Color::hex(0xB8B8B8),
        border: Color::hex(0xA0A0A0),
        freeze: Color::hex(0x9A9A9A),
        selection: Color::hex(0xCCE4F7),
        selection_header: Color::hex(0xD2D2D2),
        selection_edge: Color::hex(0x217346),
        accent: Color::hex(0x1E6B35),
        link: Color::hex(0x0969DA),
        muted: Color::hex(0x59636E),
        code: Color::hex(0x953800),
        code_bg: Color::hex(0xF6F8FA),
        note_bg: Color::hex(0xFFF4CE),
        note_text: Color::hex(0x5A4A00),
    };

    pub const DARK: Palette = Palette {
        dark: true,
        paper: Color::hex(0x1E1E1E),
        text: Color::hex(0xD4D4D4),
        soft: Color::hex(0x9E9E9E),
        label: Color::hex(0xA6A6A6),
        placeholder_text: Color::hex(0xA6A6A6),
        band: Color::hex(0x181818),
        panel: Color::hex(0x252526),
        strip: Color::hex(0x1B1B1C),
        header: Color::hex(0x2B2B2B),
        chip: Color::hex(0x3A3A3A),
        placeholder_fill: Color::hex(0x2D2D2D),
        loading: Color::hex(0x2A2A2A),
        grid: Color::hex(0x3A3A3A),
        rule: Color::hex(0x3C3C3C),
        edge: Color::hex(0x505050),
        border: Color::hex(0x5A5A5A),
        freeze: Color::hex(0x666666),
        selection: Color::hex(0x264F78),
        selection_header: Color::hex(0x454545),
        selection_edge: Color::hex(0x4CAF73),
        accent: Color::hex(0x6FCF97),
        link: Color::hex(0x4493F8),
        muted: Color::hex(0x9198A1),
        code: Color::hex(0xFFA657),
        code_bg: Color::hex(0x2D2D2D),
        note_bg: Color::hex(0x3D3415),
        note_text: Color::hex(0xE8D48A),
    };

    /// `self` with other paper: an email header is drawn on [`panel`](Self::panel).
    pub const fn on(self, paper: Color) -> Palette {
        Palette { paper, ..self }
    }
}

impl Default for Palette {
    fn default() -> Self {
        Palette::LIGHT
    }
}

/// The palette of this thread's mode.
pub fn palette() -> Palette {
    let mut p = if is_dark() { Palette::DARK } else { Palette::LIGHT };
    if let Some(host) = HOST.with(Cell::get) {
        p.paper = host.bg.unwrap_or(p.paper);
        if let Some(text) = host.text {
            p.text = text;
            p.soft = mix(text, p.paper, 0.35);
            p.muted = p.soft;
        }
        if let Some(accent) = host.accent {
            p.accent = accent;
            p.link = accent;
        }
    }
    p
}

/// [`palette`] for plain content, [`Palette::LIGHT`] for an authored page.
pub fn palette_for(themed: bool) -> Palette {
    if themed {
        palette()
    } else {
        Palette::LIGHT
    }
}
