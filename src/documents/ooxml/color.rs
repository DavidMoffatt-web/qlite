//! Office colours, shared by pptx and xlsx: the theme's colour scheme, plain colours
//! (`srgbClr`, `sysClr`, `prstClr`), DrawingML's colour changes (`lumMod`, `tint`...) and
//! SpreadsheetML's `tint`.
//!
//! All of this runs once while a file opens; nothing here is kept per frame. A [`Scheme`] is
//! twelve colours inline, so copying it per slide master costs no allocation.

use super::Node;
use crate::documents::Color;

/// A colour in the theme's scheme, in the order `a:clrScheme` lists them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Dk1,
    Lt1,
    Dk2,
    Lt2,
    Accent1,
    Accent2,
    Accent3,
    Accent4,
    Accent5,
    Accent6,
    Hlink,
    FolHlink,
}

const SLOTS: [(Slot, &str); 12] = [
    (Slot::Dk1, "dk1"),
    (Slot::Lt1, "lt1"),
    (Slot::Dk2, "dk2"),
    (Slot::Lt2, "lt2"),
    (Slot::Accent1, "accent1"),
    (Slot::Accent2, "accent2"),
    (Slot::Accent3, "accent3"),
    (Slot::Accent4, "accent4"),
    (Slot::Accent5, "accent5"),
    (Slot::Accent6, "accent6"),
    (Slot::Hlink, "hlink"),
    (Slot::FolHlink, "folHlink"),
];

impl Slot {
    /// The slot a scheme element is named after (`accent1`, `dk2`...).
    pub fn by_name(name: &str) -> Option<Slot> {
        SLOTS.iter().find(|(_, n)| *n == name).map(|(s, _)| *s)
    }

    /// The slot a cell style's `theme="n"` means. Excel numbers the light colour of each
    /// pair first (`0` is lt1, `1` is dk1), then the accents and links in scheme order.
    pub fn xlsx(index: usize) -> Option<Slot> {
        let i = match index {
            0 => 1,
            1 => 0,
            2 => 3,
            3 => 2,
            i => i,
        };
        SLOTS.get(i).map(|(s, _)| *s)
    }
}

/// The theme's twelve scheme colours; a colour the theme does not give is `None`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Scheme([Option<Color>; 12]);

impl Scheme {
    /// The scheme in a theme part (`a:theme`), or an empty one when it has none.
    pub fn parse(theme: &Node) -> Scheme {
        let mut s = Scheme::default();
        if let Some(scheme) = theme.find("clrScheme") {
            for c in scheme.elems() {
                if let Some(slot) = Slot::by_name(&c.name) {
                    s.0[slot as usize] = c.elems().find_map(plain);
                }
            }
        }
        s
    }

    pub fn get(&self, slot: Slot) -> Option<Color> {
        self.0[slot as usize]
    }

    /// True when the theme gave no colours at all (no theme part, or no scheme in it).
    pub fn is_empty(&self) -> bool {
        self.0.iter().all(Option::is_none)
    }
}

/// A colour that needs no theme: `srgbClr`, `sysClr` (its last known value) or `prstClr`.
pub fn plain(n: &Node) -> Option<Color> {
    match n.name.as_str() {
        "srgbClr" => hex(n.attr("val")?),
        "sysClr" => hex(n.attr("lastClr")?),
        "prstClr" => preset(n.attr("val")?),
        _ => None,
    }
}

/// RRGGBB, or AARRGGBB as SpreadsheetML writes it (the alpha is dropped).
pub fn hex(v: &str) -> Option<Color> {
    if v.len() != 6 && v.len() != 8 {
        return None;
    }
    let v = v.get(v.len() - 6..)?;
    u32::from_str_radix(v, 16).ok().map(Color::hex)
}

/// `base` with the DrawingML colour changes inside `n` applied in order: `lumMod`, `lumOff`
/// and `satMod` in HSL, `tint` towards white and `shade` towards black. Alpha is ignored.
pub fn transformed(base: Color, n: &Node) -> Color {
    let mut c = base;
    for t in n.elems() {
        let Some(v) = t.int("val").map(|v| v as f64 / 100_000.0) else { continue };
        match t.name.as_str() {
            "lumMod" | "lumOff" | "satMod" => {
                let (h, mut s, mut l) = to_hsl(c);
                match t.name.as_str() {
                    "lumMod" => l *= v,
                    "lumOff" => l += v,
                    _ => s *= v,
                }
                c = from_hsl(h, s.clamp(0.0, 1.0), l.clamp(0.0, 1.0));
            }
            // Towards white by (1 - v), and towards black by (1 - v).
            "tint" => c = mix(c, Color::WHITE, 1.0 - v.clamp(0.0, 1.0)),
            "shade" => c = mix(c, Color::BLACK, 1.0 - v.clamp(0.0, 1.0)),
            _ => {}
        }
    }
    c
}

