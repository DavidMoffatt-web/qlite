//! Windows Imaging Component: decoder -> scaler (to the target size) -> 32bpp PBGRA, then
//! composited over the background and turned upright. The scaler pulls rows from the decoder,
//! and JPEG decodes scaled down, so only target-sized pixels are ever held in full.

use std::{marker::PhantomData, os::windows::ffi::OsStrExt, path::Path};

use qlite::documents::{file_access, FileBytes};

use windows::{
    core::{w, PCWSTR, PROPVARIANT},
    Win32::{
        Foundation::GENERIC_READ,
        Graphics::Imaging::{
            CLSID_WICImagingFactory, GUID_ContainerFormatTiff, GUID_WICPixelFormat32bppPBGRA, IWICBitmapDecoder,
            IWICBitmapFrameDecode, IWICBitmapSource, IWICImagingFactory, WICBitmapDitherTypeNone,
            WICBitmapInterpolationModeFant, WICBitmapInterpolationModeNearestNeighbor, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand, WICRect,
        },
        System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED},
    },
};

use qlite::documents::{
    image::{composite, fit_within, Orientation, Source},
    page_stack::Role,
    picture_decoding::{self, InstallHint},
    Bitmap, Color, Rect, Size,
};

/// One opened image: its first frame, ready to decode at any size. `'a` = borrowed bytes.
/// A multi-page TIFF also keeps its decoder, to reach the other pages.
pub struct Image<'a> {
    factory: IWICImagingFactory,
    frame: IWICBitmapFrameDecode,
    stored: Size,
    orientation: Orientation,
    /// The decoder and page count of a TIFF with more than one page.
    pages: Option<(IWICBitmapDecoder, usize)>,
    /// The last page scaled for rendering (page, full size): reused for each of its tiles.
    /// Two slots, the view's and the page thumbnails': with one, a thumbnail drawn between
    /// two of the view's tiles threw the view's scaler away, and each next tile decoded its
    /// whole page again (a multi-page TIFF scan took five times as long).
    scaled: [Option<(usize, Size, IWICBitmapSource)>; 2],
    /// Which photo codec to name when decoding fails ("HEIC").
    codec_hint: Option<&'static str>,
    /// What the decoder reads, when it isn't a file WIC opened by name (a Viewer in an
    /// AppContainer): kept until the decoder is gone (fields drop in order, this last).
    _source: Option<Held>,
    _bytes: PhantomData<&'a [u8]>,
}

/// A file handle or bytes a decoder reads from.
#[allow(dead_code)] // held only to keep it alive
enum Held {
    File(FileBytes),
    Bytes(Box<[u8]>),
}

fn factory() -> Result<IWICImagingFactory, String> {
    unsafe {
        // Already initialised on this thread is fine (S_FALSE / RPC_E_CHANGED_MODE).
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).map_err(|e| format!("WIC: {e}"))
    }
}

fn unreadable(e: windows::core::Error) -> String {
    // WINCODEC_ERR_COMPONENTNOTFOUND: no codec installed for this format (WebP/HEIC extensions).
    if e.code().0 as u32 == 0x8898_2F50 {
        "Windows has no codec for this image type".to_string()
    } else {
        format!("Cannot read this image: {}", e.message())
    }
}

/// Rows pulled from the scaler at a time when a turned photo is placed upright: 64 rows of a
/// 1920-pixel picture is 480 KB.
const BAND_ROWS: u32 = 64;

/// HEIC and HEIF photos need two free Microsoft Store extensions: HEIF Image Extensions for
/// the container and HEVC Video Extensions for the pictures in it.
const HEIC_HELP: &str =
    "Windows can't open HEIC photos yet: install HEIF Image Extensions and HEVC Video Extensions from the Microsoft Store to preview them";

