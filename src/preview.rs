//! A Preview's state between window messages: the document on show, where the window is
//! looking, and what the last frame said about steps, extent and tabs. Platform-free.
//!
//! The Win32 window (`src/win/viewer.rs`) decodes its messages into the calls below, repaints
//! when they ask it to, and draws the [`Frame`] that [`Preview::paint`] returns. File I/O,
//! timing, debug records and the bench report stay in the window.

use crate::documents::select::{Kind, Selection, TextLayer};
use crate::documents::pin_button::PinButton;
use crate::documents::shield::{Protection, Shield};
use crate::documents::show_all::{self, ShowAllBar};
use crate::documents::title_bar::{Button, Caption, Content, TitleBar};
use crate::documents::toggle::ViewToggle;
use crate::documents::page_stack;
use crate::documents::thumb_strip::Strip;
use crate::documents::{theme, Color};
use crate::documents::{view_with_tabs, Document, Frame, Measure, Nav, Rect, Size, Steps, TabStrip, ViewMode, Viewport};

/// Which of the buttons drawn over the content the mouse is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Over {
    Nothing,
    Toggle,
    Pin,
    Shield,
    Open,
    ShowAll(show_all::Hit),
}

/// What the window shows the mouse as over a point of the Preview.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pointer {
    Arrow,
    /// I-beam: a press here selects text.
    Text,
    /// Open hand: a drag from here moves the content.
    Hand,
    /// Closed hand: the content is being moved.
    Grab,
}

/// A drag that moves the content with the mouse (see [`Preview::pan_press`]).
#[derive(Clone, Copy, Debug)]
struct Pan {
    /// Where the button went down, and the scroll position then.
    from: (i32, i32),
    scroll: (i32, i32),
    /// Past the drag threshold: the content follows the mouse from here on.
    moving: bool,
}

/// Most pages one wheel message turns, however fast the wheel spun: a flick of a free-spinning
/// wheel shouldn't fly through a long document.
const MAX_PAGE_NOTCHES: u32 = 3;

/// Time a paint may spend drawing page thumbnails (at least one is drawn): the rest are left
/// blank and drawn in the paints that follow.
const THUMB_BUDGET_MS: u128 = 12;
/// How long a preview of costly thumbnails (TIFF) stays open before they are drawn: browsing
/// past it with Space or the arrows then decodes no other page.
const COSTLY_THUMB_WAIT_MS: u64 = 1000;

