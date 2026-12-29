//! Rich text layout: one paragraph of differently styled runs and inline boxes (pictures,
//! placeholders) broken into lines no wider than a given width. Shared by docx paragraphs and
//! pptx text boxes; plain single-style text uses [`wrap`](super::wrap) instead.
//!
//! Lines break after whitespace, never inside a word, even one whose letters change style
//! ("**bold**er"); a word wider than a whole line is broken between characters.

use crate::cut::Cut;
use std::ops::Range;

use super::{Align, Item, Measure, Rect, TextStyle, Wrapped};

/// The widest a word, line or box is taken to be, and the furthest down a line starts, in
/// pixels: far past any window, and low enough that places in a paragraph can be added up
/// without overflow, whatever sizes a file asks for.
const FAR: i32 = 1 << 28;

/// `a` and `b`, neither over [`FAR`], added up to at most that.
fn add(a: i32, b: i32) -> i32 {
    (a + b).min(FAR)
}

fn text_width(m: &dyn Measure, text: &str, style: &TextStyle) -> i32 {
    m.text_width(text, style).clamp(0, FAR)
}

/// One piece of a paragraph's content, in reading order.
#[derive(Clone, Debug)]
pub enum Atom {
    Text(String, TextStyle),
    /// Something drawn by the caller (`id` is theirs) in a `w` x `h` box on the line.
    Box { w: i32, h: i32, id: usize },
    /// A forced line break.
    Break,
}

/// A laid-out line. Piece positions are relative to the line's left edge and top.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    /// Width of the content, without trailing whitespace.
    pub width: i32,
    pub height: i32,
    pub pieces: Vec<Piece>,
    /// The line continues the one above, wrapped to fit (not after a forced break).
    pub wrapped: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Piece {
    Text { x: i32, y: i32, w: i32, h: i32, text: String, style: TextStyle },
    Box { x: i32, y: i32, w: i32, h: i32, id: usize },
}

/// A run of one atom's text: `range` into that atom's string, its width, and whether it ends
/// in whitespace (where the line may break).
#[derive(Clone)]
struct Part {
    atom: usize,
    range: Range<usize>,
    /// Width with and without trailing whitespace.
    full: i32,
    trim: i32,
}

enum Unit {
    /// Parts that must stay on one line (a word, possibly spanning style changes).
    Word(Vec<Part>),
    Box { w: i32, h: i32, id: usize },
    Break,
}

/// Lays `atoms` out in lines no wider than `width`. A paragraph with no content is one empty
/// line as tall as `empty` text.
pub fn layout(atoms: &[Atom], width: i32, empty: &TextStyle, m: &dyn Measure) -> Vec<Line> {
    let width = width.max(1);
    // Last first, so a word that is broken up goes back on top without moving the rest along.
    let mut units = split_units(atoms, m);
    let ends_with_break = matches!(units.last(), Some(Unit::Break));
    units.reverse();
    let mut lines = Vec::new();
    let mut cur: Vec<Unit> = Vec::new();
    let mut cur_w = 0; // including trailing whitespace of the last unit
    // Whether the line being filled continues the one above after a wrap.
    let mut wrap_next = false;
    while let Some(unit) = units.pop() {
        if matches!(unit, Unit::Break) {
            lines.push(Line { wrapped: wrap_next, ..finish(std::mem::take(&mut cur), atoms, empty, m) });
            wrap_next = false;
            cur_w = 0;
            continue;
        }
        let (full, trim) = unit_width(&unit);
        if add(cur_w, trim) > width && !cur.is_empty() {
            lines.push(Line { wrapped: wrap_next, ..finish(std::mem::take(&mut cur), atoms, empty, m) });
            cur_w = 0;
            wrap_next = true;
        }
        if trim > width {
            if let Unit::Word(parts) = &unit {
                if let Some(split) = split_word(parts, width, atoms, m) {
                    units.extend(split.into_iter().rev());
                    continue;
                }
            }
        }
        cur_w = add(cur_w, full);
        cur.push(unit);
    }
    if !cur.is_empty() || lines.is_empty() || ends_with_break {
        lines.push(Line { wrapped: wrap_next, ..finish(cur, atoms, empty, m) });
    }
    lines
}

/// Total height of `lines`.
pub fn height(lines: &[Line]) -> i32 {
    lines.iter().fold(0, |y, l| add(y, l.height))
}