/// Without Media Foundation (Windows N without the Media Feature Pack) those extensions
/// can't work at all, so say what's really missing.
const HEIC_NO_MF: &str =
    "Windows can't open HEIC photos here: they need Windows Media Foundation, which this edition of Windows doesn't have (install the Media Feature Pack)";

/// AVIF pictures need the same HEIF extension, and AV1 Video Extension for the pictures.
const AVIF_HELP: &str =
    "Windows can't open AVIF pictures yet: install HEIF Image Extensions and AV1 Video Extension from the Microsoft Store to preview them";

const AVIF_NO_MF: &str =
    "Windows can't open AVIF pictures here: they need Windows Media Foundation, which this edition of Windows doesn't have (install the Media Feature Pack)";

/// What to say when WIC can't open a picture starting with `header` (named `name`): which
/// Store extensions it needs, by what it is rather than what it's called.
fn codec_hint(header: &[u8], name: Option<&str>) -> Option<&'static str> {
    let mf = super::mfplat::available();
    Some(match picture_decoding::install_hint(header, name)? {
        InstallHint::Heic if mf => HEIC_HELP,
        InstallHint::Heic => HEIC_NO_MF,
        InstallHint::Avif if mf => AVIF_HELP,
        InstallHint::Avif => AVIF_NO_MF,
    })
}

fn file_hint(path: &Path) -> Option<&'static str> {
    let name = path.file_name().map(|n| n.to_string_lossy());
    codec_hint(&picture_decoding::file_header(path), name.as_deref())
}

impl Image<'static> {
    /// Picture file `path`, which WIC opens by name.
    pub fn from_file(path: &Path) -> Result<Self, String> {
        let hint = file_hint(path);
        let fail = |e: windows::core::Error| hint.map_or_else(|| unreadable(e.clone()), str::to_string);
        let factory = factory()?;
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let decoder = unsafe { factory.CreateDecoderFromFilename(PCWSTR(wide.as_ptr()), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand) }.map_err(fail)?;
        Self::from_decoder(factory, decoder, hint, None)
    }

    /// Picture file `path` from its `bytes` (mapped or copied by `documents::map_file`), for a
    /// Viewer that can't hand WIC the path. The image keeps them.
    pub fn from_file_bytes(path: &Path, bytes: FileBytes) -> Result<Self, String> {
        let name = path.file_name().map(|n| n.to_string_lossy());
        let hint = codec_hint(&bytes[..bytes.len().min(picture_decoding::HEADER_BYTES)], name.as_deref());
        let fail = |e: windows::core::Error| hint.map_or_else(|| unreadable(e.clone()), str::to_string);
        let factory = factory()?;
        let decoder = unsafe {
            let stream = factory.CreateStream().map_err(unreadable)?;
            // The bytes move into the image below; a map's pages and a copy's heap block,
            // which the stream reads, stay where they are.
            stream.InitializeFromMemory(std::slice::from_raw_parts(bytes.as_ptr(), bytes.len())).map_err(unreadable)?;
            factory.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
        }
        .map_err(fail)?;
        Self::from_decoder(factory, decoder, hint, Some(Held::File(bytes)))
    }

    fn from_decoder(factory: IWICImagingFactory, decoder: IWICBitmapDecoder, hint: Option<&'static str>, held: Option<Held>) -> Result<Self, String> {
        let fail = |e: windows::core::Error| hint.map_or_else(|| unreadable(e.clone()), str::to_string);
        let frame = unsafe { decoder.GetFrame(0) }.map_err(fail)?;
        let mut image = Self::from_frame(factory, frame).map_err(|e| hint.map_or(e, str::to_string))?;
        image.codec_hint = hint;
        image._source = held;
        let tiff = unsafe { decoder.GetContainerFormat() }.is_ok_and(|g| g == GUID_ContainerFormatTiff);
        let count = if tiff { unsafe { decoder.GetFrameCount() }.unwrap_or(1) as usize } else { 1 };
        if count > 1 {
            image.pages = Some((decoder, count));
        }
        Ok(image)
    }
}

