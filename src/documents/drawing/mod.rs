//! DrawingML shape outlines: PowerPoint's preset shapes (rounded rectangles, arrows, stars...)
//! and freeform (`a:custGeom`) shapes, built for a given size into figures of lines and cubic
//! curves.
//!
//! Both kinds are written the same way: adjust values, guides computed from them by small
//! formulas, then paths that move, draw lines, arcs and curves between guide points. The 187
//! presets come from ECMA-376's presetShapeDefinitions.xml, converted to one line each in
//! `presets.txt` by `tools/preset_shapes.py`; a shape's line is parsed only when it is drawn.
//!
//! Units are the shape's own (EMU for slides); angles are 60000ths of a degree, clockwise.

use std::collections::HashMap;

use super::ooxml::Node;

const PRESETS: &str = include_str!("presets.txt");

/// Guides past this many are ignored, and a formula referring to a later or unknown name
/// reads 0, so a hostile freeform cannot loop or blow up.
const MAX_GUIDES: usize = 512;
/// Path commands past this many per shape are ignored.
const MAX_COMMANDS: usize = 4096;

/// A shape's outline definition, before it is given a size.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Geometry {
    /// Adjust values and their defaults (`adj`, `adj1`...).
    pub adjust: Vec<(String, f64)>,
    pub guides: Vec<(String, Vec<String>)>,
    /// Where text goes: left, top, right, bottom as guide names or numbers.
    pub text_rect: Option<[String; 4]>,
    pub paths: Vec<PathDef>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PathDef {
    /// The path's own coordinate space, scaled to the shape's size; `None` uses the shape's.
    pub size: Option<(f64, f64)>,
    pub fill: FillMode,
    pub stroke: bool,
    pub cmds: Vec<Cmd>,
}

/// How a path is filled: plainly, or with the shape's fill made lighter or darker (the shaded
/// faces of a cube or a can), or not at all.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FillMode {
    #[default]
    Norm,
    None,
    Lighten,
    LightenLess,
    Darken,
    DarkenLess,
}

impl FillMode {
    fn parse(v: &str) -> FillMode {
        match v {
            "none" => FillMode::None,
            "lighten" => FillMode::Lighten,
            "lightenLess" => FillMode::LightenLess,
            "darken" => FillMode::Darken,
            "darkenLess" => FillMode::DarkenLess,
            _ => FillMode::Norm,
        }
    }
}

/// A path command; its operands are guide names or numbers.
#[derive(Clone, Debug, PartialEq)]
pub enum Cmd {
    Move([String; 2]),
    Line([String; 2]),
    /// Width radius, height radius, start angle, swing angle.
    Arc([String; 4]),
    Quad([String; 4]),
    Cubic([String; 6]),
    Close,
}

/// A built figure step, in shape units from the shape's top-left corner.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    Move(f64, f64),
    Line(f64, f64),
    Cubic([f64; 6]),
    Close,
}

/// One built path.
#[derive(Clone, Debug, PartialEq)]
pub struct Built {
    pub steps: Vec<Step>,
    pub fill: FillMode,
    pub stroke: bool,
}

/// A shape built at a size.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outline {
    pub paths: Vec<Built>,
    /// Where text goes, as left, top, right, bottom in shape units.
    pub text_rect: Option<[f64; 4]>,
}

/// The preset named `name` (`roundRect`, `rightArrow`...), if there is one.
pub fn preset(name: &str) -> Option<Geometry> {
    let line = PRESETS.lines().find(|l| l.split('|').next() == Some(name))?;
    parse_line(line)
}

fn parse_line(line: &str) -> Option<Geometry> {
    let mut f = line.split('|');
    let _name = f.next()?;
    let adjust = split_nonempty(f.next()?, ',')
        .filter_map(|kv| {
            let (k, v) = kv.split_once('=')?;
            Some((k.to_string(), v.parse().ok()?))
        })
        .collect();
    let guides = split_nonempty(f.next()?, ';')
        .filter_map(|kv| {
            let (k, v) = kv.split_once('=')?;
            Some((k.to_string(), v.split(' ').map(str::to_string).collect()))
        })
        .collect();
    let rect: Vec<String> = f.next()?.split(' ').filter(|s| !s.is_empty()).map(str::to_string).collect();
    let text_rect = <[String; 4]>::try_from(rect).ok();
    let paths = split_nonempty(f.next()?, ';').filter_map(parse_path).collect();
    Some(Geometry { adjust, guides, text_rect, paths })
}

