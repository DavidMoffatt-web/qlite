//! The buttons qlite draws on a Preview: Pin, Open, the shield, Fill / Fit, line wrap, "Show all"
//! and the page thumbnails. One place decides where they go (in the window's own title bar, or over the
//! content's corner when Windows or a host has the title bar), which one the mouse is on, and
//! which count the second of two quick clicks.
//!
//! [`Preview::press`](crate::preview::Preview::press) asks [`Buttons::at`] first for every kind
//! of click, so a new button is an entry in [`Hit`] and nothing in the window. Sheet tabs and a
//! media preview's controls belong to their documents.

use crate::documents::pin_button::PinButton;
use crate::documents::shield::{Protection, Shield};
use crate::documents::show_all::{self, AllCost, ShowAllBar};
use crate::documents::thumb_strip::Strip;
use crate::documents::title_bar::{Button, Caption, Content, TitleBar};
use crate::documents::toggle::{ViewToggle, WrapButton};
use crate::documents::{Frame, Measure, ViewMode, Viewport};

/// The button under a point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Pin,
    Open,
    /// Only says how the Preview is protected: a press does nothing.
    Shield,
    /// Fill / Fit: the half for one mode, or the title bar's single button that flips them.
    View(Option<ViewMode>),
    /// Long lines wrap, or run past the window's edge.
    Wrap,
    ShowAll(show_all::Hit),
    /// The thumbnail strip, on this page's thumbnail or between them.
    Strip(Option<usize>),
}

impl Hit {
    /// True if the second of two quick clicks counts as another press. Only Fill / Fit and
    /// line wrap go back and forth; a second click on the rest would undo the first or answer a question
    /// the user hasn't read.
    pub fn takes_second_click(self) -> bool {
        matches!(self, Hit::View(_) | Hit::Wrap)
    }

    /// What lights up under the mouse: both halves of Fill / Fit together, thumbnails not at all.
    fn lit(self) -> Option<Hit> {
        match self {
            Hit::View(_) => Some(Hit::View(None)),
            Hit::Strip(_) => None,
            other => Some(other),
        }
    }
}

/// The buttons' state: what the window offers, and where each was last drawn.
#[derive(Default)]
pub(crate) struct Buttons {
    /// Whether this window is pinned, or `None` for no Pin button (tests, bench runs).
    pub pin: Option<bool>,
    /// How this Preview is protected, or `None` for no shield (tests, bench runs).
    pub protection: Option<Protection>,
    /// The window's own title bar, or `None` when the window has Windows' (or none: hosted).
    caption: Option<Caption>,
    /// The file's name, for the title bar.
    pub title: String,
    /// Whether the title bar offers Open (in the file's default app).
    pub open: bool,
    /// The strip of page thumbnails, as last drawn.
    pub strip: Strip,
    title_bar: TitleBar,
    toggle: ViewToggle,
    wrap_button: WrapButton,
    pin_button: PinButton,
    shield: Shield,
    show_all: ShowAllBar,
    /// "Show all" was clicked on something costly: the bar asks before reading the rest.
    asking_all: bool,
    /// Which button the mouse is over, lit while it is.
    hover: Option<Hit>,
}

impl Buttons {
    pub fn set_caption(&mut self, caption: Option<Caption>) {
        self.caption = caption.filter(|c| c.height > 0);
        if self.caption.is_none() {
            self.title_bar = TitleBar::default();
        }
    }

    pub fn caption(&self) -> Option<Caption> {
        self.caption
    }

    /// Another document, or the same file read again: "Show all" is offered afresh.
    pub fn forget_question(&mut self) {
        self.asking_all = false;
    }

    /// The button at content point (`x`, `y`), wherever it is drawn.
    pub fn at(&self, x: i32, y: i32) -> Option<Hit> {
        self.in_title_bar(x, y).or_else(|| self.over_content(x, y))
    }

    /// The title bar button at content point (`x`, `y`).
    pub fn in_title_bar(&self, x: i32, y: i32) -> Option<Hit> {
        self.caption?;
        match self.title_bar.hit(x, y)? {
            Button::Pin => self.pin.map(|_| Hit::Pin),
            Button::Open => self.open.then_some(Hit::Open),
            Button::Shield => self.protection.as_ref().map(|_| Hit::Shield),
            Button::View => Some(Hit::View(None)),
            Button::Wrap => Some(Hit::Wrap),
        }
    }

