//! WebP pictures, decoded here in Rust rather than by Windows Imaging Component.
//!
//! WIC reads WebP only through the WebP Image Extension from the Microsoft Store, which a
//! shared host may not have and which a sandboxed Viewer was seen failing to start
//! ("component initialization has failed"). Decoding it ourselves needs neither, and keeps
//! a file made to attack that codec away from it.
//!
//! The picture is decoded whole (WebP has no way to decode a part or a smaller size) and
//! then shrunk to the window: the full-size pixels live only while that happens, unless the
//! picture is zoomed past the window, when they are kept for the tiles.

use std::{
    io::{BufRead, BufReader, Cursor, Seek},
    path::{Path, PathBuf},
};

use image_webp::WebPDecoder;

use super::{
    image::{composite, fit_within, Source},
    Bitmap, Color, Rect, Size,
};

/// Largest picture decoded: 64 megapixels is 256 MB of pixels, a quarter of the Viewer's
/// memory cap. WebP allows 16383 x 16383 (1 GB), which would end the Viewer instead.
const MAX_PIXELS: u64 = 64 * 1024 * 1024;

/// Whether a picture starting with `header` (12 bytes are enough) is a WebP.
pub fn is_webp(header: &[u8]) -> bool {
    header.len() >= 12 && &header[0..4] == b"RIFF" && &header[8..12] == b"WEBP"
}

/// Decodes a WebP picture held in memory (an email's or document's) to fit inside `max`,
/// transparency over `bg`.
pub fn decode_bytes(bytes: &[u8], max: Size, bg: Color) -> Result<Bitmap, String> {
    let full = Pixels::decode(Cursor::new(bytes))?;
    Ok(full.shrunk(fit_within(full.size(), max), bg))
}

/// A WebP file, opened for decoding at any size.
pub struct Webp {
    path: PathBuf,
    size: Size,
    /// The full-size picture, kept once it is shown larger than the window.
    full: Option<Pixels>,
}

impl Webp {
    /// Reads the file's header only.
    pub fn open(path: &Path) -> Result<Self, String> {
        let decoder = WebPDecoder::new(BufReader::new(crate::documents::file_access::open(path).map_err(|e| e.to_string())?)).map_err(unreadable)?;
        let (w, h) = decoder.dimensions();
        Ok(Webp { path: path.to_path_buf(), size: Size { width: w as i32, height: h as i32 }, full: None })
    }

    fn decode_full(&self) -> Result<Pixels, String> {
        Pixels::decode(BufReader::new(crate::documents::file_access::open(&self.path).map_err(|e| e.to_string())?))
    }
}

impl Source for Webp {
    fn size(&self) -> Size {
        self.size
    }

    fn decode(&mut self, max: Size, bg: Color) -> Result<Bitmap, String> {
        let target = fit_within(self.size, max);
        match &self.full {
            Some(full) => Ok(full.shrunk(target, bg)),
            None => Ok(self.decode_full()?.shrunk(target, bg)),
        }
    }

    fn render_page(&mut self, index: usize, full: Size, src: Rect, bg: Color) -> Result<Bitmap, String> {
        if index != 0 {
            return Err("This image has one page".to_string());
        }
        if self.full.is_none() {
            self.full = Some(self.decode_full()?);
        }
        let pixels = self.full.as_ref().expect("set above");
        Ok(composite(src.w, src.h, pixels.resample(full, src), bg))
    }
}

fn unreadable(e: image_webp::DecodingError) -> String {
    format!("Cannot read this WebP picture: {e}")
}

/// A decoded picture: premultiplied BGRA, top-down rows.
struct Pixels {
    width: usize,
    height: usize,
    pbgra: Vec<u8>,
}

impl Pixels {
    fn decode<R: BufRead + Seek>(r: R) -> Result<Self, String> {
        let mut decoder = WebPDecoder::new(r).map_err(unreadable)?;
        let (w, h) = decoder.dimensions();
        if w as u64 * h as u64 > MAX_PIXELS {
            return Err(format!("This WebP picture is too large to preview ({w} x {h})"));
        }
        let (width, height) = (w as usize, h as usize);
        let alpha = decoder.has_alpha();
        let used = decoder.output_buffer_size().ok_or("This WebP picture is too large to preview")?;
        // One buffer for both steps: RGB(A) decoded into its start, then spread to BGRA.
        let mut pbgra = vec![0u8; width * height * 4];
        decoder.read_image(&mut pbgra[..used]).map_err(unreadable)?;
        if alpha {
            for px in pbgra.chunks_exact_mut(4) {
                let a = px[3] as u32;
                let (r, g, b) = (px[0] as u32, px[1] as u32, px[2] as u32);
                px[0] = ((b * a + 127) / 255) as u8;
                px[1] = ((g * a + 127) / 255) as u8;
                px[2] = ((r * a + 127) / 255) as u8;
            }
        } else {
            // Back to front, so no pixel is overwritten before it is read.
            for i in (0..width * height).rev() {
                let (r, g, b) = (pbgra[i * 3], pbgra[i * 3 + 1], pbgra[i * 3 + 2]);
                pbgra[i * 4..i * 4 + 4].copy_from_slice(&[b, g, r, 255]);
            }
        }
        Ok(Pixels { width, height, pbgra })
    }

