//! Emails (.eml and Outlook .msg), tested through the document layer: generated messages,
//! what the first view shows, how attachments open as the view comes near them, nesting,
//! jumping to an attachment and cleaning up.

mod support;

use std::{
    io::Write,
    path::{Path, PathBuf},
};

use qlite::documents::{self, Document, FixedMeasure, Frame, OpenContext, Viewport};
use support::{write_xlsx, Cell, TempDir};

const VP: Viewport = Viewport { width: 800, height: 600, scroll_x: 0, scroll_y: 0, zoom: 1.0, scale: 1.0, text_only: false, wrap: true, cells: None, mode: qlite::documents::ViewMode::Fill };

fn open(path: &Path) -> Box<dyn Document> {
    let mut doc = documents::open(path, &OpenContext::default());
    if doc.kind() != "mail" {
        panic!("{:?}", doc.view(&VP, &FixedMeasure).texts());
    }
    doc
}

fn all_text(f: &Frame) -> String {
    f.texts().join("\n")
}

/// Views at `vp` until nothing more loads near it; returns the last frame.
fn settle(doc: &mut dyn Document, vp: &Viewport) -> Frame {
    let mut f = doc.view(vp, &FixedMeasure);
    for _ in 0..50 {
        if !doc.busy() {
            break;
        }
        f = doc.view(vp, &FixedMeasure);
    }
    f
}

/// Scrolls through the whole document, collecting every text drawn.
fn read_through(doc: &mut dyn Document) -> String {
    let mut out = String::new();
    let mut vp = VP;
    for _ in 0..200 {
        let f = settle(doc, &vp);
        out.push_str(&all_text(&f));
        out.push('\n');
        if vp.scroll_y + vp.height >= f.extent.height {
            break;
        }
        vp = vp.scrolled(0, vp.scroll_y + vp.height / 2);
    }
    out
}

