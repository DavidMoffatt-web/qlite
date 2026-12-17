//! Paints a document [`Frame`] with GDI, and measures text for the document layer.

use std::{cell::{Cell, RefCell}, collections::HashMap, time::Instant};

use qlite::documents::{Align, Color, Family, Frame, Item, Measure, Rect, TextStyle};
use windows::{
    core::{w, PCWSTR},
    Win32::{
        Foundation::{COLORREF, RECT, SIZE},
        Graphics::Gdi::*,
    },
};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct FontKey {
    size: i32,
    family: Family,
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    angle: i16,
}

/// Fonts created on demand and kept for the life of the Viewer, plus a memory DC for measuring.
pub struct Gdi {
    fonts: RefCell<HashMap<FontKey, HFONT>>,
    mdc: HDC,
    /// Fonts created so far (debug mode reports how many each paint added).
    pub fonts_created: Cell<u32>,
}

/// Where one paint's time went, for debug mode.
#[derive(Clone, Copy, Debug, Default)]
pub struct PaintStats {
    pub fill_ms: f64,
    pub text_ms: f64,
    pub bitmap_ms: f64,
    pub texts: u32,
    pub fonts_created: u32,
}

impl Gdi {
    pub fn new() -> Self {
        Gdi { fonts: RefCell::new(HashMap::new()), mdc: unsafe { CreateCompatibleDC(None) }, fonts_created: Cell::new(0) }
    }

    fn font(&self, s: &TextStyle) -> HFONT {
        let key = FontKey {
            size: s.size,
            family: s.family,
            bold: s.bold,
            italic: s.italic,
            underline: s.underline,
            strike: s.strike,
            angle: s.angle,
        };
        *self.fonts.borrow_mut().entry(key).or_insert_with(|| unsafe {
            self.fonts_created.set(self.fonts_created.get() + 1);
            let loaded: Vec<u16>;
            let face = match s.family {
                Family::Sans => w!("Segoe UI"),
                Family::Serif => w!("Cambria"),
                Family::Mono => w!("Consolas"),
                Family::Icons => w!("Segoe MDL2 Assets"),
                // A font file's own face, loaded for this process while its preview is open.
                Family::Loaded(id) => match qlite::documents::font::face_name(id) {
                    Some(name) => {
                        loaded = name.encode_utf16().chain([0]).collect();
                        PCWSTR(loaded.as_ptr())
                    }
                    None => w!("Segoe UI"),
                },
            };
            CreateFontW(
                -s.size.max(1),
                0,
                s.angle as i32 * 10,
                s.angle as i32 * 10,
                if s.bold { FW_BOLD.0 as i32 } else { FW_NORMAL.0 as i32 },
                s.italic as u32,
                s.underline as u32,
                s.strike as u32,
                DEFAULT_CHARSET.0 as u32,
                OUT_DEFAULT_PRECIS.0 as u32,
                CLIP_DEFAULT_PRECIS.0 as u32,
                CLEARTYPE_QUALITY.0 as u32,
                0,
                face,
            )
        })
    }

    fn extent(&self, hdc: HDC, text: &[u16], s: &TextStyle) -> SIZE {
        let mut sz = SIZE::default();
        unsafe {
            let old = SelectObject(hdc, self.font(s));
            let _ = GetTextExtentPoint32W(hdc, text, &mut sz);
            SelectObject(hdc, old);
        }
        sz
    }
}

impl Drop for Gdi {
    fn drop(&mut self) {
        unsafe {
            for f in self.fonts.borrow().values() {
                let _ = DeleteObject(*f);
            }
            let _ = DeleteDC(self.mdc);
        }
    }
}

impl Measure for Gdi {
    fn text_width(&self, text: &str, style: &TextStyle) -> i32 {
        let t: Vec<u16> = text.encode_utf16().collect();
        self.extent(self.mdc, &t, style).cx
    }
    fn line_height(&self, style: &TextStyle) -> i32 {
        let mut tm = TEXTMETRICW::default();
        unsafe {
            let old = SelectObject(self.mdc, self.font(style));
            let _ = GetTextMetricsW(self.mdc, &mut tm);
            SelectObject(self.mdc, old);
        }
        tm.tmHeight + tm.tmExternalLeading
    }
}