impl Image<'static> {
    /// The picture stored as `len` bytes from `offset` inside a file (a camera RAW's JPEG
    /// preview), read from the file as the decoder needs them. `orientation` (EXIF 1-8),
    /// when given, replaces the picture's own.
    pub fn from_file_part(path: &Path, offset: u64, len: u64, orientation: Option<u16>) -> Result<Self, String> {
        let factory = factory()?;
        if !file_access::by_name() {
            // No stream on a file by name: the picture's bytes, read through file access.
            return Self::from_owned(factory, read_part(path, offset, len).map_err(|e| e.to_string())?, orientation);
        }
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let frame = unsafe {
            let file = factory.CreateStream().map_err(unreadable)?;
            file.InitializeFromFilename(PCWSTR(wide.as_ptr()), GENERIC_READ.0).map_err(unreadable)?;
            let part = factory.CreateStream().map_err(unreadable)?;
            part.InitializeFromIStreamRegion(&file, offset, len).map_err(unreadable)?;
            let decoder = factory
                .CreateDecoderFromStream(&part, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
                .map_err(unreadable)?;
            decoder.GetFrame(0).map_err(unreadable)?
        };
        let mut image = Self::from_frame(factory, frame)?;
        if let Some(o) = orientation {
            image.orientation = Orientation::from_exif(o);
        }
        Ok(image)
    }
}

/// `len` bytes from `offset` of file `path`.
fn read_part(path: &Path, offset: u64, len: u64) -> std::io::Result<Box<[u8]>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = file_access::open(path)?;
    f.seek(SeekFrom::Start(offset))?;
    let mut bytes = vec![0u8; usize::try_from(len).map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidData))?];
    f.read_exact(&mut bytes)?;
    Ok(bytes.into_boxed_slice())
}

impl Image<'static> {
    /// A picture in `bytes`, which the image keeps.
    fn from_owned(factory: IWICImagingFactory, bytes: Box<[u8]>, orientation: Option<u16>) -> Result<Self, String> {
        let frame = unsafe {
            let stream = factory.CreateStream().map_err(unreadable)?;
            // The box moves into the image below; its heap block, which the stream reads, stays put.
            stream.InitializeFromMemory(std::slice::from_raw_parts(bytes.as_ptr(), bytes.len())).map_err(unreadable)?;
            let decoder = factory.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand).map_err(unreadable)?;
            decoder.GetFrame(0).map_err(unreadable)?
        };
        let mut image = Self::from_frame(factory, frame)?;
        if let Some(o) = orientation {
            image.orientation = Orientation::from_exif(o);
        }
        image._source = Some(Held::Bytes(bytes));
        Ok(image)
    }
}

impl<'a> Image<'a> {
    pub fn from_bytes(bytes: &'a [u8]) -> Result<Self, String> {
        let hint = codec_hint(&bytes[..bytes.len().min(picture_decoding::HEADER_BYTES)], None);
        let fail = |e: windows::core::Error| hint.map_or_else(|| unreadable(e.clone()), str::to_string);
        let factory = factory()?;
        let frame = unsafe {
            let stream = factory.CreateStream().map_err(unreadable)?;
            stream.InitializeFromMemory(bytes).map_err(unreadable)?;
            let decoder = factory.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand).map_err(fail)?;
            decoder.GetFrame(0).map_err(fail)?
        };
        let mut image = Self::from_frame(factory, frame).map_err(|e| hint.map_or(e, str::to_string))?;
        image.codec_hint = hint;
        Ok(image)
    }

    fn from_frame(factory: IWICImagingFactory, frame: IWICBitmapFrameDecode) -> Result<Self, String> {
        let (mut w, mut h) = (0u32, 0u32);
        unsafe { frame.GetSize(&mut w, &mut h) }.map_err(unreadable)?;
        let orientation = Orientation::from_exif(exif_orientation(&frame).unwrap_or(1));
        let stored = Size { width: w as i32, height: h as i32 };
        Ok(Image { factory, frame, stored, orientation, pages: None, scaled: [None, None], codec_hint: None, _source: None, _bytes: PhantomData })
    }
}

