//! Text documents, tested through the document layer: given a file and a viewport,
//! which lines (or wrapped pieces of lines) are visible.

mod support;

use qlite::documents::{self, FixedMeasure, Measure, Nav, OpenContext, Viewport};
use support::TempDir;

fn open(dir: &TempDir, name: &str, bytes: &[u8]) -> Box<dyn documents::Document> {
    let p = dir.join(name);
    std::fs::write(&p, bytes).unwrap();
    documents::open(&p, &OpenContext::default())
}

#[test]
fn small_utf8_file_shows_its_lines() {
    let dir = TempDir::new("text");
    let mut doc = open(&dir, "notes.txt", "first line\nsecond line\r\nthird\n".as_bytes());
    assert_eq!(doc.kind(), "text");
    let f = doc.view(&Viewport::new(800, 400), &FixedMeasure);
    assert_eq!(f.texts(), vec!["first line", "second line", "third"]);
}

const ACCENTED: [&str; 3] = ["café crème", "naïve façade", "Øresund – 10 €"];

fn utf16(text: &str, big_endian: bool) -> Vec<u8> {
    let mut out = if big_endian { vec![0xFE, 0xFF] } else { vec![0xFF, 0xFE] };
    for u in text.encode_utf16() {
        out.extend(if big_endian { u.to_be_bytes() } else { u.to_le_bytes() });
    }
    out
}

fn shows_accented(bytes: &[u8]) {
    let dir = TempDir::new("text");
    let mut doc = open(&dir, "enc.txt", bytes);
    assert_eq!(doc.view(&Viewport::new(800, 400), &FixedMeasure).texts(), ACCENTED);
}

#[test]
fn utf8_without_bom() {
    shows_accented(ACCENTED.join("\n").as_bytes());
}

#[test]
fn utf8_with_bom() {
    shows_accented(&[b"\xEF\xBB\xBF", ACCENTED.join("\r\n").as_bytes()].concat());
}

#[test]
fn utf16_little_endian() {
    shows_accented(&utf16(&ACCENTED.join("\r\n"), false));
}

#[test]
fn utf16_big_endian() {
    shows_accented(&utf16(&(ACCENTED.join("\n") + "\n"), true));
}

#[test]
fn invalid_utf8_falls_back_to_the_ansi_codepage() {
    // Windows-1252 bytes, as Notepad saves "ANSI" on a Western-European system.
    let ansi: &[u8] = b"caf\xE9 cr\xE8me\r\nna\xEFve fa\xE7ade\r\n\xD8resund \x96 10 \x80\r\n";
    shows_accented(ansi);
}

/// Whether every text item fits its rect's width.
fn rows_fit(f: &documents::Frame) -> bool {
    f.items.iter().all(|i| match i {
        documents::Item::Text { rect, text, style } => FixedMeasure.text_width(text.trim_end(), style) <= rect.w,
        _ => true,
    })
}

const LONG: &str = "the quick brown fox jumps over the lazy dog and keeps running far beyond the edge of any window";

#[test]
fn long_lines_wrap_at_word_boundaries_and_rewrap_on_resize() {
    let dir = TempDir::new("text");
    let mut doc = open(&dir, "wrap.txt", format!("{LONG}\nafter\n").as_bytes());

    let wide = doc.view(&Viewport::new(2000, 400), &FixedMeasure);
    assert_eq!(wide.texts(), vec![LONG, "after"]);

    let narrow = doc.view(&Viewport::new(300, 400), &FixedMeasure);
    let t = narrow.texts();
    assert!(t.len() > 3, "wrapped into several rows: {t:?}");
    assert_eq!(t.last(), Some(&"after"));
    assert!(rows_fit(&narrow), "every row fits the window: {t:?}");
    let words: Vec<&str> = t[..t.len() - 1].iter().flat_map(|r| r.split_whitespace()).collect();
    assert_eq!(words, LONG.split(' ').collect::<Vec<_>>(), "rows break between words, none lost");

    let narrower = doc.view(&Viewport::new(200, 400), &FixedMeasure);
    assert!(narrower.texts().len() > t.len(), "resizing narrower re-wraps into more rows");
    assert!(rows_fit(&narrower));
}

