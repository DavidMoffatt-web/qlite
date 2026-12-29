//! Jupyter notebooks (.ipynb): markdown cells rendered, code cells in a shaded box coloured
//! like source code, and each cell's outputs: text, pictures (PNG and JPEG), errors. HTML
//! and script outputs are only named: nothing in a notebook is run.
//!
//! The file is JSON, read by [`json`](super::json) straight from the map; pictures stay
//! base64 in the file until they scroll into view.

use crate::cut::Cut;
use std::{ops::Range, path::Path, sync::Arc};


use super::codec::{picture, transfer::Base64};
use super::flow::{Block, Budget, Cell, FlowDocument, Flowed, Inline, Para, PictureSource, RunStyle, Table};
use super::json::{self, Value};
use super::syntax::{self, State, Syntax};
use super::{linked::Check, markdown, theme::{self, Palette}, Color, Document, Family, FileBytes, Format, OpenContext};

pub const EXTENSIONS: &[&str] = &["ipynb"];

pub const FORMAT: Format = Format { name: "ipynb", extensions: EXTENSIONS, folders: false, open };

/// Larger notebooks are refused: the JSON is read whole.
const MAX_BYTES: u64 = 64 << 20;
const CODE_PT: f32 = 10.0;
const LABEL_PT: f32 = 9.0;
/// Base64 characters decoded to find a picture's size.
const HEAD: usize = 64 * 1024;
const DEFAULT_BOX: (i32, i32) = (320, 240);
/// Most pictures shown; outputs past it are named instead.
const MAX_PICTURES: usize = 300;

fn open(path: &Path, ctx: &OpenContext) -> Result<Box<dyn Document>, String> {
    super::link_strip::open(path, ctx, open_checked)
}

/// The notebook, the picture links in its markdown cells judged by `links`.
fn open_checked(path: &Path, ctx: &OpenContext, links: Arc<Check>) -> Result<Box<dyn Document>, String> {
    let file = crate::documents::file_access::open(path).map_err(|e| format!("This notebook can't be read: {e}"))?;
    if file.metadata().map_err(|e| e.to_string())?.len() > MAX_BYTES {
        return Err("This notebook is too large to preview".to_string());
    }
    let map = super::map_file(file.file(), ctx).map_err(|e| format!("This notebook can't be read: {e}"))?;
    let pal = theme::palette();
    let (flowed, pictures) = parse(&map, &links, &pal).ok_or("This isn't a Jupyter notebook, or it is damaged")?;
    Ok(FlowDocument::plain_boxed("ipynb", flowed, pal, Outputs { map, pictures, links }, reparse, ctx.host))
}

fn reparse(src: &Outputs, pal: &Palette) -> Option<Flowed> {
    parse(&src.map, &src.links, pal).map(|(flowed, _)| flowed)
}

/// The notebook's bytes, and where each output picture's base64 text is in them.
struct Outputs {
    map: FileBytes,
    /// Picture `i` is key `out:i`: its string pieces (a notebook may split one into lines).
    pictures: Vec<Vec<Range<usize>>>,
    /// Judges the pictures markdown cells link to.
    links: Arc<Check>,
}

/// The picture whose base64 text is in `pieces` of `src`, decoded from at most `limit`
/// characters.
fn decode(src: &[u8], pieces: &[Range<usize>], limit: usize) -> Vec<u8> {
    let mut b64 = Base64::default();
    let mut out = Vec::new();
    let mut fed = 0;
    for r in pieces {
        let text = json::unescape(src, r.clone());
        let take = text.len().min(limit - fed);
        b64.feed(&text.as_bytes()[..take], &mut out);
        fed += take;
        if fed >= limit {
            break;
        }
    }
    out
}

impl PictureSource for Outputs {
    fn load(&mut self, key: &str) -> Option<Vec<u8>> {
        match key.strip_prefix("out:") {
            Some(i) => Some(decode(&self.map, self.pictures.get(i.parse::<usize>().ok()?)?, usize::MAX)),
            None => markdown::read_picture(&self.links, Path::new(key)),
        }
    }
}

