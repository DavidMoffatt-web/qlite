//! A Preview's state between window messages: the document on show, where the window is
//! looking, and what the last frame said about steps, extent and tabs. Platform-free.
//!
//! The Win32 window (`src/win/viewer.rs`) decodes its messages into the calls below, repaints
//! when they ask it to, and draws the [`Frame`] that [`Preview::paint`] returns. File I/O,
//! timing, debug records and the bench report stay in the window.

use std::time::Instant;

use crate::documents::select::{Kind, Selection, TextLayer};
use crate::documents::shield::Protection;
use crate::documents::title_bar::Caption;
use crate::documents::page_stack;
use crate::documents::thumb_pacing::{Pacing, Repaint};
use crate::documents::thumb_strip::Strip;
use crate::documents::{theme, Color};
use crate::preview_buttons::Buttons;
use crate::scrollbar::Scrollbars;
pub use crate::preview_buttons::Hit;
use crate::documents::{view_with_tabs, Document, Frame, Measure, Nav, Rect, Size, Steps, TabStrip, ViewMode, Viewport};

/// How the left button was pressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Click {
    Plain,
    /// Shift held: a selection grows to here.
    Shift,
    /// Ctrl held (Shift or not): the drag that follows moves the content.
    Ctrl,
    /// The second of two quick clicks.
    Double,
}

/// What a press asks the window to do. The Preview has done its own part already.
#[must_use]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    Nothing,
    Repaint,
    /// Pin or unpin the window.
    Pin,
    /// Open the file in its default app.
    Open,
    /// Fill or Fit was chosen: repaint, and save it for this view key.
    SaveView(&'static str, ViewMode),
    /// Line wrap was switched on or off: repaint, and save it.
    SaveWrap(bool),
    /// Open the file again with every part (see [`ShownFile::show_all`](crate::shown::ShownFile::show_all)).
    ShowAll,
    /// A file inside the shown one was opened, or left again: repaint, with that document's
    /// saved view (see [`ShownFile::apply_view_settings`](crate::shown::ShownFile::apply_view_settings))
    /// and its name as the title.
    NewFront,
}

