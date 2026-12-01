//! How flowing text looks: run formatting layered from styles, the fonts and colours formats
//! name, picture decoding, and the labelled box drawn for anything not rendered.

use std::{collections::HashMap, sync::Arc};

use crate::documents::{image, Align, Bitmap, Color, Family, Frame, Rect, Size, TextStyle};

/// Run formatting, every field optional so styles can be layered: a run's own properties over
/// its character style over its paragraph style over the document defaults ([`RunStyle::over`]).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RunStyle {
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub underline: Option<bool>,
    /// Font size in points.
    pub size_pt: Option<f32>,
    pub color: Option<Color>,
    pub family: Option<Family>,
}

/// Body text size when nothing says otherwise.
pub const DEFAULT_PT: f32 = 11.0;
pub const DEFAULT_COLOR: Color = Color::hex(0x202020);

impl RunStyle {
    /// `self`, with anything it leaves unset taken from `base`.
    pub fn over(self, base: RunStyle) -> RunStyle {
        RunStyle {
            bold: self.bold.or(base.bold),
            italic: self.italic.or(base.italic),
            underline: self.underline.or(base.underline),
            size_pt: self.size_pt.or(base.size_pt),
            color: self.color.or(base.color),
            family: self.family.or(base.family),
        }
    }

    /// The style to draw with, `factor` being zoom times DPI scale ([`Viewport::factor`](crate::documents::Viewport::factor)).
    pub fn text_style(&self, factor: f32) -> TextStyle {
        let pt = self.size_pt.unwrap_or(DEFAULT_PT);
        TextStyle {
            size: ((pt * 96.0 / 72.0 * factor).round() as i32).max(1),
            family: self.family.unwrap_or_default(),
            bold: self.bold.unwrap_or(false),
            italic: self.italic.unwrap_or(false),
            underline: self.underline.unwrap_or(false),
            color: self.color.unwrap_or(DEFAULT_COLOR),
            ..TextStyle::default()
        }
    }
}

/// A colour written as RRGGBB hex ("auto" and anything else unreadable is `None`).
pub fn hex_color(v: &str) -> Option<Color> {
    (v.len() == 6).then(|| u32::from_str_radix(v, 16).ok()).flatten().map(Color::hex)
}

/// The drawing family closest to a font name.
pub fn family_for(font: &str) -> Family {
    let f = font.to_ascii_lowercase();
    const MONO: [&str; 6] = ["courier", "consolas", "mono", "lucida console", "menlo", "code"];
    const SERIF: [&str; 8] = ["times", "cambria", "georgia", "garamond", "book antiqua", "palatino", "serif", "baskerville"];
    if MONO.iter().any(|m| f.contains(m)) {
        Family::Mono
    } else if SERIF.iter().any(|s| f.contains(s)) && !f.contains("sans") {
        Family::Serif
    } else {
        Family::Sans
    }
}

pub const PLACEHOLDER_BORDER: Color = Color::hex(0xB8B8B8);
pub const PLACEHOLDER_FILL: Color = Color::hex(0xF2F2F2);
pub const PLACEHOLDER_TEXT: Color = Color::hex(0x606060);

/// Draws a labelled box standing in for something that is not rendered (a chart, SmartArt,
/// an embedded object, a picture that could not be decoded): a grey frame with `label`
/// centred in it, `style` giving its size.
pub fn placeholder(f: &mut Frame, rect: Rect, label: &str, style: TextStyle) {
    f.fill(rect, PLACEHOLDER_BORDER);
    if rect.w > 2 && rect.h > 2 {
        f.fill(Rect::new(rect.x + 1, rect.y + 1, rect.w - 2, rect.h - 2), PLACEHOLDER_FILL);
    }
    let style = TextStyle { color: PLACEHOLDER_TEXT, align: Align::Center, ..style };
    let lh = (style.size * 5 / 4).max(1).min(rect.h);
    f.text(Rect::new(rect.x, rect.y + (rect.h - lh) / 2, rect.w, lh), label, style);
}

/// Decoded pictures of one document, by key, decoded on first use at the size asked for.
#[derive(Default)]
pub struct Pictures {
    slots: HashMap<String, Slot>,
}

enum Slot {
    Ready(Size, Arc<Bitmap>),
    Failed,
}

impl Pictures {
    /// Picture `name` decoded to fit `size`, its encoded bytes fetched by `load` only when a
    /// decode is needed. `None` if it cannot be (no codec, corrupt, missing): draw a
    /// [`placeholder`] instead. A failure is remembered; a size change decodes again.
    pub fn get(
        &mut self,
        name: &str,
        size: Size,
        bg: Color,
        load: impl FnOnce() -> Option<Vec<u8>>,
    ) -> Option<Arc<Bitmap>> {
        match self.slots.get(name) {
            Some(Slot::Failed) => return None,
            Some(Slot::Ready(s, b)) if *s == size => return Some(b.clone()),
            _ => {}
        }
        let slot = match load().ok_or(()).and_then(|bytes| image::decode_bytes(&bytes, size, bg).map_err(|_| ())) {
            Ok(b) => Slot::Ready(size, Arc::new(b)),
            Err(()) => Slot::Failed,
        };
        let out = match &slot {
            Slot::Ready(_, b) => Some(b.clone()),
            Slot::Failed => None,
        };
        self.slots.insert(name.to_string(), slot);
        out
    }

    /// Drops decoded pixels (keeps failures), e.g. after a relayout.
    pub fn clear(&mut self) {
        self.slots.retain(|_, s| matches!(s, Slot::Failed));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_styles_layer() {
        let base = RunStyle { bold: Some(true), size_pt: Some(14.0), ..Default::default() };
        let run = RunStyle { bold: Some(false), italic: Some(true), ..Default::default() };
        let s = run.over(base);
        assert_eq!((s.bold, s.italic, s.size_pt), (Some(false), Some(true), Some(14.0)));
        // 12pt at 96 dpi is 16 px; doubled by zoom.
        assert_eq!(RunStyle { size_pt: Some(12.0), ..Default::default() }.text_style(2.0).size, 32);
    }
}
