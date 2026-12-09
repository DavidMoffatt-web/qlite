//! Audio and video: the layout, the controls and the cover art in the tags, driven through a
//! stand-in player (Media Foundation exists only on Windows).

mod support;

use std::{sync::Arc, time::Duration};

use qlite::documents::{
    self,
    media::{self, clock, cover_art, layout, Event, PlayKey, Speed, Step},
    platform::PORTABLE,
    Bitmap, Document, FixedMeasure, Item, OpenContext, Viewport,
};
use support::{media_engine::SimEngine, TempDir};

fn vp() -> Viewport {
    Viewport::new(800, 600)
}

/// A preview of a stand-in file `secs` long, playing, with the opening steps taken.
fn playing(name: &str, video: bool, secs: u64) -> (SimEngine, Box<dyn Document>) {
    let e = SimEngine::new(secs, video);
    let mut doc = media::document(Box::new(e.clone()), name.into(), video, None, true, &PORTABLE);
    settle(&mut doc);
    e.steps();
    (e, doc)
}

/// Lets the player's events in, as the window does when it repaints.
fn settle(doc: &mut Box<dyn Document>) {
    for _ in 0..10 {
        doc.view(&vp(), &FixedMeasure);
    }
}

#[test]
fn audio_and_video_files_have_their_own_types_and_are_not_played_inside_an_email() {
    let p = |s: &str| std::path::PathBuf::from(s);
    for ext in ["mp3", "m4a", "aac", "wav", "wma", "flac"] {
        assert_eq!(documents::type_of(&p(&format!("a.{ext}"))), "audio", "{ext}");
    }
    for ext in ["mp4", "m4v", "mov", "wmv", "avi", "mkv", "webm", "3gp"] {
        assert_eq!(documents::type_of(&p(&format!("a.{ext}"))), "video", "{ext}");
        assert!(documents::embeddable(&p(&format!("clip.{ext}"))).is_err(), "{ext}");
    }
    assert!(documents::embeddable(&p("song.mp3")).is_err());
}

#[test]
fn off_windows_a_media_file_gets_a_card_saying_why() {
    let dir = TempDir::new("media");
    let path = dir.join("clip.mp4");
    std::fs::write(&path, b"\0\0\0\x18ftypisom").unwrap();
    let mut doc = documents::open(&path, &OpenContext::default());
    assert_eq!(doc.kind(), "file-card");
    let text = doc.view(&vp(), &FixedMeasure).texts().join("\n");
    assert!(text.contains("Media Foundation"), "{text}");
}

#[test]
fn the_button_plays_and_pauses_and_a_finished_file_starts_again() {
    let (e, mut doc) = playing("song.mp3", false, 60);
    let b = layout(&vp()).button;
    let (x, y) = (b.x + b.w / 2, b.y + b.h / 2);
    assert!(doc.click(&vp(), &FixedMeasure, x, y).is_some());
    settle(&mut doc);
    assert_eq!(e.steps(), [Step::Pause]);
    doc.click(&vp(), &FixedMeasure, x, y);
    settle(&mut doc);
    assert_eq!(e.steps(), [Step::Start(None)]);
    e.push(Event::Ended);
    settle(&mut doc);
    doc.click(&vp(), &FixedMeasure, x, y);
    settle(&mut doc);
    assert_eq!(e.steps(), [Step::Start(Some(Duration::ZERO))]);
}

#[test]
fn a_click_on_the_bar_seeks_to_that_point() {
    let (e, mut doc) = playing("clip.mp4", true, 100);
    let t = layout(&vp()).track;
    doc.click(&vp(), &FixedMeasure, t.x + t.w / 4, t.y + 1);
    let steps = e.steps();
    let [Step::Start(Some(at))] = steps[..] else { panic!("{steps:?}") };
    assert!((24_000..=26_000).contains(&at.as_millis()), "{at:?}");
}

#[test]
fn a_video_opened_without_autoplay_shows_its_first_frame_and_holds() {
    let e = SimEngine::new(10, true);
    let mut doc = media::document(Box::new(e.clone()), "clip.mp4".into(), true, None, false, &PORTABLE);
    settle(&mut doc);
    assert_eq!(e.steps(), [Step::Speed(Speed::Still), Step::Start(Some(Duration::ZERO))]);
    assert!(!e.sim.borrow().playing());
}

#[test]
fn a_click_on_a_video_plays_and_pauses_but_not_on_an_audio_files_tags() {
    let (e, mut video) = playing("clip.mp4", true, 10);
    video.click(&vp(), &FixedMeasure, 400, 200);
    assert_eq!(e.steps(), [Step::Pause]);
    let (e, mut audio) = playing("song.mp3", false, 10);
    assert!(audio.click(&vp(), &FixedMeasure, 400, 200).is_none());
    assert!(e.steps().is_empty());
}

