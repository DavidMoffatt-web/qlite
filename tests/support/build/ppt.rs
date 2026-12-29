//! Builds PowerPoint 97-2003 files.
#![allow(dead_code)]

use crate::support::write_compound;

/// A record: header (version, instance, type, length) and body.
pub fn rec(ver: u16, inst: u16, kind: u16, body: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(8 + body.len());
    v.extend_from_slice(&(ver | inst << 4).to_le_bytes());
    v.extend_from_slice(&kind.to_le_bytes());
    v.extend_from_slice(&(body.len() as u32).to_le_bytes());
    v.extend_from_slice(body);
    v
}

pub fn container(kind: u16, inst: u16, parts: &[Vec<u8>]) -> Vec<u8> {
    rec(0xF, inst, kind, &parts.concat())
}

pub fn chars(s: &str) -> Vec<u8> {
    rec(0, 0, 0x0FA0, &s.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<u8>>())
}

pub fn header(t: u32) -> Vec<u8> {
    rec(0, 0, 0x0F9F, &t.to_le_bytes())
}

pub fn u32s(v: &[u32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

pub fn write_ppt(path: &std::path::Path) {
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
