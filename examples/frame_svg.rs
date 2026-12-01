//! Draws what the Viewer would paint for a file as an SVG, so layout can be checked by eye
//! on any platform (open it in a browser). Text is drawn with the browser's fonts, so widths
//! differ a little from GDI.
//!
//!     cargo run --example frame_svg -- <file> [--tab N] [--size WxH] [--scroll X,Y] [--zoom Z] > out.svg

use std::fmt::Write;

use qlite::documents::{self, Align, Brush, FixedMeasure, Item, OpenContext, Seg, Viewport};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let file = args.first().expect("usage: frame_svg <file> [--tab N] [--size WxH] [--scroll X,Y] [--zoom Z]");
    let opt = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let pair = |s: String, sep: char| {
        let (a, b) = s.split_once(sep).expect("pair");
        (a.parse::<i32>().unwrap(), b.parse::<i32>().unwrap())
    };
    let (w, h) = opt("--size").map_or((1000, 700), |s| pair(s, 'x'));
    let (sx, sy) = opt("--scroll").map_or((0, 0), |s| pair(s, ','));
    let zoom = opt("--zoom").map_or(1.0, |z| z.parse().unwrap());

    let mut doc = documents::open(std::path::Path::new(file), &OpenContext::default());
    if let Some(t) = opt("--tab") {
        doc.select_tab(t.parse().unwrap());
    }
    let vp = Viewport::new(w, h).scrolled(sx, sy).zoomed(zoom);
    let (f, _) = documents::view_with_tabs(doc.as_mut(), &vp, &FixedMeasure);

    let hex = |c: documents::Color| format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b);
    let mut s = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" font-family="Segoe UI, Arial, sans-serif">"#
    );
    let _ = write!(s, r#"<rect width="{w}" height="{h}" fill="{}"/>"#, hex(f.background));
    for (n, item) in f.items.iter().enumerate() {
        match item {
            Item::Fill { rect: r, color } => {
                let _ = write!(
                    s,
                    r#"<rect x="{}" y="{}" width="{}" height="{}" fill="{}"/>"#,
                    r.x,
                    r.y,
                    r.w.max(0),
                    r.h.max(0),
                    hex(*color)
                );
            }
            Item::Text { rect: r, text, style } => {
                let (x, anchor) = match style.align {
                    Align::Left => (r.x, "start"),
                    Align::Center => (r.x + r.w / 2, "middle"),
                    Align::Right => (r.x + r.w, "end"),
                };
                let esc = text.replace('&', "&amp;").replace('<', "&lt;");
                let weight = if style.bold { "bold" } else { "normal" };
                let fs = if style.italic { "italic" } else { "normal" };
                let deco = if style.underline { "underline" } else { "none" };
                let _ = write!(
                    s,
                    r#"<clipPath id="c{n}"><rect x="{}" y="{}" width="{}" height="{}"/></clipPath><text clip-path="url(#c{n})" x="{x}" y="{}" font-size="{}" fill="{}" text-anchor="{anchor}" font-weight="{weight}" font-style="{fs}" text-decoration="{deco}">{esc}</text>"#,
                    r.x,
                    r.y,
                    r.w.max(0),
                    r.h.max(0),
                    r.y + style.size,
                    style.size,
                    hex(style.color)
                );
            }
            Item::Bitmap { rect: r, .. } => {
                let _ = write!(s, r#"<rect x="{}" y="{}" width="{}" height="{}" fill="gray"/>"#, r.x, r.y, r.w, r.h);
            }
            Item::Shape { rect: r, shape } => {
                let (ox, oy) = (r.x as f32, r.y as f32);
                let mut d = String::new();
                for seg in &shape.segs {
                    let _ = match *seg {
                        Seg::Move(x, y) => write!(d, "M{} {} ", ox + x, oy + y),
                        Seg::Line(x, y) => write!(d, "L{} {} ", ox + x, oy + y),
                        Seg::Cubic(c) => {
                            write!(d, "C{} {} {} {} {} {} ", ox + c[0], oy + c[1], ox + c[2], oy + c[3], ox + c[4], oy + c[5])
                        }
                        Seg::Close => write!(d, "Z "),
                    };
                }
                let fill = match &shape.fill {
                    None => "none".to_string(),
                    Some(Brush::Solid(c)) => hex(*c),
                    Some(Brush::Linear { from, to, stops }) => {
                        let _ = write!(
                            s,
                            r#"<linearGradient id="g{n}" gradientUnits="userSpaceOnUse" x1="{}" y1="{}" x2="{}" y2="{}">"#,
                            ox + from.0,
                            oy + from.1,
                            ox + to.0,
                            oy + to.1
                        );
                        for (p, c) in stops {
                            let _ = write!(s, r#"<stop offset="{p}" stop-color="{}"/>"#, hex(*c));
                        }
                        s.push_str("</linearGradient>");
                        format!("url(#g{n})")
                    }
                };
                let stroke = match &shape.pen {
                    Some(p) => {
                        let dash = match p.dash {
                            documents::Dash::Solid => "",
                            documents::Dash::Dash => r#" stroke-dasharray="4 3""#,
                            documents::Dash::Dot => r#" stroke-dasharray="1 2""#,
                            documents::Dash::DashDot => r#" stroke-dasharray="4 2 1 2""#,
                        };
                        format!(r#" stroke="{}" stroke-width="{}"{dash}"#, hex(p.color), p.width)
                    }
                    None => String::new(),
                };
                let _ = write!(s, r#"<path d="{d}" fill="{fill}" fill-rule="evenodd"{stroke}/>"#);
            }
        }
    }
    s.push_str("</svg>");
    println!("{s}");
}