#[test]
fn a_word_longer_than_the_window_is_broken() {
    let dir = TempDir::new("text");
    let word = "x".repeat(200);
    let mut doc = open(&dir, "word.txt", word.as_bytes());
    let f = doc.view(&Viewport::new(300, 400), &FixedMeasure);
    assert!(f.texts().len() > 1 && rows_fit(&f), "{:?}", f.texts());
    assert_eq!(f.texts().concat(), word);
}

#[test]
fn scrolling_counts_wrapped_rows() {
    let dir = TempDir::new("text");
    // 1000 lines that each wrap into several rows at 300 px, then a marker.
    let body: String = (0..1000).map(|i| format!("{i} {LONG}\n")).collect::<String>() + "THE END\n";
    let mut doc = open(&dir, "wrapped.log", body.as_bytes());
    let vp = Viewport::new(300, 400);
    let mut f = doc.view(&vp, &FixedMeasure);
    let rows_per_line = f.texts().iter().position(|r| r.starts_with("1 ")).unwrap() as i32;
    assert!(rows_per_line > 1);

    // Scrolling down by the rows of 500 lines brings line 500 to the top.
    f = doc.view(&vp.scrolled(0, f.steps.line_y * rows_per_line * 500), &FixedMeasure);
    assert!(f.texts()[..2].iter().any(|r| r.starts_with("500 ")), "{:?}", f.texts());
    for _ in 0..4 {
        let end = vp.navigate(Nav::End, &f.steps, f.extent);
        f = doc.view(&end, &FixedMeasure);
    }
    assert_eq!(f.texts().last(), Some(&"THE END"));
}

#[test]
fn a_huge_file_shows_its_first_lines_without_reading_the_rest() {
    let dir = TempDir::new("text");
    let p = dir.join("huge.log");
    std::fs::write(&p, "first\nsecond\n").unwrap();
    // 8 GB, sparse: reading it all would take far longer than the test is allowed.
    std::fs::OpenOptions::new().write(true).open(&p).unwrap().set_len(8 << 30).unwrap();
    let mut doc = documents::open(&p, &OpenContext::default());
    assert_eq!(doc.kind(), "text");
    let vp = Viewport::new(800, 600);
    let f = doc.view(&vp, &FixedMeasure);
    assert_eq!(&f.texts()[..2], ["first", "second"]);
    assert!(f.extent.height > 100 * vp.height, "the extent estimates the unseen rest: {:?}", f.extent);
    let next = doc.view(&vp.navigate(Nav::PageDown, &f.steps, f.extent), &FixedMeasure);
    assert!(!next.texts().is_empty());
}

#[test]
fn a_huge_line_is_shown_in_pieces_without_decoding_all_of_it() {
    let dir = TempDir::new("text");
    // 4 MB on one line (a log with no breaks, say), with an accented letter on every chunk.
    let line = "é,abc ".repeat((4 << 20) / 7);
    let mut doc = open(&dir, "min.log", format!("{line}\nlast\n").as_bytes());
    let vp = Viewport::new(800, 600);
    let f = doc.view(&vp, &FixedMeasure);
    assert!(f.texts()[0].starts_with("é,abc é,abc"), "{:?}", f.texts()[0]);
    assert!(rows_fit(&f));
    let mut f = f;
    for _ in 0..4 {
        f = doc.view(&vp.navigate(Nav::End, &f.steps, f.extent), &FixedMeasure);
    }
    assert_eq!(f.texts().last(), Some(&"last"));
    assert!(!f.texts().concat().contains('\u{FFFD}'), "no character split between pieces");
}

fn numbered(n: usize) -> String {
    (0..n).map(|i| format!("line {i}\n")).collect()
}