/// SpreadsheetML's `tint` (-1 to 1): HSL lightness moved towards black (negative) or white
/// (positive) by that fraction.
pub fn tinted(c: Color, tint: f64) -> Color {
    if tint == 0.0 {
        return c;
    }
    let tint = tint.clamp(-1.0, 1.0);
    let (h, s, l) = to_hsl(c);
    let l = if tint < 0.0 { l * (1.0 + tint) } else { l * (1.0 - tint) + tint };
    from_hsl(h, s, l.clamp(0.0, 1.0))
}

/// `a` moved towards `b` by `t` (0 to 1).
pub fn mix(a: Color, b: Color, t: f64) -> Color {
    let m = |x: u8, y: u8| (x as f64 + (y as f64 - x as f64) * t).round().clamp(0.0, 255.0) as u8;
    Color { r: m(a.r, b.r), g: m(a.g, b.g), b: m(a.b, b.b) }
}

/// Hue, saturation and lightness, each 0 to 1.
fn to_hsl(c: Color) -> (f64, f64, f64) {
    let [r, g, b] = [c.r, c.g, c.b].map(|v| v as f64 / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let l = (max + min) / 2.0;
    if max == min {
        return (0.0, 0.0, l);
    }
    let d = max - min;
    let s = if l > 0.5 { d / (2.0 - max - min) } else { d / (max + min) };
    let h = if max == r {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h / 6.0, s, l)
}

fn from_hsl(h: f64, s: f64, l: f64) -> Color {
    let ch = |v: f64| (v * 255.0).round().clamp(0.0, 255.0) as u8;
    if s == 0.0 {
        return Color { r: ch(l), g: ch(l), b: ch(l) };
    }
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    let hue = |mut t: f64| {
        t = t.rem_euclid(1.0);
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    Color { r: ch(hue(h + 1.0 / 3.0)), g: ch(hue(h)), b: ch(hue(h - 1.0 / 3.0)) }
}

/// A DrawingML preset colour (`prstClr val="..."`). The names are the CSS colour names in
/// camel case, plus short forms: `dk` for dark, `lt` for light and `med` for medium.
pub fn preset(name: &str) -> Option<Color> {
    if name.len() > 24 {
        return None;
    }
    let lower = name.to_ascii_lowercase();
    let full = if let Some(rest) = lower.strip_prefix("dk") {
        format!("dark{rest}")
    } else if let Some(rest) = lower.strip_prefix("lt") {
        format!("light{rest}")
    } else if let (Some(rest), false) = (lower.strip_prefix("med"), lower.starts_with("medium")) {
        format!("medium{rest}")
    } else {
        lower
    };
    PRESETS.binary_search_by(|(n, _)| (*n).cmp(full.as_str())).ok().map(|i| Color::hex(PRESETS[i].1))
}

/// The CSS colour names, sorted for binary search.
const PRESETS: [(&str, u32); 148] = [
    ("aliceblue", 0xF0F8FF),
    ("antiquewhite", 0xFAEBD7),
    ("aqua", 0x00FFFF),
    ("aquamarine", 0x7FFFD4),
    ("azure", 0xF0FFFF),
    ("beige", 0xF5F5DC),
    ("bisque", 0xFFE4C4),
    ("black", 0x000000),
    ("blanchedalmond", 0xFFEBCD),
    ("blue", 0x0000FF),
    ("blueviolet", 0x8A2BE2),
    ("brown", 0xA52A2A),
    ("burlywood", 0xDEB887),
    ("cadetblue", 0x5F9EA0),
    ("chartreuse", 0x7FFF00),
    ("chocolate", 0xD2691E),
    ("coral", 0xFF7F50),
    ("cornflowerblue", 0x6495ED),
    ("cornsilk", 0xFFF8DC),
    ("crimson", 0xDC143C),
    ("cyan", 0x00FFFF),
    ("darkblue", 0x00008B),
    ("darkcyan", 0x008B8B),
    ("darkgoldenrod", 0xB8860B),
    ("darkgray", 0xA9A9A9),
    ("darkgreen", 0x006400),
    ("darkgrey", 0xA9A9A9),
    ("darkkhaki", 0xBDB76B),
    ("darkmagenta", 0x8B008B),
    ("darkolivegreen", 0x556B2F),
    ("darkorange", 0xFF8C00),
    ("darkorchid", 0x9932CC),
    ("darkred", 0x8B0000),
    ("darksalmon", 0xE9967A),
    ("darkseagreen", 0x8FBC8F),
    ("darkslateblue", 0x483D8B),
    ("darkslategray", 0x2F4F4F),
    ("darkslategrey", 0x2F4F4F),
    ("darkturquoise", 0x00CED1),
    ("darkviolet", 0x9400D3),
    ("deeppink", 0xFF1493),
    ("deepskyblue", 0x00BFFF),
    ("dimgray", 0x696969),
    ("dimgrey", 0x696969),
    ("dodgerblue", 0x1E90FF),
    ("firebrick", 0xB22222),
    ("floralwhite", 0xFFFAF0),
    ("forestgreen", 0x228B22),
    ("fuchsia", 0xFF00FF),
    ("gainsboro", 0xDCDCDC),
    ("ghostwhite", 0xF8F8FF),
    ("gold", 0xFFD700),
    ("goldenrod", 0xDAA520),
    ("gray", 0x808080),
    ("green", 0x008000),
    ("greenyellow", 0xADFF2F),
    ("grey", 0x808080),
    ("honeydew", 0xF0FFF0),
    ("hotpink", 0xFF69B4),
    ("indianred", 0xCD5C5C),
    ("indigo", 0x4B0082),
    ("ivory", 0xFFFFF0),
    ("khaki", 0xF0E68C),
    ("lavender", 0xE6E6FA),
    ("lavenderblush", 0xFFF0F5),
    ("lawngreen", 0x7CFC00),
    ("lemonchiffon", 0xFFFACD),
    ("lightblue", 0xADD8E6),
    ("lightcoral", 0xF08080),
    ("lightcyan", 0xE0FFFF),
    ("lightgoldenrodyellow", 0xFAFAD2),
    ("lightgray", 0xD3D3D3),
    ("lightgreen", 0x90EE90),
    ("lightgrey", 0xD3D3D3),
    ("lightpink", 0xFFB6C1),
    ("lightsalmon", 0xFFA07A),
    ("lightseagreen", 0x20B2AA),
    ("lightskyblue", 0x87CEFA),
    ("lightslategray", 0x778899),
    ("lightslategrey", 0x778899),
    ("lightsteelblue", 0xB0C4DE),
    ("lightyellow", 0xFFFFE0),
    ("lime", 0x00FF00),
    ("limegreen", 0x32CD32),
    ("linen", 0xFAF0E6),
    ("magenta", 0xFF00FF),
    ("maroon", 0x800000),
    ("mediumaquamarine", 0x66CDAA),
    ("mediumblue", 0x0000CD),
    ("mediumorchid", 0xBA55D3),
    ("mediumpurple", 0x9370DB),
    ("mediumseagreen", 0x3CB371),
    ("mediumslateblue", 0x7B68EE),
    ("mediumspringgreen", 0x00FA9A),
    ("mediumturquoise", 0x48D1CC),
    ("mediumvioletred", 0xC71585),
    ("midnightblue", 0x191970),
    ("mintcream", 0xF5FFFA),
    ("mistyrose", 0xFFE4E1),
    ("moccasin", 0xFFE4B5),
    ("navajowhite", 0xFFDEAD),
    ("navy", 0x000080),
    ("oldlace", 0xFDF5E6),
    ("olive", 0x808000),
    ("olivedrab", 0x6B8E23),
    ("orange", 0xFFA500),
    ("orangered", 0xFF4500),
    ("orchid", 0xDA70D6),
    ("palegoldenrod", 0xEEE8AA),
    ("palegreen", 0x98FB98),
    ("paleturquoise", 0xAFEEEE),
    ("palevioletred", 0xDB7093),
    ("papayawhip", 0xFFEFD5),
    ("peachpuff", 0xFFDAB9),
    ("peru", 0xCD853F),
    ("pink", 0xFFC0CB),
    ("plum", 0xDDA0DD),
    ("powderblue", 0xB0E0E6),
    ("purple", 0x800080),
    ("rebeccapurple", 0x663399),
    ("red", 0xFF0000),
    ("rosybrown", 0xBC8F8F),
    ("royalblue", 0x4169E1),
    ("saddlebrown", 0x8B4513),
    ("salmon", 0xFA8072),
    ("sandybrown", 0xF4A460),
    ("seagreen", 0x2E8B57),
    ("seashell", 0xFFF5EE),
    ("sienna", 0xA0522D),
    ("silver", 0xC0C0C0),
    ("skyblue", 0x87CEEB),
    ("slateblue", 0x6A5ACD),
    ("slategray", 0x708090),
    ("slategrey", 0x708090),
    ("snow", 0xFFFAFA),
    ("springgreen", 0x00FF7F),
    ("steelblue", 0x4682B4),
    ("tan", 0xD2B48C),
    ("teal", 0x008080),
    ("thistle", 0xD8BFD8),
    ("tomato", 0xFF6347),
    ("turquoise", 0x40E0D0),
    ("violet", 0xEE82EE),
    ("wheat", 0xF5DEB3),
    ("white", 0xFFFFFF),
    ("whitesmoke", 0xF5F5F5),
    ("yellow", 0xFFFF00),
    ("yellowgreen", 0x9ACD32),
];

#[cfg(test)]
mod tests {
    use super::*;

    /// Excel's tint as xlsx_formats computed it before this module, kept to pin the change.
    fn old_tinted(c: Color, tint: f64) -> Color {
        let (r, g, b) = (c.r as f64 / 255.0, c.g as f64 / 255.0, c.b as f64 / 255.0);
        let (max, min) = (r.max(g).max(b), r.min(g).min(b));
        let l = (max + min) / 2.0;
        let d = max - min;
        let s = if d == 0.0 { 0.0 } else { d / (1.0 - (2.0 * l - 1.0).abs()) };
        let hue = if d == 0.0 {
            0.0
        } else if max == r {
            ((g - b) / d).rem_euclid(6.0)
        } else if max == g {
            (b - r) / d + 2.0
        } else {
            (r - g) / d + 4.0
        };
        let l = if tint < 0.0 { l * (1.0 + tint) } else { l * (1.0 - tint) + tint };
        let c2 = (1.0 - (2.0 * l - 1.0).abs()) * s;
        let x = c2 * (1.0 - (hue.rem_euclid(2.0) - 1.0).abs());
        let (r1, g1, b1) = match hue as i32 {
            0 => (c2, x, 0.0),
            1 => (x, c2, 0.0),
            2 => (0.0, c2, x),
            3 => (0.0, x, c2),
            4 => (x, 0.0, c2),
            _ => (c2, 0.0, x),
        };
        let m = l - c2 / 2.0;
        let to = |v: f64| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u8;
        Color { r: to(r1), g: to(g1), b: to(b1) }
    }

    #[test]
    fn excel_tints_match_the_old_reader_within_one_step() {
        let mut worst = 0;
        for r in (0..=255).step_by(17) {
            for g in (0..=255).step_by(17) {
                for b in (0..=255).step_by(17) {
                    let c = Color { r, g, b };
                    for t in [-0.9, -0.5, -0.25, -0.1, 0.1, 0.25, 0.4, 0.6, 0.8, 0.9] {
                        let (a, o) = (tinted(c, t), old_tinted(c, t));
                        let d = [a.r.abs_diff(o.r), a.g.abs_diff(o.g), a.b.abs_diff(o.b)].into_iter().max().unwrap();
                        worst = worst.max(d);
                    }
                }
            }
        }
        assert!(worst <= 1, "a tint moved by {worst}");
    }

    #[test]
    fn excel_tints_of_the_office_accent() {
        // Accent 1 of the Office 2013+ theme, as Excel's palette shows it.
        let accent = Color::hex(0x4472C4);
        assert_eq!(tinted(accent, 0.0), accent);
        assert_eq!(tinted(accent, 0.7999816888943144), Color::hex(0xDAE3F3));
        assert_eq!(tinted(accent, -0.249977111117893), Color::hex(0x2F5597));
        assert_eq!(tinted(Color::WHITE, -0.499984740745262), Color::hex(0x808080));
    }

    #[test]
    fn excel_numbers_the_light_colour_of_each_pair_first() {
        assert_eq!(Slot::xlsx(0), Some(Slot::Lt1));
        assert_eq!(Slot::xlsx(1), Some(Slot::Dk1));
        assert_eq!(Slot::xlsx(3), Some(Slot::Dk2));
        assert_eq!(Slot::xlsx(4), Some(Slot::Accent1));
        assert_eq!(Slot::xlsx(11), Some(Slot::FolHlink));
        assert_eq!(Slot::xlsx(12), None);
    }

    #[test]
    fn a_scheme_reads_plain_system_and_preset_colours() {
        let xml = br#"<a:theme xmlns:a="x"><a:themeElements><a:clrScheme name="t">
            <a:dk1><a:sysClr val="windowText" lastClr="000000"/></a:dk1>
            <a:lt1><a:sysClr val="window" lastClr="FFFFFF"/></a:lt1>
            <a:dk2><a:srgbClr val="44546A"/></a:dk2>
            <a:accent1><a:prstClr val="dkBlue"/></a:accent1>
            <a:accent2><a:prstClr val="medSeaGreen"/></a:accent2>
            <a:hlink><a:srgbClr val="nothex"/></a:hlink>
        </a:clrScheme></a:themeElements></a:theme>"#;
        let s = Scheme::parse(&Node::parse(xml).unwrap());
        assert_eq!(s.get(Slot::Dk1), Some(Color::BLACK));
        assert_eq!(s.get(Slot::Lt1), Some(Color::WHITE));
        assert_eq!(s.get(Slot::Dk2), Some(Color::hex(0x44546A)));
        assert_eq!(s.get(Slot::Accent1), Some(Color::hex(0x00008B)));
        assert_eq!(s.get(Slot::Accent2), Some(Color::hex(0x3CB371)));
        assert_eq!(s.get(Slot::Hlink), None);
        assert_eq!(s.get(Slot::Lt2), None);
        assert!(!s.is_empty());
        assert!(Scheme::default().is_empty());
    }

    #[test]
    fn preset_names_cover_short_and_long_forms() {
        assert!(PRESETS.windows(2).all(|w| w[0].0 < w[1].0), "PRESETS must stay sorted");
        assert_eq!(preset("black"), Some(Color::BLACK));
        assert_eq!(preset("ltGray"), Some(Color::hex(0xD3D3D3)));
        assert_eq!(preset("lightGray"), Some(Color::hex(0xD3D3D3)));
        assert_eq!(preset("dkSlateGrey"), Some(Color::hex(0x2F4F4F)));
        assert_eq!(preset("mediumPurple"), Some(Color::hex(0x9370DB)));
        assert_eq!(preset("medPurple"), Some(Color::hex(0x9370DB)));
        assert_eq!(preset("notAColour"), None);
        assert_eq!(preset(&"x".repeat(1000)), None);
    }

    #[test]
    fn hex_takes_rgb_and_argb_only() {
        assert_eq!(hex("4472C4"), Some(Color::hex(0x4472C4)));
        assert_eq!(hex("FF4472C4"), Some(Color::hex(0x4472C4)));
        assert_eq!(hex("72C4"), None);
        assert_eq!(hex("auto"), None);
        assert_eq!(hex("é472C4"), None);
    }

    #[test]
    fn drawingml_changes_apply_in_order() {
        let n = Node::parse(br#"<a:schemeClr val="accent1"><a:lumMod val="75000"/></a:schemeClr>"#).unwrap();
        assert_eq!(transformed(Color::hex(0x4472C4), &n), Color::hex(0x2F5597));
        let n = Node::parse(br#"<a:srgbClr val="000000"><a:lumMod val="50000"/><a:lumOff val="50000"/></a:srgbClr>"#).unwrap();
        assert_eq!(transformed(Color::BLACK, &n), Color::hex(0x808080));
        let n = Node::parse(br#"<a:srgbClr val="FF0000"><a:tint val="50000"/></a:srgbClr>"#).unwrap();
        assert_eq!(transformed(Color::hex(0xFF0000), &n), Color::hex(0xFF8080));
    }
}