fn split_nonempty(s: &str, sep: char) -> impl Iterator<Item = &str> {
    s.split(sep).filter(|p| !p.is_empty())
}

fn parse_path(p: &str) -> Option<PathDef> {
    let (attrs, cmds) = p.split_once(':')?;
    let mut def = PathDef { stroke: true, ..PathDef::default() };
    let (mut w, mut h) = (None, None);
    for a in split_nonempty(attrs, ',') {
        match a.split_once('=')? {
            ("w", v) => w = v.parse().ok(),
            ("h", v) => h = v.parse().ok(),
            ("fill", v) => def.fill = FillMode::parse(v),
            ("stroke", v) => def.stroke = v != "false" && v != "0",
            _ => {}
        }
    }
    def.size = w.zip(h);
    let toks: Vec<&str> = cmds.split(' ').filter(|t| !t.is_empty()).collect();
    let mut i = 0;
    let take = |i: &mut usize, n: usize| -> Option<Vec<String>> {
        let v = toks.get(*i + 1..*i + 1 + n)?.iter().map(|s| s.to_string()).collect();
        *i += 1 + n;
        Some(v)
    };
    while i < toks.len() {
        let cmd = match toks[i] {
            "M" => Cmd::Move(take(&mut i, 2)?.try_into().ok()?),
            "L" => Cmd::Line(take(&mut i, 2)?.try_into().ok()?),
            "A" => Cmd::Arc(take(&mut i, 4)?.try_into().ok()?),
            "Q" => Cmd::Quad(take(&mut i, 4)?.try_into().ok()?),
            "C" => Cmd::Cubic(take(&mut i, 6)?.try_into().ok()?),
            "Z" => {
                i += 1;
                Cmd::Close
            }
            _ => return None,
        };
        def.cmds.push(cmd);
    }
    Some(def)
}

/// A freeform shape's outline (`a:custGeom`), or a preset's when given its `a:prstGeom`
/// (whose `a:avLst` the caller reads with [`adjust_values`]).
pub fn from_xml(cust: &Node) -> Geometry {
    let gds = |list: Option<&Node>| -> Vec<(String, Vec<String>)> {
        list.map(|l| {
            l.elems()
                .filter(|g| g.name == "gd")
                .filter_map(|g| Some((g.attr("name")?.to_string(), g.attr("fmla")?.split_whitespace().map(str::to_string).collect())))
                .take(MAX_GUIDES)
                .collect()
        })
        .unwrap_or_default()
    };
    let adjust = gds(cust.child("avLst"))
        .into_iter()
        .filter_map(|(k, f)| Some((k, f.get(1)?.parse().ok()?)))
        .collect();
    let guides = gds(cust.child("gdLst"));
    let text_rect = cust.child("rect").and_then(|r| Some(["l", "t", "r", "b"].map(|k| r.attr(k).unwrap_or("0").to_string())));
    let pt = |n: &Node| -> Vec<String> {
        n.elems().filter(|p| p.name == "pt").flat_map(|p| [p.attr("x").unwrap_or("0").to_string(), p.attr("y").unwrap_or("0").to_string()]).collect()
    };
    let mut budget = MAX_COMMANDS;
    let paths = cust
        .child("pathLst")
        .map(|l| {
            l.elems()
                .filter(|p| p.name == "path")
                .map(|p| {
                    let num = |k: &str| p.attr(k).and_then(|v| v.parse::<f64>().ok());
                    let mut def = PathDef {
                        size: num("w").zip(num("h")),
                        fill: FillMode::parse(p.attr("fill").unwrap_or("norm")),
                        stroke: p.attr("stroke").map_or(true, |v| v != "0" && v != "false"),
                        cmds: Vec::new(),
                    };
                    for c in p.elems() {
                        if budget == 0 {
                            break;
                        }
                        budget -= 1;
                        let v = pt(c);
                        let cmd = match c.name.as_str() {
                            "moveTo" => v.try_into().ok().map(Cmd::Move),
                            "lnTo" => v.try_into().ok().map(Cmd::Line),
                            "quadBezTo" => v.try_into().ok().map(Cmd::Quad),
                            "cubicBezTo" => v.try_into().ok().map(Cmd::Cubic),
                            "arcTo" => Some(Cmd::Arc(["wR", "hR", "stAng", "swAng"].map(|k| c.attr(k).unwrap_or("0").to_string()))),
                            "close" => Some(Cmd::Close),
                            _ => None,
                        };
                        def.cmds.extend(cmd);
                    }
                    def
                })
                .collect()
        })
        .unwrap_or_default();
    Geometry { adjust, guides, text_rect, paths }
}

