//! JSON and XML in the text view: coloured tokens and reformatted minified files.

mod support;

use qlite::documents::{
    self,
    syntax::{self, State, Syntax},
    Color, FixedMeasure, Frame, Item, OpenContext, Viewport,
};
use support::TempDir;

fn open(dir: &TempDir, name: &str, bytes: &[u8]) -> Box<dyn documents::Document> {
    let p = dir.join(name);
    std::fs::write(&p, bytes).unwrap();
    documents::open(&p, &OpenContext::default())
}

/// Text items with their colour and x.
fn colored(f: &Frame) -> Vec<(&str, Color, i32, i32)> {
    f.items
        .iter()
        .filter_map(|i| match i {
            Item::Text { rect, text, style } => Some((text.as_str(), style.color, rect.x, rect.y)),
            _ => None,
        })
        .collect()
}

fn color_of(f: &Frame, needle: &str) -> Color {
    colored(f).into_iter().find(|(t, ..)| *t == needle).unwrap_or_else(|| panic!("no {needle:?} in {:?}", f.texts())).1
}

/// The rows as drawn: the text items of each y joined.
fn rows(f: &Frame) -> Vec<String> {
    let mut out: Vec<(i32, String)> = Vec::new();
    for (t, _, _, y) in colored(f) {
        match out.last_mut() {
            Some((ly, s)) if *ly == y => s.push_str(t),
            _ => out.push((y, t.to_string())),
        }
    }
    out.into_iter().map(|(_, s)| s).collect()
}

#[test]
fn json_keys_strings_numbers_and_literals_get_colours() {
    let dir = TempDir::new("syntax");
    let mut doc = open(&dir, "a.json", b"{\n  \"name\": \"qlite\",\n  \"size\": 12.5,\n  \"ok\": true\n}\n");
    let f = doc.view(&Viewport::new(800, 600), &FixedMeasure);
    assert_eq!(color_of(&f, "\"name\""), syntax::KEY);
    assert_eq!(color_of(&f, "\"qlite\""), syntax::STRING);
    assert_eq!(color_of(&f, "12.5"), syntax::NUMBER);
    assert_eq!(color_of(&f, "true"), syntax::LITERAL);
    assert_eq!(rows(&f), vec!["{", "  \"name\": \"qlite\",", "  \"size\": 12.5,", "  \"ok\": true", "}"]);
    // The value is drawn to the right of its key on the same row.
    let (_, _, x_key, _) = colored(&f).into_iter().find(|(t, ..)| *t == "\"name\"").unwrap();
    let (_, _, x_val, _) = colored(&f).into_iter().find(|(t, ..)| *t == "\"qlite\"").unwrap();
    assert!(x_val > x_key);
}

#[test]
fn minified_json_is_pretty_printed() {
    let dir = TempDir::new("syntax");
    let body = format!("{{\"a\":[1,2,{{}}],\"b\":{{\"c\":\"x,y:{{z}}\"}},\"pad\":\"{}\"}}", "p".repeat(300));
    let mut doc = open(&dir, "min.json", body.as_bytes());
    let f = doc.view(&Viewport::new(4000, 2000), &FixedMeasure);
    let r = rows(&f);
    assert_eq!(&r[..8], ["{", "  \"a\": [", "    1,", "    2,", "    {}", "  ],", "  \"b\": {", "    \"c\": \"x,y:{z}\""]);
    assert_eq!(r.last().unwrap(), "}");
}

#[test]
fn short_or_formatted_json_is_left_alone() {
    let dir = TempDir::new("syntax");
    let mut doc = open(&dir, "a.json", b"{\"a\":1}");
    let f = doc.view(&Viewport::new(800, 600), &FixedMeasure);
    assert_eq!(rows(&f), vec!["{\"a\":1}"]);
}

