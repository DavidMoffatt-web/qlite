//! Picture decoding: which reader turns a picture into pixels, for every picture qlite shows.
//!
//! A picture comes from a file (a Preview of a .jpg, a picture opened inside an email's
//! attachment list) or from bytes already in memory (a picture inside a Word, PowerPoint or
//! email file, an audio file's cover, one picture out of an icon). Both go through here, so
//! they get the same readers in the same order:
//!
//! 1. The header decides wherever it can: the first [`HEADER_BYTES`] bytes, read once.
//! 2. The name only breaks ties the header can't: an icon's header is weak (four bytes that
//!    plenty of other files start with), a camera RAW looks like a TIFF, and SVG is text.
//!    Bytes without a name get only what their header proves.
//!
//! The table is [`reader_for`]. The readers themselves live in their own modules; the OS
//! decoders (Windows Imaging Component, GDI+ for WMF/EMF, the photo decoder process) are
//! reached through [`platform`](super::platform), which knows nothing about which picture
//! goes where.
//!
//! Switching a type off in settings is not decided here: [`Reader::type_name`] says which
//! settings type a picture turned out to be, for whoever checks the switch.

use std::path::Path;

use crate::photo_pipe::{self, ChildPhoto, Decoder};

use super::{
    icon,
    image::{self, metafile_kind, MetafileSource, Source},
    platform::Platform, psd, raw, svg, webp, Bitmap, Color, Size,
};

/// How much of a picture's start [`reader_for`] looks at. An EMF says what it is 40 bytes in.
pub const HEADER_BYTES: usize = 64;

// ---------------------------------------------------------------------------------------------
// Caps, all in one place. Every reader that reads a picture whole has one here; the rest read
// only what they need (WIC scales while it decodes, a RAW's preview is read from the file) or
// cap inside their own format (Photoshop's sizes, in `psd`).

/// Largest icon or cursor file read: real ones are a few hundred KB at most.
pub const ICON_BYTES: u64 = 16 * 1024 * 1024;

/// Largest SVG drawing read, from a file or inside another file: real ones are rarely over a
/// few MB.
pub const SVG_BYTES: u64 = 32 * 1024 * 1024;

/// Largest WMF or EMF drawing read, from a file or inside another file.
pub const METAFILE_BYTES: u64 = 64 * 1024 * 1024;

/// Largest photo sent to a decoder process through its pipe (a HEIC inside an email or Word
/// file). A photo file is given to the decoder by its path instead.
pub const PHOTO_PIPE_BYTES: u32 = 64 * 1024 * 1024;

/// Largest photo file a decoder process reads for Windows' HEVC decoder; a bigger one goes
/// to WIC, which reads it from the file as it needs.
pub const PHOTO_FILE_BYTES: u64 = 256 * 1024 * 1024;

/// Most memory a photo decoder process may commit. A photo whose decode is planned to need
/// more is shown from its embedded thumbnail instead.
pub const PHOTO_DECODER_MEMORY: usize = 3 << 29; // 1.5 GB

/// The cap on `reader`'s input, for the readers that read a picture whole.
pub fn whole_cap(reader: Reader) -> Option<u64> {
    match reader {
        Reader::Icon => Some(ICON_BYTES),
        Reader::Svg => Some(SVG_BYTES),
        Reader::Metafile => Some(METAFILE_BYTES),
        Reader::Photo => Some(PHOTO_FILE_BYTES),
        Reader::Webp | Reader::Psd | Reader::Raw | Reader::Windows => None,
    }
}

// ---------------------------------------------------------------------------------------------
// Which reader.

/// The reader a picture goes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reader {
    /// HEIC, HEIF or AVIF: a photo decoder process, so its decoder's memory never lands in
    /// the Viewer (see `crate::photo_pipe`).
    Photo,
    /// WebP, decoded in Rust ([`webp`]): no Store extension needed.
    Webp,
    /// WMF or EMF, drawn by Windows (GDI+) at any size.
    Metafile,
    /// An icon or cursor: its best picture, not WIC's first ([`icon`]).
    Icon,
    /// Photoshop ([`psd`]).
    Psd,
    /// The JPEG preview inside a camera RAW ([`raw`]). Files only.
    Raw,
    /// SVG, drawn by resvg ([`svg`]).
    Svg,
    /// Everything else: Windows Imaging Component (PNG, JPEG, GIF, BMP, TIFF, JPEG XR, and
    /// whatever codecs are installed).
    Windows,
}

