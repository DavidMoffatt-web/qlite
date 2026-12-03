//! Decoded video pictures (NV12 / P010: a luma plane, then interleaved half-size Cb Cr) to a
//! small BGRx bitmap, shrinking on the way. The image arrives in pieces (a strip of rows, or
//! one tile of a grid at a time) and only the output rows still being filled are held, so a
//! 45 MP photo shrinks to a window without ever being RGB at full size.
//!
//! Each output pixel is the plain average of the source pixels that fall in it (a box filter),
//! averaged in YCbCr and converted once: the conversion is linear, so this is the same as
//! averaging in RGB.

use std::collections::VecDeque;

use super::heif::ColorMatrix;
use crate::documents::Bitmap;

/// A piece of a decoded picture. `wide` = 16-bit samples, high bits used (P010).
#[derive(Clone, Copy)]
pub struct Planes<'a> {
    pub y: &'a [u8],
    pub y_stride: usize,
    pub uv: &'a [u8],
    pub uv_stride: usize,
    pub width: usize,
    pub height: usize,
    pub wide: bool,
}

impl<'a> Planes<'a> {
    /// Rows `from..from + n` (`from` even, so chroma rows line up).
    pub fn rows(&self, from: usize, n: usize) -> Planes<'a> {
        debug_assert!(from % 2 == 0);
        let n = n.min(self.height.saturating_sub(from));
        let y = self.y.get(from * self.y_stride..).unwrap_or(&[]);
        let uv = self.uv.get(from / 2 * self.uv_stride..).unwrap_or(&[]);
        Planes { y, uv, height: n, ..*self }
    }

    fn luma(&self, x: usize, y: usize) -> u32 {
        sample(self.y, y * self.y_stride, x, self.wide)
    }

    fn chroma(&self, x: usize, y: usize) -> (u32, u32) {
        let row = y / 2 * self.uv_stride;
        let c = x / 2 * 2;
        (sample(self.uv, row, c, self.wide), sample(self.uv, row, c + 1, self.wide))
    }
}

fn sample(plane: &[u8], row: usize, i: usize, wide: bool) -> u32 {
    if wide {
        let at = row + i * 2;
        plane.get(at..at + 2).map_or(0, |b| u16::from_le_bytes([b[0], b[1]]) as u32)
    } else {
        plane.get(row + i).map_or(0, |&b| b as u32)
    }
}

/// Adds source row `py` of `p` (samples `K` bytes wide) into output `row`, the source column
/// `x` going to `row[cols[x]]`. Pixels go in pairs, which share their chroma, over slices whose
/// length is checked once, so the loop has no bounds checks. A short buffer (a truncated
/// decode) takes the per-pixel path, where missing samples read as 0.
#[inline(always)]
fn add_row<const K: usize>(row: &mut [[u64; 4]], cols: &[u32], p: &Planes, py: usize, shift: u32) {
    let w = cols.len();
    let even = w & !1;
    let luma = p.y.get(py * p.y_stride..).and_then(|r| r.get(..w * K));
    let chroma = p.uv.get(py / 2 * p.uv_stride..).and_then(|r| r.get(..w.div_ceil(2) * 2 * K));
    let (Some(luma), Some(chroma)) = (luma, chroma) else {
        for (px, &c) in cols.iter().enumerate() {
            let a = &mut row[c as usize];
            let (cb, cr) = p.chroma(px, py);
            a[0] += (p.luma(px, py) >> shift) as u64;
            a[1] += (cb >> shift) as u64;
            a[2] += (cr >> shift) as u64;
            a[3] += 1;
        }
        return;
    };
    let rd = |b: &[u8], i: usize| -> u64 {
        (if K == 2 { u16::from_le_bytes([b[i * 2], b[i * 2 + 1]]) as u32 } else { b[i] as u32 } >> shift) as u64
    };
    for ((ys, c), xs) in luma[..even * K].chunks_exact(2 * K).zip(chroma.chunks_exact(2 * K)).zip(cols.chunks_exact(2)) {
        let (cb, cr) = (rd(c, 0), rd(c, 1));
        for (i, &x) in xs.iter().enumerate() {
            let a = &mut row[x as usize];
            a[0] += rd(ys, i);
            a[1] += cb;
            a[2] += cr;
            a[3] += 1;
        }
    }
    if even < w {
        let a = &mut row[cols[even] as usize];
        let c = &chroma[even * K..];
        a[0] += rd(&luma[even * K..], 0);
        a[1] += rd(c, 0);
        a[2] += rd(c, 1);
        a[3] += 1;
    }
}

