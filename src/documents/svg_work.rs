//! How much work drawing an SVG would be, reckoned from the parsed drawing before resvg starts:
//! resvg can't be stopped once it has, and a few lines of SVG can ask for hours of filters
//! (a wide `feMorphology` alone looks at every pixel under its radius, for every pixel).
//!
//! The reckoning is of pixels touched, weighted by what each step costs, for the size and part
//! of the drawing being drawn. It is rough, and errs high only for steps that are rare in
//! real drawings.

use resvg::{
    tiny_skia::{self, Transform},
    usvg::{filter, Group, ImageKind, Node, NonZeroRect, Paint, Path},
};

/// About twenty seconds of drawing: a unit is roughly a nanosecond.
const LIMIT: f64 = 20e9;
/// What any node costs, however small.
const NODE: f64 = 200.0;
/// Per pixel: a plain fill, a see-through one, a shaded one, a layer of its own (cleared, drawn
/// back), and a clip or mask.
const FILL: f64 = 0.5;
const BLENDED: f64 = 20.0;
const SHADED: f64 = 30.0;
const LAYER: f64 = 40.0;
const MASK: f64 = 30.0;
/// Per pixel of a filter step: an ordinary one, a blur, light, each octave of noise, each
/// input merged, each pixel under a morphology radius and each cell of a convolve matrix.
const FILTER: f64 = 100.0;
const BLUR: f64 = 250.0;
const LIGHT: f64 = 120.0;
const OCTAVE: f64 = 100.0;
const MERGED: f64 = 50.0;
const MORPHOLOGY: f64 = 5.0;
const CONVOLVE: f64 = 10.0;
/// Per pixel of a picture decoded.
const DECODE: f64 = 10.0;
/// Per point of a path, filled or stroked. Reckoned low: a real map or plan has many.
const POINT: f64 = 300.0;

/// The biggest pattern tile, in pixels of 4 bytes. A few hundred bytes of SVG can ask for one a
/// hundred times the size of the shape it fills.
const MAX_TILE: f64 = (32 << 20) as f64;

/// How far from the canvas a path may reach, in pixels. tiny-skia 0.12 panics on some that go
/// past about 1e9 (its fixed-point sums wrap), and a panic ends the Viewer.
const FARTHEST: f32 = 1e7;

/// Whether drawing `root` through `t` on a canvas of `width` x `height` pixels would take
/// longer than anyone would wait, or can't be drawn safely ([`MAX_TILE`], [`FARTHEST`]).
pub fn too_much(root: &Group, t: Transform, width: f32, height: f32) -> bool {
    let mut work = Work { width, height, left: LIMIT };
    work.group(root, t).is_none()
}

struct Work {
    width: f32,
    height: f32,
    /// Units left. Every node takes some, so the walk ends even where the drawing's parts are
    /// shared over and over.
    left: f64,
}

/// A drawing's filter and layer areas reach at most this many canvas sizes past each edge.
const REACH: f32 = 2.0;

impl Work {
    /// Takes `units`; None once there are none left.
    fn take(&mut self, units: f64) -> Option<()> {
        self.left -= units;
        // Not `< 0`: a NaN ends it too.
        (self.left >= 0.0).then_some(())
    }

    /// The part of `r` (through `t`) within `reach` canvas sizes of the canvas: its width and
    /// height in pixels, or None if there is none.
    fn seen(&self, r: NonZeroRect, t: Transform, reach: f32) -> Option<(f64, f64)> {
        let r = r.transform(t)?;
        let span = |from: f32, to: f32, size: f32| to.min(size * (1.0 + reach)) - from.max(-size * reach);
        let (w, h) = (span(r.left(), r.right(), self.width), span(r.top(), r.bottom(), self.height));
        (w > 0.0 && h > 0.0).then(|| (f64::from(w).max(1.0), f64::from(h).max(1.0)))
    }