impl Reader {
    /// The settings type whose switch covers pictures this reader shows.
    pub fn type_name(self) -> &'static str {
        match self {
            Reader::Psd => psd::FORMAT.name,
            Reader::Raw => raw::FORMAT.name,
            Reader::Svg => svg::FORMAT.name,
            Reader::Photo | Reader::Webp | Reader::Metafile | Reader::Icon | Reader::Windows => image::FORMAT.name,
        }
    }
}

/// Where a picture's bytes are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    File,
    Bytes,
}

/// The reader for a picture that starts with `header` (its first [`HEADER_BYTES`] bytes, or
/// all of it if shorter), named `name` if it has a name (a file, a zip part, an attachment).
pub fn reader_for(header: &[u8], name: Option<&str>, from: Origin) -> Reader {
    let ext = name.map(extension).unwrap_or_default();
    let ext = ext.as_str();
    if photo_pipe::is_heavy(header) {
        Reader::Photo
    } else if webp::is_webp(header) {
        Reader::Webp
    } else if metafile_kind(header).is_some() {
        Reader::Metafile
    } else if icon::is_icon(header) && matches!(ext, "ico" | "cur") {
        Reader::Icon
    } else if psd::is_psd(header) {
        Reader::Psd
    } else if from == Origin::File && raw::EXTENSIONS.contains(&ext) {
        Reader::Raw
    } else if svg::EXTENSIONS.contains(&ext) {
        Reader::Svg
    } else {
        Reader::Windows
    }
}

fn extension(name: &str) -> String {
    Path::new(name).extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

// ---------------------------------------------------------------------------------------------
// Files.

/// A picture file whose reader is known (its header has been read) but not yet opened, so a
/// caller can check the reader's settings switch first.
pub struct PictureFile<'a> {
    path: &'a Path,
    reader: Reader,
    platform: &'static Platform,
}

impl<'a> PictureFile<'a> {
    /// Reads the first [`HEADER_BYTES`] of `path`. An unreadable file goes to WIC, which then
    /// says why it can't be read.
    /// `platform` has the Windows decoders (and starts the photo decoder process).
    pub fn new(path: &'a Path, platform: &'static Platform) -> Self {
        let header = file_header(path);
        let name = path.file_name().map(|n| n.to_string_lossy());
        PictureFile { path, reader: reader_for(&header, name.as_deref(), Origin::File), platform }
    }

    pub fn reader(&self) -> Reader {
        self.reader
    }

    /// Opens the picture for decoding at any size. `ctx` says whether its bytes, where they
    /// must be read here, are copied or mapped (see [`crate::documents::map_file`]).
    pub fn open(self, ctx: &crate::documents::OpenContext) -> Result<Box<dyn Source>, String> {
        let (path, platform) = (self.path, self.platform);
        Ok(match self.reader {
            Reader::Photo => Box::new(ChildPhoto::open(Decoder::of(platform), path)?),
            Reader::Webp => Box::new(webp::Webp::open(path)?),
            Reader::Metafile => Box::new(MetafileSource::open(path, platform)?),
            Reader::Icon => icon::open_source(path, platform)?,
            Reader::Psd => Box::new(psd::Psd::open(path)?),
            Reader::Raw => raw::open_source(path, platform)?,
            Reader::Svg => Box::new(svg::Svg::open(path, None)?),
            Reader::Windows if crate::documents::file_access::by_name() => (platform.open_image)(path)?,
            // WIC can't be handed the path: it reads the bytes, copied while pinned like any
            // other reader's.
            Reader::Windows => {
                let file = crate::documents::file_access::open(path).map_err(|e| e.to_string())?;
                let bytes = crate::documents::map_file(file.file(), ctx).map_err(|e| e.to_string())?;
                (platform.open_image_bytes)(path, bytes)?
            }
        })
    }
}

/// Opens picture file `path` for decoding at any size, with whichever reader its header (and,
/// where the header can't tell, its name) picks.
pub fn open(path: &Path, platform: &'static Platform) -> Result<Box<dyn Source>, String> {
    PictureFile::new(path, platform).open(&crate::documents::OpenContext::default())
}