#[test]
fn scrolling_down_moves_the_visible_lines() {
    let dir = TempDir::new("text");
    let mut doc = open(&dir, "big.log", numbered(10_000).as_bytes());
    let vp = Viewport::new(600, 300);
    let top = doc.view(&vp, &FixedMeasure);
    assert_eq!(top.texts()[0], "line 0");
    assert!(!top.texts().contains(&"line 100"));

    let f = doc.view(&vp.scrolled(0, top.steps.line_y * 5_000), &FixedMeasure);
    let t = f.texts();
    // Line 5000 is at the top, give or take the page margin peeking out a sliver of the line above.
    assert!(t[..2].contains(&"line 5000"), "{t:?}");
    assert!(t.contains(&"line 5005") && !t.contains(&"line 4998") && !t.contains(&"line 5100"), "{t:?}");
}

#[test]
fn end_shows_the_last_line_and_nothing_after_it() {
    let dir = TempDir::new("text");
    let mut doc = open(&dir, "big.log", numbered(10_000).as_bytes());
    let vp = Viewport::new(600, 300);
    let mut f = doc.view(&vp, &FixedMeasure);
    // Extent may be an estimate until the end has been seen; End converges within a few paints.
    let mut end = vp;
    for _ in 0..4 {
        end = vp.navigate(Nav::End, &f.steps, f.extent);
        f = doc.view(&end, &FixedMeasure);
    }
    let t = f.texts();
    assert_eq!(t.last(), Some(&"line 9999"), "{t:?}");
    assert_eq!(end.navigate(Nav::End, &f.steps, f.extent), end, "extent is exact once the end is seen");
}

/// Text drawn the way Windows draws it: Chinese twice as wide as Latin.
struct WideMeasure;

impl Measure for WideMeasure {
    fn text_width(&self, text: &str, _style: &documents::TextStyle) -> i32 {
        text.chars().map(|c| if documents::wrap::wide(c).is_some() { 12 } else { 7 }).sum()
    }
    fn line_height(&self, _style: &documents::TextStyle) -> i32 {
        16
    }
}

/// (x, right edge, text) of each piece of text drawn.
fn drawn(f: &documents::Frame, m: &dyn Measure) -> Vec<(i32, i32, String)> {
    let item = |i: &documents::Item| match i {
        documents::Item::Text { rect, text, style } => Some((rect.x, rect.x + m.text_width(text.trim_end(), style), text.to_string())),
        _ => None,
    };
    f.items.iter().filter_map(item).collect()
}

#[test]
fn chinese_lines_wrap_before_the_edge_in_every_encoding() {
    let dir = TempDir::new("text-chinese");
    let line = "自动换行开关和快捷键".repeat(12);
    for (name, bytes) in [("u8.txt", line.clone().into_bytes()), ("u16.txt", utf16(&line, false)), ("mixed.txt", format!("log {line}").into_bytes())] {
        let mut doc = open(&dir, name, &bytes);
        // 30 characters fit a row as Latin, 17 as Chinese.
        let f = doc.view(&Viewport::new(230, 4000), &WideMeasure);
        let rows = drawn(&f, &WideMeasure);
        assert!(rows.len() >= 8, "{name}: {rows:?}");
        assert!(rows.iter().all(|r| r.1 <= 230 - 8), "{name}: {rows:?}");
        // Full rows end within a character of the edge, at the width drawn, not a guess.
        assert!(rows[..rows.len() - 1].iter().all(|r| r.1 > 230 - 8 - 12), "{name}: {rows:?}");
        assert!(rows.concat_text().ends_with(&line), "{name}: nothing lost");
        // As many rows as the index counted.
        assert_eq!(f.extent.height, rows.len() as i32 * 16 + 16, "{name}");
    }
}

trait ConcatText {
    fn concat_text(&self) -> String;
}

impl ConcatText for Vec<(i32, i32, String)> {
    fn concat_text(&self) -> String {
        self.iter().map(|r| r.2.as_str()).collect()
    }
}