impl Press {
    fn repaint_if(yes: bool) -> Press {
        if yes { Press::Repaint } else { Press::Nothing }
    }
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
    /// Another document came to the front since the last paint (a file opened from an archive,
    /// or Back): its thumbnails wait like a new file's.
    new_front: bool,
    /// The Preview selection (text or cells), see [`select`](crate::documents::select).
    selection: Selection,
    /// Pin, Open, the shield, Fill / Fit, "Show all" and the thumbnail strip. With the window's
    /// own title bar the content starts below it, and the page counter is drawn there.
    buttons: Buttons,
    scrollbars: Scrollbars,
    /// Whether paged documents show page thumbnails (the setting, or T).
    thumbnails: bool,
    /// Which thumbnails a paint draws and which wait for a later one.
    pacing: Pacing,
    /// The last press was on a button: a drag from there selects nothing.
    pressed_button: bool,
    /// The last press was on an audio or video player: a quick second one is a click too.
    pressed_player: bool,
    /// A wheel notch turns a whole page (`[wheel_turns_pages]`), for documents with pages.
    page_wheel: bool,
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
            new_front: false,
            selection: Selection::None,
            buttons: Buttons::default(),
            scrollbars: Scrollbars::default(),
            thumbnails: false,
            pacing: Pacing::default(),
            pressed_button: false,
            pressed_player: false,
            page_wheel: false,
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
        self.buttons.strip.clear();
        self.selection.clear();
        self.pan = None;
        self.scrollbars.let_go();
        self.text_lines = None;
        self.buttons.forget_question();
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
        self.scrollbars.let_go();
        self.text_lines = None;
        self.buttons.forget_question();
    }

    /// Fill or Fit, from the settings, for the document just opened or swapped in. Not a
    /// choice to save. The window repaints.
    pub fn set_mode(&mut self, mode: ViewMode) {
        self.vp.mode = mode;
    }

    /// [`set_mode`](Self::set_mode) for the file on show, opened again: a new mode keeps the
    /// page at the top of the window in view, as the toggle does.
    pub fn follow_mode(&mut self, mode: ViewMode) {
        // Nothing to save: the settings already say so.
        let _ = self.set_view(mode);
    }

    /// Whether a wheel notch turns a whole page, from the settings, for the document just
    /// opened or swapped in. Documents without pages scroll as before either way.
    pub fn set_page_wheel(&mut self, on: bool) {
        self.page_wheel = on;
    }

    /// F, or a click on Fill / Fit: switches between them, in a document that has them.
    pub fn toggle_view(&mut self) -> Press {
        self.set_view(self.vp.mode.other())
    }

    /// Switches to `mode` at zoom 1, keeping the page at the top of the window in view.
    fn set_view(&mut self, mode: ViewMode) -> Press {
        let Some(key) = self.doc.view_key() else { return Press::Nothing };
        if mode == self.vp.mode {
            return Press::Nothing;
        }
        let page = self.doc.page_at(&self.vp);
        self.vp = self.vp.zoomed(1.0);
        self.vp.mode = mode;
        let top = page.and_then(|p| self.doc.page_scroll(&self.vp, p)).unwrap_or(0);
        self.vp = self.vp.scrolled(0, top);
        self.selection = Selection::None;
        Press::SaveView(key, mode)
    }

    /// Whether long lines wrap, from the settings, for the document just opened or swapped in.
    /// Not a choice to save. The window repaints.
    pub fn set_wrap(&mut self, on: bool) {
        // What can't do without wrapping is never asked to, nor is text inside it (an email's
        // attachment).
        self.vp.wrap = on || !self.doc.can_wrap();
    }

    /// [`set_wrap`](Self::set_wrap) for the file on show, about to be opened again: the line at
    /// the top of the window stays there.
    pub fn follow_wrap(&mut self, on: bool) {
        if self.doc.can_wrap() && on != self.vp.wrap {
            // Nothing to save: the settings already say so.
            let _ = self.toggle_wrap();
        }
    }

    /// W, or a click on the wrap button: wraps long lines or lets them run past the window's
    /// edge, in a document that can do both. The line at the top of the window stays there.
    pub fn toggle_wrap(&mut self) -> Press {
        if !self.doc.can_wrap() {
            return Press::Nothing;
        }
        let on = !self.vp.wrap;
        let top = self.doc.wrap_scroll(&self.vp, on).unwrap_or(0);
        self.vp = self.vp.scrolled(0, top);
        self.vp.wrap = on;
        self.selection = Selection::None;
        Press::SaveWrap(on)
    }

    /// Scrolls so page `page` is at the top. True when it moved.
    fn go_to_page(&mut self, page: usize) -> bool {
        let Some(top) = self.doc.page_scroll(&self.vp, page) else { return false };
        let next = self.vp.scrolled(self.vp.scroll_x, top).clamped(self.extent);
        std::mem::replace(&mut self.vp, next) != next
    }

    /// The button at content point (`x`, `y`), wherever it is drawn.
    pub fn button_at(&self, x: i32, y: i32) -> Option<Hit> {
        self.buttons.at(x, y)
    }

    /// Gives the Preview a title bar of its own (`Some`), or leaves the title to Windows or
    /// the host (`None`). With one, every point the window passes is in content coordinates:
    /// window y less the strip's height, so the strip lies at negative y. The window repaints.
    pub fn set_caption(&mut self, caption: Option<Caption>) {
        self.buttons.set_caption(caption);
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
        self.buttons.strip.width()
    }

    /// True if content point (`x`, `y`) is on the thumbnail strip (the wheel scrolls it).
    pub fn over_strip(&self, x: i32, y: i32) -> bool {
        matches!(self.button_at(x, y), Some(Hit::Strip(_)))
    }

    /// A wheel turn over the thumbnail strip. True when it moved (the window repaints).
    pub fn wheel_strip(&mut self, notches: i32) -> bool {
        let ui = self.vp.zoomed(1.0);
        self.buttons.strip.wheel(notches, &ui)
    }

    /// After a paint: when the window paints again by itself, for more of the document near the
    /// view (an email's attachments), a player's clock, or thumbnails left blank.
    pub fn repaint(&self) -> Repaint {
        let loading = if self.doc.busy() { Repaint::Now } else { Repaint::No };
        let clock = self.doc.repaint_after().map_or(Repaint::No, Repaint::In);
        loading.sooner(clock).sooner(self.pacing.repaint())
    }

    /// The title bar's height, 0 when the Preview has none.
    pub fn caption_height(&self) -> i32 {
        self.buttons.caption().map_or(0, |c| c.height)
    }

    /// The file's name for the title bar, and whether it offers Open. The window repaints.
    pub fn set_title(&mut self, title: &str, open: bool) {
        self.buttons.title = title.to_string();
        self.buttons.open = open;
    }

    /// True if content point (`x`, `y`) is on a button of the title bar (the window lets
    /// Windows handle the rest of the strip: dragging, the window menu, double-click).
    pub fn over_title_button(&self, x: i32, y: i32) -> bool {
        self.buttons.in_title_bar(x, y).is_some()
    }

    /// Shows the Pin button, saying whether the window is pinned, or hides it (`None`).
    /// The window repaints.
    pub fn set_pinned(&mut self, pinned: Option<bool>) {
        self.buttons.pin = pinned;
    }

    /// Shows the shield saying how this Preview is protected, or hides it (`None`).
    pub fn set_protection(&mut self, protection: Option<Protection>) {
        self.buttons.protection = protection;
    }

    /// The mouse moved to (`x`, `y`) with no button down (or left the window: pass -1, -1).
    /// True when a button lights up or dims (the window repaints).
    pub fn hover(&mut self, x: i32, y: i32) -> bool {
        let bar = self.scrollbars.hover(x, y);
        self.buttons.hover(x, y) || bar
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
            None => {
                let before = self.doc.inside_path();
                let to = self.doc.click_with(&self.vp, measure, x, y, ctrl, shift);
                if self.doc.inside_path() != before {
                    self.front_moved();
                }
                self.vp = to.unwrap_or(self.vp);
                to.is_some()
            }
        }
    }

    /// The click opened a file from an archive, or went back: nothing of the document that
    /// was in front is left.
    fn front_moved(&mut self) {
        self.buttons.strip.clear();
        self.buttons.forget_question();
        self.selection.clear();
        self.scrollbars.let_go();
        self.text_lines = None;
        // The second click of a quick double-click on Back isn't one on the listing's row there.
        self.pressed_player = false;
        self.new_front = true;
    }

    /// A left press at client point (`x`, `y`), and what it asks of the window. A button answers
    /// every kind of click alike, except that most ignore a [second click](Hit::takes_second_click).
    /// On a scrollbar it takes hold of the thumb. Off both it is a sheet tab or a link as in [`click`](Self::click), the start of a
    /// pan where [`pans_from`](Self::pans_from) (off the text of a page or picture bigger than
    /// the window), otherwise the start of a cell or text selection. With Ctrl the pan starts
    /// over text and cells too; a double-click selects the word,
    /// or on an audio or video player is a second click.
    pub fn press(&mut self, x: i32, y: i32, click: Click, measure: &dyn Measure) -> Press {
        let button = self.button_at(x, y);
        self.pressed_button = button.is_some();
        if click != Click::Double {
            // Taken before the click: one that opens a player (a row of an archive) isn't on it yet.
            self.pressed_player = self.doc.stop_before_exit();
        }
        if let Some(hit) = button {
            return if click == Click::Double && !hit.takes_second_click() { Press::Nothing } else { self.press_button(hit) };
        }
        if let Some(to) = self.scrollbars.press(&self.vp, x, y) {
            self.vp = to.clamped(self.extent);
            return Press::Repaint;
        }
        let repaint = match click {
            Click::Plain => self.press_content(x, y, false, measure),
            Click::Shift => self.press_content(x, y, true, measure),
            Click::Ctrl => self.ctrl_press_content(x, y, measure),
            // Play, pause and the speaker answer every click, however quick.
            Click::Double if self.pressed_player => self.click_with(x, y, false, false, measure),
            Click::Double => self.selection.double_click(self.doc.as_mut(), &self.vp, x, y, measure),
        };
        // Still set from a press before it if nothing was painted between: said twice is harmless.
        if repaint && self.new_front { Press::NewFront } else { Press::repaint_if(repaint) }
    }

    fn press_button(&mut self, hit: Hit) -> Press {
        match hit {
            Hit::Pin => Press::Pin,
            Hit::Open => Press::Open,
            Hit::Shield => Press::Nothing,
            Hit::View(Some(mode)) => self.set_view(mode),
            Hit::View(None) => self.toggle_view(),
            Hit::Wrap => self.toggle_wrap(),
            Hit::Strip(page) => Press::repaint_if(page.is_some_and(|p| self.go_to_page(p))),
            Hit::ShowAll(hit) => match self.doc.show_all() {
                Some(cost) if self.buttons.press_show_all(hit, cost) => {
                    // A file open from an archive opens again in its place; any other is the
                    // window's to open.
                    if self.doc.show_all_here() {
                        self.selection.clear();
                        self.text_lines = None;
                        Press::Repaint
                    } else {
                        Press::ShowAll
                    }
                }
                _ => Press::Repaint,
            },
        }
    }

    /// A press off the buttons, `extend` with Shift held. True when the window repaints.
    fn press_content(&mut self, x: i32, y: i32, extend: bool, measure: &dyn Measure) -> bool {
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
        self.pressed_button = false;
        self.scrollbars.let_go();
        self.pan = Some(Pan { from: (x, y), scroll: (self.vp.scroll_x, self.vp.scroll_y), moving: false });
    }

    /// A Ctrl+press off the buttons: the drag that follows moves the content, over text and
    /// cells too. True when the window repaints.
    fn ctrl_press_content(&mut self, x: i32, y: i32, measure: &dyn Measure) -> bool {
        // A row of an archive's listing: Ctrl+click picks it.
        if self.doc.clickable_at(&self.vp, measure, x, y) {
            return self.click_with(x, y, true, false, measure);
        }
        self.pan_press(x, y);
        false
    }

    /// The button went up (or the window lost the mouse): ends a pan, or a scrollbar's drag.
    /// True when the window repaints.
    pub fn release(&mut self) -> bool {
        self.pan = None;
        self.scrollbars.release()
    }

    /// True while a press is moving the content (a pan, or a scrollbar's drag), not selecting
    /// (the window does not scroll at the edges then).
    pub fn panning(&self) -> bool {
        self.pan.is_some() || self.scrollbars.held()
    }

    /// True if a left press at (`x`, `y`) would move the content: on a page or picture (the
    /// documents with Fill / Fit) bigger than the window, and not on a line of text.
    pub fn pans_from(&mut self, x: i32, y: i32, measure: &dyn Measure) -> bool {
        self.doc.view_key().is_some()
            && self.can_pan()
            && self.button_at(x, y).is_none()
            && !self.scrollbars.over(x, y)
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
        } else if self.scrollbars.held() || self.scrollbars.over(x, y) || self.button_at(x, y).is_some() || self.doc.clickable_at(&self.vp, measure, x, y) {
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
        if let Some(to) = self.scrollbars.drag(&self.vp, x, y) {
            let next = to.clamped(self.extent);
            return std::mem::replace(&mut self.vp, next) != next;
        }
        if self.pressed_button {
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
        if self.pressed_button {
            return;
        }
        self.vp = self.vp.scrolled(self.vp.scroll_x, self.vp.scroll_y.saturating_add(dy)).clamped(self.extent);
    }

    /// Draws the thumbnail strip at the end of `frame`, the thumbnail of `current` outlined,
    /// and blanks for those the pacing leaves to a later paint.
    fn draw_strip(&mut self, frame: &mut Frame, current: Option<usize>, measure: &dyn Measure, clock: &dyn Fn() -> Instant) {
        let ui = self.vp.zoomed(1.0);
        let dark = theme::is_dark();
        let (bg, edge, blank) = if dark {
            (Color::hex(0x262626), Color::hex(0x3A3A3A), Color::hex(0x4A4A4A))
        } else {
            (Color::hex(0xDDDDDD), Color::hex(0xC4C4C4), Color::hex(0xF4F4F4))
        };
        let accent = if dark { Color::hex(0x4CC2FF) } else { Color::hex(0x0067C0) };
        let w = self.buttons.strip.width();
        frame.fill(Rect::new(-w, 0, w, self.vp.height), bg);
        frame.fill(Rect::new(-ui.px(1), 0, ui.px(1), self.vp.height), edge);
        for &(page, r) in self.buttons.strip.slots() {
            let b = ui.px(2);
            if Some(page) == current {
                frame.fill(Rect::new(r.x - 2 * b, r.y - 2 * b, r.w + 4 * b, r.h + 4 * b), accent);
            }
            if self.pacing.draw(clock()) {
                self.doc.draw_thumbnail(frame, page, r, measure);
            } else {
                frame.fill(r, blank);
            }
        }
    }

    /// The frame to draw in a `width` x `height` client area. Keeps the scroll position inside
    /// the content (e.g. after a resize): when the first answer says it is out of range, the
    /// document is asked again at the clamped position, so it is viewed once or twice.
    pub fn paint(&mut self, width: i32, height: i32, measure: &dyn Measure) -> (Frame, PaintKind) {
        self.paint_by(width, height, measure, &Instant::now)
    }

    /// [`paint`](Self::paint) with the time from `clock`, so tests can pace the thumbnails.
    pub fn paint_by(&mut self, width: i32, height: i32, measure: &dyn Measure, clock: &dyn Fn() -> Instant) -> (Frame, PaintKind) {
        let caption = self.buttons.caption();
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
        let view = self.doc.view_key().map(|_| self.vp.mode);
        let wrap = self.doc.can_wrap().then_some(self.vp.wrap);
        // "Show all" goes above a workbook's sheet tabs.
        let bottom = self.tabs.tab_rect(0).map_or(self.vp.height, |r| r.y.min(self.vp.height));
        self.scrollbars.draw(&mut frame, &self.vp, self.extent, bottom);
        self.buttons.draw_over_content(&mut frame, &self.vp, view, wrap, self.doc.show_all(), bottom, measure);
        // Thumbnails are left blank in a first paint (of the window or of a new file), so the
        // page shows as soon as it would without them.
        let first = !self.painted || self.swapped || self.new_front;
        self.pacing.begin(clock(), first, self.doc.thumbnails_costly());
        if strip_w > 0 {
            let current = self.doc.page_at(&self.vp);
            let doc = &self.doc;
            self.buttons.strip.layout(&ui, strip_w, self.vp.height, pages.unwrap_or(0), current, |i| doc.page_shape(i));
            self.draw_strip(&mut frame, current, measure, clock);
        } else {
            self.buttons.strip.clear();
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
        if caption.is_some() {
            let page = self.doc.page_at(&self.vp).zip(self.doc.page_count());
            self.buttons.draw_title_bar(&mut frame, &self.vp, -strip_w, view, wrap, page, measure);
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
        self.new_front = false;
        (frame, kind)
    }
}