/// The first [`HEADER_BYTES`] of a file (fewer if it is shorter, none if it can't be read).
pub fn file_header(path: &Path) -> Vec<u8> {
    use std::io::Read;
    let mut header = Vec::with_capacity(HEADER_BYTES);
    let _ = crate::documents::file_access::open(path).and_then(|f| f.take(HEADER_BYTES as u64).read_to_end(&mut header));
    header
}

/// The size of file `path`, refused if over `cap` with `too_big` as the reason.
pub fn checked_len(path: &Path, cap: u64, too_big: &str) -> Result<u64, String> {
    let len = crate::documents::file_access::metadata(path).map_err(|e| e.to_string())?.len();
    if len > cap {
        return Err(too_big.to_string());
    }
    Ok(len)
}

// ---------------------------------------------------------------------------------------------
// Bytes.

/// Decodes a picture held in memory to fit inside `max` (aspect kept, never enlarged), upright,
/// see-through parts laid over `bg`. `name` (a zip part's or attachment's name) breaks ties the
/// header can't. `Err` = unreadable, too big, or no decoder (always for WIC's types off
/// Windows). `platform` has the Windows decoders.
pub fn decode_bytes(bytes: &[u8], name: Option<&str>, max: Size, bg: Color, platform: &Platform) -> Result<Bitmap, String> {
    let header = &bytes[..bytes.len().min(HEADER_BYTES)];
    decode_with(reader_for(header, name, Origin::Bytes), bytes, max, bg, platform)
}

fn decode_with(reader: Reader, bytes: &[u8], max: Size, bg: Color, platform: &Platform) -> Result<Bitmap, String> {
    if whole_cap(reader).is_some_and(|cap| bytes.len() as u64 > cap) {
        return Err("This picture is too large to preview".to_string());
    }
    match reader {
        Reader::Photo => ChildPhoto::from_bytes(Decoder::of(platform), bytes)?.decode(max, bg),
        Reader::Webp => webp::decode_bytes(bytes, max, bg),
        Reader::Metafile => image::draw_metafile(bytes, max, platform),
        // Its best picture is a PNG, or a bitmap wrapped as a one-picture icon: WIC's either way.
        Reader::Icon => {
            let (best, _) = icon::best_picture(bytes).ok_or("This icon has no pictures in it")?;
            decode_with(Reader::Windows, &best, max, bg, platform)
        }
        Reader::Psd => psd::decode_bytes(bytes, max),
        Reader::Svg => svg::Svg::from_bytes(bytes, None)?.decode(max, bg),
        Reader::Raw | Reader::Windows => (platform.decode_image)(bytes, max, bg),
    }
}

/// [`decode_bytes`] straight to Windows Imaging Component, for a picture a reader has already
/// picked out (an icon's best entry).
pub fn decode_by_windows(bytes: &[u8], max: Size, bg: Color, platform: &Platform) -> Result<Bitmap, String> {
    decode_with(Reader::Windows, bytes, max, bg, platform)
}

// ---------------------------------------------------------------------------------------------
// Missing codecs.

/// The free Store extensions a photo needs when Windows can't open it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallHint {
    /// HEIF Image Extensions + HEVC Video Extensions.
    Heic,
    /// HEIF Image Extensions + AV1 Video Extension.
    Avif,
}

/// Which extensions to suggest when WIC can't open a picture that starts with `header`: by
/// what the header says it is (a HEIC renamed .jpg still gets the HEIC hint), else by the
/// name's extension (a damaged .heic).
pub fn install_hint(header: &[u8], name: Option<&str>) -> Option<InstallHint> {
    if photo_pipe::is_heavy(header) {
        return Some(if has_avif_brand(header) { InstallHint::Avif } else { InstallHint::Heic });
    }
    match name.map(extension).as_deref() {
        Some("heic" | "heif") => Some(InstallHint::Heic),
        Some("avif") => Some(InstallHint::Avif),
        _ => None,
    }
}

/// True if the `ftyp` box's major or compatible brands (as far as `header` reaches) name AVIF:
/// many AVIFs give the generic `mif1` as their major brand.
fn has_avif_brand(header: &[u8]) -> bool {
    let size = header.get(0..4).map_or(0, |b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize);
    let end = size.min(header.len());
    let major = header.get(8..12);
    let compatible = header.get(16..end).unwrap_or(&[]).chunks_exact(4);
    major.into_iter().chain(compatible).any(|b| b == b"avif" || b == b"avis")
}
