//! Jupyter notebooks: markdown, coloured code, and saved outputs; nothing is run.

mod support;

use qlite::documents::{self, syntax, Document, FixedMeasure, Frame, Item, OpenContext, Rect, Viewport};
use support::TempDir;

fn png_b64(w: u32, h: u32) -> String {
    let mut v = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    v.extend(w.to_be_bytes());
    v.extend(h.to_be_bytes());
    v.extend([8, 2, 0, 0, 0, 0, 0, 0, 0]);
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::new();
    for c in v.chunks(3) {
        let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            s.push(if i <= c.len() { A[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    // Notebooks wrap base64 in lines; the escaped newline must not reach the decoder.
    format!("{}\\n{}", &s[..8], &s[8..])
}

fn notebook() -> String {
    format!(
        r##"{{
 "cells": [
  {{"cell_type": "markdown", "metadata": {{}}, "source": ["# Sales report\n", "Some *notes* here."]}},
  {{"cell_type": "code", "execution_count": 3, "metadata": {{}}, "source": ["import math\n", "print(\"café\")  # say hi"],
   "outputs": [
    {{"output_type": "stream", "name": "stdout", "text": ["café\n"]}},
    {{"output_type": "display_data", "data": {{"image/png": "{png}", "text/plain": ["<Figure>"]}}, "metadata": {{}}}},
    {{"output_type": "execute_result", "execution_count": 3, "data": {{"text/html": ["<b>x</b>"]}}, "metadata": {{}}}},
    {{"output_type": "error", "ename": "ZeroDivisionError", "evalue": "division by zero", "traceback": ["\u001b[0;31mZeroDivisionError\u001b[0m: division by zero"]}}
   ]}},
  {{"cell_type": "markdown", "metadata": {{}}, "source": "After"}}
 ],
 "metadata": {{"kernelspec": {{"language": "python", "name": "python3"}}}},
 "nbformat": 4, "nbformat_minor": 5
}}"##,
        png = png_b64(200, 100)
    )
}

fn rect_of(f: &Frame, needle: &str) -> Rect {
    f.items
        .iter()
        .find_map(|i| match i {
            Item::Text { rect, text, .. } if text.contains(needle) => Some(*rect),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no {needle:?} in {:?}", f.texts()))
}

#[test]
fn cells_and_outputs_show_with_code_coloured() {
    let dir = TempDir::new("ipynb");
    let p = dir.join("report.ipynb");
    std::fs::write(&p, notebook()).unwrap();
    assert_eq!(documents::type_of(&p), "ipynb");
    let mut doc: Box<dyn Document> = documents::open(&p, &OpenContext::default());
    assert_eq!(doc.kind(), "ipynb");
    let f = doc.view(&Viewport::new(900, 4000), &FixedMeasure);
    let t = f.texts().join("|");
    for want in ["Sales report", "notes", "In [3]:", "import", "café", "[HTML output]", "ZeroDivisionError: division by zero", "After"] {
        assert!(t.contains(want), "{want} in {t}");
    }
    assert!(!t.contains("[0;31m"), "terminal colour codes are stripped: {t}");
    assert!(!t.contains("<Figure>"), "the picture is shown, not its text: {t}");
    let import = f.items.iter().find_map(|i| match i {
        Item::Text { text, style, .. } if text == "import" => Some(style.color),
        _ => None,
    });
    assert_eq!(import, Some(syntax::LITERAL), "Python keywords are coloured");
    assert!(rect_of(&f, "[HTML output]").y >= rect_of(&f, "café").bottom() + 100, "the 200x100 picture sits between: {t}");
}

#[test]
fn json_that_isnt_a_notebook_gets_a_card() {
    let dir = TempDir::new("ipynb-bad");
    for (name, body) in [("a.ipynb", "{\"cells\": 5"), ("b.ipynb", "[1, 2]"), ("deep.ipynb", &"[".repeat(10_000))] {
        let p = dir.join(name);
        std::fs::write(&p, body).unwrap();
        assert_eq!(documents::open(&p, &OpenContext::default()).kind(), "file-card", "{name}");
    }
}

#[test]
fn json_with_too_many_values_is_refused() {
    use qlite::documents::json::{parse, MAX_VALUES};
    let at_cap = format!("[{}]", vec!["1"; MAX_VALUES - 1].join(","));
    assert!(parse(at_cap.as_bytes()).is_some());
    let over = format!("[{}]", vec!["1"; MAX_VALUES].join(","));
    assert!(parse(over.as_bytes()).is_none());
}