    fn over_content(&self, x: i32, y: i32) -> Option<Hit> {
        if let Some(mode) = self.toggle.hit(x, y) {
            Some(Hit::View(Some(mode)))
        } else if self.wrap_button.hit(x, y) {
            Some(Hit::Wrap)
        } else if self.pin.is_some() && self.pin_button.hit(x, y) {
            Some(Hit::Pin)
        } else if self.protection.is_some() && self.shield.hit(x, y) {
            Some(Hit::Shield)
        } else if self.strip.on_strip(x, y) {
            Some(Hit::Strip(self.strip.hit(x, y)))
        } else {
            self.show_all.hit(x, y).map(Hit::ShowAll)
        }
    }

    /// The mouse is at (`x`, `y`). True when a button lights up or dims.
    pub fn hover(&mut self, x: i32, y: i32) -> bool {
        let over = self.at(x, y).and_then(Hit::lit);
        std::mem::replace(&mut self.hover, over) != over
    }

    /// A press on the "Show all" bar, for a document whose rest costs `cost`: true to read the
    /// rest now. Past [`show_all::ASK_OVER`] the first press asks; "Cancel" puts the button back.
    pub fn press_show_all(&mut self, hit: show_all::Hit, cost: AllCost) -> bool {
        match hit {
            show_all::Hit::ShowAll => {
                let go = self.asking_all || !cost.asks();
                self.asking_all = !go;
                go
            }
            show_all::Hit::Cancel => {
                self.asking_all = false;
                false
            }
            show_all::Hit::Bar => false,
        }
    }

    /// Places and draws the buttons that lie over the content: "Show all" (`cost`, its bottom
    /// edge at `bottom`), and without a title bar of the window's own the rest too. `view` is
    /// the document's sizing, for one with Fill / Fit, and `wrap` whether its lines wrap, for one
    /// with that choice (none has both).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_over_content(&mut self, f: &mut Frame, vp: &Viewport, view: Option<ViewMode>, wrap: Option<bool>, cost: Option<AllCost>, bottom: i32, measure: &dyn Measure) {
        let corner = self.caption.is_none();
        self.toggle = if corner && view.is_some() { ViewToggle::place(vp) } else { ViewToggle::default() };
        self.wrap_button = if corner && wrap.is_some() { WrapButton::place(vp) } else { WrapButton::default() };
        let taken = self.toggle.left().or(self.wrap_button.left());
        self.pin_button = if corner && self.pin.is_some() { PinButton::place(vp, taken) } else { PinButton::default() };
        self.shield = if corner && self.protection.is_some() {
            Shield::place(vp, self.pin_button.left().or(taken))
        } else {
            Shield::default()
        };
        self.toggle.draw(f, vp, vp.mode, self.hover == Some(Hit::View(None)));
        self.wrap_button.draw(f, vp, wrap == Some(true), self.hover == Some(Hit::Wrap));
        self.show_all = match cost {
            Some(cost) => {
                let hover = match self.hover {
                    Some(Hit::ShowAll(hit)) => Some(hit),
                    _ => None,
                };
                ShowAllBar::draw(f, vp, bottom, cost, self.asking_all, hover, measure)
            }
            None => ShowAllBar::default(),
        };
        // Drawn last, so their hints lie over the toggle too.
        self.pin_button.draw(f, vp, self.pin == Some(true), self.hover == Some(Hit::Pin), measure);
        if let Some(p) = &self.protection {
            self.shield.draw(f, vp, p, self.hover == Some(Hit::Shield), measure);
        }
    }

    /// Draws the window's own title bar, if it has one, from content column `left`, with the
    /// `page` counter (page at the top, pages).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_title_bar(&mut self, f: &mut Frame, vp: &Viewport, left: i32, view: Option<ViewMode>, wrap: Option<bool>, page: Option<(usize, usize)>, measure: &dyn Measure) {
        let Some(caption) = self.caption else { return };
        let hover = match self.hover {
            Some(Hit::View(_)) => Some(Button::View),
            Some(Hit::Wrap) => Some(Button::Wrap),
            Some(Hit::Pin) => Some(Button::Pin),
            Some(Hit::Shield) => Some(Button::Shield),
            Some(Hit::Open) => Some(Button::Open),
            _ => None,
        };
        let content = Content { title: &self.title, page, view, wrap, pinned: self.pin, protection: self.protection.as_ref(), open: self.open, hover };
        self.title_bar = TitleBar::draw(f, vp, left, caption, &content, measure);
    }
}
