//! Fonts (.ttf, .otf, .ttc, .woff, .woff2): a card per face from the file's own tables, with
//! samples in the font once Windows has loaded it.

mod support;

use std::io::Write;

use qlite::documents::{
    self,
    flow::RunStyle,
    font::{self, sfnt, woff, Font},
    Document, Family, FixedMeasure, Item, OpenContext, Viewport,
};
use support::TempDir;

/// A name table with `names` as Windows English (UTF-16BE) records.
fn name_table(names: &[(u16, &str)]) -> Vec<u8> {
    let mut strings = Vec::new();
    let mut recs = Vec::new();
    for &(id, s) in names {
        let utf16: Vec<u8> = s.encode_utf16().flat_map(u16::to_be_bytes).collect();
        for v in [3u16, 1, 0x409, id, utf16.len() as u16, strings.len() as u16] {
            recs.extend_from_slice(&v.to_be_bytes());
        }
        strings.extend_from_slice(&utf16);
    }
    let mut t = Vec::new();
    for v in [0u16, names.len() as u16, (6 + recs.len()) as u16] {
        t.extend_from_slice(&v.to_be_bytes());
    }
    t.extend(recs);
    t.extend(strings);
    t
}

/// A format-4 cmap (Windows Unicode BMP) mapping the inclusive `ranges`.
fn cmap(ranges: &[(u16, u16)]) -> Vec<u8> {
    let mut segs: Vec<(u16, u16)> = ranges.to_vec();
    segs.push((0xFFFF, 0xFFFF));
    let n = segs.len() as u16;
    let mut sub = Vec::new();
    for v in [4u16, 0, 0, n * 2, 0, 0, 0] {
        sub.extend_from_slice(&v.to_be_bytes());
    }
    segs.iter().for_each(|s| sub.extend_from_slice(&s.1.to_be_bytes()));
    sub.extend_from_slice(&[0, 0]);
    segs.iter().for_each(|s| sub.extend_from_slice(&s.0.to_be_bytes()));
    segs.iter().for_each(|_| sub.extend_from_slice(&1u16.to_be_bytes())); // idDelta
    segs.iter().for_each(|_| sub.extend_from_slice(&0u16.to_be_bytes())); // idRangeOffset
    let len = sub.len() as u16;
    sub[2..4].copy_from_slice(&len.to_be_bytes());
    let mut t = Vec::new();
    for v in [0u16, 1, 3, 1] {
        t.extend_from_slice(&v.to_be_bytes());
    }
    t.extend_from_slice(&12u32.to_be_bytes());
    t.extend(sub);
    t
}

/// An sfnt with these tables (sorted by tag as the spec asks), padded to 4 bytes each.
fn sfnt_from(flavor: &[u8; 4], mut tables: Vec<([u8; 4], Vec<u8>)>, base: usize) -> Vec<u8> {
    tables.sort_by_key(|t| t.0);
    let n = tables.len();
    let mut out = Vec::new();
    out.extend_from_slice(flavor);
    for v in [n as u16, 0, 0, 0] {
        out.extend_from_slice(&v.to_be_bytes());
    }
    let mut data = Vec::new();
    let start = base + 12 + 16 * n;
    for (tag, t) in &tables {
        out.extend_from_slice(tag);
        out.extend_from_slice(&0u32.to_be_bytes());
        out.extend_from_slice(&((start + data.len()) as u32).to_be_bytes());
        out.extend_from_slice(&(t.len() as u32).to_be_bytes());
        data.extend_from_slice(t);
        while data.len() % 4 != 0 {
            data.push(0);
        }
    }
    out.extend(data);
    out
}

fn os2(weight: u16, sel: u16) -> Vec<u8> {
    let mut t = vec![0u8; 78];
    t[4..6].copy_from_slice(&weight.to_be_bytes());
    t[62..64].copy_from_slice(&sel.to_be_bytes());
    t
}

fn maxp(glyphs: u16) -> Vec<u8> {
    let mut t = vec![0u8; 6];
    t[0..4].copy_from_slice(&0x5000u32.to_be_bytes());
    t[4..6].copy_from_slice(&glyphs.to_be_bytes());
    t
}

fn tables(family: &str, style: &str, weight: u16, sel: u16, ranges: &[(u16, u16)]) -> Vec<([u8; 4], Vec<u8>)> {
    let full = format!("{family} {style}");
    vec![
        (*b"name", name_table(&[(0, "Copyright 2026 Example Foundry"), (1, family), (2, style), (4, &full), (5, "Version 2.001"), (9, "Ada Lane"), (13, "SIL Open Font License 1.1")])),
        (*b"OS/2", os2(weight, sel)),
        (*b"maxp", maxp(812)),
        (*b"cmap", cmap(ranges)),
    ]
}

