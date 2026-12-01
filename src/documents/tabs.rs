//! The tab strip along the bottom of the window, for documents with [`tabs`](Document::tabs)
//! (a workbook's sheets). The window calls [`view_with_tabs`] instead of
//! [`Document::view`] and hit-tests clicks with the returned [`TabStrip`].

use super::{theme, Align, Color, Document, Frame, Measure, Rect, TextStyle, Viewport};

// Metrics at 96 dpi, zoom 1 (the strip does not zoom with the content).
const STRIP_H: i32 = 26;
const PAD_X: i32 = 12;
const FONT: i32 = 12;

const STRIP_BG: Color = Color::hex(0xE4E4E4);
const TAB_BG: Color = Color::hex(0xF4F4F4);
const ACTIVE_BG: Color = Color::WHITE;
const EDGE: Color = Color::hex(0xB8B8B8);
const ACTIVE_TEXT: Color = Color::hex(0x1E6B35);

/// Where the tabs were drawn, for hit-testing clicks. Empty for documents without tabs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TabStrip {
    tabs: Vec<Rect>,
}

impl TabStrip {
    /// The tab under window point (`x`, `y`), if any.
    pub fn hit(&self, x: i32, y: i32) -> Option<usize> {
        self.tabs.iter().position(|r| x >= r.x && x < r.right() && y >= r.y && y < r.bottom())
    }

    /// True if window row `y` is on the strip (or below it), outside the content.
    pub fn below(&self, y: i32) -> bool {
        self.tabs.first().is_some_and(|r| y >= r.y)
    }

    /// Where tab `index` was drawn; `None` if the document has no such tab or it is off-screen.
    pub fn tab_rect(&self, index: usize) -> Option<Rect> {
        self.tabs.get(index).copied().filter(|r| r.w > 0)
    }
}

/// The document's frame for `vp` with its tab strip along the bottom. The content is laid
/// out in the space above the strip, and the extent grows by the strip's height so the last
/// row can scroll into view. Documents without tabs get exactly [`Document::view`].
pub fn view_with_tabs(doc: &mut dyn Document, vp: &Viewport, measure: &dyn Measure) -> (Frame, TabStrip) {
    let names = doc.tabs();
    if names.is_empty() {
        return (theme::view_themed(doc, vp, measure), TabStrip::default());
    }
    let unzoomed = Viewport { zoom: 1.0, ..*vp };
    let strip_h = unzoomed.px(STRIP_H).min(vp.height);
    let above = Viewport { height: vp.height - strip_h, ..*vp };
    let mut frame = theme::view_themed(doc, &above, measure);
    frame.extent.height += strip_h;
    let first = frame.items.len();

    let top = vp.height - strip_h;
    let style = TextStyle::sized(unzoomed.px(FONT));
    let pad = unzoomed.px(PAD_X);
    frame.fill(Rect::new(0, top, vp.width, strip_h), STRIP_BG);
    frame.fill(Rect::new(0, top, vp.width, 1), EDGE);

    let active = doc.active_tab();
    let mut x = unzoomed.px(4);
    let mut tabs = Vec::with_capacity(names.len());
    for (i, name) in names.iter().enumerate() {
        let w = measure.text_width(name, &style) + 2 * pad;
        // Tabs past the right edge are not drawn and cannot be clicked.
        if x >= vp.width {
            tabs.push(Rect::new(x, top, 0, strip_h));
            continue;
        }
        let r = Rect::new(x, top, w, strip_h);
        let is_active = i == active;
        frame.fill(r, if is_active { ACTIVE_BG } else { TAB_BG });
        frame.fill(Rect::new(r.right(), top, 1, strip_h), EDGE);
        let text_style = TextStyle {
            bold: is_active,
            align: Align::Center,
            color: if is_active { ACTIVE_TEXT } else { style.color },
            ..style
        };
        let text_h = measure.line_height(&style);
        frame.text(Rect::new(r.x, top + (strip_h - text_h) / 2, r.w, text_h), name.clone(), text_style);
        tabs.push(r);
        x += w + 1;
    }
    // The strip is the window's own: dark in dark mode whatever the sheet looks like.
    theme::ink_items(&mut frame.items[first..]);
    (frame, TabStrip { tabs })
}