/// The colouring for the notebook's language.
fn syntax_for(nb: &Value, src: &[u8]) -> Syntax {
    let meta = nb.get(src, "metadata");
    let lang = meta
        .and_then(|m| m.get(src, "language_info"))
        .and_then(|l| l.get(src, "name"))
        .or_else(|| meta.and_then(|m| m.get(src, "kernelspec")).and_then(|k| k.get(src, "language")))
        .and_then(|v| v.text(src))
        .unwrap_or_else(|| "python".to_string())
        .to_ascii_lowercase();
    let ext = match lang.as_str() {
        "python" | "python3" | "ipython" => "py",
        "javascript" | "typescript" => "js",
        "c++" | "cpp" | "c++17" | "c++20" => "cpp",
        "c#" | "csharp" => "cs",
        "rust" => "rs",
        "powershell" => "ps1",
        "bash" | "sh" | "shell" => "sh",
        "sql" => "sql",
        "java" => "java",
        "go" => "go",
        "scala" => "scala",
        "ruby" => "rb",
        other => other,
    };
    Syntax::for_extension(ext)
}

/// The notebook in `bytes` as blocks, and where its output pictures are.
fn parse(bytes: &[u8], links: &Arc<Check>, pal: &Palette) -> Option<(Flowed, Vec<Vec<Range<usize>>>)> {
    let nb = json::parse(bytes)?;
    let cells = nb.get(bytes, "cells")?.items();
    let syntax = syntax_for(&nb, bytes);
    let budget = Budget::default();
    let mut blocks = Vec::new();
    let mut pictures = Vec::new();
    let mono = RunStyle { family: Some(Family::Mono), size_pt: Some(CODE_PT), color: Some(pal.text), ..RunStyle::default() };
    let label = RunStyle { size_pt: Some(LABEL_PT), color: Some(pal.muted), ..RunStyle::default() };
    for cell in cells {
        if budget.spent() {
            break;
        }
        let kind = cell.get(bytes, "cell_type").and_then(|v| v.text(bytes)).unwrap_or_default();
        let source = cell.get(bytes, "source").and_then(|v| v.text(bytes)).unwrap_or_default();
        let source = budget.lines(&source);
        match kind.as_str() {
            "markdown" => blocks.extend(markdown::parse(source, links, pal).blocks),
            "code" => {
                let count = cell.get(bytes, "execution_count").and_then(Value::number).map_or(" ".to_string(), |n| format!("{n}"));
                blocks.push(Block::Para(Para { inlines: vec![Inline::Text(format!("In [{count}]:"), label)], before: 120, mark: label, ..Para::default() }));
                blocks.push(code_box(source, syntax, mono, pal));
                for out in cell.get(bytes, "outputs").map(Value::items).unwrap_or(&[]) {
                    output(out, bytes, &budget, mono, label, pal, &mut pictures, &mut blocks);
                }
            }
            // Raw cells: as written.
            _ => blocks.push(text_para(source, mono)),
        }
    }
    let mut flowed = budget.finish_in(blocks, pal);
    // Each picture's size, from its first bytes.
    for block in &mut flowed.blocks {
        if let Block::Para(p) = block {
            for inline in &mut p.inlines {
                if let Inline::Picture { key: Some(k), w, h } = inline {
                    if let Some(i) = k.strip_prefix("out:").and_then(|i| i.parse::<usize>().ok()) {
                        (*w, *h) = pictures.get(i).and_then(|p| picture::size(&decode(bytes, p, HEAD))).unwrap_or(DEFAULT_BOX);
                    }
                }
            }
        }
    }
    Some((flowed, pictures))
}

/// Code in a shaded box, coloured line by line.
fn code_box(code: &str, syntax: Syntax, style: RunStyle, pal: &Palette) -> Block {
    let mut inlines = Vec::new();
    let mut state = State::Text;
    for (i, line) in code.trim_end_matches('\n').split('\n').enumerate() {
        if i > 0 {
            inlines.push(Inline::Break);
        }
        let line = line.trim_end_matches('\r').replace('\t', "    ");
        let mut at = 0;
        for (r, c) in syntax::spans(syntax, &line, &mut state) {
            if r.start > at {
                inlines.push(Inline::Text(line.cut(at..r.start).to_string(), style));
            }
            let c = if pal.dark { syntax::dark(syntax, c) } else { c };
            inlines.push(Inline::Text(line.cut(r.clone()).to_string(), RunStyle { color: Some(c), ..style }));
            at = r.end;
        }
        if at < line.len() {
            inlines.push(Inline::Text(line.cut(at..).to_string(), style));
        }
    }
    let cell = Cell { span: 1, shade: Some(pal.code_bg), blocks: vec![Block::Para(Para { inlines, mark: style, ..Para::default() })] };
    Block::Table(Table { grid: Vec::new(), rows: vec![vec![cell]], borders: true })
}

