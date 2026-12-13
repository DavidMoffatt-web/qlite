//! Light and dark with pictures and theme changes: pictures in plain content are blended on
//! the theme's paper, and a document already open follows a change of theme, with a stand-in
//! picture decoder passed in.

mod support;

use std::time::Duration;

use qlite::documents::{
    self,
    image::Source,
    platform::{Platform, PORTABLE},
    Host,
    theme::{self, Palette},
    Bitmap, Color, Document, FixedMeasure, Frame, Item, OpenContext, Size, Viewport,
};
use support::TempDir;

/// Every picture decodes to its backdrop colour, as a fully see-through one would.
fn blank(max: Size, bg: Color) -> Bitmap {
    let mut bgrx = Vec::with_capacity((max.width * max.height * 4) as usize);
    for _ in 0..max.width * max.height {
        bgrx.extend_from_slice(&[bg.b, bg.g, bg.r, 0]);
    }
    Bitmap { alpha: false, width: max.width, height: max.height, bgrx }
}

struct Clear;

impl Source for Clear {
    fn size(&self) -> Size {
        Size { width: 30, height: 30 }
    }
    fn decode(&mut self, max: Size, bg: Color) -> Result<Bitmap, String> {
        Ok(blank(documents::image::fit_within(self.size(), max), bg))
    }
}

static FAKE: Platform = Platform {
    decode_image: |_, max, bg| {
        std::thread::sleep(Duration::from_millis(30));
        Ok(blank(max, bg))
    },
    open_image: |_| Ok(Box::new(Clear)),
    ..PORTABLE
};

/// Documents opened with the fakes above; jobs run there and then.
fn host() -> Host {
    Host { platform: &FAKE, ..Host::INLINE }
}

fn png(w: u32, h: u32) -> Vec<u8> {
    let mut v = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    v.extend_from_slice(&w.to_be_bytes());
    v.extend_from_slice(&h.to_be_bytes());
    v.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
    v
}

fn open(dir: &TempDir, name: &str, body: &[u8]) -> Box<dyn Document> {
    let p = dir.join(name);
    std::fs::write(&p, body).unwrap();
    documents::open(&p, &OpenContext { host: host(), ..OpenContext::default() })
}

fn view(doc: &mut Box<dyn Document>) -> Frame {
    doc.view(&Viewport::new(900, 4000), &FixedMeasure)
}

/// Views until no picture is still loading and the document is idle.
fn settled(doc: &mut Box<dyn Document>, loading: Color) -> Frame {
    support::view_until(
        || view(doc),
        |f| !f.items.iter().any(|i| matches!(i, Item::Fill { color, .. } if *color == loading)),
    )
}

fn picture_colour(f: &Frame) -> Option<Color> {
    f.items.iter().find_map(|i| match i {
        Item::Bitmap { bitmap, .. } => Some(Color { b: bitmap.bgrx[0], g: bitmap.bgrx[1], r: bitmap.bgrx[2] }),
        _ => None,
    })
}

