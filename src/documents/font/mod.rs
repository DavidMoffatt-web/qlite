//! Fonts (.ttf, .otf, .ttc, .otc, .woff, .woff2): a card per face with its names, version,
//! designer and licence, then the alphabet and a sample line at sizes from 12 to 72 pt,
//! drawn in the font itself.
//!
//! The names come from the file's own tables, read here. The samples need Windows to know the
//! font: the file is handed to GDI for this process only ([`platform::load_font`]), never
//! installed, and unloaded when the preview closes. WOFF is unpacked here; WOFF2 is unpacked
//! by Windows' DirectWrite. If Windows can't load the font the card still shows its names.

pub mod sfnt;
pub mod woff;

use crate::cut::Cut;
use std::{
    any::Any,
    path::Path,
    sync::{
        atomic::{AtomicU16, Ordering},
        Mutex,
    },
};

use self::sfnt::{Container, Face};
use super::{
    cards::Cards,
    flow::{FlowDocument, Flowed, PictureSource, RunStyle},
    theme::{self, Palette},
    Document, Family, Format, OpenContext,
};

pub const EXTENSIONS: &[&str] = &["ttf", "otf", "ttc", "otc", "woff", "woff2"];

pub const FORMAT: Format = Format { name: "font", extensions: EXTENSIONS, folders: false, open };

/// Largest font file read (a big CJK collection is ~40 MB).
pub const MAX_FILE: u64 = 64 * 1024 * 1024;

/// Sizes the sample line is shown at, in points.
pub const LADDER: [f32; 6] = [12.0, 18.0, 24.0, 36.0, 48.0, 72.0];

/// A pangram or a line of plain text per script, for fonts without Latin letters. The first
/// one whose characters the font has is the sample; the others it has get a line each.
const SCRIPTS: [&str; 10] = [
    "The quick brown fox jumps over the lazy dog",
    "Θέλει αρετή και τόλμη η ελευθερία",
    "Съешь же ещё этих мягких французских булок",
    "نص حكيم له سر قاطع وذو شأن عظيم",
    "דג סקרן שט בים מאוכזב ולפתע מצא חברה",
    "सभी मनुष्यों को गौरव और अधिकारों के मामले में",
    "เป็นมนุษย์สุดประเสริฐเลิศคุณค่า",
    "いろはにほへと ちりぬるを 色は匂へど",
    "我能吞下玻璃而不伤身体",
    "다람쥐 헌 쳇바퀴에 타고파",
];

const UPPER: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZ";
const LOWER: &str = "abcdefghijklmnopqrstuvwxyz";
const DIGITS: &str = "0123456789 .,;:!?&@#%*()[]{}<>\"'-+=/\\";
/// What a symbol font (Wingdings) is shown with: GDI maps these to its symbols.
const SYMBOLS: &str = "!\"#$%&'()*+,-./0123456789:;<=>?@ABCDEFGHIJKLMNOPQRSTUVWXYZ[\\]^_`abcdefghijklmnopqrstuvwxyz{|}~";

static NEXT_ID: AtomicU16 = AtomicU16::new(1);
/// Faces loaded from the file being previewed, by [`Family::Loaded`] id.
static FACES: Mutex<Vec<(u16, String)>> = Mutex::new(Vec::new());

/// The name GDI knows a [`Family::Loaded`] face by, while its preview is open.
pub fn face_name(id: u16) -> Option<String> {
    FACES.lock().ok()?.iter().find(|f| f.0 == id).map(|f| f.1.clone())
}

/// Ids handed out for one preview's faces; they are forgotten when it closes. Ids are never
/// reused, so a font the window cached for an old preview is never picked for a new one.
struct Registered(Vec<u16>);

/// The private name a face is loaded under (see [`sfnt::private_copy`]).
fn private_name(id: u16) -> String {
    format!("qlite preview {id}")
}

impl Registered {
    fn new(faces: usize) -> Registered {
        let ids: Vec<u16> = (0..faces).map(|_| NEXT_ID.fetch_add(1, Ordering::Relaxed).max(1)).collect();
        if let Ok(mut all) = FACES.lock() {
            all.extend(ids.iter().map(|id| (*id, private_name(*id))));
        }
        Registered(ids)
    }

    /// Finds the faces by the file's own names instead (when GDI took only the file as is).
    fn use_own_names(&self, faces: &[Face]) {
        if let Ok(mut all) = FACES.lock() {
            for (id, f) in self.0.iter().zip(faces) {
                if let Some(e) = all.iter_mut().find(|e| e.0 == *id) {
                    e.1 = if f.family.is_empty() { f.full_name.clone() } else { f.family.clone() };
                }
            }
        }
    }
}

