//! A Preview's state between window messages: the document on show, where the window is
//! looking, and what the last frame said about steps, extent and tabs. Platform-free.
//!
//! The Win32 window (`src/win/viewer.rs`) decodes its messages into the calls below, repaints
//! when they ask it to, and draws the [`Frame`] that [`Preview::paint`] returns. File I/O,
//! timing, debug records and the bench report stay in the window.

use crate::documents::select::{Kind, Selection};
use crate::documents::toggle::ViewToggle;
use crate::documents::{view_with_tabs, Document, Frame, Measure, Nav, Size, Steps, TabStrip, ViewMode, Viewport};

/// Which paint of the Preview this was (first, first after a swap, or any other), for
/// debug mode and the bench report. Shared with the debug log's paint events.
pub use crate::debug::PaintKind;

pub struct Preview {
    doc: Box<dyn Document>,
    /// Scroll position, zoom and scale; width/height are set by each paint.
    vp: Viewport,
    /// From the last frame, for navigation between paints.
    steps: Steps,
    extent: Size,
    /// From the last frame, for clicks on the sheet tabs.
    tabs: TabStrip,
    painted: bool,
    swapped: bool,
    /// The Preview selection (text or cells), see [`select`](crate::documents::select).
    selection: Selection,
    /// The Fill / Fit toggle as last drawn (empty for documents without one).
    toggle: ViewToggle,
    /// True while the mouse is over the toggle.
    hover: bool,
    /// The last press was on the toggle: a drag from there selects nothing.
    pressed_toggle: bool,
    /// A Fill/Fit choice the user made that the window has not saved yet.
    view_change: Option<(&'static str, ViewMode)>,
}

impl Preview {
    /// A Preview of `doc` at the top, zoom 1, before the window exists (size 0, scale 1).
    pub fn new(doc: Box<dyn Document>) -> Self {
        let vp = Viewport::new(0, 0);
        Preview {
            doc,
            vp,
            steps: Steps::for_viewport(&vp),
            extent: Size::default(),
            tabs: TabStrip::default(),
            painted: false,
            swapped: false,
            selection: Selection::None,
            toggle: ViewToggle::default(),
            hover: false,
            pressed_toggle: false,
            view_change: None,
        }
    }

    pub fn document(&self) -> &dyn Document {
        self.doc.as_ref()
    }

    /// For the `--bench-scroll` script, which drives the document directly.
    pub fn document_mut(&mut self) -> &mut dyn Document {
        self.doc.as_mut()
    }

    pub fn viewport(&self) -> Viewport {
        self.vp
    }

    /// Shows another file, at the top and at its default fit (zoom 1). The window repaints.
    pub fn swap(&mut self, doc: Box<dyn Document>) {
        self.doc = doc;
        self.selection.clear();
        self.swapped = true;
        self.vp = self.vp.scrolled(0, 0).zoomed(1.0);
    }

    /// The same file again, changed on disk (a pinned window reloading). Keeps the scroll
    /// position and zoom; the next paint clamps them if the file got shorter. The window
    /// repaints.
    pub fn reload(&mut self, doc: Box<dyn Document>) {
        self.doc = doc;
        self.selection.clear();
    }

    /// Fill or Fit, from the settings, for the document just opened or swapped in. Not a
    /// choice to save. The window repaints.
    pub fn set_mode(&mut self, mode: ViewMode) {
        self.vp.mode = mode;
    }

    /// F, or a click on the toggle's other half: switches between Fill and Fit. True when the
    /// document has the toggle (the window repaints and saves [`take_view_change`](Self::take_view_change)).
    pub fn toggle_view(&mut self) -> bool {
        self.set_view(self.vp.mode.other())
    }