    fn group(&mut self, group: &Group, t: Transform) -> Option<()> {
        self.take(NODE)?;
        let t = t.pre_concat(group.transform());
        if group.should_isolate() {
            let Some((w, h)) = group.layer_bounding_box().and_then(|r| self.seen(r, t, REACH)) else {
                // Out of sight: resvg skips it.
                return Some(());
            };
            self.take(w * h * LAYER)?;
            for f in group.filters() {
                for p in f.primitives() {
                    self.filter(p.kind(), t, w, h)?;
                }
            }
            let mut clip = group.clip_path();
            while let Some(c) = clip {
                self.take(w * h * MASK)?;
                self.group(c.root(), t.pre_concat(c.transform()))?;
                clip = c.clip_path();
            }
            let mut mask = group.mask();
            while let Some(m) = mask {
                self.take(w * h * MASK)?;
                self.group(m.root(), t)?;
                mask = m.mask();
            }
        }
        group.children().iter().try_for_each(|n| self.node(n, t))
    }

    fn node(&mut self, node: &Node, t: Transform) -> Option<()> {
        match node {
            Node::Group(g) => self.group(g, t),
            Node::Path(p) => self.path(p, t),
            Node::Text(text) => self.group(text.flattened(), t),
            Node::Image(i) => {
                self.take(NODE)?;
                if !i.is_visible() {
                    return Some(());
                }
                if let ImageKind::SVG(tree) = i.kind() {
                    // Drawn on a canvas of its own.
                    self.take(f64::from(self.width) * f64::from(self.height) * LAYER)?;
                    return self.group(tree.root(), t);
                }
                let size = i.size();
                self.take(f64::from(size.width()) * f64::from(size.height()) * DECODE)?;
                match size.to_non_zero_rect(0.0, 0.0).transform(t).and_then(|r| self.seen(r, Transform::identity(), 0.0)) {
                    Some((w, h)) => self.take(w * h * SHADED),
                    None => Some(()),
                }
            }
        }
    }

    fn path(&mut self, path: &Path, t: Transform) -> Option<()> {
        self.take(NODE)?;
        if !path.is_visible() {
            return Some(());
        }
        self.take(path.data().len() as f64 * POINT)?;
        // The path's own bounds are kept with it; those of its stroke would be worked out here.
        let half = path.stroke().map_or(0.0, |s| s.width().get() / 2.0);
        let bounds = path.data().bounds().outset(half, half);
        let far = |r: tiny_skia::Rect| [r.left(), r.top(), r.right(), r.bottom()].iter().any(|v| v.abs() > FARTHEST);
        if bounds.and_then(|r| r.transform(t)).is_none_or(far) {
            return None;
        }
        let seen = bounds.and_then(|r| r.to_non_zero_rect()).and_then(|r| self.seen(r, t, 0.0));
        let Some((w, h)) = seen else {
            // Out of sight, but resvg draws a pattern's tile before it looks.
            for paint in path.fill().map(|f| f.paint()).into_iter().chain(path.stroke().map(|s| s.paint())) {
                if matches!(paint, Paint::Pattern(_)) {
                    self.paint(paint, false, 0.0, t)?;
                }
            }
            return Some(());
        };
        if let Some(fill) = path.fill() {
            self.paint(fill.paint(), fill.opacity().get() < 1.0, w * h, t)?;
        }
        if let Some(stroke) = path.stroke() {
            // A thin line touches few of the pixels its bounds cover.
            let width = f64::from(stroke.width().get()) * scale(t) + 1.0;
            let along = (path.data().len() as f64).max(4.0) * (w + h);
            self.paint(stroke.paint(), stroke.opacity().get() < 1.0, (w * h).min(along * width), t)?;
        }
        Some(())
    }

    fn paint(&mut self, paint: &Paint, see_through: bool, pixels: f64, t: Transform) -> Option<()> {
        match paint {
            Paint::Color(_) => self.take(pixels * if see_through { BLENDED } else { FILL }),
            Paint::LinearGradient(_) | Paint::RadialGradient(_) => self.take(pixels * SHADED),
            Paint::Pattern(p) => {
                // The tile is drawn anew for every path that uses it, whole, however little shows.
                let t = t.pre_concat(p.transform());
                let k = scale(t);
                let tile = f64::from(p.rect().width()) * f64::from(p.rect().height()) * k * k;
                if tile > MAX_TILE {
                    return None;
                }
                self.take(pixels * SHADED + tile * LAYER)?;
                self.group(p.root(), t)
            }
        }
    }