/// The adjust values a shape sets in its `a:avLst`, overriding the preset's defaults.
pub fn adjust_values(av: Option<&Node>) -> Vec<(String, f64)> {
    let Some(av) = av else { return Vec::new() };
    av.elems()
        .filter(|g| g.name == "gd")
        .filter_map(|g| {
            let mut f = g.attr("fmla")?.split_whitespace();
            (f.next()? == "val").then_some(())?;
            Some((g.attr("name")?.to_string(), f.next()?.parse().ok()?))
        })
        .collect()
}

/// 60000ths of a degree to radians.
fn rad(a: f64) -> f64 {
    (a / 60000.0).to_radians()
}

/// The guide values a shape of size `w` x `h` starts with.
fn builtins(w: f64, h: f64) -> HashMap<String, f64> {
    let ss = w.min(h);
    let mut v: HashMap<String, f64> = [
        ("w", w),
        ("h", h),
        ("l", 0.0),
        ("t", 0.0),
        ("r", w),
        ("b", h),
        ("hc", w / 2.0),
        ("vc", h / 2.0),
        ("ss", ss),
        ("ls", w.max(h)),
        ("cd2", 10_800_000.0),
        ("cd4", 5_400_000.0),
        ("cd8", 2_700_000.0),
        ("3cd4", 16_200_000.0),
        ("3cd8", 8_100_000.0),
        ("5cd8", 13_500_000.0),
        ("7cd8", 18_900_000.0),
    ]
    .into_iter()
    .map(|(k, x)| (k.to_string(), x))
    .collect();
    for d in [2.0, 3.0, 4.0, 5.0, 6.0, 8.0, 10.0, 12.0, 16.0, 32.0] {
        v.insert(format!("wd{d}"), w / d);
        v.insert(format!("hd{d}"), h / d);
        v.insert(format!("ssd{d}"), ss / d);
    }
    v
}