const LATIN: &[(u16, u16)] = &[(0x20, 0x7E)];

fn latin_font() -> Vec<u8> {
    sfnt_from(&[0, 1, 0, 0], tables("Harbour Sans", "Bold", 700, 0x20, LATIN), 0)
}

/// A collection of two faces.
fn collection() -> Vec<u8> {
    let cff = |mut t: Vec<([u8; 4], Vec<u8>)>| {
        t.push((*b"CFF ", vec![1, 0, 4, 1]));
        t
    };
    let first = sfnt_from(b"OTTO", cff(tables("Harbour Serif", "Regular", 400, 0x40, LATIN)), 20);
    let second_at = 20 + first.len();
    let second = sfnt_from(b"OTTO", cff(tables("Harbour Serif", "Italic", 400, 0x01, LATIN)), second_at);
    let mut out = b"ttcf".to_vec();
    out.extend_from_slice(&0x0001_0000u32.to_be_bytes());
    out.extend_from_slice(&2u32.to_be_bytes());
    out.extend_from_slice(&20u32.to_be_bytes());
    out.extend_from_slice(&(second_at as u32).to_be_bytes());
    out.extend(first);
    out.extend(second);
    out
}

/// A WOFF 1.0 file holding `sfnt`, every table zlib-compressed.
fn to_woff(sfnt_bytes: &[u8]) -> Vec<u8> {
    let n = sfnt::u16_at(sfnt_bytes, 4).unwrap() as usize;
    let mut dir = Vec::new();
    let mut data = Vec::new();
    let start = 44 + 20 * n;
    for i in 0..n {
        let rec = 12 + 16 * i;
        let off = sfnt::u32_at(sfnt_bytes, rec + 8).unwrap() as usize;
        let len = sfnt::u32_at(sfnt_bytes, rec + 12).unwrap() as usize;
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(&sfnt_bytes[off..off + len]).unwrap();
        let comp = z.finish().unwrap();
        let (stored, comp_len) = if comp.len() < len { (comp, None) } else { (sfnt_bytes[off..off + len].to_vec(), Some(len)) };
        dir.extend_from_slice(&sfnt_bytes[rec..rec + 4]);
        dir.extend_from_slice(&((start + data.len()) as u32).to_be_bytes());
        dir.extend_from_slice(&(comp_len.unwrap_or(stored.len()) as u32).to_be_bytes());
        dir.extend_from_slice(&(len as u32).to_be_bytes());
        dir.extend_from_slice(&sfnt_bytes[rec + 4..rec + 8]);
        data.extend(stored);
        while data.len() % 4 != 0 {
            data.push(0);
        }
    }
    let mut out = b"wOFF".to_vec();
    out.extend_from_slice(&sfnt_bytes[0..4]);
    out.extend_from_slice(&((start + data.len()) as u32).to_be_bytes());
    out.extend_from_slice(&(n as u16).to_be_bytes());
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(&(sfnt_bytes.len() as u32).to_be_bytes());
    out.resize(44, 0);
    out.extend(dir);
    out.extend(data);
    out
}

fn texts(flowed_doc: &mut Box<dyn Document>) -> String {
    flowed_doc.view(&Viewport::new(900, 100_000), &FixedMeasure).texts().join(" | ")
}

fn open(dir: &TempDir, name: &str, body: &[u8]) -> Box<dyn Document> {
    let p = dir.join(name);
    std::fs::write(&p, body).unwrap();
    documents::open(&p, &OpenContext::default())
}

#[test]
fn a_font_shows_its_names_off_windows_without_samples() {
    let dir = TempDir::new("font");
    let mut doc = open(&dir, "Harbour-Bold.ttf", &latin_font());
    assert_eq!(doc.kind(), "font");
    let t = texts(&mut doc);
    for want in ["TrueType font", "Harbour Sans Bold", "Harbour Sans", "Bold, weight 700", "2.001", "Ada Lane", "SIL Open Font License 1.1", "812", "Copyright 2026 Example Foundry", "Windows couldn't load this font"] {
        assert!(t.contains(want), "{want:?} missing from {t}");
    }
    assert!(!t.contains("quick brown fox"), "no samples without the font: {t}");
}

fn fake_load(_: &[u8]) -> Result<Box<dyn std::any::Any>, String> {
    Ok(Box::new(()))
}

