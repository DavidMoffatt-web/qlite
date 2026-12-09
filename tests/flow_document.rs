//! The flow document every scrolling-column format shares, tested through its own interface
//! with hand-built blocks and a fake picture source, and the shared character budget through
//! the formats that parse within it.

mod support;

use std::{cell::RefCell, rc::Rc};

use qlite::documents::{
    self,
    flow::{self, Block, Budget, FlowDocument, Inline, Para, PictureSource, RunStyle},
    Document, FixedMeasure, Frame, Item, OpenContext, Viewport,
};
use support::TempDir;

fn para(text: &str) -> Block {
    Block::Para(Para { inlines: vec![Inline::Text(text.to_string(), RunStyle::default())], ..Para::default() })
}

fn picture(key: &str, h: i32) -> Block {
    Block::Para(Para { inlines: vec![Inline::Picture { key: Some(key.to_string()), w: 100, h }], ..Para::default() })
}

fn doc<P: PictureSource>(blocks: Vec<Block>, pictures: P) -> FlowDocument<P> {
    FlowDocument::new("test", Budget::default().finish(blocks), pictures, qlite::documents::Background::INLINE)
}

fn view(d: &mut dyn Document, vp: &Viewport) -> Frame {
    d.view(vp, &FixedMeasure)
}

/// Records every key it is asked for; has no bytes for any of them.
#[derive(Clone, Default)]
struct Recorder(Rc<RefCell<Vec<String>>>);

impl PictureSource for Recorder {
    fn load(&mut self, key: &str) -> Option<Vec<u8>> {
        self.0.borrow_mut().push(key.to_string());
        None
    }
}

fn placeholders(f: &Frame) -> usize {
    f.items.iter().filter(|i| matches!(i, Item::Fill { color, .. } if *color == qlite::documents::theme::Palette::LIGHT.edge)).count()
}

#[test]
fn draws_its_blocks_and_reports_its_kind() {
    let mut d = doc(vec![para("First paragraph"), para("Second paragraph")], flow::NoPictures);
    assert_eq!(d.kind(), "test");
    assert!(!d.capped());
    let f = view(&mut d, &Viewport::new(600, 400));
    let texts = f.texts();
    assert!(texts.iter().any(|t| t.contains("First")) && texts.iter().any(|t| t.contains("Second")), "{texts:?}");
    let first = f.items.iter().find_map(|i| match i {
        Item::Text { rect, text, .. } if text.contains("First") => Some(*rect),
        _ => None,
    });
    assert!(first.unwrap().x >= 28, "text sits inside the margin");
}

#[test]
fn pictures_load_only_when_they_scroll_into_view_and_failures_are_remembered() {
    let rec = Recorder::default();
    let mut blocks = vec![picture("top", 50)];
    blocks.extend((0..200).map(|i| para(&format!("Line {i}"))));
    blocks.push(picture("bottom", 50));
    let mut d = doc(blocks, rec.clone());
    let vp = Viewport::new(600, 300);

    let f = view(&mut d, &vp);
    assert_eq!(*rec.0.borrow(), ["top"], "only the picture on screen is asked for");
    assert_eq!(placeholders(&f), 1, "a picture with no bytes draws as a labelled box");

    view(&mut d, &vp);
    assert_eq!(rec.0.borrow().len(), 1, "a failed picture is not asked for again");

    let end = Viewport { scroll_y: i32::MAX / 4, ..vp };
    let height = d.view(&end, &FixedMeasure).extent.height;
    view(&mut d, &Viewport { scroll_y: height - vp.height, ..vp });
    assert_eq!(*rec.0.borrow(), ["top", "bottom"]);
}

#[test]
fn text_only_views_carry_only_text() {
    let mut d = doc(vec![picture("p", 50), para("Words")], Recorder::default());
    let f = view(&mut d, &Viewport { text_only: true, ..Viewport::new(600, 400) });
    assert!(!f.items.is_empty());
    assert!(f.items.iter().all(|i| matches!(i, Item::Text { .. })), "no fills or bitmaps in a text-only view");
}