/// The Orientation tag, wherever this container keeps it. `None` = no tag (or no metadata).
fn exif_orientation(frame: &IWICBitmapFrameDecode) -> Option<u16> {
    let reader = unsafe { frame.GetMetadataQueryReader() }.ok()?;
    [w!("System.Photo.Orientation"), w!("/app1/ifd/{ushort=274}"), w!("/ifd/{ushort=274}")].into_iter().find_map(|q| {
        let mut v = PROPVARIANT::default();
        unsafe { reader.GetMetadataByName(q, &mut v) }.ok()?;
        u16::try_from(&v).ok()
    })
}

/// A frame's size in pixels, stretched so its pixels come out square: faxes are often stored
/// at 204 x 98 dpi, which would otherwise show squashed to half height.
fn square_pixels(frame: &IWICBitmapFrameDecode) -> Size {
    let (mut w, mut h) = (0u32, 0u32);
    let (mut dx, mut dy) = (0f64, 0f64);
    unsafe {
        let _ = frame.GetSize(&mut w, &mut h);
        let _ = frame.GetResolution(&mut dx, &mut dy);
    }
    let h = if dx > 0.0 && dy > 0.0 && (dx - dy).abs() > 1.0 { (h as f64 * dx / dy).round() as u32 } else { h };
    Size { width: w.max(1) as i32, height: h.max(1) as i32 }
}

/// How much bigger than a thumbnail its nearest-neighbour first step is.
const PRESCALE: u32 = 4;

impl Image<'_> {
    fn page(&self, index: usize) -> Result<IWICBitmapFrameDecode, String> {
        match &self.pages {
            Some((decoder, n)) if index < *n => unsafe { decoder.GetFrame(index as u32) }.map_err(unreadable),
            _ if index == 0 => Ok(self.frame.clone()),
            _ => Err("No such page".to_string()),
        }
    }

    /// Part `src` of page `index` scaled to `full`, through the view's scaler or the thumbnails'.
    fn render(&mut self, index: usize, full: Size, src: Rect, bg: Color, role: Role) -> Result<Bitmap, String> {
        // A single photo (Fill) is turned upright like `decode`; TIFF pages are shown as stored.
        let orientation = if self.pages.is_none() { self.orientation } else { Orientation::UPRIGHT };
        let (full, src) = (orientation.displayed(full), orientation.stored_rect(src, full));
        let slot = usize::from(role == Role::Thumbnail);
        let fresh = matches!(&self.scaled[slot], Some((i, s, _)) if *i == index && *s == full);
        if !fresh {
            self.scaled[slot] = None; // let go of the previous page's decoder state first
            let frame = self.page(index)?;
            let source: IWICBitmapSource = unsafe {
                // A thumbnail is first taken nearest-neighbour to four times its size, which
                // reads only the rows it samples (a TIFF can't decode smaller), then smoothed
                // down. Fant over the whole page read every row of it, for each thumbnail.
                let mut input: IWICBitmapSource = windows::core::Interface::cast(&frame).map_err(unreadable)?;
                let (mut fw, mut fh) = (0u32, 0u32);
                let _ = frame.GetSize(&mut fw, &mut fh);
                let (pw, ph) = (full.width.max(1) as u32 * PRESCALE, full.height.max(1) as u32 * PRESCALE);
                if role == Role::Thumbnail && pw < fw && ph < fh {
                    let near = self.factory.CreateBitmapScaler().map_err(unreadable)?;
                    near.Initialize(&input, pw, ph, WICBitmapInterpolationModeNearestNeighbor).map_err(unreadable)?;
                    input = windows::core::Interface::cast(&near).map_err(unreadable)?;
                }
                let scaler = self.factory.CreateBitmapScaler().map_err(unreadable)?;
                scaler
                    .Initialize(&input, full.width.max(1) as u32, full.height.max(1) as u32, WICBitmapInterpolationModeFant)
                    .map_err(unreadable)?;
                let conv = self.factory.CreateFormatConverter().map_err(unreadable)?;
                conv.Initialize(&scaler, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)
                    .map_err(unreadable)?;
                windows::core::Interface::cast(&conv).map_err(unreadable)?
            };
            self.scaled[slot] = Some((index, full, source));
        }
        let (_, _, source) = self.scaled[slot].as_ref().expect("set above");
        let stride = src.w as u32 * 4;
        let mut pixels = vec![0u8; (stride * src.h as u32) as usize];
        let rect = WICRect { X: src.x, Y: src.y, Width: src.w, Height: src.h };
        unsafe { source.CopyPixels(&rect, stride, &mut pixels) }.map_err(unreadable)?;
        let flat = composite(src.w, src.h, pixels, bg);
        Ok(if orientation == Orientation::UPRIGHT { flat } else { orientation.apply(&flat) })
    }
}

