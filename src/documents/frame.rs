//! What a document returns for a viewport: a display list in window (client) pixels.
//! The window paints the items in order and draws nothing else.

use std::sync::Arc;

use super::view::{Size, Steps};

/// An axis-aligned rectangle in window pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Rect { x, y, w, h }
    }
    pub fn right(&self) -> i32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Color {
    /// From 0xRRGGBB.
    pub const fn hex(v: u32) -> Self {
        Color { r: (v >> 16) as u8, g: (v >> 8) as u8, b: v as u8 }
    }
    pub const WHITE: Color = Color::hex(0xFFFFFF);
    pub const BLACK: Color = Color::hex(0x000000);
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Family {
    #[default]
    Sans,
    Serif,
    Mono,
    /// A face loaded from the file being previewed (a font file), by the id
    /// [`font::face_name`](super::font::face_name) gives the name of.
    Loaded(u16),
    /// Windows' icon font (Segoe MDL2 Assets), for the title bar's buttons.
    Icons,
    /// Windows 11's icon font (Segoe Fluent Icons), which draws its caption buttons.
    FluentIcons,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

/// How a run of text is drawn. `size` is the font's pixel height in device pixels
/// (documents apply zoom and DPI scale themselves, see [`Viewport::px`](super::Viewport::px)).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TextStyle {
    pub size: i32,
    pub family: Family,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub color: Color,
    /// Horizontal alignment inside the item's rect.
    pub align: Align,
    /// Degrees counter-clockwise (-90..=90). Rotated text starts at the rect's bottom-left
    /// (top-left when negative) and is clipped to the rect.
    pub angle: i16,
    /// How this text's line follows the line above it, for copying text.
    pub wrapped: Wrapped,
    /// Not drawn: a PDF's text layer, which the page image already shows. It can still be
    /// selected and copied, and its rect is the text's own box.
    pub hidden: bool,
}

/// How a line of text follows the line above it, for copying: after a line break, or as the
/// rest of a line wrapped to fit the width.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Wrapped {
    /// A new line (a new paragraph, or a line break in the text).
    #[default]
    No,
    /// Wrapped where a space was: copied back onto the line above with a space.
    Space,
    /// Wrapped with the space (if any) kept at the end of the line above: copied back onto it
    /// as is.
    Join,
    /// A word split with a hyphen at the end of the line above: copied back onto it with the
    /// hyphen dropped.
    Hyphen,
}

impl Default for TextStyle {
    fn default() -> Self {
        TextStyle {
            size: 12,
            family: Family::Sans,
            bold: false,
            italic: false,
            underline: false,
            strike: false,
            color: Color::hex(0x202020),
            align: Align::Left,
            angle: 0,
            wrapped: Wrapped::No,
            hidden: false,
        }
    }
}

impl TextStyle {
    pub fn sized(size: i32) -> Self {
        TextStyle { size, ..Self::default() }
    }
    pub fn colored(self, color: Color) -> Self {
        TextStyle { color, ..self }
    }
}

/// Decoded pixels: 32-bit BGRx, top-down rows, `width * 4` bytes per row.
#[derive(Debug, PartialEq, Eq)]
pub struct Bitmap {
    /// The 4th byte of each pixel is premultiplied alpha (a see-through picture such as a WMF
    /// or EMF drawing). Otherwise it is unused and the picture is opaque.
    pub alpha: bool,
    pub width: i32,
    pub height: i32,
    pub bgrx: Vec<u8>,
}

/// One thing to draw.
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    /// A solid rectangle (backgrounds, grid lines, shape fills, borders).
    Fill { rect: Rect, color: Color },
    /// One line of text drawn from the rect's top edge, clipped to the rect.
    Text { rect: Rect, text: String, style: TextStyle },
    /// Pixels stretched to the rect. Shared so a cached render is not copied on every paint.
    Bitmap { rect: Rect, bitmap: Arc<Bitmap> },
    /// An outline drawn with smooth edges: filled, stroked or both. Its points are relative to
    /// the rect's top-left corner, so moving the item moves only the rect. The rect is the
    /// shape's box; a stroke or a point may reach a little outside it.
    Shape { rect: Rect, shape: Arc<Vector> },
}

