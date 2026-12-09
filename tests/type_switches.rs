//! The `[types]` switches hold wherever a file ends up: by its name, after a format hands it
//! on by its header, and inside another document.

mod support;

use qlite::documents::{self, Embedded, FixedMeasure, OpenContext, Viewport};
use qlite::settings::{Shown, TypeSet, SWITCHES, TYPES};
use support::TempDir;

fn off(name: &str) -> OpenContext {
    OpenContext { types: TypeSet::default().without(name), ..OpenContext::default() }
}

fn card_text(doc: &mut Box<dyn documents::Document>) -> String {
    doc.view(&Viewport::new(800, 400), &FixedMeasure).texts().join("\n")
}

/// Four MPEG transport stream packets: a sync byte every 188 bytes.
fn transport_stream() -> Vec<u8> {
    let mut b = vec![0u8; 188 * 4];
    for i in 0..4 {
        b[i * 188] = 0x47;
    }
    b
}

#[test]
fn a_ts_video_with_the_video_switch_off_gets_a_card_saying_so() {
    let dir = TempDir::new("ts-off");
    let p = dir.join("clip.ts");
    std::fs::write(&p, transport_stream()).unwrap();
    assert_eq!(documents::type_of(&p), "text", "the Helper only sees the text switch");
    let mut doc = documents::open(&p, &off("video"));
    assert_eq!(doc.kind(), "file-card");
    let t = card_text(&mut doc);
    assert!(t.contains("Video") && t.contains("off in Settings"), "{t}");
}

#[test]
fn typescript_still_opens_as_text_with_video_off() {
    let dir = TempDir::new("ts-code");
    let p = dir.join("app.ts");
    std::fs::write(&p, "export const x: number = 1;\n").unwrap();
    assert_eq!(documents::open(&p, &off("video")).kind(), "text");
}

#[test]
fn a_switched_off_type_opened_by_name_gets_a_card() {
    let dir = TempDir::new("csv-off");
    let p = dir.join("a.csv");
    std::fs::write(&p, "a,b\n1,2\n").unwrap();
    let mut doc = documents::open(&p, &off("csv"));
    assert_eq!(doc.kind(), "file-card");
    assert!(card_text(&mut doc).contains("CSV and TSV previews are off in Settings"));
}

const SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><rect width="4" height="4" fill="lime"/></svg>"#;

#[test]
fn an_embedded_svg_with_its_switch_off_shows_as_text() {
    let dir = TempDir::new("emb-svg");
    let p = dir.join("d.svg");
    std::fs::write(&p, SVG).unwrap();
    match documents::open_embedded(&p, &off("svg")) {
        Ok(Embedded::Document(d)) => assert_eq!(d.kind(), "text"),
        Ok(_) => panic!("drawn as a picture with svg off"),
        Err(e) => panic!("{e}"),
    }
    let both = OpenContext { types: TypeSet::default().without("svg").without("text"), ..OpenContext::default() };
    let e = documents::open_embedded(&p, &both).err().expect("svg and text off: the attachment card");
    assert!(e.contains("off in Settings"), "{e}");
}

#[test]
fn embedded_pictures_honour_their_switches() {
    let dir = TempDir::new("emb-pic");
    for (name, ty) in [("a.psd", "psd"), ("b.png", "image"), ("c.cr2", "raw")] {
        let p = dir.join(name);
        std::fs::write(&p, b"not read").unwrap();
        let e = documents::open_embedded(&p, &off(ty)).err().unwrap_or_else(|| panic!("{name} opened with {ty} off"));
        assert!(e.contains("off in Settings"), "{name}: {e}");
    }
}

#[test]
fn the_switch_set_starts_all_on_and_off_means_text_only_for_markdown_and_svg() {
    let all = TypeSet::default();
    assert!(TYPES.iter().all(|t| all.is_on(t)));
    let none = TypeSet::none();
    assert!(TYPES.iter().all(|t| !none.is_on(t)));
    for t in SWITCHES {
        let s = all.without(t.name);
        let want = if matches!(t.name, "markdown" | "svg") { Shown::Text } else { Shown::Off };
        assert_eq!(s.shown(t.name), want, "{}", t.name);
        assert_eq!(s.without("text").shown(t.name), Shown::Off, "{} with text off too", t.name);
    }
    assert!(all.without("nonsense").is_on("nonsense"), "a name that is no switch is never off");
}

#[test]
fn every_switch_has_a_label_and_names_are_unique() {
    for (i, t) in SWITCHES.iter().enumerate() {
        assert!(!t.label.is_empty(), "{} has no label", t.name);
        assert!(SWITCHES[..i].iter().all(|u| u.name != t.name && u.label != t.label), "{} twice", t.name);
    }
}

/// The start of a Photoshop file: enough for its header to pick the PSD reader.
const PSD_HEADER: &[u8] = b"8BPS\x00\x01\x00\x00\x00\x00\x00\x00\x00\x03\x00\x00\x00\x01\x00\x00\x00\x01\x00\x08\x00\x03";

#[test]
fn a_photoshop_file_named_png_honours_the_psd_switch() {
    let dir = TempDir::new("psd-png");
    let p = dir.join("layered.png");
    std::fs::write(&p, PSD_HEADER).unwrap();
    assert_eq!(documents::type_of(&p), "image", "the Helper only sees the image switch");
    let mut doc = documents::open(&p, &off("psd"));
    assert_eq!(doc.kind(), "file-card");
    assert!(card_text(&mut doc).contains("Photoshop (psd, psb) previews are off in Settings"));
    let e = documents::open_embedded(&p, &off("psd")).err().expect("attachment card");
    assert!(e.contains("Photoshop"), "{e}");
}