/// Shrinks an image of `src` size to `dst` size as its pieces arrive.
pub struct Shrink {
    src: (usize, usize),
    dst: (usize, usize),
    /// Output column of each source column.
    col: Vec<u32>,
    /// Sum of Y, Cb, Cr and the pixel count, per pixel of rows `first..first + rows.len()`.
    rows: VecDeque<Vec<[u64; 4]>>,
    first: usize,
    out: Vec<u8>,
    /// The picture's bit depth: sums and the colour conversion are in `bits`-bit values,
    /// whatever sample size the decoder gave.
    bits: u8,
    /// Sums are this many bits short of `bits` (NV12 for a 10-bit picture): scaled up once per
    /// output pixel in `emit`, not per sample. A decoder gives one format for a whole picture.
    up: u32,
    matrix: ColorMatrix,
}

impl Shrink {
    /// `bits`: the picture's bit depth (from the file, not the decoder's output format).
    pub fn new(src: (u32, u32), dst: (u32, u32), bits: u8, matrix: ColorMatrix) -> Self {
        let src = (src.0.max(1) as usize, src.1.max(1) as usize);
        let dst = (dst.0.clamp(1, src.0 as u32) as usize, dst.1.clamp(1, src.1 as u32) as usize);
        let col = (0..src.0).map(|x| (x * dst.0 / src.0) as u32).collect();
        Shrink { src, dst, col, rows: VecDeque::new(), first: 0, out: Vec::with_capacity(dst.0 * dst.1 * 4), bits, up: 0, matrix }
    }

    /// Output size.
    pub fn size(&self) -> (u32, u32) {
        (self.dst.0 as u32, self.dst.1 as u32)
    }

    fn out_row(&self, y: usize) -> usize {
        y * self.dst.1 / self.src.1
    }

    /// Adds `p`, whose top-left pixel is at (`x0`, `y0`) of the image. Parts outside the image
    /// (a grid's padding) are skipped. Rows must arrive no earlier than the last [`done_above`].
    pub fn add(&mut self, x0: usize, y0: usize, p: &Planes) {
        // P010 holds `bits`-bit samples in the top bits of 16. NV12 is always 8-bit, even when a
        // decoder gives it for a 10-bit picture: `emit` scales those sums up.
        let bits = self.bits.min(16) as u32;
        let shift = if p.wide { 16 - bits } else { 8u32.saturating_sub(bits) };
        let w = p.width.min(self.src.0.saturating_sub(x0));
        for py in 0..p.height {
            let y = y0 + py;
            if y >= self.src.1 {
                break;
            }
            let oy = self.out_row(y);
            if oy < self.first {
                continue;
            }
            while self.first + self.rows.len() <= oy {
                self.rows.push_back(vec![[0; 4]; self.dst.0]);
            }
            let row = &mut self.rows[oy - self.first];
            let cols = &self.col[x0..x0 + w];
            if p.wide {
                add_row::<2>(row, cols, p, py, shift);
            } else {
                add_row::<1>(row, cols, p, py, shift);
            }
        }
        self.up = if p.wide { 0 } else { bits.saturating_sub(8) };
    }

    /// Every source row above `y` has been added: converts the output rows they complete.
    pub fn done_above(&mut self, y: usize) {
        while !self.rows.is_empty() {
            // Output row `first` takes source rows up to the first one that maps past it.
            let last_src = ((self.first + 1) * self.src.1).div_ceil(self.dst.1);
            if y < last_src.min(self.src.1) {
                break;
            }
            let row = self.rows.pop_front().expect("not empty");
            self.emit(&row);
            self.first += 1;
        }
    }

    fn emit(&mut self, row: &[[u64; 4]]) {
        // NV12 sums of a 10-bit picture are scaled up to `bits`; every other picture keeps the
        // plain loop, so it costs nothing there.
        if self.up == 0 {
            self.emit_scaled::<false>(row)
        } else {
            self.emit_scaled::<true>(row)
        }
    }