impl Geometry {
    /// The outline at `w` x `h`, with `adjust` overriding default adjust values by name.
    pub fn build(&self, w: f64, h: f64, adjust: &[(String, f64)]) -> Outline {
        let mut vars = builtins(w, h);
        for (k, d) in &self.adjust {
            let v = adjust.iter().find(|(n, _)| n == k).map_or(*d, |(_, v)| *v);
            vars.insert(k.clone(), v);
        }
        for (name, f) in self.guides.iter().take(MAX_GUIDES) {
            let v = eval(f, &vars);
            vars.insert(name.clone(), if v.is_finite() { v } else { 0.0 });
        }
        let val = |s: &str| -> f64 { vars.get(s).copied().or_else(|| s.parse().ok()).unwrap_or(0.0) };
        let mut paths = Vec::new();
        let mut budget = MAX_COMMANDS;
        for p in &self.paths {
            let (sx, sy) = match p.size {
                Some((pw, ph)) if pw > 0.0 && ph > 0.0 => (w / pw, h / ph),
                _ => (1.0, 1.0),
            };
            // Built in the path's own units (arcs are defined there), then scaled to the shape.
            let pt = |x: &str, y: &str| (val(x), val(y));
            let mut steps = Vec::new();
            let mut cur = (0.0, 0.0);
            for c in p.cmds.iter().take(budget) {
                match c {
                    Cmd::Move([x, y]) => {
                        cur = pt(x, y);
                        steps.push(Step::Move(cur.0, cur.1));
                    }
                    Cmd::Line([x, y]) => {
                        cur = pt(x, y);
                        steps.push(Step::Line(cur.0, cur.1));
                    }
                    Cmd::Quad([x1, y1, x, y]) => {
                        let (c, e) = (pt(x1, y1), pt(x, y));
                        steps.push(Step::Cubic([
                            cur.0 + 2.0 / 3.0 * (c.0 - cur.0),
                            cur.1 + 2.0 / 3.0 * (c.1 - cur.1),
                            e.0 + 2.0 / 3.0 * (c.0 - e.0),
                            e.1 + 2.0 / 3.0 * (c.1 - e.1),
                            e.0,
                            e.1,
                        ]));
                        cur = e;
                    }
                    Cmd::Cubic([x1, y1, x2, y2, x, y]) => {
                        let (a, b, e) = (pt(x1, y1), pt(x2, y2), pt(x, y));
                        steps.push(Step::Cubic([a.0, a.1, b.0, b.1, e.0, e.1]));
                        cur = e;
                    }
                    Cmd::Arc([wr, hr, st, sw]) => {
                        cur = arc(&mut steps, cur, val(wr), val(hr), val(st), val(sw));
                    }
                    Cmd::Close => steps.push(Step::Close),
                }
            }
            if (sx, sy) != (1.0, 1.0) {
                for s in &mut steps {
                    match s {
                        Step::Move(x, y) | Step::Line(x, y) => {
                            *x *= sx;
                            *y *= sy;
                        }
                        Step::Cubic(c) => {
                            for i in 0..3 {
                                c[2 * i] *= sx;
                                c[2 * i + 1] *= sy;
                            }
                        }
                        Step::Close => {}
                    }
                }
            }
            budget = budget.saturating_sub(p.cmds.len());
            paths.push(Built { steps, fill: p.fill, stroke: p.stroke });
        }
        let text_rect = self.text_rect.as_ref().map(|r| [val(&r[0]), val(&r[1]), val(&r[2]), val(&r[3])]);
        Outline { paths, text_rect }
    }
}

/// Appends an elliptic arc from `cur`, which lies on the ellipse at angle `st`, swinging `sw`
/// (both 60000ths of a degree, clockwise). Returns the end point.
fn arc(out: &mut Vec<Step>, cur: (f64, f64), wr: f64, hr: f64, st: f64, sw: f64) -> (f64, f64) {
    if wr <= 0.0 || hr <= 0.0 || sw == 0.0 {
        return cur;
    }
    // Angles are measured to the point on the ellipse, so turn them into the ellipse's
    // parameter before walking it.
    let param = |a: f64| {
        let a = rad(a);
        (wr * a.sin()).atan2(hr * a.cos())
    };
    let t1 = param(st);
    let mut dt = param(st + sw) - t1;
    let full = std::f64::consts::TAU;
    if sw.abs() >= 21_600_000.0 {
        dt = full * sw.signum();
    } else if sw > 0.0 && dt <= 0.0 {
        dt += full;
    } else if sw < 0.0 && dt >= 0.0 {
        dt -= full;
    }
    let (cx, cy) = (cur.0 - wr * t1.cos(), cur.1 - hr * t1.sin());
    let n = (dt.abs() / std::f64::consts::FRAC_PI_2).ceil().max(1.0) as usize;
    let step = dt / n as f64;
    let k = 4.0 / 3.0 * (step / 4.0).tan();
    let mut t = t1;
    let mut end = cur;
    for _ in 0..n {
        let t2 = t + step;
        let (p0, p3) = ((cx + wr * t.cos(), cy + hr * t.sin()), (cx + wr * t2.cos(), cy + hr * t2.sin()));
        let d0 = (-wr * t.sin(), hr * t.cos());
        let d3 = (-wr * t2.sin(), hr * t2.cos());
        out.push(Step::Cubic([p0.0 + k * d0.0, p0.1 + k * d0.1, p3.0 - k * d3.0, p3.1 - k * d3.1, p3.0, p3.1]));
        end = p3;
        t = t2;
    }
    end
}