fn colorref(c: Color) -> COLORREF {
    COLORREF(c.r as u32 | (c.g as u32) << 8 | (c.b as u32) << 16)
}

fn rect(r: Rect) -> RECT {
    RECT { left: r.x, top: r.y, right: r.right(), bottom: r.bottom() }
}

/// Paints `frame` onto `hdc` through an off-screen bitmap the size of `client`, copied to the
/// window in one step, so the screen never shows a half-drawn frame (the background filled
/// but page tiles or the selection not drawn yet) while a drag repaints quickly. The bitmap
/// lives only for this paint. If it can't be made, paints straight onto `hdc`.
///
/// `opaque_top` rows are the window's own title bar; its rightmost `clear_right` pixels are
/// left see-through, so Windows' minimize, maximize and close show there, except the one
/// `lit` (0 to 2), which the frame draws itself.
pub unsafe fn paint_buffered(hdc: HDC, gdi: &Gdi, frame: &Frame, client: RECT, opaque_top: i32, clear_right: i32, lit: Option<u8>) -> PaintStats {
    let (w, h) = (client.right - client.left, client.bottom - client.top);
    if w <= 0 || h <= 0 {
        return paint_frame(hdc, gdi, frame, client);
    }
    let mem = CreateCompatibleDC(hdc);
    let bmp = CreateCompatibleBitmap(hdc, w, h);
    if mem.is_invalid() || bmp.is_invalid() {
        if !bmp.is_invalid() {
            let _ = DeleteObject(bmp);
        }
        if !mem.is_invalid() {
            let _ = DeleteDC(mem);
        }
        return paint_frame(hdc, gdi, frame, client);
    }
    let old = SelectObject(mem, bmp);
    let st = paint_frame(mem, gdi, frame, client);
    let _ = BitBlt(hdc, client.left, client.top, w, h, mem, client.left, client.top, SRCCOPY);
    if opaque_top > 0 {
        title_rows(hdc, mem, client, opaque_top.min(h), clear_right.clamp(0, w), lit);
    }
    SelectObject(mem, old);
    let _ = DeleteObject(bmp);
    let _ = DeleteDC(mem);
    st
}

/// The window's own title bar lies where Windows draws the frame: Windows reads its pixels'
/// alpha there, which GDI leaves at 0 (see-through). Its `rows` are copied again from `mem`
/// through bits of our own, opaque but for the `clear_right` pixels of Windows' buttons (and
/// in those, opaque again for the one `lit`). Only the bar's rows: a whole window of such bits
/// would be counted against the Viewer's own memory (a few MB), where GDI's bitmap is not.
unsafe fn title_rows(hdc: HDC, mem: HDC, client: RECT, rows: i32, clear_right: i32, lit: Option<u8>) {
    let w = client.right - client.left;
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            // Top-down: row 0 is the window's top.
            biHeight: -rows,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
    let Ok(dib) = CreateDIBSection(hdc, &info, DIB_RGB_COLORS, &mut bits, None, 0) else { return };
    let bar = CreateCompatibleDC(hdc);
    if dib.is_invalid() || bits.is_null() || bar.is_invalid() {
        if !bar.is_invalid() {
            let _ = DeleteDC(bar);
        }
        let _ = DeleteObject(dib);
        return;
    }
    let old = SelectObject(bar, dib);
    let _ = BitBlt(bar, 0, 0, w, rows, mem, client.left, client.top, SRCCOPY);
    let _ = GdiFlush();
    // SAFETY: a w x rows top-down 32-bit DIB section, so `bits` holds w * rows pixels of four
    // bytes, touched after GDI has finished drawing into it.
    let px = std::slice::from_raw_parts_mut(bits as *mut u32, rows as usize * w as usize);
    let solid = (w - clear_right) as usize;
    let lit = lit.map(|i| {
        let (x, bw) = qlite::documents::title_bar::system_button_span(i, w, clear_right);
        let x = (x.max(0) as usize).min(w as usize);
        (x, (x + bw.max(0) as usize).min(w as usize))
    });
    for row in px.chunks_exact_mut(w as usize) {
        let (ours, windows) = row.split_at_mut(solid);
        for p in ours {
            *p |= 0xFF00_0000;
        }
        // Fully transparent: the frame Windows draws, with its caption buttons.
        windows.fill(0);
        if let Some((a, b)) = lit {
            for p in &mut row[a..b] {
                *p |= 0xFF00_0000;
            }
        }
    }
    let _ = BitBlt(hdc, client.left, client.top, w, rows, bar, 0, 0, SRCCOPY);
    SelectObject(bar, old);
    let _ = DeleteObject(dib);
    let _ = DeleteDC(bar);
}