#[test]
fn json_lines_are_coloured_but_never_reformatted() {
    let dir = TempDir::new("syntax");
    let line = format!("{{\"k\":\"{}\"}}\n", "v".repeat(400));
    let mut doc = open(&dir, "a.jsonl", line.repeat(3).as_bytes());
    let f = doc.view(&Viewport::new(8000, 600), &FixedMeasure);
    assert_eq!(rows(&f).len(), 3);
    assert_eq!(color_of(&f, "\"k\""), syntax::KEY);
}

#[test]
fn xml_tags_attributes_values_and_comments_get_colours() {
    let dir = TempDir::new("syntax");
    let xml = "<?xml version=\"1.0\"?>\n<root id=\"7\">\n  <!-- a\n  comment -->\n  <item>a &amp; b</item>\n</root>\n";
    let mut doc = open(&dir, "a.xml", xml.as_bytes());
    let f = doc.view(&Viewport::new(800, 600), &FixedMeasure);
    assert_eq!(color_of(&f, "<root"), syntax::TAG);
    assert_eq!(color_of(&f, "id"), syntax::ATTR);
    assert_eq!(color_of(&f, "\"7\""), syntax::VALUE);
    assert_eq!(color_of(&f, "  comment -->"), syntax::COMMENT, "the comment's second line is still a comment");
    assert_eq!(color_of(&f, "&amp;"), syntax::ENTITY);
    assert_eq!(rows(&f)[4], "  <item>a &amp; b</item>");
}

#[test]
fn xml_state_is_found_when_scrolled_into_a_multi_line_tag() {
    let dir = TempDir::new("syntax");
    let mut xml = String::from("<Project\n");
    for i in 0..200 {
        xml.push_str(&format!("  Attr{i}=\"v{i}\"\n"));
    }
    xml.push_str(">\n</Project>\n");
    let mut doc = open(&dir, "big.csproj", xml.as_bytes());
    let vp = Viewport::new(800, 300);
    let first = doc.view(&vp, &FixedMeasure);
    let lh = first.steps.line_y;
    let f = doc.view(&Viewport { scroll_y: 100 * lh, ..vp }, &FixedMeasure);
    let attr = colored(&f).into_iter().find(|(t, ..)| t.starts_with("Attr")).unwrap();
    assert_eq!(attr.1, syntax::ATTR, "{attr:?}");
}

#[test]
fn minified_xml_is_indented_with_text_only_elements_on_one_line() {
    let out = syntax::pretty_xml(b"<?xml version=\"1.0\"?><a x=\"1>2\"><b>text</b><c/><d><e></e></d><!-- note --></a>").unwrap();
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "<?xml version=\"1.0\"?>\n<a x=\"1>2\">\n  <b>text</b>\n  <c/>\n  <d>\n    <e></e>\n  </d>\n  <!-- note -->\n</a>"
    );
}

#[test]
fn xml_extensions_are_text_and_coloured() {
    use std::path::Path;
    for ext in ["xml", "csproj", "resx", "xaml", "plist", "config"] {
        assert_eq!(documents::type_of(Path::new(&format!("a.{ext}"))), "text", "{ext}");
        assert_eq!(Syntax::for_extension(ext), Syntax::Xml, "{ext}");
    }
    // SVG is drawn as a picture; shown as text (its switch off) it is coloured as XML.
    assert_eq!(documents::type_of(Path::new("a.svg")), "svg");
    assert_eq!(Syntax::for_extension("svg"), Syntax::Xml);
    assert_eq!(Syntax::for_extension("html"), Syntax::Xml, "HTML is coloured as markup");
}

#[test]
fn lexer_carries_state_across_lines() {
    let mut st = State::Text;
    syntax::spans(Syntax::Xml, "<a href=\"multi", &mut st);
    assert_eq!(st, State::Value(b'"'));
    let s = syntax::spans(Syntax::Xml, "line\" b=1>", &mut st);
    assert_eq!(s[0], (0..5, syntax::VALUE));
    assert_eq!(st, State::Text);
}