/// Evaluates guide formula `f` (operator then operands).
fn eval(f: &[String], vars: &HashMap<String, f64>) -> f64 {
    let arg = |i: usize| -> f64 {
        f.get(i).map_or(0.0, |s| vars.get(s.as_str()).copied().or_else(|| s.parse().ok()).unwrap_or(0.0))
    };
    let (x, y, z) = (arg(1), arg(2), arg(3));
    let deg = |a: f64| a.to_degrees() * 60000.0;
    match f.first().map(String::as_str).unwrap_or("") {
        "val" => x,
        "*/" => {
            if z == 0.0 {
                0.0
            } else {
                x * y / z
            }
        }
        "+-" => x + y - z,
        "+/" => {
            if z == 0.0 {
                0.0
            } else {
                (x + y) / z
            }
        }
        "?:" => {
            if x > 0.0 {
                y
            } else {
                z
            }
        }
        "abs" => x.abs(),
        "at2" => deg(y.atan2(x)),
        "cat2" => x * z.atan2(y).cos(),
        "sat2" => x * z.atan2(y).sin(),
        "cos" => x * rad(y).cos(),
        "sin" => x * rad(y).sin(),
        "tan" => x * rad(y).tan(),
        "max" => x.max(y),
        "min" => x.min(y),
        "mod" => (x * x + y * y + z * z).sqrt(),
        "pin" => {
            if y < x {
                x
            } else if y > z {
                z
            } else {
                y
            }
        }
        "sqrt" => x.max(0.0).sqrt(),
        _ => 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ends(o: &Outline) -> Vec<(i64, i64)> {
        o.paths[0]
            .steps
            .iter()
            .filter_map(|s| match *s {
                Step::Move(x, y) | Step::Line(x, y) => Some((x.round() as i64, y.round() as i64)),
                Step::Cubic(c) => Some((c[4].round() as i64, c[5].round() as i64)),
                Step::Close => None,
            })
            .collect()
    }

    #[test]
    fn every_preset_parses_and_builds() {
        let names: Vec<&str> = PRESETS.lines().filter_map(|l| l.split('|').next()).collect();
        assert_eq!(names.len(), 187);
        for n in names {
            let g = preset(n).unwrap_or_else(|| panic!("{n} does not parse"));
            let o = g.build(1000.0, 600.0, &[]);
            assert!(!o.paths.is_empty(), "{n}");
            for p in &o.paths {
                for s in &p.steps {
                    let ok = match *s {
                        Step::Move(x, y) | Step::Line(x, y) => x.is_finite() && y.is_finite(),
                        Step::Cubic(c) => c.iter().all(|v| v.is_finite()),
                        Step::Close => true,
                    };
                    assert!(ok, "{n}: {s:?}");
                }
            }
        }
    }

    #[test]
    fn a_right_arrow_follows_its_adjust_values() {
        let g = preset("rightArrow").unwrap();
        // Shaft half the height, head as long as the height (50000 of the shorter side).
        let o = g.build(1000.0, 400.0, &[]);
        assert_eq!(ends(&o), vec![(0, 100), (800, 100), (800, 0), (1000, 200), (800, 400), (800, 300), (0, 300)]);
        let thin = g.build(1000.0, 400.0, &[("adj1".into(), 20000.0)]);
        assert_eq!(ends(&thin)[0], (0, 160));
    }

    #[test]
    fn an_ellipse_passes_through_its_four_sides() {
        let o = preset("ellipse").unwrap().build(200.0, 100.0, &[]);
        assert_eq!(ends(&o), vec![(0, 50), (100, 0), (200, 50), (100, 100), (0, 50)]);
        let r = o.text_rect.unwrap();
        assert!((r[0] - 29.3).abs() < 0.1 && (r[1] - 14.6).abs() < 0.1, "text sits inside the curve: {r:?}");
    }

    #[test]
    fn hostile_guides_read_zero_instead_of_failing() {
        let g = Geometry {
            guides: vec![
                ("a".into(), vec!["*/".into(), "w".into(), "1".into(), "0".into()]),
                ("b".into(), vec!["?:".into(), "nope".into(), "1".into(), "2".into()]),
                ("c".into(), vec!["bogus".into()]),
            ],
            paths: vec![PathDef { cmds: vec![Cmd::Move(["a".into(), "b".into()]), Cmd::Line(["c".into(), "zzz".into()])], ..PathDef::default() }],
            ..Geometry::default()
        };
        assert_eq!(ends(&g.build(10.0, 10.0, &[])), vec![(0, 2), (0, 0)]);
    }
}
