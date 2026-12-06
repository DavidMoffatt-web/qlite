//! Reading OpenType and TrueType fonts (.ttf, .otf, .ttc): each face's names, style, glyph
//! count and outlines, and which characters it has. Only the tables needed for that are read
//! (`name`, `head`, `OS/2`, `maxp`, `fvar`, `cmap`), each bounds-checked: the bytes are
//! untrusted and nothing here is handed to Windows except the whole file, by the caller.

/// Most faces read from a collection (.ttc); CJK collections hold a handful, never this many.
pub const MAX_FACES: usize = 16;

pub fn u16_at(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_be_bytes(b.get(i..i.checked_add(2)?)?.try_into().ok()?))
}

pub fn u32_at(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(i..i.checked_add(4)?)?.try_into().ok()?))
}

/// What kind of font file the bytes start like.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Container {
    /// A single TrueType or OpenType face.
    Sfnt,
    /// A TrueType collection (.ttc, sometimes .otc).
    Collection,
    Woff,
    Woff2,
}

pub fn container(b: &[u8]) -> Option<Container> {
    match b.get(..4)? {
        [0, 1, 0, 0] | b"true" | b"OTTO" | b"typ1" => Some(Container::Sfnt),
        b"ttcf" => Some(Container::Collection),
        b"wOFF" => Some(Container::Woff),
        b"wOF2" => Some(Container::Woff2),
        _ => None,
    }
}

/// One face, as the card shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Face {
    /// Name ID 1: the family GDI knows the face by (with the style below picking the face).
    pub family: String,
    /// Name ID 2: Regular, Bold, Italic, Bold Italic.
    pub subfamily: String,
    /// Names 16 and 17 where the font has them (a family wider than four styles), else 1 and 2.
    pub typo_family: String,
    pub typo_subfamily: String,
    /// Name ID 4.
    pub full_name: String,
    pub version: String,
    pub copyright: String,
    pub trademark: String,
    pub manufacturer: String,
    pub designer: String,
    pub description: String,
    pub vendor_url: String,
    pub license: String,
    pub license_url: String,
    /// Name ID 19: the sample text the designer chose, if any.
    pub sample: String,
    pub bold: bool,
    pub italic: bool,
    /// OS/2 weight class (100-900), 0 if the font has no OS/2 table.
    pub weight: u16,
    pub glyphs: u16,
    /// PostScript (CFF) outlines rather than TrueType ones.
    pub cff: bool,
    /// Variation axes of a variable font, by tag ("wght", "wdth").
    pub axes: Vec<Axis>,
    /// True if the cmap is the Windows symbol encoding (Wingdings and the like).
    pub symbol: bool,
    /// Character ranges the cmap maps, sorted, for [`Face::has`].
    pub ranges: Vec<(u32, u32)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Axis {
    pub tag: String,
    pub min: f32,
    pub default: f32,
    pub max: f32,
}

impl Face {
    /// True if the font maps every character in `s` other than spaces.
    pub fn has_all(&self, s: &str) -> bool {
        s.chars().filter(|c| !c.is_whitespace()).all(|c| self.has(c as u32))
    }

    pub fn has(&self, c: u32) -> bool {
        let i = self.ranges.partition_point(|r| r.1 < c);
        self.ranges.get(i).is_some_and(|r| r.0 <= c)
    }

    /// Up to `n` characters the font maps, skipping controls and spaces: a sample for a font
    /// with no complete script (an icon font).
    /// Private-use characters come first: an icon font maps its icons there, and the letters
    /// it maps too are only the blank parts of ligatures ("home" for the home icon).
    pub fn own_characters(&self, n: usize) -> String {
        let private = |c: u32| (0xE000..=0xF8FF).contains(&c) || c >= 0xF_0000;
        let (pua, rest): (Vec<&(u32, u32)>, Vec<&(u32, u32)>) = self.ranges.iter().partition(|r| private(r.0));
        pua.into_iter()
            .chain(rest)
            .flat_map(|r| r.0..=r.1.min(r.0.saturating_add(4096)))
            .filter_map(char::from_u32)
            .filter(|c| !c.is_control() && !c.is_whitespace())
            .take(n)
            .collect()
    }
}

/// Table offsets of each face in an sfnt or collection (a TTC's directories all index the
/// one file). Empty if the bytes are not a font.
pub fn face_offsets(b: &[u8]) -> Vec<usize> {
    match container(b) {
        Some(Container::Sfnt) => vec![0],
        Some(Container::Collection) => {
            let n = u32_at(b, 8).unwrap_or(0) as usize;
            (0..n.min(MAX_FACES)).filter_map(|i| u32_at(b, 12 + 4 * i).map(|o| o as usize)).collect()
        }
        _ => Vec::new(),
    }
}