    fn filter(&mut self, kind: &filter::Kind, t: Transform, w: f64, h: f64) -> Option<()> {
        use filter::Kind;
        let pixels = w * h;
        match kind {
            Kind::Morphology(m) => {
                let (sx, sy) = (f64::from(t.sx.hypot(t.ky)), f64::from(t.kx.hypot(t.sy)));
                let under = |r: f32, scale: f64, side: f64| (f64::from(r) * scale * 2.0 + 1.0).min(side);
                self.take(pixels * (FILTER + MORPHOLOGY * under(m.radius_x().get(), sx, w) * under(m.radius_y().get(), sy, h)))
            }
            Kind::ConvolveMatrix(m) => {
                let cells = f64::from(m.matrix().columns()) * f64::from(m.matrix().rows());
                self.take(pixels * (FILTER + CONVOLVE * cells))
            }
            Kind::Turbulence(n) => self.take(pixels * (FILTER + OCTAVE * f64::from(n.num_octaves()))),
            Kind::DiffuseLighting(_) | Kind::SpecularLighting(_) => self.take(pixels * LIGHT),
            Kind::GaussianBlur(_) | Kind::DropShadow(_) => self.take(pixels * BLUR),
            Kind::Merge(m) => self.take(pixels * (FILTER + MERGED * m.inputs().len() as f64)),
            Kind::Image(i) => {
                self.take(pixels * FILTER)?;
                self.group(i.root(), t)
            }
            _ => self.take(pixels * FILTER),
        }
    }
}

/// How much `t` enlarges, by area.
fn scale(t: Transform) -> f64 {
    (f64::from(t.sx) * f64::from(t.sy) - f64::from(t.kx) * f64::from(t.ky)).abs().sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;
    use resvg::usvg::{Options, Tree};

    fn refused(body: &str) -> bool {
        let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="1000" height="800">{body}</svg>"#);
        let tree = Tree::from_str(&svg, &Options::default()).unwrap();
        too_much(tree.root(), Transform::identity(), 1000.0, 800.0)
    }

    fn filtered(steps: &str, times: usize) -> String {
        let shape = r#"<rect width="1000" height="800" filter="url(#f)"/>"#;
        format!(r#"<filter id="f">{steps}</filter>{}"#, shape.repeat(times))
    }

    #[test]
    fn effects_that_would_take_minutes_are_refused() {
        assert!(refused(&filtered(r#"<feMorphology operator="dilate" radius="100"/>"#, 1)));
        assert!(refused(&filtered(r#"<feGaussianBlur stdDeviation="50"/>"#, 300)));
        assert!(refused(&filtered(r#"<feTurbulence baseFrequency="0.05" numOctaves="100000"/>"#, 1)));
        assert!(refused(&r#"<rect width="1000" height="800" opacity="0.5"/>"#.repeat(2000)));
        // Hidden in a mask, a pattern and a picture inside the picture.
        let slow = filtered(r#"<feMorphology operator="dilate" radius="100"/>"#, 1);
        assert!(refused(&format!(r#"<mask id="m">{slow}</mask><rect width="9" height="9" mask="url(#m)"/>"#)));
        assert!(refused(&format!(
            r#"<pattern id="p" width="1000" height="800" patternUnits="userSpaceOnUse">{slow}</pattern><rect width="1000" height="800" fill="url(#p)"/>"#
        )));
    }

    #[test]
    fn a_shared_mask_counts_each_time_it_is_drawn() {
        let mut body = r#"<mask id="m0"><rect width="1000" height="800" fill="white"/></mask>"#.to_string();
        for i in 1..4 {
            let rects = format!(r##"<rect width="1000" height="800" fill="white" mask="url(#m{})"/>"##, i - 1).repeat(10);
            body += &format!(r#"<mask id="m{i}">{rects}</mask>"#);
        }
        body += r##"<rect width="1000" height="800" mask="url(#m3)"/>"##;
        assert!(refused(&body));
    }

    #[test]
    fn ordinary_drawings_are_drawn() {
        let shadow = r#"<feDropShadow dx="5" dy="5" stdDeviation="10"/>"#;
        assert!(!refused(&filtered(shadow, 20)));
        assert!(!refused(&r#"<path d="M1 1L5 5L1 5z"/>"#.repeat(100_000)));
        assert!(!refused(&r#"<path fill="none" stroke="red" d="M0 0L300 700L600 100L1000 800"/>"#.repeat(20_000)));
        // Far outside the canvas: never drawn, so it costs nothing.
        let away = r#"<g transform="translate(90000 0)" opacity="0.5"><rect width="1000" height="800"/></g>"#;
        assert!(!refused(&away.repeat(5000)));
    }
}