    fn size(&self) -> Size {
        Size { width: self.width as i32, height: self.height as i32 }
    }

    /// The whole picture at `target` size, transparency over `bg`.
    fn shrunk(&self, target: Size, bg: Color) -> Bitmap {
        let all = Rect::new(0, 0, target.width, target.height);
        composite(target.width, target.height, self.resample(target, all), bg)
    }

    /// The part `rect` of this picture drawn at `full` size, premultiplied BGRA. Shrinking
    /// averages the source pixels each output pixel covers; enlarging blends the nearest two
    /// in each direction.
    fn resample(&self, full: Size, rect: Rect) -> Vec<u8> {
        let (out_w, out_h) = (rect.w.max(0) as usize, rect.h.max(0) as usize);
        let mut out = vec![0u8; out_w * out_h * 4];
        if out_w == 0 || out_h == 0 || self.width == 0 || self.height == 0 {
            return out;
        }
        let xs = weights(rect.x, out_w, full.width, self.width);
        let ys = weights(rect.y, out_h, full.height, self.height);
        // The source columns the output needs.
        let x_lo = xs.iter().map(|w| w.0).min().unwrap_or(0);
        let x_hi = xs.iter().map(|w| w.0 + w.1.len()).max().unwrap_or(0);
        let mut row = vec![0f32; (x_hi - x_lo) * 4];
        for (oy, (y0, wy)) in ys.iter().enumerate() {
            // The source rows under this output row, blended into one.
            row.fill(0.0);
            for (k, &w) in wy.iter().enumerate() {
                let line = &self.pbgra[(y0 + k) * self.width * 4..][x_lo * 4..x_hi * 4];
                for (acc, &v) in row.iter_mut().zip(line) {
                    *acc += v as f32 * w;
                }
            }
            let dst = &mut out[oy * out_w * 4..(oy + 1) * out_w * 4];
            for (px, (x0, wx)) in dst.chunks_exact_mut(4).zip(&xs) {
                let mut sum = [0f32; 4];
                for (k, &w) in wx.iter().enumerate() {
                    let at = (x0 - x_lo + k) * 4;
                    for c in 0..4 {
                        sum[c] += row[at + c] * w;
                    }
                }
                for c in 0..4 {
                    px[c] = sum[c].round().clamp(0.0, 255.0) as u8;
                }
            }
        }
        out
    }
}