fn no_woff2(_: &[u8]) -> Result<Vec<u8>, String> {
    Err("not here".into())
}

fn sample_items(font: &Font) -> Vec<(String, Family, i32, bool)> {
    let mut doc = documents::flow::FlowDocument::plain_boxed("font", font.cards(&Default::default()), Default::default(), documents::flow::NoPictures, |_, _| None, documents::Background::INLINE);
    let frame = doc.view(&Viewport::new(1400, 100_000), &FixedMeasure);
    frame
        .items
        .iter()
        .filter_map(|i| match i {
            Item::Text { text, style, .. } => Some((text.clone(), style.family, style.size, style.bold)),
            _ => None,
        })
        .collect()
}

#[test]
fn once_loaded_the_samples_are_drawn_in_the_font_at_each_size() {
    let font = Font::load(&latin_font(), fake_load, no_woff2).unwrap();
    let id = match font.faces.len() {
        1 => sample_items(&font).iter().find_map(|(_, f, _, _)| match f {
            Family::Loaded(id) => Some(*id),
            _ => None,
        }),
        n => panic!("{n} faces"),
    }
    .expect("samples use the loaded face");
    assert_eq!(font::face_name(id), Some(format!("qlite preview {id}")), "loaded under its private name");
    let items = sample_items(&font);
    let ladder: Vec<i32> = items.iter().filter(|(t, f, _, _)| t.starts_with("The quick") && *f == Family::Loaded(id)).map(|i| i.2).collect();
    assert_eq!(ladder.len(), font::LADDER.len(), "one sample line per size: {items:?}");
    assert!(ladder.windows(2).all(|w| w[0] < w[1]), "sizes grow: {ladder:?}");
    assert!(items.iter().any(|(t, f, _, b)| t.starts_with("ABCDEFGHIJ") && *f == Family::Loaded(id) && *b), "alphabet, bold as the face is");
    drop(font);
    assert_eq!(font::face_name(id), None, "the face is forgotten when the preview closes");
}

#[test]
fn a_collection_shows_each_face() {
    let font = Font::load(&collection(), fake_load, no_woff2).unwrap();
    assert_eq!(font.faces.len(), 2);
    assert!(font.faces[0].cff && !font.faces[0].italic && font.faces[1].italic);
    let t: Vec<String> = sample_items(&font).into_iter().map(|i| i.0).collect();
    let t = t.join(" | ");
    for want in ["face 1 of 2", "face 2 of 2", "Harbour Serif Regular", "Harbour Serif Italic"] {
        assert!(t.contains(want), "{want:?} missing from {t}");
    }
}

#[test]
fn woff_unpacks_to_the_same_font() {
    let ttf = latin_font();
    let woff_bytes = to_woff(&ttf);
    let back = woff::unpack(&woff_bytes).unwrap();
    assert_eq!(sfnt::faces(&back), sfnt::faces(&ttf));
    let font = Font::load(&woff_bytes, fake_load, no_woff2).unwrap();
    assert!(font.kind.starts_with("WOFF web font"), "{}", font.kind);
}

#[test]
fn woff2_goes_to_windows_and_says_so_when_it_cant() {
    let mut woff2 = b"wOF2".to_vec();
    woff2.resize(64, 0);
    let err = Font::load(&woff2, fake_load, no_woff2).err().unwrap();
    assert!(err.contains("WOFF2") && err.contains("not here"), "{err}");
    let font = Font::load(&woff2, fake_load, |_| Ok(latin_font())).unwrap();
    assert!(font.kind.starts_with("WOFF2 web font"), "{}", font.kind);
}

#[test]
fn a_font_without_latin_letters_is_sampled_in_its_own_script() {
    let greek = sfnt_from(&[0, 1, 0, 0], tables("Kyma", "Regular", 400, 0x40, &[(0x20, 0x20), (0x370, 0x3FF)]), 0);
    let f = &sfnt::faces(&greek)[0];
    assert!(font::sample(f).starts_with("Θέλει"), "{}", font::sample(f));
    let font = Font::load(&greek, fake_load, no_woff2).unwrap();
    let items = sample_items(&font);
    assert!(!items.iter().any(|i| i.0.starts_with("ABCDEFG")), "no Latin alphabet for a Greek-only font");
}