    /// Switches to `mode` at zoom 1, keeping the page at the top of the window in view.
    /// True when the view changed.
    fn set_view(&mut self, mode: ViewMode) -> bool {
        let Some(key) = self.doc.view_key() else { return false };
        if mode == self.vp.mode {
            return false;
        }
        let page = self.doc.page_at(&self.vp);
        self.vp = self.vp.zoomed(1.0);
        self.vp.mode = mode;
        let top = page.and_then(|p| self.doc.page_scroll(&self.vp, p)).unwrap_or(0);
        self.vp = self.vp.scrolled(0, top);
        self.selection = Selection::None;
        self.view_change = Some((key, mode));
        true
    }

    /// The Fill/Fit choice made since the last call, for the window to save (view key, mode).
    pub fn take_view_change(&mut self) -> Option<(&'static str, ViewMode)> {
        self.view_change.take()
    }

    /// True if window point (`x`, `y`) is on the Fill / Fit toggle (the window shows an arrow).
    pub fn over_toggle(&self, x: i32, y: i32) -> bool {
        self.toggle.hit(x, y).is_some()
    }

    /// The mouse moved to (`x`, `y`) with no button down (or left the window: pass -1, -1).
    /// True when the toggle lights up or dims (the window repaints).
    pub fn hover(&mut self, x: i32, y: i32) -> bool {
        let over = self.over_toggle(x, y);
        std::mem::replace(&mut self.hover, over) != over
    }

    /// The monitor's DPI scale changed (or is first known). The window repaints.
    pub fn set_scale(&mut self, scale: f32) {
        self.vp = self.vp.scaled(scale);
    }

    /// One key press or wheel notch, by the last frame's steps. In Fit, Page Up and Page Down
    /// go to the previous and next page instead. The window repaints.
    pub fn navigate(&mut self, nav: Nav) {
        if self.vp.mode == ViewMode::Fit && matches!(nav, Nav::PageUp | Nav::PageDown) {
            if let Some(page) = self.doc.page_at(&self.vp) {
                let at = |p: usize| self.doc.page_scroll(&self.vp, p);
                let top = if nav == Nav::PageDown {
                    at(page + 1).unwrap_or(i32::MAX)
                } else {
                    match at(page) {
                        // Partway down a page (zoomed in): back to its top first.
                        Some(t) if self.vp.scroll_y > t + 1 => t,
                        _ => page.checked_sub(1).and_then(at).unwrap_or(0),
                    }
                };
                self.vp = self.vp.scrolled(self.vp.scroll_x, top).clamped(self.extent);
                return;
            }
        }
        self.vp = self.vp.navigate(nav, &self.steps, self.extent);
    }

    /// Ctrl+wheel: zoom around client point (`x`, `y`); the next paint clamps the scroll.
    /// The window repaints.
    pub fn zoom_wheel(&mut self, notches: i32, x: i32, y: i32) {
        self.vp = self.vp.zoom_wheel(notches, x, y);
    }

    /// A click at client point (`x`, `y`). On a sheet tab other than the active one, switches
    /// to that sheet, scrolled to its top-left corner; off the tab strip, the document decides
    /// (an email's attachment name scrolls to that attachment). True when the window repaints.
    pub fn click(&mut self, x: i32, y: i32, measure: &dyn Measure) -> bool {
        match self.tabs.hit(x, y) {
            Some(i) if i != self.doc.active_tab() && self.doc.select_tab(i) => {
                self.vp = self.vp.scrolled(0, 0);
                self.selection.clear();
                true
            }
            Some(_) => false,
            None => match self.doc.click(&self.vp, measure, x, y) {
                Some(vp) => {
                    self.vp = vp;
                    true
                }
                None => false,
            },
        }
    }

    /// A mouse press at client point (`x`, `y`): a sheet tab or a link as in [`click`](Self::click),
    /// otherwise the start of a cell or text selection (`extend`: Shift held, so the selection
    /// grows to here). True when the window repaints.
    pub fn press(&mut self, x: i32, y: i32, extend: bool, measure: &dyn Measure) -> bool {
        self.pressed_toggle = false;
        if let Some(mode) = self.toggle.hit(x, y) {
            self.pressed_toggle = true;
            self.set_view(mode);
            return true;
        }
        if self.tabs.hit(x, y).is_some() || self.tabs.below(y) {
            return self.click(x, y, measure);
        }
        if self.click(x, y, measure) {
            self.selection.clear();
            return true;
        }
        self.selection.press(self.doc.as_mut(), &self.vp, x, y, extend, measure)
    }