impl Drop for Registered {
    fn drop(&mut self) {
        if let Ok(mut all) = FACES.lock() {
            all.retain(|f| !self.0.contains(&f.0));
        }
    }
}

/// What the card is made from, kept so it can be made again in the other theme's colours.
pub struct Font {
    pub faces: Vec<Face>,
    /// The file's name: the title of a face whose names are blank.
    pub file_name: String,
    /// "TrueType font", "WOFF2 web font"...
    pub kind: String,
    /// Faces in the file, when more than were read.
    pub total: usize,
    /// Why there are no samples, if Windows couldn't load the font.
    pub not_loaded: Option<String>,
    /// The family to draw each face's samples in: [`Family::Loaded`], or `None` with no samples.
    families: Vec<Option<Family>>,
    // Dropped after `registered`'s names are gone: the font is unloaded last.
    _registered: Option<Registered>,
    _loaded: Option<Box<dyn Any>>,
}

impl PictureSource for Font {
    fn load(&mut self, _key: &str) -> Option<Vec<u8>> {
        None
    }
}

fn open(path: &Path, ctx: &OpenContext) -> Result<Box<dyn Document>, String> {
    let file = crate::documents::file_access::open(path).map_err(|e| format!("This font can't be read: {e}"))?;
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    if len > MAX_FILE {
        return Err(format!("This font is too big to preview ({} MB)", len / (1024 * 1024)));
    }
    let map = super::map_file(file.file(), ctx).map_err(|e| format!("This font can't be read: {e}"))?;
    let mut font = Font::load(&map, ctx.host.platform.load_font, ctx.host.platform.unpack_woff2)?;
    font.file_name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let pal = theme::palette();
    let flowed = font.cards(&pal);
    Ok(FlowDocument::plain_boxed("font", flowed, pal, font, |f, pal| Some(f.cards(pal)), ctx.host))
}

impl Font {
    /// Reads a font file's faces and has Windows load it with `load` (WOFF2 unpacked with
    /// `woff2` first).
    pub fn load(
        bytes: &[u8],
        load: fn(&[u8]) -> Result<Box<dyn Any>, String>,
        woff2: fn(&[u8]) -> Result<Vec<u8>, String>,
    ) -> Result<Font, String> {
        let container = sfnt::container(bytes).ok_or("This isn't a font file, or it is damaged")?;
        let unpacked;
        let sfnt_bytes: &[u8] = match container {
            Container::Woff => {
                unpacked = woff::unpack(bytes)?;
                &unpacked
            }
            Container::Woff2 => {
                unpacked = woff2(bytes).map_err(|e| format!("This WOFF2 web font can't be unpacked: {e}"))?;
                &unpacked
            }
            _ => bytes,
        };
        let faces = sfnt::faces(sfnt_bytes);
        let first = faces.first().ok_or("This isn't a font file, or it is damaged")?;
        let outlines = if first.cff { "OpenType font, PostScript outlines" } else { "TrueType font" };
        let variable = if first.axes.is_empty() { "" } else { "Variable " };
        let kind = match container {
            Container::Woff => format!("WOFF web font ({variable}{outlines})"),
            Container::Woff2 => format!("WOFF2 web font ({variable}{outlines})"),
            Container::Collection => format!("Font collection, {} faces", sfnt::faces_in_file(sfnt_bytes)),
            Container::Sfnt => format!("{variable}{outlines}"),
        };
        let total = sfnt::faces_in_file(sfnt_bytes);
        // Each face goes to GDI under a name of its own, so it is the one drawn. Should GDI
        // refuse the renamed copy, the file as it is is tried, found by its own names.
        let ids = Registered::new(faces.len());
        let names: Vec<String> = ids.0.iter().map(|id| private_name(*id)).collect();
        let copy = sfnt::private_copy(sfnt_bytes, &names, &faces);
        let renamed = copy.as_deref().map(load);
        drop(copy);
        let (loaded, not_loaded) = match renamed {
            Some(Ok(h)) => (Some(h), None),
            _ => match load(sfnt_bytes) {
                Ok(h) => {
                    ids.use_own_names(&faces);
                    (Some(h), None)
                }
                Err(e) => (None, Some(e)),
            },
        };
        let registered = loaded.as_ref().map(|_| ids);
        let families = match &registered {
            Some(r) => r.0.iter().map(|id| Some(Family::Loaded(*id))).collect(),
            None => vec![None; faces.len()],
        };
        Ok(Font { faces, file_name: String::new(), kind, total, not_loaded, families, _registered: registered, _loaded: loaded })
    }

