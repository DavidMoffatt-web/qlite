//! PowerPoint 97-2003 presentations, tested with a minimal .ppt built here: a current-user
//! record, a user edit and persist directory, the document's slide list and one slide drawing.

mod support;

use qlite::documents::{self, ppt, FixedMeasure, OpenContext, Viewport};
use support::{write_compound, TempDir};

/// A record: header (version, instance, type, length) and body.
fn rec(ver: u16, inst: u16, kind: u16, body: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(8 + body.len());
    v.extend_from_slice(&(ver | inst << 4).to_le_bytes());
    v.extend_from_slice(&kind.to_le_bytes());
    v.extend_from_slice(&(body.len() as u32).to_le_bytes());
    v.extend_from_slice(body);
    v
}
fn container(kind: u16, inst: u16, parts: &[Vec<u8>]) -> Vec<u8> {
    rec(0xF, inst, kind, &parts.concat())
}
fn chars(s: &str) -> Vec<u8> {
    rec(0, 0, 0x0FA0, &s.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<u8>>())
}
fn header(t: u32) -> Vec<u8> {
    rec(0, 0, 0x0F9F, &t.to_le_bytes())
}
fn u32s(v: &[u32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

fn write_ppt(path: &std::path::Path) {
    // Slide list: slide 1 (persist id 2) and slide 2 (persist id 3, no drawing of its own).
    let slide_list = container(
        0x0FF0,
        0,
        &[
            rec(0, 0, 0x03F3, &u32s(&[2, 0, 0, 256, 0])),
            header(0),
            chars("Quarterly results"),
            header(1),
            chars("Revenue up 12%\rCosts flat"),
            rec(0, 0, 0x03F3, &u32s(&[3, 0, 0, 257, 0])),
            header(0),
            chars("Next steps"),
        ],
    );
    let document = container(0x03E8, 0, &[slide_list]);
    // Slide 1's drawing: the title placeholder refers to the slide list's text, the body
    // placeholder too, and a loose text box has its own text.
    let shape = |parts: &[Vec<u8>]| container(0xF004, 0, parts);
    let placeholder = |t: u8| container(0xF011, 0, &[rec(0, 0, 0x0BC3, &[0, 0, 0, 0, t, 0, 0, 0])]);
    let textbox = |parts: &[Vec<u8>]| container(0xF00D, 0, parts);
    let drawing = container(
        0x040C,
        0,
        &[container(
            0xF002,
            0,
            &[container(
                0xF003,
                0,
                &[
                    shape(&[placeholder(0x0D), textbox(&[rec(0, 0, 0x0F9E, &0u32.to_le_bytes())])]),
                    shape(&[placeholder(0x0E), textbox(&[rec(0, 0, 0x0F9E, &1u32.to_le_bytes())])]),
                    shape(&[textbox(&[header(4), rec(0, 0, 0x0FA8, b"A loose text box")])]),
                ],
            )],
        )],
    );
    let slide = container(0x03EE, 0, &[drawing]);
    // An older copy of slide 1, left over from a quick save: never shown.
    let stale = container(0x03EE, 0, &[textbox(&[header(0), chars("STALE TITLE")])]);

    let mut stream = Vec::new();
    let stale_at = stream.len() as u32;
    stream.extend(stale);
    let doc_at = stream.len() as u32;
    stream.extend(document);
    let slide_at = stream.len() as u32;
    stream.extend(slide);
    // The old edit maps slide 1 to the stale copy; the new one overrides it.
    let old_dir_at = stream.len() as u32;
    stream.extend(rec(0, 0, 0x1772, &u32s(&[1 | 2 << 20, doc_at, stale_at])));
    let old_edit_at = stream.len() as u32;
    stream.extend(rec(0, 0, 0x0FF5, &u32s(&[0, 3, 0, old_dir_at, 1, 4, 1])));
    let dir_at = stream.len() as u32;
    stream.extend(rec(0, 0, 0x1772, &u32s(&[2 | 1 << 20, slide_at])));
    let edit_at = stream.len() as u32;
    stream.extend(rec(0, 0, 0x0FF5, &u32s(&[0, 3, old_edit_at, dir_at, 1, 4, 1])));

    let user = rec(0, 0, 0x0FF6, &u32s(&[0x14, 0xE391_C05F, edit_at, 0]));
    write_compound(path, &[("/Current User", &user), ("/PowerPoint Document", &stream)]);
}

#[test]
fn slides_show_in_order_with_titles_bullets_and_text_boxes() {
    let dir = TempDir::new("ppt");
    let p = dir.join("deck.ppt");
    write_ppt(&p);
    let mut doc = documents::open(&p, &OpenContext::default());
    assert_eq!(doc.kind(), "ppt", "{:?}", doc.view(&Viewport::new(800, 600), &FixedMeasure).texts());
    let t: Vec<String> = doc.view(&Viewport::new(800, 2000), &FixedMeasure).texts().into_iter().map(str::to_string).collect();
    let pos = |s: &str| t.iter().position(|x| x == s).unwrap_or_else(|| panic!("{s:?} missing: {t:?}"));
    assert!(pos("SLIDE 1") < pos("Quarterly results"));
    assert!(pos("Quarterly results") < pos("Revenue up 12%"));
    assert!(pos("Revenue up 12%") < pos("Costs flat"));
    assert!(pos("Costs flat") < pos("A loose text box"));
    assert!(pos("A loose text box") < pos("SLIDE 2"));
    assert!(pos("SLIDE 2") < pos("Next steps"), "a slide without a drawing uses the slide list's text");
    assert!(t.iter().filter(|s| *s == "\u{2022}").count() == 2, "body lines are bullets: {t:?}");
    assert!(!t.iter().any(|s| s.contains("STALE")), "old copies are never shown: {t:?}");
}

#[test]
fn an_encrypted_or_foreign_file_gets_a_file_card() {
    let dir = TempDir::new("ppt2");
    let p = dir.join("locked.ppt");
    let user = rec(0, 0, 0x0FF6, &u32s(&[0x14, 0xF3D1_C4DF, 0, 0]));
    write_compound(&p, &[("/Current User", &user), ("/PowerPoint Document", b"")]);
    let mut doc = documents::open(&p, &OpenContext::default());
    assert_eq!(doc.kind(), "file-card");
    assert!(doc.view(&Viewport::new(600, 400), &FixedMeasure).texts().join(" ").contains("password"));
    let q = dir.join("x.ppt");
    std::fs::write(&q, b"not a presentation").unwrap();
    assert_eq!(documents::open(&q, &OpenContext::default()).kind(), "file-card");
}

/// The two streams of a presentation whose slide list names `slide` `times` times over.
fn streams(slide: Vec<u8>, times: usize) -> (Vec<u8>, Vec<u8>) {
    let persists: Vec<Vec<u8>> = (0..times).map(|_| rec(0, 0, 0x03F3, &u32s(&[2, 0, 0, 256, 0]))).collect();
    let mut stream = container(0x03E8, 0, &[container(0x0FF0, 0, &persists)]);
    let slide_at = stream.len() as u32;
    stream.extend(slide);
    let dir_at = stream.len() as u32;
    stream.extend(rec(0, 0, 0x1772, &u32s(&[1 | 2 << 20, 0, slide_at])));
    let edit_at = stream.len() as u32;
    stream.extend(rec(0, 0, 0x0FF5, &u32s(&[0, 3, 0, dir_at, 1, 4, 1])));
    (rec(0, 0, 0x0FF6, &u32s(&[0x14, 0xE391_C05F, edit_at, 0])), stream)
}

#[test]
fn a_record_claiming_to_reach_past_its_parent_is_cut_off_there() {
    // Each pair: a container 8 bytes long holding only the header of a container that claims
    // to run to the end of the file. Read at its word, each would show everything after it
    // again, doubling the text for every pair.
    let mut parts: Vec<Vec<u8>> = Vec::new();
    for _ in 0..8 {
        let mut inner = rec(0xF, 0, 0x1234, &[]);
        inner[4..8].copy_from_slice(&0x7FFF_FFFFu32.to_le_bytes());
        parts.push(container(0x1234, 0, &[inner]));
    }
    parts.push(rec(0, 0, 0x0FA8, b"Said once"));
    let (user, stream) = streams(container(0x03EE, 0, &parts), 1);
    let slides = ppt::slides(&user, &stream).unwrap();
    let said: usize = slides.iter().flatten().filter(|(_, t)| t == "Said once").count();
    assert_eq!(said, 1);
}

#[test]
fn text_named_many_times_over_stops_at_the_text_limit() {
    // One slide of 1 MB, listed 100 times: 100 MB of text from a 1 MB file.
    let slide = container(0x03EE, 0, &[rec(0, 0, 0x0FA8, &vec![b'a'; 1024 * 1024])]);
    let (user, stream) = streams(slide, 100);
    let slides = ppt::slides(&user, &stream).unwrap();
    let total: usize = slides.iter().flatten().map(|(_, t)| t.len()).sum();
    assert!(total > 0 && total <= ppt::MAX_TEXT, "{total}");
}

#[test]
fn edits_that_name_each_other_in_a_circle_are_followed_once() {
    let (user, mut stream) = streams(container(0x03EE, 0, &[rec(0, 0, 0x0FA8, b"Hello")]), 1);
    let first_at = u32::from_le_bytes(user[16..20].try_into().unwrap()) as usize;
    // A second, later edit with a big directory of its own; each edit names the other as the
    // one before it. Followed round and round, the directory would be read a thousand times.
    let dir_at = stream.len() as u32;
    let runs: Vec<u32> = (0..250).flat_map(|_| std::iter::once(100 | 4095 << 20).chain(std::iter::repeat(0).take(4095))).collect();
    stream.extend(rec(0, 0, 0x1772, &u32s(&runs)));
    let second_at = stream.len() as u32;
    stream.extend(rec(0, 0, 0x0FF5, &u32s(&[0, 3, first_at as u32, dir_at, 1, 4, 1])));
    stream[first_at + 16..first_at + 20].copy_from_slice(&second_at.to_le_bytes());
    let started = std::time::Instant::now();
    assert_eq!(ppt::slides(&user, &stream).unwrap().len(), 1);
    assert!(started.elapsed().as_secs() < 5, "{:?}", started.elapsed());
}
