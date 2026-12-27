//! Viewport and navigation: where the window is looking, and how keys/wheel move it.
//! Platform-free; the window converts its messages into [`Nav`] and asks for the next viewport.

/// User zoom limits and the factor per Ctrl+wheel notch.
pub const MIN_ZOOM: f32 = 0.25;
pub const MAX_ZOOM: f32 = 8.0;
pub const ZOOM_STEP: f32 = 1.2;

/// A size in device pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Size {
    pub width: i32,
    pub height: i32,
}

/// How a paged document or picture is sized to the window (see the Preview's Fill/Fit toggle).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ViewMode {
    /// As wide as the window: a PDF page at fit-width, a tall picture scrolled.
    #[default]
    Fill,
    /// A whole page (or the whole picture) in view.
    Fit,
}

impl ViewMode {
    /// The settings file's word for it.
    pub fn name(self) -> &'static str {
        match self {
            ViewMode::Fill => "fill",
            ViewMode::Fit => "fit",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "fill" => Some(ViewMode::Fill),
            "fit" => Some(ViewMode::Fit),
            _ => None,
        }
    }

    pub fn other(self) -> Self {
        match self {
            ViewMode::Fill => ViewMode::Fit,
            ViewMode::Fit => ViewMode::Fill,
        }
    }
}

/// What the window is showing: its client size, the scroll position of the content's top-left
/// corner, the user's zoom and the monitor's DPI scale (1.0 = 96 dpi). All in device pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    pub width: i32,
    pub height: i32,
    pub scroll_x: i32,
    pub scroll_y: i32,
    /// User zoom, 1.0 = the format's default (e.g. fit-width for PDF).
    pub zoom: f32,
    /// Monitor DPI / 96.
    pub scale: f32,
    /// Only the text is wanted, for selecting or copying it: documents leave out pictures,
    /// page images and labels that are not content, and a PDF adds its (hidden) text layer.
    pub text_only: bool,
    /// Fill or Fit, for documents that have the toggle; the rest ignore it.
    pub mode: ViewMode,
    /// Whether long lines go on in the next row, for documents that can do without (plain
    /// text); the rest ignore it.
    pub wrap: bool,
    /// Cells the user has selected, for a document that [selects cells](super::Selectable::Cells)
    /// to draw (blue fill under the text, green edge). Set by the Preview for each view.
    pub cells: Option<super::grid::Selection>,
}

impl Viewport {
    pub fn new(width: i32, height: i32) -> Self {
        Viewport { width, height, scroll_x: 0, scroll_y: 0, zoom: 1.0, scale: 1.0, text_only: false, cells: None, mode: ViewMode::Fill, wrap: true }
    }

    pub fn scrolled(self, scroll_x: i32, scroll_y: i32) -> Self {
        Viewport { scroll_x, scroll_y, ..self }
    }

    pub fn zoomed(self, zoom: f32) -> Self {
        Viewport { zoom, ..self }
    }

    pub fn scaled(self, scale: f32) -> Self {
        Viewport { scale, ..self }
    }

    /// The same viewport, asking for text only (see [`text_only`](Self::text_only)).
    pub fn text(self) -> Self {
        Viewport { text_only: true, ..self }
    }

    /// Zoom times DPI scale: multiply a 96-dpi, zoom-1 length by this to get device pixels.
    pub fn factor(&self) -> f32 {
        self.zoom * self.scale
    }

    /// `v` (a 96-dpi, zoom-1 length) in device pixels, at least 1.
    pub fn px(&self, v: i32) -> i32 {
        ((v as f32 * self.factor()).round() as i32).max(1)
    }

    /// The viewport at `zoom` (clamped to [`MIN_ZOOM`]..=[`MAX_ZOOM`]), scrolled so the content
    /// under window point (`cx`, `cy`) stays there. Exact for content that scales in proportion
    /// to zoom (PDF pages); the window clamps the result to the new extent.
    pub fn zoom_at(self, zoom: f32, cx: i32, cy: i32) -> Self {
        let zoom = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        let ratio = zoom as f64 / self.zoom as f64;
        let keep = |scroll: i32, c: i32| ((scroll + c) as f64 * ratio - c as f64).round() as i32;
        Viewport { zoom, scroll_x: keep(self.scroll_x, cx), scroll_y: keep(self.scroll_y, cy), ..self }
    }

    /// Ctrl+wheel: `notches` as Windows reports them (positive = away from the user = zoom in),
    /// around window point (`cx`, `cy`).
    pub fn zoom_wheel(self, notches: i32, cx: i32, cy: i32) -> Self {
        self.zoom_at(self.zoom * ZOOM_STEP.powi(notches), cx, cy)
    }

    /// Scroll position kept inside the content: never before its start, never past its end.
    pub fn clamped(self, extent: Size) -> Self {
        let max_x = (extent.width - self.width).max(0);
        let max_y = (extent.height - self.height).max(0);
        Viewport { scroll_x: self.scroll_x.clamp(0, max_x), scroll_y: self.scroll_y.clamp(0, max_y), ..self }
    }

    /// The viewport after one key press or wheel notch, using the document's `steps`.
    pub fn navigate(self, nav: Nav, steps: &Steps, extent: Size) -> Self {
        // Nothing to scroll sideways (e.g. a fitted PDF page): left/right step vertically instead.
        let sideways = extent.width > self.width;
        let (dx, dy) = match nav {
            Nav::LineUp => (0, -steps.line_y),
            Nav::LineDown => (0, steps.line_y),
            Nav::LineLeft if sideways => (-steps.line_x, 0),
            Nav::LineLeft => (0, -steps.line_y),
            Nav::LineRight if sideways => (steps.line_x, 0),
            Nav::LineRight => (0, steps.line_y),
            Nav::PageUp => (0, -steps.page_y),
            Nav::PageDown => (0, steps.page_y),
            Nav::Wheel(notches) => (0, -notches * steps.wheel_y),
            Nav::WheelSideways(notches) if sideways => (notches * 3 * steps.line_x, 0),
            Nav::WheelSideways(_) => return self,
            Nav::Home => return Viewport { scroll_x: 0, scroll_y: 0, ..self },
            Nav::End => return self.scrolled(self.scroll_x, i32::MAX).clamped(extent),
        };
        self.scrolled(self.scroll_x.saturating_add(dx), self.scroll_y.saturating_add(dy)).clamped(extent)
    }
}

/// A navigation request from the keyboard or the mouse wheel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Nav {
    LineUp,
    LineDown,
    LineLeft,
    LineRight,
    PageUp,
    PageDown,
    Home,
    End,
    /// Wheel notches as Windows reports them: positive = away from the user (scroll up).
    Wheel(i32),
    /// Sideways wheel notches (Shift+wheel or a tilt wheel): positive = scroll right. Nothing
    /// when the content fits the window's width.
    WheelSideways(i32),
}

/// How far one step moves, in device pixels. Each document picks its own (a sheet row,
/// a PDF page, a text line) and returns them with every [`Frame`](super::Frame).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Steps {
    pub line_x: i32,
    pub line_y: i32,
    pub page_y: i32,
    /// Per wheel notch.
    pub wheel_y: i32,
}

impl Steps {
    /// A sensible default for flowing content in this viewport.
    pub fn for_viewport(vp: &Viewport) -> Self {
        let line = vp.px(40);
        Steps { line_x: line, line_y: line, page_y: (vp.height - line).max(line), wheel_y: 3 * line }
    }
}