    /// The cards, in `pal`'s colours.
    pub fn cards(&self, pal: &Palette) -> Flowed {
        let mut c = Cards::new(pal);
        let n = self.faces.len();
        for (i, (f, family)) in self.faces.iter().zip(&self.families).enumerate() {
            let kicker = if n > 1 { format!("{} \u{2022} face {} of {}", self.kind, i + 1, self.total) } else { self.kind.clone() };
            let title = if f.full_name.is_empty() { &self.file_name } else { &f.full_name };
            c.start(Some(&kicker), title);
            face_rows(&mut c, f);
            if let Some(family) = family {
                samples(&mut c, f, *family);
            }
        }
        if self.total > n {
            c.footer(&format!("Only the first {n} of {} faces are shown", self.total));
        }
        if let Some(e) = &self.not_loaded {
            c.footer(&format!("Windows couldn't load this font, so it can't be shown in its own letters: {e}"));
        }
        c.into_flowed()
    }
}

fn clip(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((i, _)) => format!("{}\u{2026}", s.cut(..i).trim_end()),
        None => s.to_string(),
    }
}

fn axis_name(tag: &str) -> String {
    match tag {
        "wght" => "Weight".into(),
        "wdth" => "Width".into(),
        "ital" => "Italic".into(),
        "slnt" => "Slant".into(),
        "opsz" => "Optical size".into(),
        t => t.to_string(),
    }
}

fn num(v: f32) -> String {
    if v.fract() == 0.0 {
        format!("{v:.0}")
    } else {
        format!("{v:.1}")
    }
}

fn face_rows(c: &mut Cards, f: &Face) {
    c.subtitle(&f.description.lines().next().map(|l| clip(l, 200)).unwrap_or_default());
    c.row("Family", &f.typo_family);
    let style = match (f.weight, f.typo_subfamily.as_str()) {
        (0, s) => s.to_string(),
        (w, "") => format!("Weight {w}"),
        (w, s) => format!("{s}, weight {w}"),
    };
    c.row("Style", &style);
    c.row("Version", f.version.trim_start_matches("Version ").trim());
    c.row("Designer", &f.designer);
    c.row("Made by", &f.manufacturer);
    c.row("Copyright", &clip(&f.copyright, 300));
    c.row("Trademark", &clip(&f.trademark, 200));
    c.row("Licence", &clip(&f.license, 400));
    c.row("Licence link", &f.license_url);
    c.row("Website", &f.vendor_url);
    if !f.axes.is_empty() {
        let axes: Vec<String> = f.axes.iter().map(|a| format!("{} {}\u{2013}{}", axis_name(&a.tag), num(a.min), num(a.max))).collect();
        c.row("Axes", &axes.join(", "));
    }
    if f.glyphs > 0 {
        c.row("Glyphs", &f.glyphs.to_string());
    }
}

/// The sample line: the designer's own when the font has its letters, else the first script
/// line it has, else (a symbol font) printable ASCII, which GDI maps to its symbols.
pub fn sample(f: &Face) -> String {
    if !f.sample.is_empty() && f.has_all(&f.sample) {
        return f.sample.clone();
    }
    if f.symbol {
        return SYMBOLS.to_string();
    }
    match SCRIPTS.iter().find(|s| f.has_all(s)) {
        Some(s) => s.to_string(),
        // No whole script (an icon font): the characters it does have.
        None => f.own_characters(40),
    }
}

fn samples(c: &mut Cards, f: &Face, family: Family) {
    let style = |pt: f32| RunStyle { size_pt: Some(pt), family: Some(family), bold: Some(f.bold), italic: Some(f.italic), ..RunStyle::default() };
    let label = RunStyle { size_pt: Some(8.0), color: Some(c.palette().soft), ..RunStyle::default() };
    if f.has_all(UPPER) && f.has_all(LOWER) {
        c.styled(UPPER, style(20.0), 40);
        c.styled(LOWER, style(20.0), 40);
        c.styled(DIGITS, style(20.0), 200);
    }
    let main = sample(f);
    for other in SCRIPTS.iter().copied().filter(|s| *s != main.as_str() && !f.symbol && f.has_all(s)) {
        c.styled(other, style(16.0), 80);
    }
    for pt in LADDER {
        c.styled(&format!("{} pt", num(pt)), label, 0);
        c.styled(&main, style(pt), 160);
    }
}
