//! Builds Outlook messages.
#![allow(dead_code)]

use std::{io::Write, path::Path};

/// One property: id, type and value.
pub enum Prop<'a> {
    Str(u16, &'a str),
    Bin(u16, &'a [u8]),
    Long(u16, i32),
    Bool(u16, bool),
    Time(u16, u64),
}

pub fn write_props(cf: &mut cfb::CompoundFile<std::fs::File>, base: &str, header: usize, props: &[Prop]) {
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

pub fn entry(fixed: &mut Vec<u8>, id: u16, ty: u16, v: &[u8; 8]) {
    fixed.extend(ty.to_le_bytes());
    fixed.extend(id.to_le_bytes());
    fixed.extend(6u32.to_le_bytes());
    fixed.extend(v);
}

/// FILETIME for a UTC date at midnight plus hours and minutes.
pub fn filetime(days_since_1970: u64, h: u64, m: u64) -> u64 {
    ((days_since_1970 * 86_400 + h * 3600 + m * 60) + 11_644_473_600) * 10_000_000
}

/// Uncompressed ("MELA") PR_RTF_COMPRESSED around `rtf`.
pub fn mela(rtf: &[u8]) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend(((rtf.len() + 12) as u32).to_le_bytes());
    v.extend((rtf.len() as u32).to_le_bytes());
    v.extend(0x414C_454Du32.to_le_bytes());
    v.extend(0u32.to_le_bytes());
    v.extend(rtf);
    v
}

pub fn write_msg(path: &Path) {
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

pub fn utf16(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect()
}

/// A tiny but valid PNG header (only its size is read off Windows).
pub fn png(w: u32, h: u32) -> Vec<u8> {
    let mut v = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    v.extend(w.to_be_bytes());
    v.extend(h.to_be_bytes());
    v.extend([8, 2, 0, 0, 0, 0, 0, 0, 0]);
    v
}