#[test]
fn damaged_and_truncated_fonts_never_panic() {
    let good = latin_font();
    for cut in (0..good.len()).step_by(7) {
        let _ = Font::load(&good[..cut], fake_load, no_woff2);
        let _ = woff::unpack(&to_woff(&good)[..cut.min(to_woff(&good).len())]);
    }
    let mut bad = good.clone();
    // A table offset far past the end of the file.
    bad[12 + 8..12 + 12].copy_from_slice(&0xFFFF_FFF0u32.to_be_bytes());
    let _ = Font::load(&bad, fake_load, no_woff2);
    let dir = TempDir::new("font-bad");
    let mut doc = open(&dir, "junk.ttf", b"not a font at all");
    assert_eq!(doc.kind(), "file-card");
    assert!(texts(&mut doc).contains("isn't a font file"));
}

#[test]
fn style_runs_keep_the_face() {
    // RunStyle carries a loaded family through to the drawn text style.
    let s = RunStyle { family: Some(Family::Loaded(7)), ..RunStyle::default() };
    assert_eq!(s.text_style(1.0).family, Family::Loaded(7));
}

#[test]
fn an_icon_font_is_sampled_with_its_icons() {
    let icons = sfnt_from(b"OTTO", tables("Glyphs", "Regular", 400, 0x40, &[(0x30, 0x39), (0x61, 0x7A), (0xE000, 0xE003)]), 0);
    let f = &sfnt::faces(&icons)[0];
    assert!(font::sample(f).starts_with("\u{E000}\u{E001}\u{E002}\u{E003}"), "{:?}", font::sample(f));
}

#[test]
fn faces_load_under_a_private_name_and_blank_names_fall_back_to_the_file_name() {
    // Names made of a dot and DEL, as some web fonts ship them.
    let junk = sfnt_from(&[0, 1, 0, 0], tables(".\u{7f}", "\u{7f}", 400, 0x40, LATIN), 0);
    let f = &sfnt::faces(&junk)[0];
    assert!(f.family.is_empty() && f.full_name.is_empty(), "{f:?}");
    let names = vec!["qlite preview 9".to_string()];
    let copy = sfnt::private_copy(&junk, &names, std::slice::from_ref(f)).unwrap();
    let back = &sfnt::faces(&copy)[0];
    assert_eq!((back.family.as_str(), back.full_name.as_str(), back.version.as_str()), ("qlite preview 9", "qlite preview 9 Regular", "Version 2.001"));
    assert_eq!(back.glyphs, 812, "the other tables are untouched");

    let dir = TempDir::new("font-junk");
    let mut doc = open(&dir, "NoNames.ttf", &junk);
    let t = texts(&mut doc);
    assert!(t.contains("NoNames.ttf") && !t.contains('\u{7f}'), "{t}");
}

/// GDI, faked: refuses any font that carries a private "qlite preview" name.
fn refuses_renamed(b: &[u8]) -> Result<Box<dyn std::any::Any>, String> {
    let marker: Vec<u8> = "qlite preview".encode_utf16().flat_map(u16::to_be_bytes).collect();
    if b.windows(marker.len()).any(|w| w == marker) {
        Err("refused".into())
    } else {
        Ok(Box::new(()))
    }
}

#[test]
fn if_the_renamed_copy_is_refused_the_file_is_loaded_as_it_is() {
    let font = Font::load(&latin_font(), refuses_renamed, no_woff2).unwrap();
    assert!(font.not_loaded.is_none());
    let id = sample_items(&font).iter().find_map(|(_, f, _, _)| match f {
        Family::Loaded(id) => Some(*id),
        _ => None,
    });
    assert_eq!(id.and_then(font::face_name).as_deref(), Some("Harbour Sans"), "found by its own family name");
}

#[test]
fn a_symbol_font_keeps_its_names_in_the_symbol_encoding() {
    let mut t = tables("Glyph Dings", "Regular", 400, 0x40, LATIN);
    // A (3,0) symbol cmap instead of (3,1).
    let cm = t.iter_mut().find(|x| &x.0 == b"cmap").unwrap();
    cm.1[6..8].copy_from_slice(&0u16.to_be_bytes());
    let b = sfnt_from(&[0, 1, 0, 0], t, 0);
    let f = sfnt::faces(&b).remove(0);
    assert!(f.symbol);
    let copy = sfnt::private_copy(&b, &["qlite preview 3".to_string()], std::slice::from_ref(&f)).unwrap();
    let name = sfnt::table(&copy, 0, b"name").unwrap();
    // The first record is ours: platform 3, encoding 0 (symbol).
    assert_eq!(&name[6..10], &[0, 3, 0, 0]);
    assert_eq!(sfnt::faces(&copy)[0].family, "qlite preview 3");
}
