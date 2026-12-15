//! The Document for every format that reads as one scrolling column (a **Flow document**):
//! Word, RTF, ODT, Markdown, contact and calendar cards.
//!
//! A format parses its file into [`Flowed`] blocks within a [`Budget`](super::Budget) and
//! hands them over with a [`PictureSource`] that knows how its picture keys name bytes in the
//! file. Everything else (layout, drawing, text selection, `busy`, `capped`) lives here.

use super::{Flowed, FlowView};
use crate::documents::{ooxml::Package, theme::{self, Palette}, Host, Document, Frame, Measure, Viewport};

/// Margins at 96 dpi, zoom 1.
const MARGIN_X: i32 = 28;
const MARGIN_Y: i32 = 20;

/// Where a flow document's pictures come from: the encoded bytes of the picture its parser
/// named `key`, read only when the picture first scrolls into view. Each format owns its key
/// convention ("pic:3", a zip part name, a file path).
pub trait PictureSource {
    fn load(&mut self, key: &str) -> Option<Vec<u8>>;
}

/// For documents without pictures: every key is missing (drawn as a placeholder).
pub struct NoPictures;

impl PictureSource for NoPictures {
    fn load(&mut self, _key: &str) -> Option<Vec<u8>> {
        None
    }
}

/// Zip packages (docx, odt) name pictures by part.
impl PictureSource for Package {
    fn load(&mut self, key: &str) -> Option<Vec<u8>> {
        self.read(key)
    }
}

/// Parses a plain flow document's file again in a palette's colours (see [`FlowDocument::plain`]).
pub type Reparse<P> = fn(&P, &Palette) -> Option<Flowed>;

/// A flow document: parsed blocks laid out a screen at a time, with pictures from `P`.
pub struct FlowDocument<P> {
    kind: &'static str,
    flow: FlowView,
    capped: bool,
    /// What "Show all" would cost, when it is offered.
    offer: Option<crate::documents::show_all::AllCost>,
    pictures: P,
    /// Plain content only: how to parse the file again when the theme changes.
    reparse: Option<Reparse<P>>,
}

impl<P: PictureSource> FlowDocument<P> {
    /// An authored page (Word, RTF, ODT): drawn in the light palette in both modes. `bg`
    /// wakes the window as pictures finish decoding.
    pub fn new(kind: &'static str, flowed: Flowed, pictures: P, bg: Host) -> Self {
        let flow = FlowView::new(flowed.blocks, Palette::LIGHT, MARGIN_X, MARGIN_Y, bg);
        FlowDocument { kind, flow, capped: flowed.capped, offer: flowed.offer, pictures, reparse: None }
    }

    /// Plain content (Markdown, cards): `flowed` was parsed in `pal`, this thread's palette.
    /// Its colours are fixed when it is parsed, so when the theme changes the next view
    /// parses the file again with `reparse` (or, if that fails, keeps the old blocks and
    /// changes only the paper, text and rules).
    pub fn plain(kind: &'static str, flowed: Flowed, pal: Palette, pictures: P, reparse: Reparse<P>, bg: Host) -> Self {
        let flow = FlowView::new(flowed.blocks, pal, MARGIN_X, MARGIN_Y, bg);
        FlowDocument { kind, flow, capped: flowed.capped, offer: flowed.offer, pictures, reparse: Some(reparse) }
    }

    /// Parses again if this thread's palette is not the one the blocks were made in.
    fn follow_theme(&mut self) {
        let Some(reparse) = self.reparse else { return };
        let pal = theme::palette();
        if self.flow.palette() == pal {
            return;
        }
        let flowed = reparse(&self.pictures, &pal);
        if let Some(f) = &flowed {
            self.capped = f.capped;
        }
        self.flow.restyle(pal, flowed.map(|f| f.blocks));
    }
}

impl<P: PictureSource + 'static> FlowDocument<P> {
    /// [`new`](Self::new), boxed as a format's `open` returns it.
    pub fn boxed(kind: &'static str, flowed: Flowed, pictures: P, bg: Host) -> Box<dyn Document> {
        Box::new(Self::new(kind, flowed, pictures, bg))
    }

    /// [`plain`](Self::plain), boxed.
    pub fn plain_boxed(kind: &'static str, flowed: Flowed, pal: Palette, pictures: P, reparse: Reparse<P>, bg: Host) -> Box<dyn Document> {
        Box::new(Self::plain(kind, flowed, pal, pictures, reparse, bg))
    }
}

impl<P: PictureSource> Document for FlowDocument<P> {
    fn kind(&self) -> &'static str {
        self.kind
    }

    fn view(&mut self, vp: &Viewport, m: &dyn Measure) -> Frame {
        self.follow_theme();
        let FlowDocument { flow, pictures, .. } = self;
        flow.view(vp, m, &mut |key| pictures.load(key))
    }

    fn busy(&self) -> bool {
        self.flow.busy()
    }

    fn capped(&self) -> bool {
        self.capped
    }

    fn show_all(&self) -> Option<crate::documents::show_all::AllCost> {
        self.offer.filter(|_| self.capped)
    }
}