#[test]
fn coloured_chinese_does_not_overlap_what_follows_it() {
    let dir = TempDir::new("text-chinese-json");
    let mut doc = open(&dir, "a.json", "{\"名字\": \"自动换行\", \"n\": 1}\n".as_bytes());
    let runs = drawn(&doc.view(&Viewport::new(2000, 400), &WideMeasure), &WideMeasure);
    assert!(runs.len() > 3, "{runs:?}");
    assert!(runs.windows(2).all(|w| w[0].1 <= w[1].0), "{runs:?}");
}

fn unwrapped(width: i32, height: i32) -> Viewport {
    Viewport { wrap: false, ..Viewport::new(width, height) }
}

#[test]
fn unwrapped_lines_take_one_row_and_scroll_sideways() {
    let dir = TempDir::new("text-nowrap");
    let long: String = (0..2000).map(|i| format!("w{i:04} ")).collect();
    let mut doc = open(&dir, "a.txt", format!("first\n{long}\nlast").as_bytes());
    let vp = unwrapped(300, 400);
    let f = doc.view(&vp, &FixedMeasure);
    assert_eq!(f.extent.height, 3 * f.steps.line_y + 16);
    assert_eq!(f.extent.width, 2000 * 6 * 8 + 16);
    let shown: usize = f.texts().iter().map(|t| t.len()).sum();
    assert!(shown < 600, "only what is near the window is drawn: {shown}");

    // The end of the line.
    let end = vp.scrolled(i32::MAX, 0).clamped(f.extent);
    let f = doc.view(&end, &FixedMeasure);
    let t = drawn(&f, &FixedMeasure);
    assert!(t.iter().any(|r| r.2.ends_with("w1999 ") && r.1 <= 300 && r.1 > 200), "{t:?}");

    // Scrolled on to where only short lines are, sideways goes as far as before.
    let mut doc = open(&dir, "b.txt", format!("{long}\n{}", "x\n".repeat(500)).as_bytes());
    let wide = doc.view(&vp, &FixedMeasure).extent.width;
    assert_eq!(doc.view(&vp.scrolled(500, 3000), &FixedMeasure).extent.width, wide);
}

#[test]
fn copying_an_unwrapped_line_takes_all_of_it_and_adds_nothing() {
    use qlite::preview::Preview;
    let dir = TempDir::new("text-nowrap-copy");
    let long = "自动 word ".repeat(400) + &"x".repeat(3000);
    let text = format!("{{\r\n{long}\r\n\r\nend");
    let mut p = Preview::new(open(&dir, "a.txt", text.as_bytes()));
    p.set_wrap(false);
    p.paint(300, 400, &WideMeasure);
    assert!(p.select_all());
    assert_eq!(p.copy(&WideMeasure).as_deref(), Some(text.as_str()));
}

#[test]
fn switching_wrap_keeps_the_line_at_the_top() {
    use qlite::preview::{Press, Preview};
    let dir = TempDir::new("text-wrap-switch");
    let body: String = (0..2000).map(|i| format!("{i} {LONG}\n")).collect();
    let mut p = Preview::new(open(&dir, "a.log", body.as_bytes()));
    let top = |p: &mut Preview| {
        let (f, _) = p.paint(300, 400, &FixedMeasure);
        // The first row below the window's top edge that starts a line.
        let starts = f.texts().iter().find_map(|t| t.split(' ').next().unwrap().parse::<i32>().ok());
        starts.unwrap()
    };
    assert_eq!(top(&mut p), 0);
    for _ in 0..40 {
        p.navigate(Nav::PageDown);
    }
    let _ = top(&mut p);
    assert_eq!(p.toggle_wrap(), Press::SaveWrap(false));
    let line = top(&mut p);
    assert!(line > 100, "{line}");
    p.navigate(Nav::WheelSideways(3));
    assert!(p.viewport().scroll_x > 0);
    for on in [true, false, true] {
        assert_eq!(p.toggle_wrap(), Press::SaveWrap(on));
        assert_eq!(top(&mut p), line);
        assert_eq!(p.viewport().scroll_x, 0);
    }
}