#[test]
fn a_long_document_lays_out_as_it_scrolls() {
    let blocks: Vec<Block> = (0..20_000).map(|i| para(&format!("Paragraph number {i}"))).collect();
    let mut d = doc(blocks, flow::NoPictures);
    view(&mut d, &Viewport::new(600, 400));
    assert!(d.busy(), "the first view lays out what it shows, not all 20,000 paragraphs");
    // A view near the guessed end lays out everything, so it lands on the real end.
    let vp = Viewport::new(600, 400);
    let height = view(&mut d, &Viewport { scroll_y: i32::MAX / 4, ..vp }).extent.height;
    assert!(!d.busy());
    let f = view(&mut d, &Viewport { scroll_y: height - vp.height, ..vp });
    assert!(f.texts().iter().any(|t| t.contains("Paragraph number 19999")));
}

#[test]
fn a_document_cut_by_its_budget_says_so() {
    let budget = Budget::new(10);
    let kept = budget.text("A long first paragraph");
    assert!(budget.spent());
    let mut d = FlowDocument::new("test", budget.finish(vec![para(kept)]), flow::NoPictures, qlite::documents::Background::INLINE);
    assert!(d.capped());
    let f = view(&mut d, &Viewport::new(600, 400));
    let texts = f.texts();
    assert!(texts.iter().any(|t| t.contains("A long fir")), "{texts:?}");
    assert!(!texts.iter().any(|t| t.contains("paragraph")), "{texts:?}");
    assert!(texts.last().unwrap().contains("Only the first part"), "{texts:?}");
}

// ---------------------------------------------------------------------------------------------
// The budget through the formats.

/// About 1.2 million characters of text in `n`-character paragraphs.
fn many_words(n: usize) -> Vec<String> {
    let line = "word ".repeat(n / 5);
    vec![line; 1_200_000 / n]
}

fn last_texts(d: &mut Box<dyn Document>) -> Vec<String> {
    let vp = Viewport::new(800, 600);
    let h = d.view(&Viewport { scroll_y: i32::MAX / 4, ..vp }, &FixedMeasure).extent.height;
    d.view(&Viewport { scroll_y: h - vp.height, ..vp }, &FixedMeasure).texts().into_iter().map(String::from).collect()
}

#[test]
fn rtf_stops_at_the_budget_with_the_note() {
    let dir = TempDir::new("flow-rtf");
    let p = dir.join("big.rtf");
    let mut rtf = String::from(r"{\rtf1\ansi ");
    for line in many_words(1000) {
        rtf.push_str(&line);
        rtf.push_str("\\par\n");
    }
    rtf.push_str("THE END\\par}");
    std::fs::write(&p, rtf).unwrap();
    let mut d = documents::open(&p, &OpenContext::default());
    assert_eq!(d.kind(), "rtf");
    assert!(d.capped());
    let texts = last_texts(&mut d);
    assert!(texts.last().unwrap().contains("Only the first part"), "{texts:?}");
    assert!(!texts.iter().any(|t| t.contains("THE END")));
}

#[test]
fn a_small_file_is_not_capped() {
    let dir = TempDir::new("flow-small");
    let p = dir.join("small.rtf");
    std::fs::write(&p, r"{\rtf1\ansi Hello\par}").unwrap();
    let d = documents::open(&p, &OpenContext::default());
    assert_eq!(d.kind(), "rtf");
    assert!(!d.capped());
}

#[test]
fn plain_email_bodies_have_their_own_budget() {
    let body = many_words(1000).join("\n");
    let blocks = documents::mail::html::text_blocks(&body);
    let Some(Block::Para(last)) = blocks.last() else { panic!("paragraphs") };
    assert!(matches!(&last.inlines[0], Inline::Text(t, _) if t.starts_with("Only the first part")));
    assert!(blocks.len() < 1_200_000 / 1000 + 1, "reading stopped at the budget");
}

#[test]
fn html_email_bodies_have_their_own_budget() {
    let html: String = many_words(1000).iter().map(|l| format!("<p>{l}</p>")).collect::<String>() + "<p>THE END</p>";
    let parsed = documents::mail::html::blocks(&html, &mut |_| None);
    let Some(Block::Para(last)) = parsed.blocks.last() else { panic!("paragraphs") };
    assert!(matches!(&last.inlines[0], Inline::Text(t, _) if t.starts_with("Only the first part")));
}
