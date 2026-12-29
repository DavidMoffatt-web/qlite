//! How flowing text looks: run formatting layered from styles, the fonts and colours formats
//! name, and the labelled box drawn for anything not rendered.

use crate::documents::{theme::Palette, Align, Color, Family, Frame, Rect, TextStyle};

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

/// The biggest text drawn, in pixels: several screens tall. A file can ask for any size at all.
const BIGGEST_TEXT: i32 = 1 << 14;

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
        self.text_style_in(factor, DEFAULT_COLOR)
    }

    /// [`text_style`](Self::text_style), with `text` for a run that has no colour of its own.
    pub fn text_style_in(&self, factor: f32, text: Color) -> TextStyle {
        let pt = self.size_pt.unwrap_or(DEFAULT_PT);
        TextStyle {
            size: ((pt * 96.0 / 72.0 * factor).round() as i32).clamp(1, BIGGEST_TEXT),
            family: self.family.unwrap_or_default(),
            bold: self.bold.unwrap_or(false),
            italic: self.italic.unwrap_or(false),
            underline: self.underline.unwrap_or(false),
            color: self.color.unwrap_or(text),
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

/// Draws a labelled box standing in for something that is not rendered (a chart, SmartArt,
/// an embedded object, a picture that could not be decoded): a grey frame with `label`
/// centred in it, `style` giving its size, in `pal`'s placeholder colours.
pub fn placeholder(f: &mut Frame, rect: Rect, label: &str, style: TextStyle, pal: &Palette) {
    f.fill(rect, pal.edge);
    if rect.w > 2 && rect.h > 2 {
        f.fill(Rect::new(rect.x + 1, rect.y + 1, rect.w - 2, rect.h - 2), pal.placeholder_fill);
    }
    let style = TextStyle { color: pal.placeholder_text, align: Align::Center, ..style };
    let lh = (style.size * 5 / 4).max(1).min(rect.h);
    f.text(Rect::new(rect.x, rect.y + (rect.h - lh) / 2, rect.w, lh), label, style);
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