/// Paints `frame` onto `hdc`, whose client area is `client`.
pub unsafe fn paint_frame(hdc: HDC, gdi: &Gdi, frame: &Frame, client: RECT) -> PaintStats {
    let fonts_before = gdi.fonts_created.get();
    let mut st = PaintStats::default();
    let ms = |t: Instant| t.elapsed().as_secs_f64() * 1000.0;
    let mut brushes: HashMap<Color, HBRUSH> = HashMap::new();
    let mut brush = |c: Color| *brushes.entry(c).or_insert_with(|| CreateSolidBrush(colorref(c)));
    FillRect(hdc, &client, brush(frame.background));
    SetBkMode(hdc, TRANSPARENT);
    let old_font = SelectObject(hdc, GetStockObject(DEFAULT_GUI_FONT));
    // Shapes are drawn with GDI+, which holds the DC until released before GDI draws again.
    let mut canvas = super::gdiplus::Canvas::new(hdc);
    for item in &frame.items {
        let t = Instant::now();
        if !matches!(item, Item::Shape { .. }) {
            canvas.release();
        }
        match item {
            Item::Shape { rect: r, shape } => {
                canvas.shape(*r, shape);
                // Counted with fills: both are flat drawing, and the debug log keeps its fields.
                st.fill_ms += ms(t);
            }
            Item::Fill { rect: r, color } => {
                FillRect(hdc, &rect(*r), brush(*color));
                st.fill_ms += ms(t);
            }
            Item::Text { style, .. } if style.hidden => {}
            Item::Text { rect: r, text, style } => {
                st.texts += 1;
                let started = t;
                let t: Vec<u16> = text.encode_utf16().collect();
                SelectObject(hdc, gdi.font(style));
                SetTextColor(hdc, colorref(style.color));
                let (x, y) = if style.angle > 0 {
                    // Rising from the bottom-left corner.
                    let up = (style.size as f32 * (style.angle as f32).to_radians().cos()) as i32;
                    (r.x, r.bottom() - up - 2)
                } else if style.angle < 0 {
                    (r.x + style.size / 2, r.y)
                } else {
                    let x = match style.align {
                        Align::Left => r.x,
                        Align::Center => r.x + (r.w - gdi.extent(hdc, &t, style).cx) / 2,
                        Align::Right => r.right() - gdi.extent(hdc, &t, style).cx,
                    };
                    (x, r.y)
                };
                let clip = rect(*r);
                let _ = ExtTextOutW(hdc, x, y, ETO_CLIPPED, Some(&clip), PCWSTR(t.as_ptr()), t.len() as u32, None);
                st.text_ms += ms(started);
            }
            Item::Bitmap { rect: r, bitmap } if bitmap.alpha => {
                paint_see_through(hdc, *r, bitmap);
                st.bitmap_ms += ms(t);
            }
            Item::Bitmap { bitmap, .. } if !whole(bitmap) => {}
            Item::Bitmap { rect: r, bitmap } => {
                let bmi = bitmap_info(bitmap.width, bitmap.height);
                if r.w == bitmap.width && r.h == bitmap.height {
                    SetDIBitsToDevice(
                        hdc,
                        r.x,
                        r.y,
                        r.w as u32,
                        r.h as u32,
                        0,
                        0,
                        0,
                        r.h as u32,
                        bitmap.bgrx.as_ptr().cast(),
                        &bmi,
                        DIB_RGB_COLORS,
                    );
                } else {
                    SetStretchBltMode(hdc, HALFTONE);
                    StretchDIBits(
                        hdc,
                        r.x,
                        r.y,
                        r.w,
                        r.h,
                        0,
                        0,
                        bitmap.width,
                        bitmap.height,
                        Some(bitmap.bgrx.as_ptr().cast()),
                        &bmi,
                        DIB_RGB_COLORS,
                        SRCCOPY,
                    );
                }
                st.bitmap_ms += ms(t);
            }
        }
    }
    canvas.release();
    SelectObject(hdc, old_font);
    if !frame.marks.is_empty() {
        paint_marks(hdc, &frame.marks);
    }
    for b in brushes.into_values() {
        let _ = DeleteObject(b);
    }
    st.fonts_created = gdi.fonts_created.get() - fonts_before;
    st
}

