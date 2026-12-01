//! GDI+, loaded the first time something needs it: smooth-edged vector shapes (slide shapes)
//! and WMF/EMF pictures. Most previews never draw either, so gdiplus.dll is not imported by
//! the exe; it is loaded with `LoadLibrary` on first use and stays loaded (about 0.6 MB).

use std::{ffi::c_void, sync::OnceLock};

use qlite::documents::{image::fit_within, Bitmap, Brush, Color, Dash, Pen, Rect, Seg, Size, Vector};
use windows::{
    core::{s, w},
    Win32::{
        Foundation::HMODULE,
        Graphics::Gdi::*,
        System::{
            DataExchange::{SetWinMetaFileBits, METAFILEPICT},
            LibraryLoader::{GetProcAddress, LoadLibraryW},
        },
    },
};

type Status = i32;
type G = *mut c_void;
const OK: Status = 0;

#[repr(C)]
struct StartupInput {
    version: u32,
    debug_callback: *mut c_void,
    suppress_background_thread: i32,
    suppress_external_codecs: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct PointF {
    x: f32,
    y: f32,
}

/// The few GDI+ flat-API functions used, looked up once.
#[allow(non_snake_case)]
struct Api {
    CreateFromHDC: unsafe extern "system" fn(HDC, *mut G) -> Status,
    DeleteGraphics: unsafe extern "system" fn(G) -> Status,
    SetSmoothingMode: unsafe extern "system" fn(G, i32) -> Status,
    SetPixelOffsetMode: unsafe extern "system" fn(G, i32) -> Status,
    CreatePath: unsafe extern "system" fn(i32, *mut G) -> Status,
    DeletePath: unsafe extern "system" fn(G) -> Status,
    StartPathFigure: unsafe extern "system" fn(G) -> Status,
    ClosePathFigure: unsafe extern "system" fn(G) -> Status,
    AddPathLine: unsafe extern "system" fn(G, f32, f32, f32, f32) -> Status,
    AddPathBezier: unsafe extern "system" fn(G, f32, f32, f32, f32, f32, f32, f32, f32) -> Status,
    FillPath: unsafe extern "system" fn(G, G, G) -> Status,
    DrawPath: unsafe extern "system" fn(G, G, G) -> Status,
    CreateSolidFill: unsafe extern "system" fn(u32, *mut G) -> Status,
    CreateLineBrush: unsafe extern "system" fn(*const PointF, *const PointF, u32, u32, i32, *mut G) -> Status,
    SetLinePresetBlend: unsafe extern "system" fn(G, *const u32, *const f32, i32) -> Status,
    DeleteBrush: unsafe extern "system" fn(G) -> Status,
    CreatePen1: unsafe extern "system" fn(u32, f32, i32, *mut G) -> Status,
    SetPenDashStyle: unsafe extern "system" fn(G, i32) -> Status,
    DeletePen: unsafe extern "system" fn(G) -> Status,
    CreateMetafileFromEmf: unsafe extern "system" fn(HENHMETAFILE, i32, *mut G) -> Status,
    DrawImageRectI: unsafe extern "system" fn(G, G, i32, i32, i32, i32) -> Status,
    DisposeImage: unsafe extern "system" fn(G) -> Status,
    CreateBitmapFromScan0: unsafe extern "system" fn(i32, i32, i32, i32, *mut u8, *mut G) -> Status,
    GetImageGraphicsContext: unsafe extern "system" fn(G, *mut G) -> Status,
}

// The API holds only function pointers into a DLL that is never unloaded.
unsafe impl Send for Api {}
unsafe impl Sync for Api {}

static API: OnceLock<Option<Api>> = OnceLock::new();

/// GDI+, started on first use. `None` if it can't be loaded (then shapes and metafiles are
/// skipped or shown as placeholders).
fn api() -> Option<&'static Api> {
    API.get_or_init(|| unsafe { load() }).as_ref()
}

