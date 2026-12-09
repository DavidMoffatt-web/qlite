//! Markdown, tested through the document layer: given a .md file and a viewport, what is
//! laid out where and how it is styled.

mod support;

use qlite::documents::{self, markdown, Family, FixedMeasure, Frame, Item, OpenContext, Rect, TextStyle, Viewport};
use support::TempDir;

fn open_with(dir: &TempDir, text: &str, ctx: &OpenContext) -> Box<dyn documents::Document> {
    let p = dir.join("readme.md");
    std::fs::write(&p, text).unwrap();
    documents::open(&p, ctx)
}

fn open(dir: &TempDir, text: &str) -> Box<dyn documents::Document> {
    open_with(dir, text, &OpenContext::default())
}

fn view(doc: &mut Box<dyn documents::Document>) -> Frame {
    doc.view(&Viewport::new(900, 3000), &FixedMeasure)
}

fn texts(f: &Frame) -> Vec<(Rect, &str, TextStyle)> {
    f.items
        .iter()
        .filter_map(|i| match i {
            Item::Text { rect, text, style } => Some((*rect, text.as_str(), *style)),
            _ => None,
        })
        .collect()
}

fn find<'f>(f: &'f Frame, needle: &str) -> (Rect, &'f str, TextStyle) {
    texts(f).into_iter().find(|(_, t, _)| t.contains(needle)).unwrap_or_else(|| panic!("no {needle:?} in {:?}", f.texts()))
}

#[test]
fn headings_emphasis_code_and_links_are_styled() {
    let dir = TempDir::new("md");
    let mut doc = open(&dir, "# Title\n\nSome **bold** and *slanted* and `code` and [a link](https://example.com).\n\n### Small\n");
    assert_eq!(doc.kind(), "markdown");
    let f = view(&mut doc);
    let (title, body) = (find(&f, "Title").2, find(&f, "Some").2);
    assert!(title.bold && title.size > body.size);
    assert!(find(&f, "Small").2.size < title.size);
    assert!(find(&f, "bold").2.bold);
    assert!(find(&f, "slanted").2.italic);
    assert_eq!(find(&f, "code").2.family, Family::Mono);
    assert!(find(&f, "a link").2.underline);
    assert!(!f.texts().iter().any(|t| t.contains('*') || t.contains('#') || t.contains('`')), "{:?}", f.texts());
}

#[test]
fn lists_get_bullets_numbers_and_task_boxes() {
    let dir = TempDir::new("md");
    let mut doc = open(&dir, "- one\n- two\n  - nested\n\n3. three\n4. four\n\n- [x] done\n- [ ] todo\n");
    let f = view(&mut doc);
    let t = f.texts();
    for label in ["\u{2022}", "\u{25E6}", "3.", "4.", "\u{2611}", "\u{2610}"] {
        assert!(t.contains(&label), "label {label:?} in {t:?}");
    }
    assert!(find(&f, "nested").0.x > find(&f, "two").0.x);
}

#[test]
fn code_blocks_keep_their_lines_in_a_shaded_box() {
    let dir = TempDir::new("md");
    let mut doc = open(&dir, "Before\n\n```rust\nfn main() {\n    let x = 1;\n}\n```\n\nAfter\n");
    let f = view(&mut doc);
    let (a, b) = (find(&f, "fn main").0, find(&f, "let x").0);
    assert!(b.y > a.y && b.x == a.x, "lines kept: {a:?} {b:?}");
    assert_eq!(find(&f, "let x").1, "    let x = 1;", "indent kept");
    assert_eq!(find(&f, "fn main").2.family, Family::Mono);
    assert!(f.items.iter().any(|i| matches!(i, Item::Fill { rect, .. } if rect.y < a.y && rect.bottom() > b.bottom())));
}

#[test]
fn tables_lay_out_in_columns_with_a_bold_header() {
    let dir = TempDir::new("md");
    let mut doc = open(&dir, "| Name | Qty |\n|------|----:|\n| Apples | 3 |\n| Pears | 12 |\n");
    let f = view(&mut doc);
    let (name, qty, apples) = (find(&f, "Name"), find(&f, "Qty"), find(&f, "Apples"));
    assert!(name.2.bold && !apples.2.bold);
    assert_eq!(name.0.y, qty.0.y);
    assert!(qty.0.x > name.0.x && apples.0.y > name.0.y);
}