/// Selected text: the system highlight colour laid over the rects, see-through so text and
/// page images under it still show.
unsafe fn paint_marks(hdc: HDC, marks: &[Rect]) {
    let c = GetSysColor(COLOR_HIGHLIGHT);
    // One premultiplied BGRA pixel, stretched over each rect.
    const ALPHA: u32 = 0x60;
    let (r, g, b) = (c & 0xFF, (c >> 8) & 0xFF, (c >> 16) & 0xFF);
    let px: u32 = (ALPHA << 24) | ((r * ALPHA / 255) << 16) | ((g * ALPHA / 255) << 8) | (b * ALPHA / 255);
    let mdc = CreateCompatibleDC(hdc);
    let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
    let Ok(bmp) = CreateDIBSection(hdc, &bitmap_info(1, 1), DIB_RGB_COLORS, &mut bits, None, 0) else {
        let _ = DeleteDC(mdc);
        return;
    };
    if !bits.is_null() {
        *(bits as *mut u32) = px;
    }
    let old = SelectObject(mdc, bmp);
    let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
    for m in marks {
        if m.w > 0 && m.h > 0 {
            let _ = AlphaBlend(hdc, m.x, m.y, m.w, m.h, mdc, 0, 0, 1, 1, blend);
        }
    }
    SelectObject(mdc, old);
    let _ = DeleteObject(bmp);
    let _ = DeleteDC(mdc);
}

/// Whether `bitmap` holds all the pixels its size says (positive sides, worked out without
/// wrapping): Windows reads that many from it, so a short one is never handed over.
fn whole(bitmap: &qlite::documents::Bitmap) -> bool {
    bitmap.width > 0 && bitmap.height > 0 && (bitmap.width as u64 * bitmap.height as u64 * 4) <= bitmap.bgrx.len() as u64
}

/// A picture with premultiplied alpha, blended over what is already drawn.
unsafe fn paint_see_through(hdc: HDC, r: Rect, bitmap: &qlite::documents::Bitmap) {
    if r.w <= 0 || r.h <= 0 || !whole(bitmap) {
        return;
    }
    let mdc = CreateCompatibleDC(hdc);
    let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
    let Ok(bmp) = CreateDIBSection(hdc, &bitmap_info(bitmap.width, bitmap.height), DIB_RGB_COLORS, &mut bits, None, 0) else {
        let _ = DeleteDC(mdc);
        return;
    };
    if !bits.is_null() {
        std::ptr::copy_nonoverlapping(bitmap.bgrx.as_ptr(), bits as *mut u8, bitmap.width as usize * bitmap.height as usize * 4);
    }
    let old = SelectObject(mdc, bmp);
    let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
    let _ = AlphaBlend(hdc, r.x, r.y, r.w, r.h, mdc, 0, 0, bitmap.width, bitmap.height, blend);
    SelectObject(mdc, old);
    let _ = DeleteObject(bmp);
    let _ = DeleteDC(mdc);
}

fn bitmap_info(w: i32, h: i32) -> BITMAPINFO {
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h, // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    }
}