/// How far the mouse moves before a press becomes a pan, until the window says
/// (Windows' drag threshold).
const DRAG_SLOP: i32 = 4;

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
    /// The Pin button as last drawn (empty when there is none).
    pin_button: PinButton,
    /// Whether this window is pinned, or `None` for no Pin button (tests, bench runs).
    pin: Option<bool>,
    /// The shield as last drawn (empty when there is none).
    shield: Shield,
    /// How this Preview is protected, or `None` for no shield (tests, bench runs).
    protection: Option<Protection>,
    /// The window's own title bar, or `None` when the window has Windows' (or none: hosted).
    /// With one, the Pin, Fill / Fit and shield buttons and the page counter are drawn in it
    /// instead of over the content, and the content starts below it.
    caption: Option<Caption>,
    /// The file's name, for the title bar.
    title: String,
    /// Whether the title bar offers Open (in the file's default app).
    open: bool,
    /// The title bar as last drawn.
    title_bar: TitleBar,
    /// Whether paged documents show page thumbnails (the setting, or T).
    thumbnails: bool,
    /// The strip of page thumbnails, as last drawn.
    strip: Strip,
    /// Thumbnails left as blanks last paint, to draw in the next one.
    thumbs_pending: bool,
    /// When the shown file was first painted, and how long until costly thumbnails may start.
    shown_at: Option<std::time::Instant>,
    thumbs_wait: Option<u32>,
    /// The "Show all" bar as last drawn (empty when the document shows everything).
    show_all: ShowAllBar,
    /// "Show all" was clicked on something costly: the bar asks before reading the rest.
    asking_all: bool,
    /// "Show all" was chosen: the window opens the file again with every part (see
    /// [`take_show_all`](Preview::take_show_all)).
    wants_all: bool,
    /// Which button the mouse is over, lit while it is.
    hover: Over,
    /// The last press was on the toggle or the Pin button: a drag from there selects nothing.
    pressed_toggle: bool,
    /// The last press was on an audio or video player: a quick second one is a click too.
    pressed_player: bool,
    /// A wheel notch turns a whole page (`[wheel_turns_pages]`), for documents with pages.
    page_wheel: bool,
    /// A Fill/Fit choice the user made that the window has not saved yet.
    view_change: Option<(&'static str, ViewMode)>,
    /// The drag under way moves the content instead of selecting.
    pan: Option<Pan>,
    /// Pixels the mouse moves before a press becomes a pan.
    drag_slop: i32,
    /// Where the lines of text are in the window, for the viewport they were found in: a press
    /// on one selects, elsewhere on a page it pans. Found when first needed after a scroll.
    text_lines: Option<(Viewport, Vec<Rect>)>,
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
            pin_button: PinButton::default(),
            pin: None,
            shield: Shield::default(),
            protection: None,
            caption: None,
            title: String::new(),
            open: false,
            title_bar: TitleBar::default(),
            thumbnails: false,
            strip: Strip::default(),
            thumbs_pending: false,
            shown_at: None,
            thumbs_wait: None,
            show_all: ShowAllBar::default(),
            asking_all: false,
            wants_all: false,
            hover: Over::Nothing,
            pressed_toggle: false,
            pressed_player: false,
            page_wheel: false,
            view_change: None,
            pan: None,
            drag_slop: DRAG_SLOP,
            text_lines: None,
        }
    }

    /// Windows' drag threshold in pixels: a press becomes a pan once the mouse moves further.
    pub fn set_drag_slop(&mut self, px: i32) {
        self.drag_slop = px.max(0);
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
        self.strip.clear();
        self.selection.clear();
        self.pan = None;
        self.text_lines = None;
        self.asking_all = false;
        self.wants_all = false;
        self.swapped = true;
        self.pressed_player = false;
        // The window sets it again for a document with pages.
        self.page_wheel = false;
        self.vp = self.vp.scrolled(0, 0).zoomed(1.0);
    }

    /// The same file again, changed on disk (a pinned window reloading). Keeps the scroll
    /// position and zoom; the next paint clamps them if the file got shorter. The window
    /// repaints.
    pub fn reload(&mut self, doc: Box<dyn Document>) {
        self.doc = doc;
        self.selection.clear();
        self.pan = None;
        self.text_lines = None;
        self.asking_all = false;
        self.wants_all = false;
    }

    /// True once, after "Show all" was chosen: the window opens the file again with every
    /// part (see [`ShownFile::show_all`](crate::shown::ShownFile::show_all)).
    pub fn take_show_all(&mut self) -> bool {
        std::mem::take(&mut self.wants_all)
    }

    /// A press on the "Show all" bar: the button reads the rest, or first asks when it may
    /// use more than [`show_all::ASK_OVER`]; "Cancel" puts the button back.
    fn press_show_all(&mut self, hit: show_all::Hit) {
        let Some(cost) = self.doc.show_all() else { return };
        match hit {
            show_all::Hit::ShowAll if self.asking_all || !cost.asks() => {
                self.asking_all = false;
                self.wants_all = true;
            }
            show_all::Hit::ShowAll => self.asking_all = true,
            show_all::Hit::Cancel => self.asking_all = false,
            show_all::Hit::Bar => {}
        }
    }

    /// Fill or Fit, from the settings, for the document just opened or swapped in. Not a
    /// choice to save. The window repaints.
    pub fn set_mode(&mut self, mode: ViewMode) {
        self.vp.mode = mode;
    }

    /// Whether a wheel notch turns a whole page, from the settings, for the document just
    /// opened or swapped in. Documents without pages scroll as before either way.
    pub fn set_page_wheel(&mut self, on: bool) {
        self.page_wheel = on;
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

    /// Scrolls so page `page` is at the top. True when it moved.
    fn go_to_page(&mut self, page: usize) -> bool {
        let Some(top) = self.doc.page_scroll(&self.vp, page) else { return false };
        let next = self.vp.scrolled(self.vp.scroll_x, top).clamped(self.extent);
        std::mem::replace(&mut self.vp, next) != next
    }

    /// The Fill/Fit choice made since the last call, for the window to save (view key, mode).
    pub fn take_view_change(&mut self) -> Option<(&'static str, ViewMode)> {
        self.view_change.take()
    }

    /// True if window point (`x`, `y`) is on the Fill / Fit toggle (the window shows an arrow).
    pub fn over_toggle(&self, x: i32, y: i32) -> bool {
        self.toggle.hit(x, y).is_some() || self.bar_hit(x, y) == Some(Button::View)
    }

    /// The title bar button at content point (`x`, `y`), if any.
    fn bar_hit(&self, x: i32, y: i32) -> Option<Button> {
        self.caption.and_then(|_| self.title_bar.hit(x, y))
    }

    /// Gives the Preview a title bar of its own (`Some`), or leaves the title to Windows or
    /// the host (`None`). With one, every point the window passes is in content coordinates:
    /// window y less the strip's height, so the strip lies at negative y. The window repaints.
    pub fn set_caption(&mut self, caption: Option<Caption>) {
        self.caption = caption.filter(|c| c.height > 0);
        if self.caption.is_none() {
            self.title_bar = TitleBar::default();
        }
    }

    /// Shows page thumbnails beside paged documents, or not. The window repaints.
    pub fn set_thumbnails(&mut self, on: bool) {
        self.thumbnails = on;
    }

    /// T: shows or hides the page thumbnails. The new choice, to save, when the document has
    /// pages (the window repaints); `None` for other documents (nothing changes).
    pub fn toggle_thumbnails(&mut self) -> Option<bool> {
        self.doc.page_count().filter(|&n| n >= 2)?;
        self.thumbnails = !self.thumbnails;
        Some(self.thumbnails)
    }

    /// The thumbnail strip's width, 0 when there is none: client x less this (and y less
    /// [`caption_height`](Self::caption_height)) is the content's point.
    pub fn strip_width(&self) -> i32 {
        self.strip.width()
    }

    /// True if content point (`x`, `y`) is on the thumbnail strip (the wheel scrolls it).
    pub fn over_strip(&self, x: i32, y: i32) -> bool {
        self.strip.on_strip(x, y)
    }

    /// A wheel turn over the thumbnail strip. True when it moved (the window repaints).
    pub fn wheel_strip(&mut self, notches: i32) -> bool {
        let ui = self.vp.zoomed(1.0);
        self.strip.wheel(notches, &ui)
    }

    /// Thumbnails were left blank last paint, to keep it quick: the window paints again once
    /// input is handled.
    pub fn thumbs_pending(&self) -> bool {
        self.thumbs_pending
    }

    /// Milliseconds until the strip's costly thumbnails may be drawn: paint again then.
    pub fn thumbs_wait(&self) -> Option<u32> {
        self.thumbs_wait
    }

    /// The title bar's height, 0 when the Preview has none.
    pub fn caption_height(&self) -> i32 {
        self.caption.map_or(0, |c| c.height)
    }

    /// The file's name for the title bar, and whether it offers Open. The window repaints.
    pub fn set_title(&mut self, title: &str, open: bool) {
        self.title = title.to_string();
        self.open = open;
    }

    /// True if content point (`x`, `y`) is on a button of the title bar (the window lets
    /// Windows handle the rest of the strip: dragging, the window menu, double-click).
    pub fn over_title_button(&self, x: i32, y: i32) -> bool {
        self.bar_hit(x, y).is_some()
    }

    /// True if content point (`x`, `y`) is on the title bar's Open button: a press there opens
    /// the file in its default app (the window does that).
    pub fn over_open(&self, x: i32, y: i32) -> bool {
        self.open && self.bar_hit(x, y) == Some(Button::Open)
    }

    /// Shows the Pin button, saying whether the window is pinned, or hides it (`None`).
    /// The window repaints.
    pub fn set_pinned(&mut self, pinned: Option<bool>) {
        self.pin = pinned;
    }

    /// Shows the shield saying how this Preview is protected, or hides it (`None`).
    pub fn set_protection(&mut self, protection: Option<Protection>) {
        self.protection = protection;
    }

    /// True if window point (`x`, `y`) is on the shield (a press there does nothing).
    pub fn over_shield(&self, x: i32, y: i32) -> bool {
        self.protection.is_some() && (self.shield.hit(x, y) || self.bar_hit(x, y) == Some(Button::Shield))
    }

    /// True if window point (`x`, `y`) is on the Pin button: a press there pins or unpins the
    /// window (the window does that, see [`press`](Self::press)).
    pub fn over_pin(&self, x: i32, y: i32) -> bool {
        self.pin.is_some() && (self.pin_button.hit(x, y) || self.bar_hit(x, y) == Some(Button::Pin))
    }

    /// True if window point (`x`, `y`) is on a button drawn over the content.
    fn over_button(&self, x: i32, y: i32) -> bool {
        self.over_toggle(x, y)
            || self.over_pin(x, y)
            || self.over_shield(x, y)
            || self.over_open(x, y)
            || self.strip.on_strip(x, y)
            || self.show_all.hit(x, y).is_some()
    }

    /// The mouse moved to (`x`, `y`) with no button down (or left the window: pass -1, -1).
    /// True when the toggle or the Pin button lights up or dims (the window repaints).
    pub fn hover(&mut self, x: i32, y: i32) -> bool {
        let over = if self.over_toggle(x, y) {
            Over::Toggle
        } else if self.over_pin(x, y) {
            Over::Pin
        } else if self.over_shield(x, y) {
            Over::Shield
        } else if self.over_open(x, y) {
            Over::Open
        } else if let Some(hit) = self.show_all.hit(x, y) {
            Over::ShowAll(hit)
        } else {
            Over::Nothing
        };
        std::mem::replace(&mut self.hover, over) != over
    }

    /// The monitor's DPI scale changed (or is first known). The window repaints.
    pub fn set_scale(&mut self, scale: f32) {
        self.vp = self.vp.scaled(scale);
    }

    /// One key press or wheel notch, by the last frame's steps. In Fit, Page Up and Page Down
    /// go to the previous and next page instead; with [page wheel](Self::set_page_wheel) on,
    /// so does each wheel notch (see [`wheel_page`](Self::wheel_page)). The window repaints.
    pub fn navigate(&mut self, nav: Nav) {
        if let Nav::Wheel(notches) = nav {
            if self.page_wheel && self.doc.page_at(&self.vp).is_some() {
                for _ in 0..notches.unsigned_abs().min(MAX_PAGE_NOTCHES) {
                    self.wheel_page(notches < 0);
                }
                return;
            }
        }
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

    /// One wheel notch with page wheel on: down goes to the top of the next page, up to the
    /// top of the previous one. A page taller than the window (Fill, or zoomed in) is first
    /// scrolled a window at a time to its end (down) or start (up), so no part of it is
    /// skipped; coming up onto such a page shows its end first.
    fn wheel_page(&mut self, down: bool) {
        let Some(page) = self.doc.page_at(&self.vp) else { return };
        let at = |p: usize| self.doc.page_scroll(&self.vp, p);
        let (y, h, step) = (self.vp.scroll_y, self.vp.height, self.steps.page_y.max(1));
        let top = at(page).unwrap_or(0);
        let next = at(page + 1);
        let to = if down {
            // The next page's top, or the end of the document after the last page.
            let next = next.unwrap_or(i32::MAX);
            if y.saturating_add(h) < next {
                // The rest of this page is below the window: show the next window of it,
                // stopping where the next page starts at the bottom edge.
                let rest = next.saturating_sub(h);
                if rest > y + 1 {
                    (y + step).min(rest)
                } else {
                    next
                }
            } else {
                next
            }
        } else if y > top + 1 {
            // Partway down this page: up a window, but not past its top.
            (y - step).max(top)
        } else {
            match page.checked_sub(1).and_then(at) {
                // The previous page's end in view, or its top if it fits.
                Some(prev) => top.saturating_sub(h).max(prev),
                None => 0,
            }
        };
        self.vp = self.vp.scrolled(self.vp.scroll_x, to).clamped(self.extent);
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
        self.click_with(x, y, false, false, measure)
    }

    /// [`click`](Self::click) with Ctrl and/or Shift held.
    fn click_with(&mut self, x: i32, y: i32, ctrl: bool, shift: bool, measure: &dyn Measure) -> bool {
        match self.tabs.hit(x, y) {
            Some(i) if i != self.doc.active_tab() && self.doc.select_tab(i) => {
                self.vp = self.vp.scrolled(0, 0);
                self.selection.clear();
                true
            }
            Some(_) => false,
            None => match self.doc.click_with(&self.vp, measure, x, y, ctrl, shift) {
                Some(vp) => {
                    self.vp = vp;
                    true
                }
                None => false,
            },
        }
    }

    /// A mouse press at client point (`x`, `y`): a sheet tab or a link as in [`click`](Self::click),
    /// the start of a pan where [`pans_from`](Self::pans_from) (off the text of a page or picture
    /// bigger than the window), otherwise the start of a cell or text selection (`extend`: Shift
    /// held, so the selection grows to here). True when the window repaints.
    ///
    /// A press on the Pin button changes nothing here: the window checks
    /// [`over_pin`](Self::over_pin) first and pins or unpins itself.
    pub fn press(&mut self, x: i32, y: i32, extend: bool, measure: &dyn Measure) -> bool {
        self.pressed_toggle = false;
        // Taken before the click: one that opens a player (a row of an archive) isn't on it yet.
        self.pressed_player = self.doc.stop_before_exit();
        if self.over_pin(x, y) || self.over_shield(x, y) || self.over_open(x, y) {
            self.pressed_toggle = true;
            return false;
        }
        if self.bar_hit(x, y) == Some(Button::View) {
            self.pressed_toggle = true;
            return self.toggle_view();
        }
        if self.strip.on_strip(x, y) {
            self.pressed_toggle = true;
            return self.strip.hit(x, y).is_some_and(|page| self.go_to_page(page));
        }
        if let Some(mode) = self.toggle.hit(x, y) {
            self.pressed_toggle = true;
            self.set_view(mode);
            return true;
        }
        if let Some(hit) = self.show_all.hit(x, y) {
            self.pressed_toggle = true;
            self.press_show_all(hit);
            return true;
        }
        if self.tabs.hit(x, y).is_some() || self.tabs.below(y) {
            return self.click(x, y, measure);
        }
        if self.click_with(x, y, false, extend, measure) {
            self.selection.clear();
            return true;
        }
        if !extend && self.pans_from(x, y, measure) {
            self.pan_press(x, y);
            let had = self.selection != Selection::None;
            self.selection.clear();
            return had;
        }
        self.selection.press(self.doc.as_mut(), &self.vp, x, y, extend, measure)
    }

    /// A middle-button press at client point (`x`, `y`), or a left press where
    /// [`pans_from`](Self::pans_from): the drag that follows moves the content with the mouse,
    /// once it is past the drag threshold. Ends with [`release`](Self::release).
    pub fn pan_press(&mut self, x: i32, y: i32) {
        self.pressed_toggle = false;
        self.pan = Some(Pan { from: (x, y), scroll: (self.vp.scroll_x, self.vp.scroll_y), moving: false });
    }

    /// Ctrl+press at (`x`, `y`): the drag that follows moves the content, over text and cells
    /// too. On the Fill / Fit toggle it is a plain press instead. True when the window repaints.
    pub fn ctrl_press(&mut self, x: i32, y: i32, measure: &dyn Measure) -> bool {
        if self.over_button(x, y) {
            return self.press(x, y, false, measure);
        }
        self.pressed_player = self.doc.stop_before_exit();
        // A row of an archive's listing: Ctrl+click picks it.
        if self.doc.clickable_at(&self.vp, measure, x, y) {
            return self.click_with(x, y, true, false, measure);
        }
        self.pan_press(x, y);
        false
    }

    /// The button went up (or the window lost the mouse): ends a pan.
    pub fn release(&mut self) {
        self.pan = None;
    }

    /// True while a press is moving the content, not selecting (the window does not scroll at
    /// the edges then).
    pub fn panning(&self) -> bool {
        self.pan.is_some()
    }

    /// True if a left press at (`x`, `y`) would move the content: on a page or picture (the
    /// documents with Fill / Fit) bigger than the window, and not on a line of text.
    pub fn pans_from(&mut self, x: i32, y: i32, measure: &dyn Measure) -> bool {
        self.doc.view_key().is_some()
            && self.can_pan()
            && !self.over_button(x, y)
            && !self.on_text(x, y, measure)
    }

    /// The content is bigger than the window, one way or the other.
    fn can_pan(&self) -> bool {
        self.extent.width > self.vp.width || self.extent.height > self.vp.height
    }

    /// True if window point (`x`, `y`) is on a line of selectable text.
    fn on_text(&mut self, x: i32, y: i32, measure: &dyn Measure) -> bool {
        if self.doc.selectable().kind() != Kind::Text {
            return false;
        }
        let vp = Viewport { cells: None, ..self.vp };
        if self.text_lines.as_ref().is_none_or(|(at, _)| *at != vp) {
            let tvp = vp.text();
            let frame = self.doc.view(&tvp, measure);
            let lines = TextLayer::new(&frame, &tvp, measure).line_boxes();
            self.text_lines = Some((vp, lines));
        }
        let pad = self.vp.px(4);
        let lines = self.text_lines.as_ref().map(|(_, l)| l.as_slice()).unwrap_or_default();
        lines.iter().any(|r| r.x - pad <= x && x < r.right() + pad && r.y <= y && y < r.bottom())
    }

    /// What the mouse looks like at window point (`x`, `y`), `ctrl` held or not.
    pub fn pointer(&mut self, x: i32, y: i32, ctrl: bool, measure: &dyn Measure) -> Pointer {
        if self.pan.is_some() {
            Pointer::Grab
        } else if self.over_button(x, y) || self.doc.clickable_at(&self.vp, measure, x, y) {
            Pointer::Arrow
        } else if ctrl && self.can_pan() {
            Pointer::Hand
        } else if self.pans_from(x, y, measure) {
            Pointer::Hand
        } else if self.selects() == Kind::Text {
            Pointer::Text
        } else {
            Pointer::Arrow
        }
    }

    /// The mouse at (`x`, `y`) during a pan: the content follows it. True when it moved.
    fn pan_to(&mut self, x: i32, y: i32) -> bool {
        let Some(pan) = self.pan.as_mut() else { return false };
        let (dx, dy) = (x - pan.from.0, y - pan.from.1);
        if !pan.moving && dx.abs() <= self.drag_slop && dy.abs() <= self.drag_slop {
            return false;
        }
        pan.moving = true;
        let (sx, sy) = (pan.scroll.0.saturating_sub(dx), pan.scroll.1.saturating_sub(dy));
        let next = self.vp.scrolled(sx, sy).clamped(self.extent);
        std::mem::replace(&mut self.vp, next) != next
    }

    /// The mouse moved to client point (`x`, `y`) with the button down, maybe outside the
    /// window: during a pan the content follows it; otherwise the selection does, kept inside
    /// the window and above the tab strip. True when the window repaints.
    pub fn drag(&mut self, x: i32, y: i32, measure: &dyn Measure) -> bool {
        if self.pan.is_some() {
            return self.pan_to(x, y);
        }
        if self.pressed_toggle {
            return false;
        }
        // A drag the document took (a media preview's volume slider).
        if self.doc.drag(&self.vp, x, y) {
            return true;
        }
        let bottom = match self.tabs.tab_rect(0).or_else(|| self.tabs.tab_rect(self.doc.active_tab())) {
            Some(r) => r.y.min(self.vp.height),
            None => self.vp.height,
        };
        self.selection.drag(self.doc.as_mut(), &self.vp, x, y, bottom, measure)
    }

    /// A volume the user set on the document since the last call (see
    /// [`Document::take_volume`]), for the window to save.
    pub fn take_volume(&mut self) -> Option<u8> {
        self.doc.take_volume()
    }

    /// A double-click at client point (`x`, `y`): selects the word there, or on an audio or
    /// video player is a second click. True when the window repaints.
    pub fn double_click(&mut self, x: i32, y: i32, measure: &dyn Measure) -> bool {
        // The second click of a quick double-click on the toggle.
        if let Some(mode) = self.toggle.hit(x, y) {
            return self.set_view(mode);
        }
        // The second click of a quick double-click on Pin or Show all does nothing more.
        if self.strip.on_strip(x, y) {
            return false;
        }
        if self.bar_hit(x, y).is_some() {
            // Each click on the title bar's Fill / Fit flips it; the second one comes here.
            return self.bar_hit(x, y) == Some(Button::View) && self.toggle_view();
        }
        if self.over_pin(x, y) || self.over_shield(x, y) || self.show_all.hit(x, y).is_some() {
            return false;
        }
        if self.pressed_player {
            // Play, pause and the speaker answer every click, however quick.
            return self.click_with(x, y, false, false, measure);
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

    /// Draws the thumbnail strip at the end of `frame`, the thumbnail of `current` outlined.
    /// A first paint draws blanks; later ones draw thumbnails until [`THUMB_BUDGET_MS`] is
    /// spent (one at least), then blanks. True when a blank is left, to draw next paint.
    fn draw_strip(&mut self, frame: &mut Frame, current: Option<usize>, first: bool, measure: &dyn Measure) -> bool {
        let ui = self.vp.zoomed(1.0);
        let dark = theme::is_dark();
        let (bg, edge, blank) = if dark {
            (Color::hex(0x262626), Color::hex(0x3A3A3A), Color::hex(0x4A4A4A))
        } else {
            (Color::hex(0xDDDDDD), Color::hex(0xC4C4C4), Color::hex(0xF4F4F4))
        };
        let accent = if dark { Color::hex(0x4CC2FF) } else { Color::hex(0x0067C0) };
        let w = self.strip.width();
        frame.fill(Rect::new(-w, 0, w, self.vp.height), bg);
        frame.fill(Rect::new(-ui.px(1), 0, ui.px(1), self.vp.height), edge);
        let started = std::time::Instant::now();
        let mut pending = false;
        let mut drew = 0;
        for &(page, r) in self.strip.slots() {
            let b = ui.px(2);
            if Some(page) == current {
                frame.fill(Rect::new(r.x - 2 * b, r.y - 2 * b, r.w + 4 * b, r.h + 4 * b), accent);
            }
            // A costly thumbnail (a TIFF page's decode) outlasts the budget, so those come one per
            // paint, while ones already cached still draw for free.
            let late = drew > 0 && started.elapsed().as_millis() >= THUMB_BUDGET_MS;
            if first || late {
                frame.fill(r, blank);
                pending = true;
            } else {
                self.doc.draw_thumbnail(frame, page, r, measure);
                drew += 1;
            }
        }
        pending
    }

    /// The frame to draw in a `width` x `height` client area. Keeps the scroll position inside
    /// the content (e.g. after a resize): when the first answer says it is out of range, the
    /// document is asked again at the clamped position, so it is viewed once or twice.
    pub fn paint(&mut self, width: i32, height: i32, measure: &dyn Measure) -> (Frame, PaintKind) {
        let caption = self.caption;
        let bar_h = caption.map_or(0, |c| c.height);
        let ui = self.vp.zoomed(1.0);
        let pages = self.doc.page_count().filter(|_| self.thumbnails);
        let strip_w = Strip::width_for(&ui, width, pages);
        self.vp.width = width - strip_w;
        self.vp.height = (height - bar_h).max(0);
        page_stack::set_label(caption.is_none());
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
            Some(_) if caption.is_none() => ViewToggle::place(&self.vp),
            _ => ViewToggle::default(),
        };
        self.toggle.draw(&mut frame, &self.vp, self.vp.mode, self.hover == Over::Toggle);
        self.pin_button = match self.pin {
            Some(_) if caption.is_none() => PinButton::place(&self.vp, self.toggle.left()),
            _ => PinButton::default(),
        };
        self.shield = match self.protection {
            Some(_) if caption.is_none() => Shield::place(&self.vp, self.pin_button.left().or(self.toggle.left())),
            _ => Shield::default(),
        };
        self.show_all = match self.doc.show_all() {
            Some(cost) => {
                // Above a workbook's sheet tabs.
                let bottom = self.tabs.tab_rect(0).map_or(self.vp.height, |r| r.y.min(self.vp.height));
                let hover = match self.hover {
                    Over::ShowAll(hit) => Some(hit),
                    _ => None,
                };
                ShowAllBar::draw(&mut frame, &self.vp, bottom, cost, self.asking_all, hover, measure)
            }
            None => ShowAllBar::default(),
        };
        // Drawn last, so its hint lies over the toggle too.
        self.pin_button.draw(&mut frame, &self.vp, self.pin == Some(true), self.hover == Over::Pin, measure);
        if let Some(p) = &self.protection {
            self.shield.draw(&mut frame, &self.vp, p, self.hover == Over::Shield, measure);
        }
        // Thumbnails are left blank in a first paint (of the window or of a new file), so the
        // page shows as soon as it would without them.
        let first = !self.painted || self.swapped;
        if first || self.shown_at.is_none() {
            self.shown_at = Some(std::time::Instant::now());
        }
        self.thumbs_pending = false;
        self.thumbs_wait = None;
        if strip_w > 0 {
            let current = self.doc.page_at(&self.vp);
            let doc = &self.doc;
            self.strip.layout(&ui, strip_w, self.vp.height, pages.unwrap_or(0), current, |i| doc.page_shape(i));
            let costly = self.doc.thumbnails_costly();
            let open_ms = self.shown_at.map_or(0, |t| t.elapsed().as_millis() as u64);
            let waiting = costly && open_ms < COSTLY_THUMB_WAIT_MS;
            if waiting {
                self.thumbs_wait = Some((COSTLY_THUMB_WAIT_MS - open_ms) as u32);
            }
            let pending = self.draw_strip(&mut frame, current, first || waiting, measure);
            self.thumbs_pending = pending && !waiting;
        } else {
            self.strip.clear();
        }
        if caption.is_some() || strip_w > 0 {
            // The selection's highlight is drawn after every item: keep it off the title bar
            // and the thumbnails.
            frame.marks.retain_mut(|m| {
                if m.y < 0 {
                    m.h += m.y;
                    m.y = 0;
                }
                if m.x < 0 {
                    m.w += m.x;
                    m.x = 0;
                }
                m.h > 0 && m.w > 0
            });
        }
        if let Some(caption) = caption {
            let hover = match self.hover {
                Over::Toggle => Some(Button::View),
                Over::Pin => Some(Button::Pin),
                Over::Shield => Some(Button::Shield),
                Over::Open => Some(Button::Open),
                _ => None,
            };
            let page = self.doc.page_at(&self.vp).zip(self.doc.page_count());
            let content = Content {
                title: &self.title,
                page,
                view: self.doc.view_key().map(|_| self.vp.mode),
                pinned: self.pin,
                protection: self.protection.as_ref(),
                open: self.open,
                hover,
            };
            self.title_bar = TitleBar::draw(&mut frame, &self.vp, -strip_w, caption, &content, measure);
        }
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