/// Places `lines` with their top-left at (`x`, `y`) in a column `width` wide, aligned as asked:
/// text becomes [`Item::Text`] in `out`, and `on_box` is called with each box's rect and id.
/// Returns the y below the last line.
pub fn emit(
    lines: &[Line],
    x: i32,
    mut y: i32,
    width: i32,
    align: Align,
    out: &mut Vec<Item>,
    mut on_box: impl FnMut(Rect, usize),
) -> i32 {
    for line in lines {
        let dx = match align {
            Align::Left => 0,
            Align::Center => ((width - line.width) / 2).max(0),
            Align::Right => (width - line.width).max(0),
        };
        for p in &line.pieces {
            match p {
                Piece::Text { x: px, y: py, w, h, text, style } => {
                    let style = if line.wrapped { TextStyle { wrapped: Wrapped::Space, ..*style } } else { *style };
                    out.push(Item::Text { rect: Rect::new(x + dx + px, y + py, *w, *h), text: text.clone(), style })
                }
                Piece::Box { x: px, y: py, w, h, id } => on_box(Rect::new(x + dx + px, y + py, *w, *h), *id),
            }
        }
        y = y.saturating_add(line.height).min(FAR.max(y));
    }
    y
}

fn split_units(atoms: &[Atom], m: &dyn Measure) -> Vec<Unit> {
    let mut units = Vec::new();
    let mut word: Vec<Part> = Vec::new();
    for (ai, atom) in atoms.iter().enumerate() {
        match atom {
            Atom::Text(text, style) => {
                let mut at = 0;
                while at < text.len() {
                    let word_end = text.cut(at..).find(char::is_whitespace).map_or(text.len(), |i| at + i);
                    let end = text.cut(word_end..).find(|c: char| !c.is_whitespace()).map_or(text.len(), |i| word_end + i);
                    let trim = if word_end > at { text_width(m, text.cut(at..word_end), style) } else { 0 };
                    let full = if end > word_end { add(trim, text_width(m, text.cut(word_end..end), style)) } else { trim };
                    word.push(Part { atom: ai, range: at..end, full, trim });
                    if end > word_end {
                        units.push(Unit::Word(std::mem::take(&mut word)));
                    }
                    at = end;
                }
            }
            Atom::Box { w, h, id } => {
                if !word.is_empty() {
                    units.push(Unit::Word(std::mem::take(&mut word)));
                }
                units.push(Unit::Box { w: (*w).clamp(0, FAR), h: (*h).clamp(0, FAR), id: *id });
            }
            Atom::Break => {
                if !word.is_empty() {
                    units.push(Unit::Word(std::mem::take(&mut word)));
                }
                units.push(Unit::Break);
            }
        }
    }
    if !word.is_empty() {
        units.push(Unit::Word(word));
    }
    units
}

/// (width with trailing whitespace, width without).
fn unit_width(u: &Unit) -> (i32, i32) {
    match u {
        Unit::Word(parts) => {
            let before: i32 = parts[..parts.len() - 1].iter().fold(0, |w, p| add(w, p.full));
            let last = parts.last().map_or((0, 0), |p| (p.full, p.trim));
            (add(before, last.0), add(before, last.1))
        }
        Unit::Box { w, .. } => (*w, *w),
        Unit::Break => (0, 0),
    }
}

/// A word wider than a line, in pieces that each fill one (broken between characters). `None` if
/// it can't be broken. Whole lines at a time: a word can be a megabyte long.
fn split_word(parts: &[Part], width: i32, atoms: &[Atom], m: &dyn Measure) -> Option<Vec<Unit>> {
    let mut out: Vec<Vec<Part>> = vec![Vec::new()];
    let mut line = 0;
    for p in parts {
        let Atom::Text(text, style) = &atoms[p.atom] else { continue };
        for (i, c) in text.cut(p.range.clone()).char_indices() {
            let s = p.range.start + i;
            let r = s..s + c.len_utf8();
            let w = text_width(m, text.cut(r.clone()), style);
            let trim = if c.is_whitespace() { 0 } else { w };
            if add(line, trim) > width && line > 0 {
                out.push(Vec::new());
                line = 0;
            }
            let piece = out.last_mut().expect("starts with one");
            match piece.last_mut() {
                Some(last) if last.atom == p.atom => {
                    last.trim = if trim > 0 { add(last.full, trim) } else { last.trim };
                    last.full = add(last.full, w);
                    last.range.end = r.end;
                }
                _ => piece.push(Part { atom: p.atom, range: r, full: w, trim }),
            }
            line = add(line, w);
        }
    }
    (out.len() > 1).then(|| out.into_iter().map(Unit::Word).collect())
}