#[test]
fn quotes_and_rules() {
    let dir = TempDir::new("md");
    let mut doc = open(&dir, "Plain\n\n> Quoted words\n\n---\n\nEnd\n");
    let f = view(&mut doc);
    assert!(find(&f, "Quoted").0.x > find(&f, "Plain").0.x);
    assert_ne!(find(&f, "Quoted").2.color, find(&f, "Plain").2.color);
}

#[test]
fn local_pictures_are_sized_from_their_header_and_web_pictures_show_their_description() {
    let dir = TempDir::new("md");
    // A PNG header saying 120 x 60 (the rest is missing, so it draws as a labelled box).
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    png.extend_from_slice(&120u32.to_be_bytes());
    png.extend_from_slice(&60u32.to_be_bytes());
    std::fs::create_dir_all(dir.join("img")).unwrap();
    std::fs::write(dir.join("img/pic one.png"), &png).unwrap();
    let mut doc = open(&dir, "Above\n\n![local](img/pic%20one.png)\n\n![a cat](https://example.com/cat.png)\n\nBelow\n");
    let f = support::view_until(|| view(&mut doc), |f| f.texts().contains(&"Picture"));
    assert!(f.texts().contains(&"Picture"), "{:?}", f.texts());
    assert!(find(&f, "[a cat]").2.italic);
    let gap = find(&f, "[a cat]").0.y - find(&f, "Above").0.bottom();
    assert!(gap >= 60, "the 60 px picture sits between them: {gap}");
}

#[test]
fn only_pictures_beside_the_file_are_opened() {
    let dir = TempDir::new("md");
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    png.extend_from_slice(&120u32.to_be_bytes());
    png.extend_from_slice(&60u32.to_be_bytes());
    std::fs::create_dir_all(dir.join("docs")).unwrap();
    std::fs::write(dir.join("pic.png"), &png).unwrap();
    let abs = dir.join("pic.png").to_string_lossy().replace('\\', "/");
    // A link that names a place by itself (another computer, a drive, the root, a file: URL)
    // is never opened, even when a picture is there: opening a share signs in to its server.
    let named = [
        abs.clone(),
        format!("file:///{}", abs.trim_start_matches('/')),
        format!("file://{abs}"),
        abs.replace('/', "%2F"),
        format!("/{abs}"),
        "\\\\server\\share\\pic.png".to_string(),
        "/\\server/share/pic.png".to_string(),
        "%5C%5Cserver%5Cshare%5Cpic.png".to_string(),
        "C:pic.png".to_string(),
        "pic.png:stream".to_string(),
    ];
    for link in &named {
        let mut doc = open(&dir, &format!("![far](<{link}>)\n"));
        let f = view(&mut doc);
        assert_eq!(f.texts(), vec!["[far]"], "{link}");
    }
    // Relative links still work, also up and back down.
    let mut doc = open(&dir, "![near](docs/../pic.png)\n");
    let f = support::view_until(|| view(&mut doc), |f| f.texts().contains(&"Picture"));
    assert!(f.texts().contains(&"Picture"), "{:?}", f.texts());
}

#[test]
fn raw_html_shows_its_text() {
    let dir = TempDir::new("md");
    let mut doc = open(&dir, "<p align=\"center\">\n  <b>Centered</b> words\n</p>\n\nNext\n");
    let f = view(&mut doc);
    let all = f.texts().concat();
    assert!(all.contains("Centered words") && !all.contains('<'), "{all}");
}

#[test]
fn off_or_too_big_shows_plain_text() {
    let dir = TempDir::new("md");
    let off = OpenContext { types: qlite::settings::TypeSet::default().without("markdown"), ..OpenContext::default() };
    let mut doc = open_with(&dir, "# Title\n", &off);
    assert_eq!(doc.kind(), "text");
    assert_eq!(view(&mut doc).texts(), vec!["# Title"]);
    let big = "word ".repeat(markdown::MAX_BYTES as usize / 5 + 10);
    assert_eq!(open(&dir, &big).kind(), "text");
}

#[test]
fn header_sizes_of_common_picture_types() {
    let gif = b"GIF89a\x40\x01\xF0\x00";
    assert_eq!(qlite::documents::codec::picture::header_size(gif), Some((320, 240)));
    let jpeg = [0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0, 0, 0xFF, 0xC0, 0x00, 0x11, 0x08, 0x01, 0x00, 0x02, 0x00, 0x03];
    assert_eq!(qlite::documents::codec::picture::header_size(&jpeg), Some((512, 256)));
    assert_eq!(qlite::documents::codec::picture::header_size(b"nope"), None);
}