unsafe fn load() -> Option<Api> {
    let dll: HMODULE = LoadLibraryW(w!("gdiplus.dll")).ok()?;
    macro_rules! f {
        ($name:literal) => {
            std::mem::transmute(GetProcAddress(dll, s!($name))?)
        };
    }
    let startup: unsafe extern "system" fn(*mut usize, *const StartupInput, *mut c_void) -> Status = f!("GdiplusStartup");
    let api = Api {
        CreateFromHDC: f!("GdipCreateFromHDC"),
        DeleteGraphics: f!("GdipDeleteGraphics"),
        SetSmoothingMode: f!("GdipSetSmoothingMode"),
        SetPixelOffsetMode: f!("GdipSetPixelOffsetMode"),
        CreatePath: f!("GdipCreatePath"),
        DeletePath: f!("GdipDeletePath"),
        StartPathFigure: f!("GdipStartPathFigure"),
        ClosePathFigure: f!("GdipClosePathFigure"),
        AddPathLine: f!("GdipAddPathLine"),
        AddPathBezier: f!("GdipAddPathBezier"),
        FillPath: f!("GdipFillPath"),
        DrawPath: f!("GdipDrawPath"),
        CreateSolidFill: f!("GdipCreateSolidFill"),
        CreateLineBrush: f!("GdipCreateLineBrush"),
        SetLinePresetBlend: f!("GdipSetLinePresetBlend"),
        DeleteBrush: f!("GdipDeleteBrush"),
        CreatePen1: f!("GdipCreatePen1"),
        SetPenDashStyle: f!("GdipSetPenDashStyle"),
        DeletePen: f!("GdipDeletePen"),
        CreateMetafileFromEmf: f!("GdipCreateMetafileFromEmf"),
        DrawImageRectI: f!("GdipDrawImageRectI"),
        DisposeImage: f!("GdipDisposeImage"),
        CreateBitmapFromScan0: f!("GdipCreateBitmapFromScan0"),
        GetImageGraphicsContext: f!("GdipGetImageGraphicsContext"),
    };
    let mut token = 0usize;
    let input = StartupInput { version: 1, debug_callback: std::ptr::null_mut(), suppress_background_thread: 0, suppress_external_codecs: 0 };
    (startup(&mut token, &input, std::ptr::null_mut()) == OK).then_some(api)
}

fn argb(c: Color) -> u32 {
    0xFF00_0000 | (c.r as u32) << 16 | (c.g as u32) << 8 | c.b as u32
}

// GDI+ enum values.
const SMOOTHING_ANTIALIAS: i32 = 4;
const PIXEL_FORMAT_32BPP_PARGB: i32 = 0xE200B;
const PIXEL_OFFSET_HALF: i32 = 4;
const FILL_MODE_ALTERNATE: i32 = 0;
const WRAP_TILE_FLIP_XY: i32 = 3;
const UNIT_PIXEL: i32 = 2;

/// A GDI+ drawing surface over a DC, made when the first shape of a run is drawn and
/// released (which flushes it) before plain GDI draws on the DC again.
pub struct Canvas {
    hdc: HDC,
    g: G,
}

impl Canvas {
    pub fn new(hdc: HDC) -> Self {
        Canvas { hdc, g: std::ptr::null_mut() }
    }

    /// Draws `v` with its points relative to `r`'s top-left corner.
    pub unsafe fn shape(&mut self, r: Rect, v: &Vector) {
        let Some(a) = api() else { return };
        if self.g.is_null() {
            if (a.CreateFromHDC)(self.hdc, &mut self.g) != OK {
                self.g = std::ptr::null_mut();
                return;
            }
            (a.SetSmoothingMode)(self.g, SMOOTHING_ANTIALIAS);
            (a.SetPixelOffsetMode)(self.g, PIXEL_OFFSET_HALF);
        }
        let mut path: G = std::ptr::null_mut();
        if (a.CreatePath)(FILL_MODE_ALTERNATE, &mut path) != OK {
            return;
        }
        let (ox, oy) = (r.x as f32, r.y as f32);
        let mut cur = (0.0, 0.0);
        for s in &v.segs {
            match *s {
                Seg::Move(x, y) => {
                    (a.StartPathFigure)(path);
                    cur = (ox + x, oy + y);
                }
                Seg::Line(x, y) => {
                    let to = (ox + x, oy + y);
                    (a.AddPathLine)(path, cur.0, cur.1, to.0, to.1);
                    cur = to;
                }
                Seg::Cubic(c) => {
                    let to = (ox + c[4], oy + c[5]);
                    (a.AddPathBezier)(path, cur.0, cur.1, ox + c[0], oy + c[1], ox + c[2], oy + c[3], to.0, to.1);
                    cur = to;
                }
                Seg::Close => {
                    (a.ClosePathFigure)(path);
                }
            }
        }
        if let Some(b) = &v.fill {
            let brush = brush(a, b, ox, oy);
            if !brush.is_null() {
                (a.FillPath)(self.g, brush, path);
                (a.DeleteBrush)(brush);
            }
        }
        if let Some(p) = &v.pen {
            draw_line(a, self.g, path, p);
        }
        (a.DeletePath)(path);
    }