/// Turns the units of one line into positioned pieces, merging neighbouring parts of the same
/// run into one text piece and dropping the line's trailing whitespace.
fn finish(units: Vec<Unit>, atoms: &[Atom], empty: &TextStyle, m: &dyn Measure) -> Line {
    // (atom, range) for text, or a box id, in order.
    enum Seg {
        Text(usize, Range<usize>),
        Box { w: i32, h: i32, id: usize },
    }
    let mut segs: Vec<Seg> = Vec::new();
    for u in units {
        match u {
            Unit::Word(parts) => {
                for p in parts {
                    match segs.last_mut() {
                        Some(Seg::Text(a, r)) if *a == p.atom && r.end == p.range.start => r.end = p.range.end,
                        _ => segs.push(Seg::Text(p.atom, p.range)),
                    }
                }
            }
            Unit::Box { w, h, id } => segs.push(Seg::Box { w, h, id }),
            Unit::Break => {}
        }
    }
    // Trailing whitespace of the last text piece does not count.
    if let Some(Seg::Text(a, r)) = segs.last_mut() {
        if let Atom::Text(text, _) = &atoms[*a] {
            r.end = r.start + text.cut(r.clone()).trim_end().len();
        }
    }

    let mut pieces = Vec::new();
    let mut x = 0;
    let mut height = 0;
    for s in segs {
        match s {
            Seg::Text(a, r) => {
                let Atom::Text(text, style) = &atoms[a] else { continue };
                let t = text.cut(r);
                let w = text_width(m, t, style);
                let h = m.line_height(style);
                height = height.max(h);
                if !t.is_empty() {
                    pieces.push(Piece::Text { x, y: 0, w, h, text: t.to_string(), style: *style });
                }
                x = add(x, w);
            }
            Seg::Box { w, h, id } => {
                height = height.max(h);
                pieces.push(Piece::Box { x, y: 0, w, h, id });
                x = add(x, w);
            }
        }
    }
    if height == 0 {
        height = m.line_height(empty);
    }
    // Everything sits on the line's bottom edge.
    for p in &mut pieces {
        match p {
            Piece::Text { y, h, .. } | Piece::Box { y, h, .. } => *y = height - *h,
        }
    }
    Line { width: x, height, pieces, wrapped: false }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::documents::FixedMeasure;

    fn t(s: &str, size: i32) -> Atom {
        Atom::Text(s.into(), TextStyle::sized(size))
    }

    fn line_texts(l: &Line) -> Vec<&str> {
        l.pieces
            .iter()
            .filter_map(|p| match p {
                Piece::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn runs_wrap_at_spaces_and_merge_per_line() {
        // size 20: 11 px per char. 100 px fits 9 chars.
        let atoms = [t("one two ", 20), t("three four", 20)];
        let lines = layout(&atoms, 100, &TextStyle::default(), &FixedMeasure);
        let got: Vec<Vec<&str>> = lines.iter().map(line_texts).collect();
        assert_eq!(got, vec![vec!["one two"], vec!["three"], vec!["four"]]);
    }

    #[test]
    fn a_word_split_across_styles_stays_together() {
        let bold = Atom::Text("bold".into(), TextStyle { bold: true, ..TextStyle::sized(20) });
        let atoms = [t("aaaa ", 20), bold, t("er", 20)];
        let lines = layout(&atoms, 100, &TextStyle::default(), &FixedMeasure);
        assert_eq!(lines.iter().map(line_texts).collect::<Vec<_>>(), vec![vec!["aaaa"], vec!["bold", "er"]]);
        let Piece::Text { x, .. } = &lines[1].pieces[1] else { panic!() };
        assert_eq!(*x, 44, "'er' follows 'bold'");
    }

    #[test]
    fn long_words_break_between_characters() {
        let lines = layout(&[t("abcdefghijkl", 20)], 50, &TextStyle::default(), &FixedMeasure);
        assert_eq!(lines.iter().map(line_texts).collect::<Vec<_>>(), vec![vec!["abcd"], vec!["efgh"], vec!["ijkl"]]);
    }

    #[test]
    fn boxes_and_breaks() {
        let atoms = [t("a", 20), Atom::Box { w: 60, h: 40, id: 7 }, Atom::Break, t("b", 20)];
        let lines = layout(&atoms, 500, &TextStyle::default(), &FixedMeasure);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].height, 40);
        assert!(matches!(lines[0].pieces[1], Piece::Box { x: 11, y: 0, w: 60, h: 40, id: 7 }));
        let Piece::Text { y, .. } = lines[0].pieces[0] else { panic!() };
        assert_eq!(y, 40 - 25, "text sits on the line's bottom");
    }
}