    /// The mouse moved to client point (`x`, `y`) with the button down, maybe outside the
    /// window: the selection follows it, kept inside the window and above the tab strip.
    /// True when the window repaints.
    pub fn drag(&mut self, x: i32, y: i32, measure: &dyn Measure) -> bool {
        if self.pressed_toggle {
            return false;
        }
        let bottom = match self.tabs.tab_rect(0).or_else(|| self.tabs.tab_rect(self.doc.active_tab())) {
            Some(r) => r.y.min(self.vp.height),
            None => self.vp.height,
        };
        self.selection.drag(self.doc.as_mut(), &self.vp, x, y, bottom, measure)
    }

    /// A double-click at client point (`x`, `y`): selects the word there. True when the window
    /// repaints.
    pub fn double_click(&mut self, x: i32, y: i32, measure: &dyn Measure) -> bool {
        // The second click of a quick double-click on the toggle.
        if let Some(mode) = self.toggle.hit(x, y) {
            return self.set_view(mode);
        }
        self.selection.double_click(self.doc.as_mut(), &self.vp, x, y, measure)
    }

    /// Ctrl+A. True when the window repaints.
    pub fn select_all(&mut self) -> bool {
        self.selection.select_all(self.doc.as_mut(), &self.vp)
    }

    /// Ctrl+C: the selected cells or text, or `None` if nothing is selected.
    pub fn copy(&mut self, measure: &dyn Measure) -> Option<String> {
        self.selection.copy(self.doc.as_mut(), &self.vp, measure)
    }

    /// What the document lets the user select: the window shows an I-beam over text, and a
    /// drag past its edge scrolls text or cells.
    pub fn selects(&mut self) -> Kind {
        self.doc.selectable().kind()
    }

    /// Scrolls by `dy` pixels, kept inside the content: a drag past the window's edge.
    /// The window repaints.
    pub fn scroll_by(&mut self, dy: i32) {
        if self.pressed_toggle {
            return;
        }
        self.vp = self.vp.scrolled(self.vp.scroll_x, self.vp.scroll_y.saturating_add(dy)).clamped(self.extent);
    }

    /// The frame to draw in a `width` x `height` client area. Keeps the scroll position inside
    /// the content (e.g. after a resize): when the first answer says it is out of range, the
    /// document is asked again at the clamped position, so it is viewed once or twice.
    pub fn paint(&mut self, width: i32, height: i32, measure: &dyn Measure) -> (Frame, PaintKind) {
        self.vp.width = width;
        self.vp.height = height;
        let cells = self.selection.cells();
        let (mut frame, mut tabs) = view_with_tabs(self.doc.as_mut(), &Viewport { cells, ..self.vp }, measure);
        let clamped = self.vp.clamped(frame.extent);
        if clamped != self.vp {
            self.vp = clamped;
            (frame, tabs) = view_with_tabs(self.doc.as_mut(), &Viewport { cells, ..self.vp }, measure);
        }
        self.tabs = tabs;
        frame.marks = self.selection.marks(self.doc.as_mut(), &self.vp, measure);
        self.steps = frame.steps;
        self.extent = frame.extent;
        self.toggle = match self.doc.view_key() {
            Some(_) => ViewToggle::place(&self.vp),
            None => ViewToggle::default(),
        };
        self.toggle.draw(&mut frame, &self.vp, self.vp.mode, self.hover);
        let kind = if !self.painted {
            PaintKind::First
        } else if self.swapped {
            PaintKind::AfterSwap
        } else {
            PaintKind::Repeat
        };
        self.painted = true;
        self.swapped = false;
        (frame, kind)
    }
}