fn text_para(text: &str, style: RunStyle) -> Block {
    let mut inlines = Vec::new();
    for (i, line) in strip_ansi(text).trim_end_matches('\n').split('\n').enumerate() {
        if i > 0 {
            inlines.push(Inline::Break);
        }
        if !line.is_empty() {
            inlines.push(Inline::Text(line.trim_end_matches('\r').replace('\t', "    "), style));
        }
    }
    Block::Para(Para { inlines, mark: style, before: 60, ..Para::default() })
}

/// Terminal colour codes in tracebacks.
fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' && chars.peek() == Some(&'[') {
            for d in chars.by_ref() {
                if d.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

const ERROR: Color = Color::hex(0xB00020);
const ERROR_DARK: Color = Color::hex(0xF48771);

#[allow(clippy::too_many_arguments)]
fn output(out: &Value, src: &[u8], budget: &Budget, mono: RunStyle, label: RunStyle, pal: &Palette, pictures: &mut Vec<Vec<Range<usize>>>, blocks: &mut Vec<Block>) {
    let kind = out.get(src, "output_type").and_then(|v| v.text(src)).unwrap_or_default();
    match kind.as_str() {
        "stream" => {
            let text = out.get(src, "text").and_then(|v| v.text(src)).unwrap_or_default();
            blocks.push(text_para(budget.lines(&text), mono));
        }
        "error" => {
            let style = RunStyle { color: Some(if pal.dark { ERROR_DARK } else { ERROR }), ..mono };
            let tb = out.get(src, "traceback").map(|t| t.items().iter().filter_map(|l| l.text(src)).collect::<Vec<_>>().join("\n"));
            let text = tb.filter(|t| !t.is_empty()).unwrap_or_else(|| {
                let name = out.get(src, "ename").and_then(|v| v.text(src)).unwrap_or_default();
                let value = out.get(src, "evalue").and_then(|v| v.text(src)).unwrap_or_default();
                format!("{name}: {value}")
            });
            blocks.push(text_para(budget.lines(&text), style));
        }
        "execute_result" | "display_data" | "pyout" => {
            let Some(data) = out.get(src, "data") else { return };
            let picture = ["image/png", "image/jpeg"].iter().find_map(|t| data.get(src, t));
            if let Some(pic) = picture.filter(|_| pictures.len() < MAX_PICTURES) {
                let pieces = match pic {
                    Value::Str(r) => vec![r.clone()],
                    Value::Array(a) => a.iter().filter_map(|v| if let Value::Str(r) = v { Some(r.clone()) } else { None }).collect(),
                    _ => Vec::new(),
                };
                pictures.push(pieces);
                let key = format!("out:{}", pictures.len() - 1);
                let (w, h) = DEFAULT_BOX;
                blocks.push(Block::Para(Para { inlines: vec![Inline::Picture { key: Some(key), w, h }], before: 60, ..Para::default() }));
            } else if let Some(text) = data.get(src, "text/plain").and_then(|v| v.text(src)) {
                blocks.push(text_para(budget.lines(&text), mono));
            } else if let Some((kind, _)) = data.members(src).next() {
                let name = match kind.as_str() {
                    "text/html" => "HTML output",
                    k if k.contains("javascript") => "Script output",
                    k if k.starts_with("image/") => "Picture output",
                    _ => "Output",
                };
                blocks.push(Block::Para(Para { inlines: vec![Inline::Text(format!("[{name}]"), RunStyle { italic: Some(true), ..label })], before: 60, mark: label, ..Para::default() }));
            }
        }
        _ => {}
    }
}
