//! The Document for every format that reads as one scrolling column (a **Flow document**):
//! Word, RTF, ODT, Markdown, contact and calendar cards.
//!
//! A format parses its file into [`Flowed`] blocks within a [`Budget`](super::Budget) and
//! hands them over with a [`PictureSource`] that knows how its picture keys name bytes in the
//! file. Everything else (layout, drawing, text selection, `busy`, `capped`) lives here.

use super::{Flowed, FlowView};
use crate::documents::{ooxml::Package, Color, Document, Frame, Measure, Viewport};

const BG: Color = Color::WHITE;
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

/// A flow document: parsed blocks laid out a screen at a time, with pictures from `P`.
pub struct FlowDocument<P> {
    kind: &'static str,
    flow: FlowView,
    capped: bool,
    pictures: P,
}

impl<P: PictureSource> FlowDocument<P> {
    pub fn new(kind: &'static str, flowed: Flowed, pictures: P) -> Self {
        FlowDocument { kind, flow: FlowView::new(flowed.blocks, BG, MARGIN_X, MARGIN_Y), capped: flowed.capped, pictures }
    }
}

impl<P: PictureSource + 'static> FlowDocument<P> {
    /// [`new`](Self::new), boxed as a format's `open` returns it.
    pub fn boxed(kind: &'static str, flowed: Flowed, pictures: P) -> Box<dyn Document> {
        Box::new(Self::new(kind, flowed, pictures))
    }
}

impl<P: PictureSource> Document for FlowDocument<P> {
    fn kind(&self) -> &'static str {
        self.kind
    }

    /// Markdown and the cards are the reader's text, not an author's page: they go dark with
    /// the theme. Word, RTF and ODT keep their paper.
    fn themed(&self) -> bool {
        matches!(self.kind, "markdown" | "ics" | "vcf")
    }

    fn view(&mut self, vp: &Viewport, m: &dyn Measure) -> Frame {
        let FlowDocument { flow, pictures, .. } = self;
        flow.view(vp, m, &mut |key| pictures.load(key))
    }

    fn busy(&self) -> bool {
        self.flow.busy()
    }

    fn capped(&self) -> bool {
        self.capped
    }
}