#[test]
fn left_and_right_jump_five_seconds_inside_the_file_and_enter_toggles() {
    let (e, mut doc) = playing("song.mp3", false, 12);
    e.sim.borrow_mut().clock = Duration::from_secs(3);
    assert!(doc.media_key(PlayKey::Back));
    assert_eq!(e.steps(), [Step::Start(Some(Duration::ZERO))]);
    settle(&mut doc);
    e.sim.borrow_mut().clock = Duration::from_secs(10);
    doc.media_key(PlayKey::Forward);
    assert_eq!(e.steps(), [Step::Start(Some(Duration::from_secs(12)))]);
    settle(&mut doc);
    doc.media_key(PlayKey::Toggle);
    assert_eq!(e.steps(), [Step::Pause]);
}

#[test]
fn other_documents_leave_the_media_keys_to_scrolling() {
    let dir = TempDir::new("media");
    let path = dir.join("a.txt");
    std::fs::write(&path, "hello").unwrap();
    let mut doc = documents::open(&path, &OpenContext::default());
    assert!(!doc.media_key(PlayKey::Back));
    assert_eq!(doc.repaint_after(), None);
}

#[test]
fn a_video_frame_is_fitted_above_the_controls_with_its_shape_kept() {
    let mut e = SimEngine::new(10, true);
    e.frame = Some(Arc::new(Bitmap { alpha: false, width: 160, height: 90, bgrx: vec![0; 160 * 90 * 4] }));
    let mut doc = media::document(Box::new(e), "clip.mp4".into(), true, None, true, &PORTABLE);
    settle(&mut doc);
    let frame = doc.view(&vp(), &FixedMeasure);
    let content = layout(&vp()).content;
    let rect = frame
        .items
        .iter()
        .find_map(|i| match i {
            Item::Bitmap { rect, bitmap } if bitmap.width == 160 => Some(*rect),
            _ => None,
        })
        .expect("the frame is drawn");
    assert_eq!(rect.w, 800);
    assert_eq!(rect.h, 450);
    assert!(rect.y >= content.y && rect.bottom() <= content.bottom());
    // Video repaints as frames come; nothing to tick.
    assert_eq!(doc.repaint_after(), None);
}

#[test]
fn an_audio_file_shows_its_tags_and_time_and_ticks_only_while_playing() {
    let mut e = SimEngine::new(225, false);
    e.info.title = Some("Blue Train".into());
    e.info.artist = Some("John Coltrane".into());
    let mut doc = media::document(Box::new(e.clone()), "track01.mp3".into(), false, None, true, &PORTABLE);
    settle(&mut doc);
    e.sim.borrow_mut().clock = Duration::from_secs(61);
    let text = doc.view(&vp(), &FixedMeasure).texts().join("\n");
    for want in ["Blue Train", "John Coltrane", "track01.mp3", "1:01 / 3:45"] {
        assert!(text.contains(want), "{want}: {text}");
    }
    assert!(doc.repaint_after().is_some());
    doc.media_key(PlayKey::Toggle);
    settle(&mut doc);
    assert_eq!(doc.repaint_after(), None);
}

#[test]
fn a_preview_looks_again_while_the_player_has_not_answered() {
    let e = SimEngine::new(10, true);
    e.sim.borrow_mut().auto = false;
    let mut doc = media::document(Box::new(e.clone()), "clip.mp4".into(), true, None, true, &PORTABLE);
    assert!(doc.repaint_after().is_some(), "the start is waiting for its event");
    e.push(Event::Started);
    settle(&mut doc);
    assert_eq!(doc.repaint_after(), None);
}

#[test]
fn a_failure_is_shown_in_words() {
    let e = SimEngine::new(10, true);
    e.push(Event::Failed("Windows has no decoder for this file's audio or video".into()));
    let mut doc = media::document(Box::new(e), "clip.mkv".into(), true, None, true, &PORTABLE);
    let text = doc.view(&vp(), &FixedMeasure).texts().join("\n");
    assert!(text.contains("no decoder"), "{text}");
}

#[test]
fn clock_text() {
    assert_eq!(clock(Duration::from_secs(5)), "0:05");
    assert_eq!(clock(Duration::from_secs(600)), "10:00");
    assert_eq!(clock(Duration::from_secs(3723)), "1:02:03");
}

const JPEG: &[u8] = b"\xFF\xD8\xFF\xE0fake-jpeg";
const PNG: &[u8] = b"\x89PNGfake-png";

fn syncsafe(n: usize) -> [u8; 4] {
    [(n >> 21) as u8 & 0x7F, (n >> 14) as u8 & 0x7F, (n >> 7) as u8 & 0x7F, n as u8 & 0x7F]
}

fn id3v23(frames: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
    let mut body = Vec::new();
    for (id, data) in frames {
        body.extend_from_slice(*id);
        body.extend((data.len() as u32).to_be_bytes());
        body.extend([0, 0]);
        body.extend(data);
    }
    let mut tag = b"ID3\x03\x00\x00".to_vec();
    tag.extend(syncsafe(body.len()));
    tag.extend(body);
    tag
}

