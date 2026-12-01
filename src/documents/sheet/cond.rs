//! Colour scales and data bars: each cell's look from where its value sits among the
//! values of the range a rule covers, worked out once when the sheet loads.

use std::collections::HashMap;

use super::super::grid::CondLook;
use super::super::Color;
use super::xlsx_formats::{Cfvo, CondFormat, CondKind};

/// Data bars run from a tenth of the cell to nine tenths, as Excel 2007 draws them.
const BAR_MIN: f64 = 100.0;
const BAR_MAX: f64 = 900.0;

/// The look of every cell `rules` reach, from `values` (the numbers in those cells).
/// The first colour scale and the first data bar on a cell win.
pub fn looks(rules: &[CondFormat], values: &HashMap<(u32, u32), f64>) -> HashMap<(u32, u32), CondLook> {
    let mut out: HashMap<(u32, u32), CondLook> = HashMap::new();
    for rule in rules {
        let cells: Vec<((u32, u32), f64)> = values
            .iter()
            .filter(|((r, c), _)| rule.ranges.iter().any(|m| m.contains(*r as usize, *c as usize)))
            .map(|(&at, &v)| (at, v))
            .collect();
        if cells.is_empty() {
            continue;
        }
        let mut sorted: Vec<f64> = cells.iter().map(|&(_, v)| v).collect();
        sorted.sort_by(f64::total_cmp);
        let at = |vo: Cfvo| resolve(vo, &sorted);
        match &rule.kind {
            CondKind::Scale(stops) => {
                let stops: Vec<(f64, Color)> = stops.iter().map(|&(vo, c)| (at(vo), c)).collect();
                for (cell, v) in cells {
                    let look = out.entry(cell).or_default();
                    look.fill = look.fill.or(Some(scale(&stops, v)));
                }
            }
            CondKind::Bar { min, max, color } => {
                let (lo, hi) = (at(*min), at(*max));
                for (cell, v) in cells {
                    let t = if hi > lo { ((v - lo) / (hi - lo)).clamp(0.0, 1.0) } else { 1.0 };
                    let share = (BAR_MIN + t * (BAR_MAX - BAR_MIN)).round() as u16;
                    let look = out.entry(cell).or_default();
                    look.bar = look.bar.or(Some((share, *color)));
                }
            }
        }
    }
    out
}

/// The value a stop stands for among `sorted` (not empty).
fn resolve(vo: Cfvo, sorted: &[f64]) -> f64 {
    let (min, max) = (sorted[0], sorted[sorted.len() - 1]);
    match vo {
        Cfvo::Min => min,
        Cfvo::Max => max,
        Cfvo::Num(v) => v,
        Cfvo::Percent(p) => min + (max - min) * p / 100.0,
        Cfvo::Percentile(p) => {
            // As PERCENTILE.INC: between the two nearest values.
            let rank = (p / 100.0).clamp(0.0, 1.0) * (sorted.len() - 1) as f64;
            let (i, frac) = (rank.floor() as usize, rank.fract());
            let next = sorted.get(i + 1).copied().unwrap_or(sorted[i]);
            sorted[i] + (next - sorted[i]) * frac
        }
    }
}

/// The colour for `v` between `stops` (value, colour), low to high.
fn scale(stops: &[(f64, Color)], v: f64) -> Color {
    let (first, last) = (stops[0], stops[stops.len() - 1]);
    if v <= first.0 {
        return first.1;
    }
    if v >= last.0 {
        return last.1;
    }
    for w in stops.windows(2) {
        let ((a, ca), (b, cb)) = (w[0], w[1]);
        if v <= b {
            let t = if b > a { (v - a) / (b - a) } else { 1.0 };
            let mix = |x: u8, y: u8| (x as f64 + (y as f64 - x as f64) * t).round() as u8;
            return Color { r: mix(ca.r, cb.r), g: mix(ca.g, cb.g), b: mix(ca.b, cb.b) };
        }
    }
    last.1
}