impl Source for Image<'_> {
    fn size(&self) -> Size {
        self.orientation.displayed(self.stored)
    }

    fn pages(&self) -> usize {
        self.pages.as_ref().map_or(1, |(_, n)| *n)
    }

    fn page_size(&mut self, index: usize) -> Size {
        self.page(index).map(|f| square_pixels(&f)).unwrap_or(Size { width: 1, height: 1 })
    }

    fn render_page(&mut self, index: usize, full: Size, src: Rect, bg: Color) -> Result<Bitmap, String> {
        self.render(index, full, src, bg, Role::View)
    }

    fn render_thumbnail(&mut self, index: usize, full: Size, src: Rect, bg: Color) -> Result<Bitmap, String> {
        self.render(index, full, src, bg, Role::Thumbnail)
    }

    fn decode(&mut self, max: Size, bg: Color) -> Result<Bitmap, String> {
        // Scale in stored orientation, then turn the (small) result upright.
        let target = self.orientation.displayed(fit_within(self.size(), max));
        let (w, h) = (target.width as u32, target.height as u32);
        let stride = w * 4;
        // Upright, the scaled picture lands straight in the result. Turned, it is pulled a
        // band of rows at a time and each band placed upright, so the stored copy is never
        // held whole next to the upright one (a phone photo is usually turned).
        let mut pixels = vec![0u8; (stride * h) as usize];
        let hint = self.codec_hint;
        let failed = |e: windows::core::Error| hint.map_or_else(|| unreadable(e), str::to_string);
        unsafe {
            let scaler = self.factory.CreateBitmapScaler().map_err(unreadable)?;
            scaler.Initialize(&self.frame, w, h, WICBitmapInterpolationModeFant).map_err(unreadable)?;
            let conv = self.factory.CreateFormatConverter().map_err(unreadable)?;
            conv.Initialize(&scaler, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)
                .map_err(unreadable)?;
            if self.orientation == Orientation::UPRIGHT {
                conv.CopyPixels(std::ptr::null(), stride, &mut pixels).map_err(failed)?;
            } else {
                let mut band = vec![0u8; (stride * BAND_ROWS.min(h)) as usize];
                let mut y = 0;
                while y < h {
                    let rows = BAND_ROWS.min(h - y);
                    let part = &mut band[..(stride * rows) as usize];
                    let rect = WICRect { X: 0, Y: y as i32, Width: w as i32, Height: rows as i32 };
                    conv.CopyPixels(&rect, stride, part).map_err(failed)?;
                    self.orientation.place_rows(part, y as i32, w as i32, h as i32, &mut pixels);
                    y += rows;
                }
            }
        }
        let upright = self.orientation.displayed(target);
        Ok(composite(upright.width, upright.height, pixels, bg))
    }
}