fn apic(kind: u8, encoding: u8, picture: &[u8]) -> Vec<u8> {
    let mut b = vec![encoding];
    b.extend(b"image/jpeg\0");
    b.push(kind);
    if encoding == 1 {
        b.extend(b"\xFF\xFEc\0\0\0"); // "c" in UTF-16 with a BOM, then the two-byte end
    } else {
        b.extend(b"cover\0");
    }
    b.extend(picture);
    b
}

#[test]
fn an_mp3s_front_cover_is_found_in_its_id3_tag() {
    let mut file = id3v23(&[(b"TIT2", b"\0Song".to_vec()), (b"APIC", apic(0, 0, PNG)), (b"APIC", apic(3, 1, JPEG))]);
    file.extend(b"\xFF\xFB audio frames");
    assert_eq!(cover_art(&file), Some(JPEG));
    // With no front cover, the first picture.
    let file = id3v23(&[(b"APIC", apic(0, 0, PNG))]);
    assert_eq!(cover_art(&file), Some(PNG));
}

#[test]
fn an_id3v22_pic_frame_is_read_too() {
    let mut pic = vec![0u8];
    pic.extend(b"JPG");
    pic.push(3);
    pic.extend(b"\0");
    pic.extend(JPEG);
    let mut body = b"PIC".to_vec();
    body.extend(&(pic.len() as u32).to_be_bytes()[1..]);
    body.extend(&pic);
    let mut file = b"ID3\x02\x00\x00".to_vec();
    file.extend(syncsafe(body.len()));
    file.extend(body);
    assert_eq!(cover_art(&file), Some(JPEG));
}

#[test]
fn a_flac_picture_block_is_found_even_behind_an_id3_tag() {
    let mut pic = Vec::new();
    pic.extend(3u32.to_be_bytes());
    pic.extend(10u32.to_be_bytes());
    pic.extend(b"image/jpeg");
    pic.extend(0u32.to_be_bytes());
    pic.extend([0u8; 16]);
    pic.extend((JPEG.len() as u32).to_be_bytes());
    pic.extend(JPEG);
    let mut flac = b"fLaC".to_vec();
    flac.extend([0x00, 0, 0, 34]);
    flac.extend([0u8; 34]); // STREAMINFO
    flac.push(0x80 | 6);
    flac.extend(&(pic.len() as u32).to_be_bytes()[1..]);
    flac.extend(&pic);
    assert_eq!(cover_art(&flac), Some(JPEG));
    let mut tagged = id3v23(&[(b"TIT2", b"\0Song".to_vec())]);
    tagged.extend(&flac);
    assert_eq!(cover_art(&tagged), Some(JPEG));
}

fn mp4_box(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut b = ((body.len() + 8) as u32).to_be_bytes().to_vec();
    b.extend(kind);
    b.extend(body);
    b
}

#[test]
fn an_m4as_cover_atom_is_found_wherever_moov_is() {
    let mut data = vec![0, 0, 0, 13, 0, 0, 0, 0];
    data.extend(JPEG);
    let covr = mp4_box(b"covr", &mp4_box(b"data", &data));
    let mut meta = vec![0u8; 4];
    meta.extend(mp4_box(b"hdlr", &[0u8; 25]));
    meta.extend(mp4_box(b"ilst", &covr));
    let moov = mp4_box(b"moov", &[mp4_box(b"mvhd", &[0u8; 100]), mp4_box(b"udta", &mp4_box(b"meta", &meta))].concat());
    let mut file = mp4_box(b"ftyp", b"M4A \0\0\0\0");
    file.extend(mp4_box(b"mdat", &[1u8; 500]));
    file.extend(&moov);
    assert_eq!(cover_art(&file), Some(JPEG));
}

#[test]
fn files_without_a_cover_or_with_broken_tags_have_none() {
    assert_eq!(cover_art(b""), None);
    assert_eq!(cover_art(b"RIFF\0\0\0\0WAVE"), None);
    assert_eq!(cover_art(b"ID3\x03\x00\x00\x7F\x7F\x7F\x7FAPIC"), None);
    let mut flac = b"fLaC".to_vec();
    flac.extend([0x86, 0xFF, 0xFF, 0xFF]);
    assert_eq!(cover_art(&flac), None);
    // A run of empty ID3 tags ends without a cover.
    let mut many = Vec::new();
    for _ in 0..10_000 {
        many.extend(b"ID3\x03\x00\x00\x00\x00\x00\x00");
    }
    assert_eq!(cover_art(&many), None);
}

#[test]
fn only_a_player_is_stopped_with_a_time_limit_when_the_viewer_exits() {
    let (_, audio) = playing("song.mp3", false, 10);
    let (_, video) = playing("clip.mp4", true, 10);
    assert!(audio.stop_before_exit() && video.stop_before_exit());
    let dir = TempDir::new("media-exit");
    let path = dir.join("notes.txt");
    std::fs::write(&path, b"hello").unwrap();
    assert!(!documents::open(&path, &OpenContext::default()).stop_before_exit());
}