fn text_colour(f: &Frame, needle: &str) -> Color {
    f.items
        .iter()
        .find_map(|i| match i {
            Item::Text { text, style, .. } if text.contains(needle) => Some(style.color),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no {needle:?} in {:?}", f.texts()))
}

#[test]
fn a_markdown_picture_sits_on_the_paper_and_follows_the_theme() {
    let dir = TempDir::new("theme-md-picture");
    std::fs::write(dir.join("clear.png"), png(40, 20)).unwrap();
    theme::set_dark(true);
    let mut doc = open(&dir, "a.md", b"[a link](https://example.com)\n\n![clear](clear.png)\n");

    // While it decodes, its box is the dark palette's, not a light grey one.
    let first = view(&mut doc);
    assert!(first.items.iter().any(|i| matches!(i, Item::Fill { color, .. } if *color == Palette::DARK.loading)), "a dark loading box");
    let f = settled(&mut doc, Palette::DARK.loading);
    assert_eq!(f.background, Palette::DARK.paper);
    assert_eq!(picture_colour(&f), Some(Palette::DARK.paper), "see-through parts show the dark paper, not a white box");
    assert_eq!(text_colour(&f, "a link"), Palette::DARK.link);

    // Switching to light while open: the link and the picture follow, without reopening.
    theme::set_dark(false);
    let f = settled(&mut doc, Palette::LIGHT.loading);
    assert_eq!(f.background, Color::WHITE);
    assert_eq!(text_colour(&f, "a link"), Palette::LIGHT.link);
    assert_eq!(picture_colour(&f), Some(Color::WHITE));
}

#[test]
fn cards_follow_a_change_of_theme() {
    let dir = TempDir::new("theme-cards");
    let vcf = "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Ana Diaz\r\nTEL;TYPE=CELL:+44 1234\r\nEND:VCARD\r\n";
    theme::set_dark(false);
    let mut doc = open(&dir, "ana.vcf", vcf.as_bytes());
    let light = view(&mut doc);
    theme::set_dark(true);
    let dark = view(&mut doc);
    assert_eq!(dark.background, Palette::DARK.paper);
    let labels: Vec<Color> = [&light, &dark].iter().map(|f| text_colour(f, "Phone")).collect();
    assert_eq!(labels, [Palette::LIGHT.soft, Palette::DARK.soft], "the label colour is parsed again");
    assert_eq!(text_colour(&dark, "Ana Diaz"), Palette::DARK.text);
    theme::set_dark(false);
}

fn eml(png_b64: &str) -> String {
    format!(
        "From: Ana <ana@example.com>\r\nTo: Bo <bo@example.com>\r\nSubject: Numbers\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"m\"\r\n\r\n--m\r\nContent-Type: text/plain\r\n\r\nHello\r\n--m\r\nContent-Type: image/png; name=\"p.png\"\r\nContent-Disposition: attachment; filename=\"p.png\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{png_b64}\r\n--m--\r\n"
    )
}

fn mail_frame(doc: &mut Box<dyn Document>) -> Frame {
    let mut f = view(doc);
    for _ in 0..50 {
        if !doc.busy() && picture_colour(&f).is_some() {
            break;
        }
        f = view(doc);
    }
    f
}

#[test]
fn an_attached_picture_sits_on_the_email_paper_in_both_modes() {
    let dir = TempDir::new("theme-mail-picture");
    // Any bytes do: the stand-in decoder opens every picture.
    let body = eml("iVBORw0KGgo=");
    for pal in [Palette::LIGHT, Palette::DARK] {
        theme::set_dark(pal.dark);
        let mut doc = open(&dir, "m.eml", body.as_bytes());
        let f = mail_frame(&mut doc);
        assert_eq!(picture_colour(&f), Some(pal.paper), "dark: {}", pal.dark);
        assert_eq!(text_colour(&f, "From"), pal.label);
    }
    theme::set_dark(false);
}

#[test]
fn an_open_email_header_follows_a_change_of_theme() {
    let dir = TempDir::new("theme-mail-switch");
    theme::set_dark(false);
    let mut doc = open(&dir, "m.eml", eml("iVBORw0KGgo=").as_bytes());
    let light = mail_frame(&mut doc);
    theme::set_dark(true);
    let dark = mail_frame(&mut doc);
    assert_eq!(text_colour(&light, "From"), Palette::LIGHT.label);
    assert_eq!(text_colour(&dark, "From"), Palette::DARK.label);
    assert_eq!(text_colour(&dark, "Numbers"), Palette::DARK.text);
    assert_eq!(picture_colour(&dark), Some(Palette::DARK.paper), "the attached picture is decoded again on dark paper");
    theme::set_dark(false);
}

/// A player that never plays: enough for an audio file's cover and tags.
struct Silent;

impl documents::media::Engine for Silent {
    fn info(&self) -> documents::media::MediaInfo {
        documents::media::MediaInfo { duration: Some(Duration::from_secs(60)), ..Default::default() }
    }
    fn caps(&self) -> documents::media::Caps {
        documents::media::Caps::default()
    }
    fn clock(&self) -> Duration {
        Duration::ZERO
    }
    fn frame(&self) -> Option<std::sync::Arc<Bitmap>> {
        None
    }
    fn events(&mut self) -> Vec<documents::media::Event> {
        Vec::new()
    }
    fn run(&mut self, _: documents::media::Step) -> Result<(), String> {
        Ok(())
    }
}

#[test]
fn an_audio_files_see_through_cover_follows_a_change_of_theme() {
    theme::set_dark(false);
    let mut doc = documents::media::document(Box::new(Silent), "song.mp3".into(), false, Some(png(40, 40)), false, 100, &FAKE);
    let light = view(&mut doc);
    assert_eq!(picture_colour(&light), Some(theme::surround().bg));
    theme::set_dark(true);
    let dark = view(&mut doc);
    assert_eq!(dark.background, theme::surround().bg);
    assert_eq!(picture_colour(&dark), Some(theme::surround().bg), "the cover is decoded again on the dark surround");
    assert_ne!(picture_colour(&light), picture_colour(&dark));
    theme::set_dark(false);
}