/// Faces in the collection besides the ones read.
pub fn faces_in_file(b: &[u8]) -> usize {
    match container(b) {
        Some(Container::Collection) => u32_at(b, 8).unwrap_or(0) as usize,
        Some(Container::Sfnt) => 1,
        _ => 0,
    }
}

/// The table `tag` of the face whose directory starts at `dir`.
pub fn table<'a>(b: &'a [u8], dir: usize, tag: &[u8; 4]) -> Option<&'a [u8]> {
    let n = u16_at(b, dir + 4)? as usize;
    for i in 0..n.min(512) {
        let rec = dir + 12 + 16 * i;
        if b.get(rec..rec + 4)? == tag {
            let off = u32_at(b, rec + 8)? as usize;
            let len = u32_at(b, rec + 12)? as usize;
            return b.get(off..off.checked_add(len)?);
        }
    }
    None
}

/// Reads the face whose table directory is at `dir`. `None` if it has no name table, so it
/// isn't really a font. Its names may all be empty (some web fonts blank them).
pub fn face(b: &[u8], dir: usize) -> Option<Face> {
    let name = table(b, dir, b"name")?;
    let mut f = Face::default();
    let n = |id| name_string(name, id).unwrap_or_default();
    f.family = n(1);
    f.subfamily = n(2);
    f.full_name = n(4);
    f.version = n(5);
    f.copyright = n(0);
    f.trademark = n(7);
    f.manufacturer = n(8);
    f.designer = n(9);
    f.description = n(10);
    f.vendor_url = n(11);
    f.license = n(13);
    f.license_url = n(14);
    f.sample = n(19);
    f.typo_family = name_string(name, 16).unwrap_or_else(|| f.family.clone());
    f.typo_subfamily = name_string(name, 17).unwrap_or_else(|| f.subfamily.clone());
    if f.full_name.is_empty() && !f.family.is_empty() {
        f.full_name = format!("{} {}", f.family, f.subfamily).trim().to_string();
    }
    if let Some(head) = table(b, dir, b"head") {
        let mac = u16_at(head, 44).unwrap_or(0);
        f.bold = mac & 1 != 0;
        f.italic = mac & 2 != 0;
    }
    if let Some(os2) = table(b, dir, b"OS/2") {
        f.weight = u16_at(os2, 4).unwrap_or(0);
        if let Some(sel) = u16_at(os2, 62) {
            f.bold = sel & 0x20 != 0;
            f.italic = sel & 1 != 0;
        }
    }
    f.glyphs = table(b, dir, b"maxp").and_then(|m| u16_at(m, 4)).unwrap_or(0);
    f.cff = table(b, dir, b"CFF ").is_some() || table(b, dir, b"CFF2").is_some();
    if let Some(fvar) = table(b, dir, b"fvar") {
        f.axes = axes(fvar);
    }
    if let Some(cmap) = table(b, dir, b"cmap") {
        (f.ranges, f.symbol) = cmap_ranges(cmap);
    }
    Some(f)
}

/// Every face in the file (at most [`MAX_FACES`]).
pub fn faces(b: &[u8]) -> Vec<Face> {
    face_offsets(b).into_iter().filter_map(|dir| face(b, dir)).collect()
}

fn axes(fvar: &[u8]) -> Vec<Axis> {
    let fixed = |i| u32_at(fvar, i).map(|v| v as i32 as f32 / 65536.0);
    let (Some(start), Some(count), Some(size)) = (u16_at(fvar, 4), u16_at(fvar, 8), u16_at(fvar, 10)) else {
        return Vec::new();
    };
    let (start, size) = (start as usize, size.max(20) as usize);
    (0..count.min(32) as usize)
        .filter_map(|i| {
            let a = start + i * size;
            let tag = fvar.get(a..a + 4)?;
            Some(Axis { tag: String::from_utf8_lossy(tag).trim().to_string(), min: fixed(a + 4)?, default: fixed(a + 8)?, max: fixed(a + 12)? })
        })
        .collect()
}

