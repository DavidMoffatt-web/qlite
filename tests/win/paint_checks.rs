//! Windows checks of `src/win/paint.rs`, compiled into the binary's tests (see the `#[path]`
//! there): what reaches the window is opaque, and its colours are the ones drawn.

use super::*;
use qlite::documents::{Bitmap, Size, Steps};
use std::sync::Arc;

const W: i32 = 320;
const H: i32 = 180;

/// Paints `frame` into a bitmap standing in for the window, and gives its pixels (0xAARRGGBB).
fn painted(frame: &Frame, how: unsafe fn(HDC, &Gdi, &Frame, RECT) -> PaintStats) -> Vec<u32> {
    unsafe {
        let gdi = Gdi::new();
        let hdc = CreateCompatibleDC(None);
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let bmp = CreateDIBSection(hdc, &bitmap_info(W, H), DIB_RGB_COLORS, &mut bits, None, 0).unwrap();
        let old = SelectObject(hdc, bmp);
        how(hdc, &gdi, frame, RECT { left: 0, top: 0, right: W, bottom: H });
        let _ = GdiFlush();
        let px = std::slice::from_raw_parts(bits.cast::<u32>(), (W * H) as usize).to_vec();
        SelectObject(hdc, old);
        let _ = DeleteObject(bmp);
        let _ = DeleteDC(hdc);
        px
    }
}

#[test]
fn every_pixel_reaches_the_window_opaque_with_its_colour_unchanged() {
    // A video frame (alpha left at 0, as a decoder leaves it) over a fill, with a text line.
    let bitmap = Arc::new(Bitmap { alpha: false, width: 2, height: 1, bgrx: vec![0, 0, 0, 0, 0x30, 0x20, 0x10, 0] });
    let frame = Frame {
        background: Color { r: 0x30, g: 0x30, b: 0x30 },
        items: vec![
            Item::Fill { rect: Rect { x: 0, y: 0, w: 100, h: 40 }, color: Color { r: 0x1C, g: 0x1C, b: 0x1C } },
            Item::Bitmap { rect: Rect { x: 200, y: 100, w: 2, h: 1 }, bitmap },
            Item::Text { rect: Rect { x: 10, y: 60, w: 200, h: 30 }, text: "qlite".into(), style: TextStyle { size: 20, ..Default::default() } },
        ],
        extent: Size::default(),
        steps: Steps { line_x: 0, line_y: 0, page_y: 0, wheel_y: 0 },
        marks: vec![],
    };
    let px = painted(&frame, paint_buffered);
    assert!(px.iter().all(|p| p >> 24 == 0xFF), "a pixel was left see-through");
    let at = |x: i32, y: i32| px[(y * W + x) as usize];
    assert_eq!(at(300, 170), 0xFF30_3030, "background");
    assert_eq!(at(50, 20), 0xFF1C_1C1C, "fill");
    assert_eq!(at(200, 100), 0xFF00_0000, "video black");
    assert_eq!(at(201, 100), 0xFF10_2030, "video colour");
    let direct = painted(&frame, paint_frame);
    assert!(px.iter().zip(&direct).all(|(a, b)| a & 0xFF_FFFF == b & 0xFF_FFFF), "the colours changed");
}