/// For output pixels `start..start + n` of a line `full` long, drawn from a source line
/// `len` long: the first source pixel each reads and the weights of it and those after it.
fn weights(start: i32, n: usize, full: i32, len: usize) -> Vec<(usize, Vec<f32>)> {
    let full = full.max(1) as f64;
    let step = len as f64 / full; // source pixels per output pixel
    (0..n)
        .map(|i| {
            let d = (start as f64 + i as f64).clamp(0.0, full - 1.0);
            if step > 1.0 {
                let (a, b) = (d * step, ((d + 1.0) * step).min(len as f64));
                let first = (a.floor() as usize).min(len - 1);
                let last = (b.ceil() as usize).clamp(first + 1, len);
                let w = (first..last)
                    .map(|s| ((s as f64 + 1.0).min(b) - (s as f64).max(a)).max(0.0) / (b - a))
                    .map(|w| w as f32)
                    .collect();
                (first, w)
            } else {
                let c = ((d + 0.5) * step - 0.5).clamp(0.0, (len - 1) as f64);
                let first = (c.floor() as usize).min(len - 1);
                let t = (c - first as f64) as f32;
                if first + 1 < len && t > 0.0 {
                    (first, vec![1.0 - t, t])
                } else {
                    (first, vec![1.0])
                }
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(width: usize, height: usize, bgra: [u8; 4]) -> Pixels {
        Pixels { width, height, pbgra: bgra.repeat(width * height) }
    }

    #[test]
    fn webp_is_known_by_its_header() {
        assert!(is_webp(b"RIFF\x10\0\0\0WEBPVP8 "));
        assert!(!is_webp(b"RIFF\x10\0\0\0WAVEfmt "));
        assert!(!is_webp(b"RIFF"));
    }

    #[test]
    fn weights_sum_to_one() {
        for (n, full, len) in [(7, 7, 20), (20, 20, 7), (1, 1, 5000), (300, 300, 299), (13, 13, 13)] {
            for (first, w) in weights(0, n, full, len) {
                let sum: f32 = w.iter().sum();
                assert!((sum - 1.0).abs() < 1e-4, "n={n} len={len} sum={sum}");
                assert!(first + w.len() <= len);
            }
        }
    }

    #[test]
    fn shrinking_averages_what_each_pixel_covers() {
        // Left half black, right half white, shrunk 4 to 2 wide: one black, one white.
        let mut p = solid(4, 2, [0, 0, 0, 255]);
        for y in 0..2 {
            for x in 2..4 {
                p.pbgra[(y * 4 + x) * 4..][..3].copy_from_slice(&[255, 255, 255]);
            }
        }
        let out = p.resample(Size { width: 2, height: 1 }, Rect::new(0, 0, 2, 1));
        assert_eq!(out, vec![0, 0, 0, 255, 255, 255, 255, 255]);
        // Shrunk to one pixel: mid grey.
        let out = p.resample(Size { width: 1, height: 1 }, Rect::new(0, 0, 1, 1));
        assert_eq!(&out[..4], &[128, 128, 128, 255]);
    }

    #[test]
    fn a_part_of_an_enlarged_picture_is_that_part() {
        let p = solid(10, 10, [10, 20, 30, 255]);
        let out = p.resample(Size { width: 40, height: 40 }, Rect::new(30, 30, 5, 5));
        assert_eq!(out.len(), 5 * 5 * 4);
        assert!(out.chunks_exact(4).all(|px| px == [10, 20, 30, 255]));
    }

    #[test]
    fn see_through_pixels_are_laid_over_the_background() {
        let p = solid(2, 2, [0, 0, 0, 0]);
        let b = p.shrunk(Size { width: 2, height: 2 }, Color::WHITE);
        assert!(b.bgrx.chunks_exact(4).all(|px| px[..3] == [255, 255, 255]));
    }

    /// A lossless WebP of `rgba` pixels, made by the crate's own encoder.
    fn encoded(width: u32, height: u32, rgba: &[u8], alpha: bool) -> Vec<u8> {
        let mut out = Vec::new();
        let kind = if alpha { image_webp::ColorType::Rgba8 } else { image_webp::ColorType::Rgb8 };
        image_webp::WebPEncoder::new(&mut out).encode(rgba, width, height, kind).unwrap();
        out
    }

    #[test]
    fn decodes_a_real_webp() {
        // Red, green / blue, white: shown at its own size, as BGRx.
        let rgb = [255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255];
        let file = encoded(2, 2, &rgb, false);
        assert!(is_webp(&file));
        let b = decode_bytes(&file, Size { width: 100, height: 100 }, Color::WHITE).unwrap();
        assert_eq!((b.width, b.height), (2, 2));
        let px: Vec<[u8; 3]> = b.bgrx.chunks_exact(4).map(|p| [p[0], p[1], p[2]]).collect();
        assert_eq!(px, vec![[0, 0, 255], [0, 255, 0], [255, 0, 0], [255, 255, 255]]);
    }

    #[test]
    fn decodes_a_see_through_webp_over_the_background() {
        // Half see-through red over white is pink; fully see-through is the background.
        let rgba = [255, 0, 0, 128, 0, 0, 0, 0];
        let file = encoded(2, 1, &rgba, true);
        let b = decode_bytes(&file, Size { width: 10, height: 10 }, Color::WHITE).unwrap();
        assert_eq!(&b.bgrx[..3], &[127, 127, 255]);
        assert_eq!(&b.bgrx[4..7], &[255, 255, 255]);
    }

    #[test]
    fn rejects_what_is_not_webp() {
        assert!(decode_bytes(b"RIFF\x04\0\0\0WEBPjunkjunkjunk", Size { width: 10, height: 10 }, Color::WHITE).is_err());
        assert!(decode_bytes(b"", Size { width: 10, height: 10 }, Color::WHITE).is_err());
    }
}
