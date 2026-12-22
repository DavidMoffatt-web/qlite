//! Light and dark: which previews go dark, that every colour they draw has a dark partner,
//! that authored pages keep their own colours, and the theme setting itself.

mod support;

use qlite::documents::{
    self,
    theme::{self, Choice, Palette},
    view_with_tabs, Color, Document, FixedMeasure, Frame, Item, OpenContext, Viewport,
};
use qlite::helper::{Action, Event, Helper, TrayCommand};
use qlite::settings::{self, Settings};
use support::{write_xlsx, Cell, TempDir};

fn luma(c: Color) -> f32 {
    (0.299 * c.r as f32 + 0.587 * c.g as f32 + 0.114 * c.b as f32) / 255.0
}

fn open(dir: &TempDir, name: &str, body: &[u8]) -> Box<dyn Document> {
    let p = dir.join(name);
    std::fs::write(&p, body).unwrap();
    documents::open(&p, &OpenContext::default())
}

fn frame(doc: &mut Box<dyn Document>) -> Frame {
    view_with_tabs(doc.as_mut(), &Viewport::new(900, 2000), &FixedMeasure).0
}

/// Every colour in `f` reads as dark mode: dark paper and panels, light text.
fn assert_dark(what: &str, f: &Frame) {
    assert!(luma(f.background) < 0.25, "{what}: background {:?}", f.background);
    for item in &f.items {
        match item {
            Item::Fill { color, .. } => assert!(luma(*color) < 0.5, "{what}: light fill {color:?} left in dark mode"),
            Item::Text { style, text, .. } => {
                assert!(luma(style.color) > 0.45, "{what}: dark text {:?} on dark paper: {text:?}", style.color)
            }
            Item::Bitmap { .. } | Item::Shape { .. } => {}
        }
    }
}

const MARKDOWN: &str = "# Title\n\nSome **bold**, `code` and [a link](https://example.com).\n\n> quoted\n\n```\nfn main() {}\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n- one\n- two\n\n---\n\n![missing](nope.png)\n";
const ICS: &str = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nSUMMARY:Budget review\r\nDTSTART:20261201T090000Z\r\nDTEND:20261201T100000Z\r\nLOCATION:Room 4\r\nDESCRIPTION:Bring\\nnumbers\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
const VCF: &str = "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Ana Diaz\r\nTEL;TYPE=CELL:+44 1234\r\nEMAIL:ana@example.com\r\nNOTE:Met at the fair\r\nEND:VCARD\r\n";