    fn emit_scaled<const UP: bool>(&mut self, row: &[[u64; 4]]) {
        let max = ((1u32 << self.bits) - 1) as f32;
        let s = (1u32 << self.bits.saturating_sub(8)) as f32;
        let ColorMatrix { kr, kb, full_range } = self.matrix;
        let kg = 1.0 - kr - kb;
        let scale = (1u32 << self.up) as f32;
        for a in row {
            let n = a[3].max(1) as f32;
            let n = if UP { n / scale } else { n };
            let (y, cb, cr) = (a[0] as f32 / n, a[1] as f32 / n, a[2] as f32 / n);
            let (y, cb, cr) = if full_range {
                let mid = (max + 1.0) / 2.0;
                (y / max, (cb - mid) / max, (cr - mid) / max)
            } else {
                ((y - 16.0 * s) / (219.0 * s), (cb - 128.0 * s) / (224.0 * s), (cr - 128.0 * s) / (224.0 * s))
            };
            let r = y + 2.0 * (1.0 - kr) * cr;
            let b = y + 2.0 * (1.0 - kb) * cb;
            let g = (y - kr * r - kb * b) / kg;
            let px = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            self.out.extend_from_slice(&[px(b), px(g), px(r), 255]);
        }
    }

    /// The finished bitmap. Rows never filled (a short or failed decode) come out black.
    pub fn finish(mut self) -> Bitmap {
        self.done_above(usize::MAX);
        let (w, h) = self.dst;
        self.out.resize(w * h * 4, 0);
        for px in self.out.chunks_exact_mut(4) {
            px[3] = 255;
        }
        Bitmap { alpha: false, width: w as i32, height: h as i32, bgrx: self.out }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An 8-bit NV12 picture where every pixel has the same Y, Cb, Cr.
    fn flat(w: usize, h: usize, y: u8, cb: u8, cr: u8) -> (Vec<u8>, Vec<u8>) {
        (vec![y; w * h], [cb, cr].repeat(w.div_ceil(2) * h.div_ceil(2)))
    }

    fn planes<'a>(y: &'a [u8], uv: &'a [u8], w: usize, h: usize) -> Planes<'a> {
        Planes { y, y_stride: w, uv, uv_stride: w.div_ceil(2) * 2, width: w, height: h, wide: false }
    }

    #[test]
    fn grey_and_red_convert_with_the_right_matrix() {
        let (y, uv) = flat(8, 8, 128, 128, 128);
        let mut s = Shrink::new((8, 8), (2, 2), 8, ColorMatrix::default());
        s.add(0, 0, &planes(&y, &uv, 8, 8));
        let b = s.finish();
        assert!(b.bgrx.chunks(4).all(|p| p == [128, 128, 128, 255]), "{:?}", &b.bgrx[..4]);

        // Pure red in full-range BT.601: Y 76, Cb 85, Cr 255.
        let (y, uv) = flat(4, 4, 76, 85, 255);
        let mut s = Shrink::new((4, 4), (4, 4), 8, ColorMatrix::default());
        s.add(0, 0, &planes(&y, &uv, 4, 4));
        let px = &s.finish().bgrx[..4];
        assert!(px[2] >= 250 && px[1] <= 3 && px[0] <= 3, "{px:?}");

        // Limited range black is 16.
        let (y, uv) = flat(2, 2, 16, 128, 128);
        let mut s = Shrink::new((2, 2), (1, 1), 8, ColorMatrix::from_nclx(1, false));
        s.add(0, 0, &planes(&y, &uv, 2, 2));
        assert_eq!(s.finish().bgrx, [0, 0, 0, 255]);
    }

    #[test]
    fn ten_bit_samples_use_their_top_bits() {
        let w = 4;
        let y: Vec<u8> = (0..w * 2).flat_map(|_| ((1023u16) << 6).to_le_bytes()).collect();
        let uv: Vec<u8> = (0..w).flat_map(|_| ((512u16) << 6).to_le_bytes()).collect();
        let p = Planes { y: &y, y_stride: w * 2, uv: &uv, uv_stride: w * 2, width: w, height: 2, wide: true };
        let mut s = Shrink::new((4, 2), (2, 1), 10, ColorMatrix::default());
        s.add(0, 0, &p);
        assert_eq!(s.finish().bgrx, [255, 255, 255, 255, 255, 255, 255, 255]);
    }

    #[test]
    fn tiles_and_strips_give_the_same_picture_as_one_piece() {
        // A 12 x 10 gradient, shrunk to 5 x 3, whole vs as 2 x 2 tiles of 6 x 6 added in
        // strips, finishing rows as they complete.
        let (w, h) = (12usize, 10usize);
        let y: Vec<u8> = (0..w * h).map(|i| (i * 2 % 256) as u8).collect();
        let uv: Vec<u8> = (0..w * h / 2).map(|i| (100 + i % 50) as u8).collect();
        let whole = {
            let mut s = Shrink::new((12, 10), (5, 3), 8, ColorMatrix::default());
            s.add(0, 0, &planes(&y, &uv, w, h));
            s.finish()
        };
        let mut s = Shrink::new((12, 10), (5, 3), 8, ColorMatrix::default());
        for band in 0..2 {
            // Tiles are 6 x 6 cut from the same picture; the second band's lower 2 rows are
            // padding past the image.
            for strip in (0..6).step_by(2) {
                for col in 0..2 {
                    let (tx, ty) = (col * 6, band * 6 + strip);
                    if ty >= h {
                        continue;
                    }
                    let p = Planes {
                        y: &y[ty * w + tx..],
                        y_stride: w,
                        uv: &uv[ty / 2 * w + tx..],
                        uv_stride: w,
                        width: 6,
                        height: 2,
                        wide: false,
                    };
                    s.add(tx, ty, &p);
                }
                s.done_above(band * 6 + strip + 2);
                assert!(s.rows.len() <= 2, "only rows being filled are held");
            }
        }
        assert_eq!(s.finish(), whole);
    }

    #[test]
    fn odd_widths_and_both_sample_sizes_match_pixel_by_pixel() {
        // A 7 x 4 picture at full size: each output pixel is its own source pixel, so the
        // paired fast path must give what one pixel at a time gives.
        let (w, h) = (7usize, 4usize);
        for wide in [false, true] {
            let k = if wide { 2 } else { 1 };
            let bits = if wide { 10 } else { 8 };
            let val = |i: usize| if wide { ((i * 37 % 1024) as u16) << 6 } else { (i * 37 % 256) as u16 };
            let bytes = |v: u16| if wide { v.to_le_bytes().to_vec() } else { vec![v as u8] };
            let cw = w.div_ceil(2) * 2;
            let ys: Vec<u16> = (0..w * h).map(val).collect();
            let uvs: Vec<u16> = (0..cw * h / 2).map(|i| val(i * 5 + 3)).collect();
            let y: Vec<u8> = ys.iter().flat_map(|&v| bytes(v)).collect();
            let uv: Vec<u8> = uvs.iter().flat_map(|&v| bytes(v)).collect();
            let p = Planes { y: &y, y_stride: w * k, uv: &uv, uv_stride: cw * k, width: w, height: h, wide };
            let mut s = Shrink::new((7, 4), (7, 4), bits, ColorMatrix::default());
            s.add(0, 0, &p);
            let whole = s.finish();
            for py in 0..h {
                for px in 0..w {
                    let c = py / 2 * cw + px / 2 * 2;
                    let y1 = bytes(ys[py * w + px]);
                    let uv1: Vec<u8> = [uvs[c], uvs[c + 1]].iter().flat_map(|&v| bytes(v)).collect();
                    let one = Planes { y: &y1, y_stride: k, uv: &uv1, uv_stride: 2 * k, width: 1, height: 1, wide };
                    let mut s = Shrink::new((1, 1), (1, 1), bits, ColorMatrix::default());
                    s.add(0, 0, &one);
                    let i = (py * w + px) * 4;
                    assert_eq!(&whole.bgrx[i..i + 4], &s.finish().bgrx[..], "wide {wide} at {px},{py}");
                }
            }
        }
    }

    #[test]
    fn short_input_does_not_panic() {
        let p = Planes { y: &[1, 2], y_stride: 8, uv: &[], uv_stride: 8, width: 8, height: 8, wide: true };
        let mut s = Shrink::new((8, 8), (3, 3), 10, ColorMatrix::default());
        s.add(0, 0, &p);
        assert_eq!(s.finish().bgrx.len(), 3 * 3 * 4);
    }
}