/// A vector shape in pixels, relative to its item's rect.
#[derive(Clone, Debug, PartialEq)]
pub struct Vector {
    pub segs: Vec<Seg>,
    pub fill: Option<Brush>,
    pub pen: Option<Pen>,
}

/// One step of an outline. Each `Move` starts a new figure.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Seg {
    Move(f32, f32),
    Line(f32, f32),
    /// Two control points, then the end point.
    Cubic([f32; 6]),
    Close,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Brush {
    Solid(Color),
    /// Colours along the line from `from` to `to`, at positions 0 to 1, first to last.
    Linear { from: (f32, f32), to: (f32, f32), stops: Vec<(f32, Color)> },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pen {
    pub color: Color,
    /// In pixels.
    pub width: f32,
    pub dash: Dash,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Dash {
    #[default]
    Solid,
    Dash,
    Dot,
    DashDot,
}

/// A document's answer for one viewport.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    /// Fills the whole window before the items are drawn.
    pub background: Color,
    /// Size of the whole content at this width and zoom, for clamping the scroll position.
    /// A document that has not seen its end yet (a huge text file) may return an estimate.
    pub extent: Size,
    pub steps: Steps,
    /// In paint order; later items draw over earlier ones.
    pub items: Vec<Item>,
    /// Selected text, drawn over the items in the highlight colour, see-through.
    pub marks: Vec<Rect>,
}

impl Frame {
    /// Moves everything by (`dx`, `dy`) pixels: the window's own title bar and the page
    /// thumbnails sit above and left of the content, which is drawn in coordinates that start
    /// below and right of them.
    pub fn shift(&mut self, dx: i32, dy: i32) {
        if dx == 0 && dy == 0 {
            return;
        }
        for item in &mut self.items {
            match item {
                Item::Fill { rect, .. } | Item::Text { rect, .. } | Item::Bitmap { rect, .. } | Item::Shape { rect, .. } => {
                    rect.x += dx;
                    rect.y += dy;
                }
            }
        }
        for m in &mut self.marks {
            m.x += dx;
            m.y += dy;
        }
    }

    pub fn new(background: Color, extent: Size, steps: Steps) -> Self {
        Frame { background, extent, steps, items: Vec::new(), marks: Vec::new() }
    }

    pub fn fill(&mut self, rect: Rect, color: Color) {
        self.items.push(Item::Fill { rect, color });
    }

    pub fn text(&mut self, rect: Rect, text: impl Into<String>, style: TextStyle) {
        self.items.push(Item::Text { rect, text: text.into(), style });
    }

    /// Every text item's string, in paint order. Handy for tests and tracing.
    pub fn texts(&self) -> Vec<&str> {
        self.items
            .iter()
            .filter_map(|i| match i {
                Item::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }
}

/// Text metrics, so documents can wrap and lay out without knowing the platform.
/// The window passes a GDI-backed one; tests pass [`FixedMeasure`].
pub trait Measure {
    /// Width in device pixels of `text` on one line.
    fn text_width(&self, text: &str, style: &TextStyle) -> i32;
    /// Distance between baselines of consecutive lines.
    fn line_height(&self, style: &TextStyle) -> i32;
}

/// Platform-free approximation: every character is the same width.
#[derive(Clone, Copy, Debug, Default)]
pub struct FixedMeasure;

impl Measure for FixedMeasure {
    fn text_width(&self, text: &str, style: &TextStyle) -> i32 {
        let per = if style.family == Family::Mono { 0.6 } else { 0.55 };
        (text.chars().count() as f32 * style.size as f32 * per).ceil() as i32
    }
    fn line_height(&self, style: &TextStyle) -> i32 {
        (style.size as f32 * 1.25).ceil() as i32
    }
}