/// A name record's text: Windows English (US) first, then any Windows language, then
/// Unicode, then Mac Roman.
pub fn name_string(name: &[u8], id: u16) -> Option<String> {
    let count = u16_at(name, 2)? as usize;
    let strings = u16_at(name, 4)? as usize;
    let mut best: Option<(u8, usize, usize, bool)> = None;
    for i in 0..count.min(4096) {
        let r = 6 + 12 * i;
        let (Some(pid), Some(eid), Some(lang), Some(nid), Some(len), Some(off)) =
            (u16_at(name, r), u16_at(name, r + 2), u16_at(name, r + 4), u16_at(name, r + 6), u16_at(name, r + 8), u16_at(name, r + 10))
        else {
            break;
        };
        if nid != id {
            continue;
        }
        let rank = match (pid, eid, lang) {
            (3, 1 | 10 | 0, 0x409) => 0,
            (3, 1 | 10 | 0, _) => 1,
            (0, _, _) => 2,
            (1, 0, 0) => 3,
            _ => continue,
        };
        if best.is_none_or(|b| rank < b.0) {
            best = Some((rank, strings + off as usize, len as usize, pid != 1));
        }
    }
    let (_, off, len, utf16) = best?;
    let raw = name.get(off..off + len)?;
    let s = if utf16 {
        let units: Vec<u16> = raw.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
        String::from_utf16_lossy(&units)
    } else {
        raw.iter().map(|&c| if c < 0x80 { c as char } else { super::super::platform::cp1252(c) }).collect()
    };
    // Some web fonts blank their names with control characters (". DEL"): read those as missing.
    let s: String = s.chars().filter(|c| !c.is_control()).collect();
    let s = s.trim().to_string();
    (!s.is_empty() && s.chars().any(char::is_alphanumeric)).then_some(s)
}

/// The ranges of characters a cmap maps, and whether it is a symbol font's.
fn cmap_ranges(cmap: &[u8]) -> (Vec<(u32, u32)>, bool) {
    let n = u16_at(cmap, 2).unwrap_or(0) as usize;
    let mut best: Option<(u8, usize)> = None;
    for i in 0..n.min(64) {
        let r = 4 + 8 * i;
        let (Some(pid), Some(eid), Some(off)) = (u16_at(cmap, r), u16_at(cmap, r + 2), u32_at(cmap, r + 4)) else { break };
        let rank = match (pid, eid) {
            (3, 10) | (0, 4 | 6) => 0,
            (3, 1) | (0, 0..=3) => 1,
            (3, 0) => 2,
            _ => continue,
        };
        if best.is_none_or(|b| rank < b.0) {
            best = Some((rank, off as usize));
        }
    }
    let Some((rank, off)) = best else { return (Vec::new(), false) };
    let Some(sub) = cmap.get(off..) else { return (Vec::new(), false) };
    let mut ranges = match u16_at(sub, 0) {
        Some(4) => format4(sub),
        Some(12) => format12(sub),
        _ => Vec::new(),
    };
    ranges.sort_unstable();
    // Merge touching ranges so the lookup is a plain binary search.
    let mut merged: Vec<(u32, u32)> = Vec::with_capacity(ranges.len());
    for (a, b) in ranges {
        match merged.last_mut() {
            Some(last) if a <= last.1.saturating_add(1) => last.1 = last.1.max(b),
            _ => merged.push((a, b)),
        }
    }
    (merged, rank == 2)
}

/// Segments of a format-4 subtable. A segment whose glyphs are all 0 still counts: telling
/// them apart would mean reading every glyph id, and fonts rarely have such segments.
fn format4(sub: &[u8]) -> Vec<(u32, u32)> {
    let segs = u16_at(sub, 6).unwrap_or(0) as usize / 2;
    let ends = 14;
    let starts = ends + 2 * segs + 2;
    (0..segs.min(8192))
        .filter_map(|i| {
            let (s, e) = (u16_at(sub, starts + 2 * i)?, u16_at(sub, ends + 2 * i)?);
            (s <= e && s != 0xFFFF).then_some((s as u32, e as u32))
        })
        .collect()
}

fn format12(sub: &[u8]) -> Vec<(u32, u32)> {
    let groups = u32_at(sub, 12).unwrap_or(0) as usize;
    (0..groups.min(65_536))
        .filter_map(|i| {
            let g = 16 + 12 * i;
            let (s, e) = (u32_at(sub, g)?, u32_at(sub, g + 4)?);
            (s <= e).then_some((s, e))
        })
        .collect()
}

/// Name IDs a private copy replaces: family, style, unique and full names, and the
/// typographic and WWS families. The PostScript name (6) stays: a CFF font's must match the
/// name inside its CFF table, or GDI refuses it.
const RENAMED: [u16; 8] = [1, 2, 3, 4, 16, 17, 21, 22];