    /// Releases GDI+'s hold on the DC so plain GDI can draw on it.
    pub unsafe fn release(&mut self) {
        if !self.g.is_null() {
            if let Some(a) = api() {
                (a.DeleteGraphics)(self.g);
            }
            self.g = std::ptr::null_mut();
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe { self.release() }
    }
}

unsafe fn brush(a: &Api, b: &Brush, ox: f32, oy: f32) -> G {
    let mut out: G = std::ptr::null_mut();
    match b {
        Brush::Solid(c) => {
            (a.CreateSolidFill)(argb(*c), &mut out);
        }
        Brush::Linear { from, to, stops } => {
            let (p1, p2) = (PointF { x: ox + from.0, y: oy + from.1 }, PointF { x: ox + to.0, y: oy + to.1 });
            let (first, last) = (stops.first().map_or(Color::BLACK, |s| s.1), stops.last().map_or(Color::BLACK, |s| s.1));
            if (p1.x - p2.x).abs() + (p1.y - p2.y).abs() < 0.01 {
                (a.CreateSolidFill)(argb(first), &mut out);
                return out;
            }
            if (a.CreateLineBrush)(&p1, &p2, argb(first), argb(last), WRAP_TILE_FLIP_XY, &mut out) != OK {
                return std::ptr::null_mut();
            }
            // Preset blends must run from 0 to 1.
            let mut colors: Vec<u32> = Vec::with_capacity(stops.len() + 2);
            let mut pos: Vec<f32> = Vec::with_capacity(stops.len() + 2);
            if stops.first().is_some_and(|s| s.0 > 0.0) {
                colors.push(argb(first));
                pos.push(0.0);
            }
            for &(p, c) in stops {
                colors.push(argb(c));
                pos.push(p.clamp(0.0, 1.0));
            }
            if stops.last().is_some_and(|s| s.0 < 1.0) {
                colors.push(argb(last));
                pos.push(1.0);
            }
            if colors.len() >= 2 {
                (a.SetLinePresetBlend)(out, colors.as_ptr(), pos.as_ptr(), colors.len() as i32);
            }
        }
    }
    out
}

unsafe fn draw_line(a: &Api, g: G, path: G, p: &Pen) {
    let mut pen: G = std::ptr::null_mut();
    if (a.CreatePen1)(argb(p.color), p.width, UNIT_PIXEL, &mut pen) != OK {
        return;
    }
    let dash = match p.dash {
        Dash::Solid => 0,
        Dash::Dash => 1,
        Dash::Dot => 2,
        Dash::DashDot => 3,
    };
    (a.SetPenDashStyle)(pen, dash);
    (a.DrawPath)(g, pen, path);
    (a.DeletePen)(pen);
}

/// A WMF or EMF picture drawn to fit `max`, keeping its shape, see-through where it draws nothing.
pub fn render_metafile(bytes: &[u8], max: Size) -> Result<Bitmap, String> {
    let a = api().ok_or("GDI+ is not available")?;
    unsafe {
        let (emf, natural) = enhanced(bytes).ok_or("This picture is a damaged WMF or EMF")?;
        let size = fit_any(natural, max);
        let (w, h) = (size.width.max(1), size.height.max(1));
        // Premultiplied BGRA, starting fully see-through: a drawing shows what is under it
        // (a slide's background picture) where it draws nothing.
        let mut px = vec![0u8; (w * h * 4) as usize];
        let mut target: G = std::ptr::null_mut();
        let mut image: G = std::ptr::null_mut();
        // GDI+ takes the handle and deletes it with the image.
        if (a.CreateMetafileFromEmf)(emf, 1, &mut image) != OK {
            let _ = DeleteEnhMetaFile(emf);
            return Err("This WMF or EMF picture could not be read".into());
        }
        let mut ok = (a.CreateBitmapFromScan0)(w, h, w * 4, PIXEL_FORMAT_32BPP_PARGB, px.as_mut_ptr(), &mut target) == OK;
        if ok {
            let mut g: G = std::ptr::null_mut();
            ok = (a.GetImageGraphicsContext)(target, &mut g) == OK;
            if ok {
                (a.SetSmoothingMode)(g, SMOOTHING_ANTIALIAS);
                ok = (a.DrawImageRectI)(g, image, 0, 0, w, h) == OK;
                (a.DeleteGraphics)(g);
            }
            (a.DisposeImage)(target);
        }
        (a.DisposeImage)(image);
        if !ok {
            return Err("This WMF or EMF picture could not be drawn".into());
        }
        Ok(Bitmap { alpha: true, width: w, height: h, bgrx: px })
    }
}

/// `natural` scaled to fit `max`, larger or smaller: a metafile is drawn sharp at any size.
fn fit_any(natural: Size, max: Size) -> Size {
    let big = Size { width: natural.width.max(1) * 64, height: natural.height.max(1) * 64 };
    fit_within(big, max)
}

/// An enhanced metafile handle for WMF or EMF `bytes`, and its size in 96-dpi pixels.
unsafe fn enhanced(bytes: &[u8]) -> Option<(HENHMETAFILE, Size)> {
    let u16_at = |i: usize| Some(u16::from_le_bytes(bytes.get(i..i + 2)?.try_into().ok()?));
    let i16_at = |i: usize| u16_at(i).map(|v| v as i16 as i32);
    let i32_at = |i: usize| Some(i32::from_le_bytes(bytes.get(i..i + 4)?.try_into().ok()?));
    match qlite::documents::image::metafile_kind(bytes)? {
        qlite::documents::image::Metafile::Emf => {
            // rclFrame, in hundredths of a millimetre.
            let (l, t, r, b) = (i32_at(24)?, i32_at(28)?, i32_at(32)?, i32_at(36)?);
            let px = |v: i32| ((v as f64 / 2540.0 * 96.0).round() as i32).max(1);
            let emf = SetEnhMetaFileBits(bytes);
            (!emf.is_invalid()).then_some((emf, Size { width: px(r - l), height: px(b - t) }))
        }
        qlite::documents::image::Metafile::Wmf { placeable } => {
            let (body, size, pict) = if placeable {
                // Aldus header: bounding box in units of `inch` per inch.
                let (l, t, r, b, inch) = (i16_at(6)?, i16_at(8)?, i16_at(10)?, i16_at(12)?, u16_at(14)?.max(1) as i32);
                let px = |v: i32| ((v as f64 / inch as f64 * 96.0).round().abs() as i32).max(1);
                // The picture's extent in hundredths of a millimetre.
                let himetric = |v: i32| (v as f64 / inch as f64 * 2540.0).round().abs() as i32;
                let pict = METAFILEPICT { mm: MM_ANISOTROPIC.0, xExt: himetric(r - l), yExt: himetric(b - t), hMF: HMETAFILE::default() };
                (bytes.get(22..)?, Size { width: px(r - l), height: px(b - t) }, Some(pict))
            } else {
                (bytes, Size { width: 640, height: 480 }, None)
            };
            let emf = SetWinMetaFileBits(body, None, pict.as_ref().map(|p| p as *const METAFILEPICT));
            (!emf.is_invalid()).then_some((emf, size))
        }
    }
}