fn b64(data: &[u8]) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for (n, c) in data.chunks(3).enumerate() {
        if n > 0 && n % 19 == 0 {
            out.push_str("\r\n");
        }
        let v = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= c.len() {
                out.push(A[(v >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// A tiny but valid PNG header (only its size is read off Windows).
fn png(w: u32, h: u32) -> Vec<u8> {
    let mut v = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    v.extend(w.to_be_bytes());
    v.extend(h.to_be_bytes());
    v.extend([8, 2, 0, 0, 0, 0, 0, 0, 0]);
    v
}

fn eml(dir: &TempDir, name: &str, xlsx: Option<&Path>) -> PathBuf {
    let mut parts = vec![
        format!(
            "Content-Type: multipart/related; boundary=\"rel\"\r\n\r\n--rel\r\nContent-Type: text/html; charset=utf-8\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\n<html><body><p>Hello Dana,</p><p>Caf=C3=A9 numbers <b>attached</b>.</p><img src=3D\"cid:logo@x\"></body></html>\r\n--rel\r\nContent-Type: image/png\r\nContent-ID: <logo@x>\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n--rel--",
            b64(&png(64, 32))
        ),
        "Content-Type: text/plain; name=\"notes.txt\"\r\nContent-Disposition: attachment; filename=\"notes.txt\"\r\n\r\nfirst note line\r\nsecond note line".to_string(),
        format!(
            "Content-Type: application/x-iso9660-image\r\nContent-Disposition: attachment; filename=\"bundle.vhdx\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{}",
            b64(b"PK\x03\x04 not really")
        ),
        "Content-Type: message/rfc822\r\n\r\nFrom: Old Sender <old@example.com>\r\nSubject: Original thread\r\nContent-Type: text/plain\r\n\r\nquoted original text".to_string(),
    ];
    if let Some(x) = xlsx {
        parts.push(format!(
            "Content-Type: application/vnd.openxmlformats-officedocument.spreadsheetml.sheet\r\nContent-Disposition: attachment; filename=\"figures.xlsx\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{}",
            b64(&std::fs::read(x).unwrap())
        ));
    }
    let mut body = String::from(
        "From: =?utf-8?Q?Ren=C3=A9e?= <renee@example.com>\r\nTo: Dana <dana@example.com>, ops@example.com\r\nCc: boss@example.com\r\nSubject: =?utf-8?B?UTMgbnVtYmVycw==?=\r\nDate: Tue, 4 Mar 2025 09:15:00 +0000\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"mix\"\r\n\r\nThis is a multi-part message.\r\n",
    );
    for p in parts {
        body.push_str("--mix\r\n");
        body.push_str(&p);
        body.push_str("\r\n");
    }
    body.push_str("--mix--\r\n");
    let path = dir.join(name);
    std::fs::write(&path, body).unwrap();
    path
}

#[test]
fn first_view_is_header_and_body_only() {
    let dir = TempDir::new("mail-first");
    let path = eml(&dir, "q3.eml", None);
    let mut doc = open(&path);
    let f = doc.view(&VP, &FixedMeasure);
    let t = all_text(&f);
    for want in ["Q3 numbers", "Renée <renee@example.com>", "Dana <dana@example.com>, ops@example.com", "boss@example.com", "2025-03-04 09:15", "Hello Dana,", "Café numbers", "attached", "notes.txt", "bundle.vhdx", "Original thread"] {
        assert!(t.contains(want), "missing {want:?} in\n{t}");
    }
    for label in ["From", "To", "Cc", "Sent"] {
        assert!(f.texts().contains(&label), "{label}");
    }
    // The inline logo is the body's, not an attachment of its own.
    assert!(!t.contains("attachment 1.png") && !t.contains("logo"), "{t}");
    // Nothing has been opened yet, but more is on its way.
    assert!(doc.busy());
    assert!(!t.contains("first note line"));
    assert_eq!(f.texts().last().copied(), Some("Message"));
}

#[test]
fn attachments_follow_as_the_view_comes_near() {
    let dir = TempDir::new("mail-follow");
    let path = eml(&dir, "q3.eml", None);
    let mut doc = open(&path);
    let t = read_through(doc.as_mut());
    assert!(t.contains("first note line") && t.contains("second note line"), "{t}");
    assert!(t.contains("No preview for .vhdx files"), "{t}");
    assert!(t.contains("Attached email"), "{t}");
    assert!(t.contains("quoted original text") && t.contains("Old Sender <old@example.com>"), "{t}");
    assert!(t.contains("1 / 3  notes.txt") || t.contains("2 / 3  bundle.vhdx"), "{t}");
    assert!(!doc.busy());
}

#[test]
fn clicking_an_attachment_name_jumps_to_it() {
    let dir = TempDir::new("mail-jump");
    let path = eml(&dir, "q3.eml", None);
    let mut doc = open(&path);
    let f = doc.view(&VP, &FixedMeasure);
    // Find the archive's chip: the text item naming it.
    let chip = f
        .items
        .iter()
        .find_map(|i| match i {
            documents::Item::Text { rect, text, .. } if text.starts_with("bundle.vhdx") => Some(*rect),
            _ => None,
        })
        .expect("chip drawn");
    let to = doc.click(&VP, &FixedMeasure, chip.x + 2, chip.y + 2).expect("jumps");
    assert!(to.scroll_y > 0);
    let f = doc.view(&to, &FixedMeasure);
    let t = all_text(&f);
    assert!(t.contains("bundle.vhdx") && t.contains("No preview for .vhdx files"), "{t}");
    assert!(t.contains("2 / 3  bundle.vhdx"), "{t}");
    // Clicking elsewhere does nothing.
    assert!(doc.click(&VP, &FixedMeasure, 5, 590).is_none());
}

#[test]
fn workbook_sheets_stack_with_their_names_and_a_row_cap() {
    let dir = TempDir::new("mail-xlsx");
    let x = dir.join("figures.xlsx");
    let big: Vec<Vec<Cell>> = (0..600).map(|r| vec![Cell::N(r as f64)]).collect();
    write_xlsx(&x, &[("Summary", vec![vec![Cell::S("total"), Cell::N(42.0)]]), ("Detail", big)]);
    let path = eml(&dir, "q3.eml", Some(&x));
    let mut doc = open(&path);
    let t = read_through(doc.as_mut());
    assert!(t.contains("figures.xlsx"), "{t}");
    assert!(t.contains("Summary") && t.contains("Detail"), "{t}");
    assert!(t.contains("total") && t.contains("42"), "{t}");
    assert!(t.contains("Only the first 500 rows are shown"), "{t}");
    assert!(!t.contains("\n550\n"), "row 550 is past the cap");
}

#[test]
fn temporary_copies_go_when_the_preview_closes() {
    let dir = TempDir::new("mail-temp");
    let path = eml(&dir, "q3.eml", None);
    let before = mail_temp_dirs();
    let mut doc = open(&path);
    read_through(doc.as_mut());
    // Other tests in this process make and remove their own copies meanwhile: follow only the
    // folders that appeared while this one read through.
    let mine: Vec<PathBuf> = mail_temp_dirs().into_iter().filter(|d| !before.contains(d)).collect();
    assert!(!mine.is_empty());
    drop(doc);
    let after = mail_temp_dirs();
    // A folder another test made meanwhile may still be there; ours alone must have gone, and
    // at least one of those that appeared was ours.
    assert!(mine.iter().any(|d| !after.contains(d)), "{mine:?} {after:?}");
}

fn mail_temp_dirs() -> Vec<PathBuf> {
    let me = format!("qlite-mail-{}-", std::process::id());
    std::fs::read_dir(std::env::temp_dir())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().starts_with(&me))
        .map(|e| e.path())
        .collect()
}

#[test]
fn plain_text_bodies_and_broken_files() {
    let dir = TempDir::new("mail-plain");
    let p = dir.join("plain.eml");
    std::fs::write(&p, "Subject: Plain\nFrom: a@b.c\n\nline one\n\nline three\n").unwrap();
    let mut doc = open(&p);
    let t = all_text(&doc.view(&VP, &FixedMeasure));
    assert!(t.contains("Plain") && t.contains("line one") && t.contains("line three"), "{t}");
    assert!(!doc.busy());

    let empty = dir.join("empty.eml");
    std::fs::write(&empty, "").unwrap();
    assert_eq!(documents::open(&empty, &OpenContext::default()).kind(), "file-card");
    let bad = dir.join("bad.msg");
    std::fs::write(&bad, "not a compound file").unwrap();
    assert_eq!(documents::open(&bad, &OpenContext::default()).kind(), "file-card");
}

// ---------------------------------------------------------------------------------------------
// Outlook .msg, generated as compound files.

/// One property: id, type and value.
enum Prop<'a> {
    Str(u16, &'a str),
    Bin(u16, &'a [u8]),
    Long(u16, i32),
    Bool(u16, bool),
    Time(u16, u64),
}

fn write_props(cf: &mut cfb::CompoundFile<std::fs::File>, base: &str, header: usize, props: &[Prop]) {
    let mut fixed = vec![0u8; header];
    let path = |name: String| if base == "/" { format!("/{name}") } else { format!("{base}/{name}") };
    for p in props {
        match p {
            Prop::Str(id, s) => {
                let v: Vec<u8> = s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
                cf.create_stream(path(format!("__substg1.0_{id:04X}001F"))).unwrap().write_all(&v).unwrap();
            }
            Prop::Bin(id, b) => {
                cf.create_stream(path(format!("__substg1.0_{id:04X}0102"))).unwrap().write_all(b).unwrap();
            }
            Prop::Long(id, v) => entry(&mut fixed, *id, 0x0003, &(*v as u32 as u64).to_le_bytes()),
            Prop::Bool(id, v) => entry(&mut fixed, *id, 0x000B, &(*v as u64).to_le_bytes()),
            Prop::Time(id, v) => entry(&mut fixed, *id, 0x0040, &v.to_le_bytes()),
        }
    }
    cf.create_stream(path("__properties_version1.0".into())).unwrap().write_all(&fixed).unwrap();
}

fn entry(fixed: &mut Vec<u8>, id: u16, ty: u16, v: &[u8; 8]) {
    fixed.extend(ty.to_le_bytes());
    fixed.extend(id.to_le_bytes());
    fixed.extend(6u32.to_le_bytes());
    fixed.extend(v);
}

/// FILETIME for a UTC date at midnight plus hours and minutes.
fn filetime(days_since_1970: u64, h: u64, m: u64) -> u64 {
    ((days_since_1970 * 86_400 + h * 3600 + m * 60) + 11_644_473_600) * 10_000_000
}

/// Uncompressed ("MELA") PR_RTF_COMPRESSED around `rtf`.
fn mela(rtf: &[u8]) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend(((rtf.len() + 12) as u32).to_le_bytes());
    v.extend((rtf.len() as u32).to_le_bytes());
    v.extend(0x414C_454Du32.to_le_bytes());
    v.extend(0u32.to_le_bytes());
    v.extend(rtf);
    v
}

fn write_msg(path: &Path) {
    let mut cf = cfb::create(path).unwrap();
    // 2025-03-04 = day 20151 since 1970.
    let rtf = br"{\rtf1\ansi\ansicpg1252\fromhtml1 {\*\htmltag19 <html>}{\*\htmltag34 <body>}\htmlrtf {\htmlrtf0 Agenda for {\*\htmltag84 <b>}Monday{\*\htmltag92 </b>}\htmlrtf\par}\htmlrtf0 {\*\htmltag58 </body>}}";
    let compressed = mela(rtf);
    write_props(
        &mut cf,
        "/",
        32,
        &[
            Prop::Str(0x001A, "IPM.Schedule.Meeting.Request"),
            Prop::Str(0x0037, "Planning meeting"),
            Prop::Str(0x0042, "Sam Organiser"),
            Prop::Str(0x5D02, "sam@example.com"),
            Prop::Str(0x0E04, "fallback display to"),
            Prop::Bin(0x1009, &compressed),
            Prop::Str(0x1000, "Agenda for Monday (plain)"),
            Prop::Time(0x0039, filetime(20151, 9, 15)),
            Prop::Time(0x0060, filetime(20152, 14, 0)),
            Prop::Time(0x0061, filetime(20152, 15, 30)),
        ],
    );
    // Named property: PidLidLocation in PSETID_Appointment, mapped to 0x8000.
    cf.create_storage("/__nameid_version1.0").unwrap();
    let guid = [0x02, 0x20, 0x06, 0x00, 0, 0, 0, 0, 0xC0, 0, 0, 0, 0, 0, 0, 0x46];
    cf.create_stream("/__nameid_version1.0/__substg1.0_00020102").unwrap().write_all(&guid).unwrap();
    let mut e = Vec::new();
    e.extend(0x8208u32.to_le_bytes());
    e.extend(((3u16) << 1).to_le_bytes());
    e.extend(0u16.to_le_bytes());
    cf.create_stream("/__nameid_version1.0/__substg1.0_00030102").unwrap().write_all(&e).unwrap();
    cf.create_stream("/__substg1.0_8000001F").unwrap().write_all(&utf16("Room 4")).unwrap();

    for (i, (name, email, ty)) in [("Dana", "dana@example.com", 1), ("Lee", "lee@example.com", 2), ("Secret", "s@example.com", 3)].iter().enumerate() {
        let base = format!("/__recip_version1.0_#{i:08X}");
        cf.create_storage(&base).unwrap();
        write_props(&mut cf, &base, 8, &[Prop::Str(0x3001, name), Prop::Str(0x39FE, email), Prop::Long(0x0C15, *ty)]);
    }

    let a0 = "/__attach_version1.0_#00000000";
    cf.create_storage(a0).unwrap();
    write_props(&mut cf, a0, 8, &[Prop::Str(0x3707, "minutes.txt"), Prop::Bin(0x3701, b"minute one\r\nminute two"), Prop::Long(0x3705, 1)]);

    let a1 = "/__attach_version1.0_#00000001";
    cf.create_storage(a1).unwrap();
    write_props(
        &mut cf,
        a1,
        8,
        &[Prop::Str(0x3707, "sig.png"), Prop::Bin(0x3701, &png(10, 10)), Prop::Str(0x3712, "sig@1"), Prop::Bool(0x7FFE, true), Prop::Long(0x3705, 1)],
    );

    let a2 = "/__attach_version1.0_#00000002";
    cf.create_storage(a2).unwrap();
    write_props(&mut cf, a2, 8, &[Prop::Str(0x3001, "Earlier note"), Prop::Long(0x3705, 5)]);
    let nested = format!("{a2}/__substg1.0_3701000D");
    cf.create_storage(&nested).unwrap();
    write_props(&mut cf, &nested, 24, &[Prop::Str(0x0037, "Earlier note"), Prop::Str(0x0C1A, "Kim"), Prop::Str(0x1000, "nested body text")]);
    cf.flush().unwrap();
}

fn utf16(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect()
}

#[test]
fn outlook_items_show_header_body_and_attachments() {
    let dir = TempDir::new("mail-msg");
    let path = dir.join("planning.msg");
    write_msg(&path);
    let mut doc = open(&path);
    let f = doc.view(&VP, &FixedMeasure);
    let t = all_text(&f);
    for want in [
        "Planning meeting",
        "Sam Organiser <sam@example.com>",
        "Dana <dana@example.com>",
        "Lee <lee@example.com>",
        "2025-03-04 09:15",
        "2025-03-05 14:00 - 15:30",
        "Room 4",
        "Agenda for",
        "Monday",
        "minutes.txt",
        "Earlier note.msg",
    ] {
        assert!(t.contains(want), "missing {want:?} in\n{t}");
    }
    for label in ["When", "Where"] {
        assert!(f.texts().contains(&label), "{label}");
    }
    // The RTF's encapsulated HTML wins over the plain body; Bcc stays out; hidden pictures are not pages.
    assert!(!t.contains("(plain)") && !t.contains("Secret") && !t.contains("sig.png"), "{t}");

    let t = read_through(doc.as_mut());
    assert!(t.contains("minute one") && t.contains("minute two"), "{t}");
    assert!(t.contains("nested body text") && t.contains("Kim"), "{t}");
}

#[test]
fn the_registry_and_settings_know_mail() {
    assert_eq!(documents::type_of(Path::new("a.MSG")), "mail");
    assert_eq!(documents::type_of(Path::new("b.eml")), "mail");
}

/// A one-body .msg: subject, PR_RTF_COMPRESSED around `rtf`, and an optional plain body.
fn write_rtf_msg(path: &Path, rtf: &[u8], plain: Option<&str>) {
    let mut cf = cfb::create(path).unwrap();
    let compressed = mela(rtf);
    let mut props = vec![Prop::Str(0x001A, "IPM.Note"), Prop::Str(0x0037, "Quarterly notes"), Prop::Bin(0x1009, &compressed)];
    if let Some(p) = plain {
        props.push(Prop::Str(0x1000, p));
    }
    write_props(&mut cf, "/", 32, &props);
    cf.flush().unwrap();
}

fn find_style(f: &Frame, needle: &str) -> Option<qlite::documents::TextStyle> {
    f.items.iter().find_map(|i| match i {
        qlite::documents::Item::Text { text, style, .. } if text.contains(needle) => Some(*style),
        _ => None,
    })
}

#[test]
fn native_rtf_bodies_keep_their_formatting() {
    let dir = TempDir::new("mail-rtf");
    let path = dir.join("rtf.msg");
    let rtf = br"{\rtf1\ansi\ansicpg1252\deff0{\fonttbl{\f0\fswiss Arial;}}{\colortbl;\red192\green0\blue0;}\pard Totals are {\b up} and {\cf1 costs} are {\i flat}.\par
\trowd\cellx2000\cellx4000\intbl North\cell 12\cell\row\pard Caf\'e9 closing\par}";
    write_rtf_msg(&path, rtf, Some("Totals are up (plain)"));
    let mut doc = open(&path);
    let f = settle(doc.as_mut(), &VP);
    let t = all_text(&f);
    for want in ["Quarterly notes", "Totals are", "North", "12", "Café closing"] {
        assert!(t.contains(want), "missing {want:?} in\n{t}");
    }
    assert!(!t.contains("(plain)") && !t.contains("Arial"), "{t}");
    assert!(find_style(&f, "up").is_some_and(|s| s.bold), "{t}");
    assert!(find_style(&f, "flat").is_some_and(|s| s.italic), "{t}");
    assert_eq!(find_style(&f, "costs").map(|s| s.color), Some(qlite::documents::Color::hex(0xC00000)));
}

#[test]
fn rtf_made_from_plain_text_shows_the_plain_body() {
    let dir = TempDir::new("mail-rtf-text");
    let path = dir.join("text.msg");
    write_rtf_msg(&path, br"{\rtf1\ansi\ansicpg1252\fromtext \deff0{\fonttbl{\f0 Courier;}}\pard rtf copy\par}", Some("plain copy"));
    let t = all_text(&settle(open(&path).as_mut(), &VP));
    assert!(t.contains("plain copy") && !t.contains("rtf copy"), "{t}");
}

#[test]
fn rtf_body_pictures_get_their_box() {
    let dir = TempDir::new("mail-rtf-pic");
    let path = dir.join("pic.msg");
    let rtf = br"{\rtf1\ansi\deff0\pard Chart: {\pict\pngblip\picw10\pich5\picwgoal1500\pichgoal750
89504e470d0a1a0a0000000d49484452}\par}";
    write_rtf_msg(&path, rtf, None);
    let f = settle(open(&path).as_mut(), &VP);
    assert!(f.texts().iter().any(|s| s.contains("Chart:")), "{:?}", f.texts());
    let boxed = f.items.iter().any(|i| matches!(i, qlite::documents::Item::Fill { rect, .. } if rect.w == 100 && rect.h == 50));
    assert!(boxed, "1500 x 750 twips is 100 x 50 px: {:?}", f.items);
}

#[test]
fn a_long_rtf_body_lays_out_a_screen_first_and_attachments_still_land_right() {
    let dir = TempDir::new("mail-rtf-long");
    let path = dir.join("long.msg");
    let mut rtf = br"{\rtf1\ansi\deff0".to_vec();
    for i in 0..20_000 {
        rtf.extend(format!(r"\pard Paragraph {i} of the long body\par").as_bytes());
    }
    rtf.extend(br"\pard The very last line\par}");
    let mut cf = cfb::create(&path).unwrap();
    let compressed = mela(&rtf);
    write_props(&mut cf, "/", 32, &[Prop::Str(0x001A, "IPM.Note"), Prop::Str(0x0037, "Long"), Prop::Bin(0x1009, &compressed)]);
    let a0 = "/__attach_version1.0_#00000000";
    cf.create_storage(a0).unwrap();
    write_props(&mut cf, a0, 8, &[Prop::Str(0x3707, "after.txt"), Prop::Bin(0x3701, b"text after the body"), Prop::Long(0x3705, 1)]);
    cf.flush().unwrap();

    let mut doc = open(&path);
    let f = doc.view(&VP, &FixedMeasure);
    assert!(all_text(&f).contains("Paragraph 0 of"), "{:?}", f.texts());
    assert!(doc.busy(), "the rest of the body is laid out over later views");

    // The chip jumps to the attachment's real top, under the whole body.
    let chip = f
        .items
        .iter()
        .find_map(|i| match i {
            documents::Item::Text { rect, text, .. } if text.starts_with("after.txt") => Some(*rect),
            _ => None,
        })
        .expect("chip drawn");
    let to = doc.click(&VP, &FixedMeasure, chip.x + 2, chip.y + 2).expect("jumps");
    let f = settle(doc.as_mut(), &to);
    let t = all_text(&f);
    assert!(t.contains("after.txt") && t.contains("text after the body"), "{t}");
    let above = settle(doc.as_mut(), &to.scrolled(0, (to.scroll_y - VP.height / 2).max(0)));
    assert!(all_text(&above).contains("The very last line"), "{:?}", above.texts());
}

/// An email with one attachment of `name`, `data` as its base64 body.
fn eml_with(dir: &TempDir, file: &str, name: &str, mime: &str, data: &[u8]) -> PathBuf {
    let body = format!(
        "From: Ann <ann@example.com>\r\nSubject: Data\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"mix\"\r\n\r\n--mix\r\nContent-Type: text/plain\r\n\r\nSee attached.\r\n--mix\r\nContent-Type: {mime}\r\nContent-Disposition: attachment; filename=\"{name}\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n--mix--\r\n",
        b64(data)
    );
    let path = dir.join(file);
    std::fs::write(&path, body).unwrap();
    path
}

#[test]
fn attached_csv_is_capped_like_an_attached_sheet() {
    let dir = TempDir::new("mail-csv");
    let csv: String = (0..2000).map(|r| format!("row{r},{}\n", r * 2)).collect();
    let path = eml_with(&dir, "csv.eml", "data.csv", "text/csv", csv.as_bytes());
    let mut doc = open(&path);
    let t = read_through(doc.as_mut());
    assert!(t.contains("row0"), "{t}");
    assert!(t.contains("Only the first 500 rows are shown"), "{t}");
    assert!(!t.contains("row1500"), "row 1500 is past the cap");
}

#[test]
fn a_picture_named_in_another_script_is_shown_not_a_crash() {
    let dir = TempDir::new("mail-img-name");
    let path = dir.join("pic.eml");
    let body = "From: a@example.com\r\nSubject: Photos\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<html><body><p>See below</p><img src=\"\u{753b}\u{50cf}.png\"><img src=\"\u{753b}:x\"></body></html>\r\n";
    std::fs::write(&path, body).unwrap();
    let mut doc = open(&path);
    assert!(read_through(doc.as_mut()).contains("See below"));
}

#[test]
fn an_inline_heic_photo_gets_its_own_shape_before_it_is_decoded() {
    let dir = TempDir::new("mail-heic");
    // A HEIC header: its 400 x 200 extent (ispe) is in the meta box near the start.
    let mut heic = vec![0, 0, 0, 24];
    heic.extend(b"ftypheic\0\0\0\0mif1heic");
    heic.extend(b"\0\0\0\x24meta\0\0\0\0\0\0\0\x14ispe\0\0\0\0");
    heic.extend(400u32.to_be_bytes());
    heic.extend(200u32.to_be_bytes());
    heic.extend(vec![0u8; 200_000]);
    let eml = format!(
        "From: Ann <ann@example.com>\r\nSubject: Photo\r\nMIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=\"rel\"\r\n\r\n--rel\r\nContent-Type: text/html\r\n\r\n<p>Above</p><img src=\"cid:p@x\"><p>Below</p>\r\n--rel\r\nContent-Type: image/heic\r\nContent-ID: <p@x>\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n--rel--\r\n",
        b64(&heic)
    );
    let path = dir.join("heic.eml");
    std::fs::write(&path, eml).unwrap();
    let mut doc = open(&path);
    let f = doc.view(&VP, &FixedMeasure);
    let y = |needle: &str| {
        f.items
            .iter()
            .find_map(|i| match i {
                qlite::documents::Item::Text { rect, text, .. } if text.contains(needle) => Some(*rect),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no {needle}: {:?}", f.texts()))
    };
    let gap = y("Below").y - y("Above").bottom();
    assert!((200..260).contains(&gap), "a 200 px tall box between the paragraphs: {gap}");
}

/// An email whose parts nest thousands of multipart levels deep is read without running the
/// stack out: levels past the cap are skipped, the shallow text is kept.
#[test]
fn deeply_nested_multipart_is_capped() {
    use std::rc::Rc;
    let levels = 5000;
    let mut s = String::from("Subject: deep\r\nContent-Type: multipart/mixed; boundary=\"b0\"\r\n\r\n");
    s.push_str("--b0\r\nContent-Type: text/plain\r\n\r\nshallow text\r\n");
    for i in 0..levels {
        s.push_str(&format!("--b{i}\r\nContent-Type: multipart/mixed; boundary=\"b{}\"\r\n\r\n", i + 1));
    }
    for i in (0..=levels).rev() {
        s.push_str(&format!("--b{i}--\r\n"));
    }
    let buf: qlite::documents::mail::mime::Buf = Rc::new(s.into_bytes());
    let started = std::time::Instant::now();
    let m = qlite::documents::mail::mime::parse(buf, 0);
    assert_eq!(m.subject, "deep");
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
}

/// A boundary that another one starts with ("b1" and "b10") splits only at its own lines.
#[test]
fn a_boundary_is_not_matched_inside_a_longer_one() {
    use std::rc::Rc;
    let s = "Subject: prefix\r\nContent-Type: multipart/mixed; boundary=\"b1\"\r\n\r\n\
--b1\r\nContent-Type: multipart/alternative; boundary=\"b10\"\r\n\r\n\
--b10\r\nContent-Type: text/plain\r\n\r\nthe body\r\n--b10--\r\n\
--b1--\r\n";
    let buf: qlite::documents::mail::mime::Buf = Rc::new(s.as_bytes().to_vec());
    let m = qlite::documents::mail::mime::parse(buf, 0);
    assert!(m.attachments.is_empty(), "{} attachments", m.attachments.len());
}