/// Plain content of every themed kind.
fn plain_documents(dir: &TempDir) -> Vec<(&'static str, Box<dyn Document>)> {
    let x = dir.join("plain.xlsx");
    write_xlsx(&x, &[("One", vec![vec![Cell::S("name"), Cell::N(4.5)]]), ("Two", vec![vec![Cell::S("x")]])]);
    vec![
        ("txt", open(dir, "notes.txt", b"first line\nsecond line\n")),
        ("json", open(dir, "data.json", br#"{"name": "qlite", "n": 12.5, "ok": true, "none": null}"#)),
        ("xml", open(dir, "a.xml", b"<?xml version=\"1.0\"?>\n<root id=\"7\"><!-- note -->a &amp; b<![CDATA[x]]></root>\n")),
        ("csv", open(dir, "t.csv", b"a,b,c\n1,2,3\n4,5,6\n")),
        ("markdown", open(dir, "readme.md", MARKDOWN.as_bytes())),
        ("ics", open(dir, "invite.ics", ICS.as_bytes())),
        ("vcf", open(dir, "ana.vcf", VCF.as_bytes())),
        ("xlsx", documents::open(&x, &OpenContext::default())),
    ]
}

#[test]
fn plain_content_goes_dark_with_every_colour_swapped() {
    let dir = TempDir::new("theme-dark");
    theme::set_dark(true);
    for (what, mut doc) in plain_documents(&dir) {
        assert_dark(what, &frame(&mut doc));
    }
}

#[test]
fn plain_content_stays_as_it_was_in_light_mode() {
    let dir = TempDir::new("theme-light");
    theme::set_dark(false);
    for (what, mut doc) in plain_documents(&dir) {
        let f = frame(&mut doc);
        assert_eq!(f.background, Color::WHITE, "{what}");
        assert!(f.items.iter().all(|i| !matches!(i, Item::Text { style, .. } if luma(style.color) > 0.6)), "{what}: light text on white");
    }
}

#[test]
fn json_and_xml_take_the_dark_plus_colours() {
    let dir = TempDir::new("theme-syntax");
    theme::set_dark(true);
    let colour_of = |f: &Frame, needle: &str| {
        f.items
            .iter()
            .find_map(|i| match i {
                Item::Text { text, style, .. } if text == needle => Some(style.color),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no {needle:?} in {:?}", f.texts()))
    };
    let mut json = open(&dir, "d.json", b"{\"k\": \"v\", \"n\": 1, \"t\": true}\n");
    let f = frame(&mut json);
    assert_eq!(colour_of(&f, "\"k\""), Color::hex(0x9CDCFE));
    assert_eq!(colour_of(&f, "\"v\""), Color::hex(0xCE9178));
    assert_eq!(colour_of(&f, "1"), Color::hex(0xB5CEA8));
    assert_eq!(colour_of(&f, "true"), Color::hex(0x569CD6));
    let mut xml = open(&dir, "d.xml", b"<root id=\"7\"/>\n");
    let f = frame(&mut xml);
    assert_eq!(colour_of(&f, "id"), Color::hex(0x9CDCFE));
    assert_eq!(colour_of(&f, "\"7\""), Color::hex(0xCE9178), "an attribute value is a string in Dark+");
}

#[test]
fn a_styled_workbook_keeps_its_colours_but_its_tabs_go_dark() {
    let dir = TempDir::new("theme-styled");
    let x = dir.join("styled.xlsx");
    let styles = r#"<fills count="3"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill><fill><patternFill patternType="solid"><fgColor rgb="FFFFFF00"/></patternFill></fill></fills><cellXfs count="2"><xf numFmtId="0"/><xf numFmtId="0" fillId="2" applyFill="1"/></cellXfs>"#;
    let sheet = |body: &str| support::RawSheet { name: "S", state: "", body: body.to_string() };
    let filled = r#"<sheetData><row r="1"><c r="A1" s="1" t="inlineStr"><is><t>hi</t></is></c></row></sheetData>"#;
    let plain = r#"<sheetData><row r="1"><c r="A1"><v>1</v></c></row></sheetData>"#;
    support::write_xlsx_raw(&x, &[sheet(filled), support::RawSheet { name: "T", ..sheet(plain) }], Some(styles));
    theme::set_dark(true);
    let mut doc = documents::open(&x, &OpenContext::default());
    assert_eq!(doc.kind(), "sheet");
    let f = frame(&mut doc);
    assert_eq!(f.background, Color::WHITE, "the sheet keeps its paper");
    assert!(f.items.iter().any(|i| matches!(i, Item::Fill { color, .. } if *color == Color::hex(0xFFFF00))), "the yellow fill stays");
    // The tab strip along the bottom is the window's: dark.
    let strip = f.items.iter().rev().find_map(|i| match i {
        Item::Text { text, style, .. } if text == "T" => Some(style.color),
        _ => None,
    });
    assert!(strip.is_some_and(|c| luma(c) > 0.45), "tab names light on a dark strip: {strip:?}");
}

#[test]
fn word_documents_keep_their_paper_in_dark_mode() {
    let dir = TempDir::new("theme-rtf");
    let rtf = br"{\rtf1\ansi{\colortbl;\red200\green0\blue0;}Plain and \cf1 red\cf0  text.\par}";
    theme::set_dark(false);
    let light = frame(&mut open(&dir, "a.rtf", rtf));
    theme::set_dark(true);
    let mut doc = open(&dir, "b.rtf", rtf);
    assert_eq!(frame(&mut doc), light, "the page is drawn exactly as in light mode");
}

#[test]
fn the_surround_and_folder_follow_the_theme_both_ways() {
    let dir = TempDir::new("theme-surround");
    std::fs::create_dir(dir.join("sub")).unwrap();
    std::fs::write(dir.join("sub").join("a.txt"), b"x").unwrap();
    for dark in [false, true] {
        theme::set_dark(dark);
        let mut folder = documents::open(&dir.join("sub"), &OpenContext::default());
        let f = frame(&mut folder);
        assert_eq!(f.background, theme::surround().bg);
        assert_eq!(luma(f.background) < 0.5, dark, "folder background in {} mode", if dark { "dark" } else { "light" });
        let text = f.items.iter().find_map(|i| match i {
            Item::Text { style, .. } => Some(style.color),
            _ => None,
        });
        assert_eq!(text.map(|c| luma(c) > 0.5), Some(dark), "folder text contrasts with its background");
        let mut card = open(&dir, "x.unknownext", b"\0");
        assert_eq!(frame(&mut card).background, theme::surround().bg, "File card");
    }
}

#[test]
fn an_email_header_goes_dark_and_its_body_keeps_its_paper() {
    let dir = TempDir::new("theme-mail");
    let eml = "From: Ana <ana@example.com>\r\nTo: Bo <bo@example.com>\r\nSubject: Numbers\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"m\"\r\n\r\n--m\r\nContent-Type: text/html\r\n\r\n<html><body><p>Hello <b>Bo</b></p></body></html>\r\n--m\r\nContent-Type: text/plain; name=\"notes.txt\"\r\nContent-Disposition: attachment; filename=\"notes.txt\"\r\n\r\nnote line\r\n--m--\r\n";
    theme::set_dark(true);
    let mut doc = open(&dir, "m.eml", eml.as_bytes());
    assert_eq!(doc.kind(), "mail");
    let vp = Viewport::new(800, 4000);
    let mut f = doc.view(&vp, &FixedMeasure);
    for _ in 0..20 {
        if !doc.busy() {
            break;
        }
        f = doc.view(&vp, &FixedMeasure);
    }
    let colour_of = |needle: &str| {
        f.items
            .iter()
            .find_map(|i| match i {
                Item::Text { text, style, .. } if text.contains(needle) => Some(style.color),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no {needle:?} in {:?}", f.texts()))
    };
    assert!(luma(colour_of("Numbers")) > 0.45, "the subject is light on the dark header");
    assert!(luma(colour_of("Hello")) < 0.3, "the body's text stays dark on its white paper");
    assert!(f.items.iter().any(|i| matches!(i, Item::Fill { color, .. } if *color == Color::WHITE)), "the body's paper");
    assert!(luma(colour_of("note line")) > 0.45, "a text attachment follows the theme");
    assert!(luma(f.background) < 0.25);
}

#[test]
fn the_palettes_are_light_and_dark() {
    let (l, d) = (Palette::LIGHT, Palette::DARK);
    assert!(!l.dark && d.dark);
    assert_eq!(l.paper, Color::WHITE);
    assert!(luma(d.paper) < 0.25 && luma(d.band) < 0.25 && luma(d.panel) < 0.25);
    for (what, c) in [("text", d.text), ("soft", d.soft), ("label", d.label), ("link", d.link), ("accent", d.accent), ("note", d.note_text)] {
        assert!(luma(c) > 0.45, "dark {what} {c:?} is hard to read on dark paper");
    }
    theme::set_dark(true);
    assert_eq!(theme::palette(), d);
    assert_eq!(theme::palette_for(false), l, "authored pages keep the light palette");
    theme::set_dark(false);
    assert_eq!(theme::palette(), l);
}

#[test]
fn theme_choice_reads_and_writes_in_the_settings_file() {
    assert_eq!(Settings::parse(settings::DEFAULT_FILE).settings.theme, Choice::System);
    assert_eq!(Settings::parse("[view]\ntheme = \"dark\"\n").settings.theme, Choice::Dark);
    let bad = Settings::parse("[view]\ntheme = \"purple\"\n");
    assert_eq!(bad.settings.theme, Choice::System);
    assert!(bad.problems[0].contains("view.theme"), "{:?}", bad.problems);

    let text = "[view]\n# mine\npdf = \"fit\"\ntheme = \"light\"   # kept\n";
    let out = settings::with_theme(text, Choice::Dark);
    assert_eq!(out, "[view]\n# mine\npdf = \"fit\"\ntheme = \"dark\"   # kept\n");
    // An older file without the line gets it under [view].
    let out = settings::with_theme("[view]\npdf = \"fit\"\n", Choice::Light);
    assert_eq!(Settings::parse(&out).settings.theme, Choice::Light);
    assert!(out.contains("pdf = \"fit\""));
    for c in Choice::ALL {
        assert_eq!(Choice::from_name(c.name()), Some(c));
        assert_eq!(Choice::from_code(c.code()), Some(c));
    }
}

#[test]
fn picking_a_theme_in_the_tray_saves_and_applies_it() {
    let mut h = Helper::new();
    assert_eq!(h.handle(Event::Tray(TrayCommand::Theme(Choice::Dark))), vec![Action::SetTheme(Choice::Dark), Action::PushSettings]);
    assert_eq!(h.handle(Event::Tray(TrayCommand::Theme(Choice::System))), vec![Action::SetTheme(Choice::System), Action::PushSettings]);
}

#[test]
fn system_follows_windows_and_the_others_do_not() {
    assert!(Choice::System.is_dark(true));
    assert!(!Choice::System.is_dark(false));
    assert!(Choice::Dark.is_dark(false));
    assert!(!Choice::Light.is_dark(true));
}