#[test]
fn only_text_can_be_switched() {
    use qlite::preview::{Press, Preview};
    let dir = TempDir::new("text-wrap-only");
    let mut p = Preview::new(open(&dir, "a.csv", b"a,b\n1,2\n"));
    p.set_wrap(false);
    assert!(p.viewport().wrap, "text inside other documents always wraps");
    assert_eq!(p.toggle_wrap(), Press::Nothing);
}

#[test]
fn the_wrap_button_is_in_both_places_and_answers_quick_clicks() {
    use qlite::documents::title_bar::Caption;
    use qlite::preview::{Click, Hit, Press, Preview};
    let dir = TempDir::new("text-wrap-button");
    for caption in [true, false] {
        let mut p = Preview::new(open(&dir, "a.txt", LONG.as_bytes()));
        p.set_pinned(Some(false));
        p.set_caption(caption.then(|| Caption { height: 32, reserve: 138, ..Caption::default() }));
        p.paint(800, 400, &FixedMeasure);
        let (x, y) = (-32..100).flat_map(|y| (0..800).map(move |x| (x, y))).find(|&(x, y)| p.button_at(x, y) == Some(Hit::Wrap)).expect("drawn");
        assert_eq!(y < 0, caption);
        assert_eq!(p.press(x, y, Click::Plain, &FixedMeasure), Press::SaveWrap(false));
        assert_eq!(p.press(x, y, Click::Double, &FixedMeasure), Press::SaveWrap(true));
    }
}

#[test]
fn chinese_after_a_space_starts_on_the_same_row_and_punctuation_stays_with_its_text() {
    let dir = TempDir::new("text-chinese-breaks");
    let line = format!("1. {}", "自动换行，快捷键（默认）。".repeat(20));
    let mut doc = open(&dir, "a.txt", line.as_bytes());
    for width in 200..260 {
        let rows = drawn(&doc.view(&Viewport::new(width, 4000), &WideMeasure), &WideMeasure);
        assert!(rows[0].2.starts_with("1. 自动"), "{rows:?}");
        assert!(rows.iter().all(|r| !r.2.starts_with(['，', '。', '）']) && !r.2.ends_with('（')), "{rows:?}");
        assert_eq!(rows.concat_text(), line);
    }
    // Korean has spaces between its words, and breaks there.
    let mut doc = open(&dir, "b.txt", "자동 줄바꿈 기능 단축키 기본값 설정 자동 줄바꿈 기능".as_bytes());
    let rows = drawn(&doc.view(&Viewport::new(150, 4000), &WideMeasure), &WideMeasure);
    assert!(rows.len() > 2 && rows[..rows.len() - 1].iter().all(|r| r.2.ends_with(' ')), "{rows:?}");
}

#[test]
fn switching_wrap_on_in_chinese_text_opened_without_it_keeps_the_line() {
    use qlite::preview::Preview;
    let dir = TempDir::new("text-chinese-switch");
    let body: String = (0..500).map(|i| format!("{i} {}\n", "自动换行".repeat(30))).collect();
    let mut p = Preview::new(open(&dir, "a.txt", body.as_bytes()));
    p.set_wrap(false);
    p.paint(300, 400, &WideMeasure);
    for _ in 0..5 {
        p.navigate(Nav::PageDown);
    }
    let first = |p: &mut Preview| p.paint(300, 400, &WideMeasure).0.texts()[0].split(' ').next().unwrap().to_string();
    // From a line's top edge, which is where switching puts it.
    let _ = p.toggle_wrap();
    let _ = p.toggle_wrap();
    let line = first(&mut p);
    let _ = p.toggle_wrap();
    assert_eq!(first(&mut p), line);
}