/// A copy of the font for GDI to load privately, each face renamed to `names[i]` so it can be
/// asked for by that name alone. That way an installed font of the same name never stands in
/// for the file's own, a font whose names are blank or junk still loads, and a variable font
/// shows its default instance (its `fvar` table is hidden, so GDI sees one plain face).
/// `None` if the file's directories can't be read.
pub fn private_copy(b: &[u8], names: &[String], faces: &[Face]) -> Option<Vec<u8>> {
    let dirs = face_offsets(b);
    let mut out = b.to_vec();
    for ((dir, name), face) in dirs.iter().zip(names).zip(faces) {
        let n = u16_at(b, dir + 4)? as usize;
        let rec = (0..n.min(512)).map(|i| dir + 12 + 16 * i).find(|&r| b.get(r..r + 4) == Some(b"name"))?;
        let old = table(b, *dir, b"name")?;
        let style = match (face.bold, face.italic) {
            (true, true) => "Bold Italic",
            (true, false) => "Bold",
            (false, true) => "Italic",
            _ => "Regular",
        };
        let new = rename_table(old, &[(1, name.clone()), (2, style.to_string()), (3, name.clone()), (4, format!("{name} {style}"))], face.symbol);
        while out.len() % 4 != 0 {
            out.push(0);
        }
        let at = u32::try_from(out.len()).ok()?;
        out.extend_from_slice(&new);
        out[rec + 8..rec + 12].copy_from_slice(&at.to_be_bytes());
        out[rec + 12..rec + 16].copy_from_slice(&(new.len() as u32).to_be_bytes());
        // Hide `fvar` (same sort position, so a binary search still finds the rest).
        if let Some(r) = (0..n.min(512)).map(|i| dir + 12 + 16 * i).find(|&r| b.get(r..r + 4) == Some(b"fvar")) {
            out[r + 3] = b'R';
        }
    }
    while out.len() % 4 != 0 {
        out.push(0);
    }
    Some(out)
}

/// A name table with the records of `old` except [`RENAMED`] ones, plus `names` as Windows
/// English (US) records: in the symbol encoding for a symbol font (Wingdings), whose names GDI
/// only reads from there.
fn rename_table(old: &[u8], names: &[(u16, String)], symbol: bool) -> Vec<u8> {
    let count = u16_at(old, 2).unwrap_or(0) as usize;
    let strings = u16_at(old, 4).unwrap_or(0) as usize;
    let mut recs: Vec<(u16, u16, u16, u16, Vec<u8>)> = Vec::new();
    for i in 0..count.min(4096) {
        let r = 6 + 12 * i;
        let (Some(pid), Some(eid), Some(lang), Some(nid), Some(len), Some(off)) =
            (u16_at(old, r), u16_at(old, r + 2), u16_at(old, r + 4), u16_at(old, r + 6), u16_at(old, r + 8), u16_at(old, r + 10))
        else {
            break;
        };
        if RENAMED.contains(&nid) {
            continue;
        }
        if let Some(data) = old.get(strings + off as usize..strings + off as usize + len as usize) {
            recs.push((pid, eid, lang, nid, data.to_vec()));
        }
    }
    for (id, s) in names {
        recs.push((3, u16::from(!symbol), 0x409, *id, s.encode_utf16().flat_map(u16::to_be_bytes).collect()));
    }
    recs.sort_by_key(|r| (r.0, r.1, r.2, r.3));
    // String offsets are 16-bit: the new names' strings go first, and old strings that would
    // start past 64 KB (long licence texts in many languages) are dropped.
    let mut data = Vec::new();
    let mut at = vec![None; recs.len()];
    for pass in [true, false] {
        for (i, r) in recs.iter().enumerate() {
            if (r.0 == 3 && r.2 == 0x409 && RENAMED.contains(&r.3)) == pass && data.len() + r.4.len() <= 0xFFFF {
                at[i] = Some(data.len());
                data.extend_from_slice(&r.4);
            }
        }
    }
    let kept: Vec<(usize, &(u16, u16, u16, u16, Vec<u8>))> = recs.iter().enumerate().filter(|(i, _)| at[*i].is_some()).collect();
    let mut head = Vec::new();
    for v in [0u16, kept.len() as u16, (6 + 12 * kept.len()) as u16] {
        head.extend_from_slice(&v.to_be_bytes());
    }
    for (i, (pid, eid, lang, nid, bytes)) in kept {
        for v in [*pid, *eid, *lang, *nid, bytes.len() as u16, at[i].unwrap_or(0) as u16] {
            head.extend_from_slice(&v.to_be_bytes());
        }
    }
    head.extend(data);
    head
}
