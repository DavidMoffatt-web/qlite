//! The HEIF container around an HEVC photo (HEIC): which coded pictures make up the primary
//! image, where their bytes are, and how to show them (size, grid layout, rotation, colour).
//! [`Heif::decode`] plans the decode: which grid tiles to skip, where each decoded tile lands,
//! when a row of tiles is complete, and the final rotation. Decoding the coded pictures
//! themselves is the platform's job ([`PictureDecoder`]), fed one grid tile at a time instead
//! of the whole photo at once.
//!
//! Only what a preview needs is read: `pitm`, `iinf`, `iloc` (+ `idat`), `iref` `dimg`,
//! `ipco`/`ipma` (`hvcC`, `ispe`, `colr` nclx, `irot`, `imir`, `pixi`) and the `grid`
//! descriptor. Anything else (`clap` crops, alpha planes, depth maps) is ignored. Malformed
//! input gives `None`, never a panic.

use super::yuv::{Planes, Shrink};
use crate::documents::{
    image::{fit_within, Orientation},
    Bitmap, Size,
};

/// Rows shrunk at a time when a single picture is the whole photo.
const STRIP: usize = 64;

/// The platform's HEVC decoder, as [`Heif::decode`] uses it.
pub trait PictureDecoder {
    /// Decodes coded pictures (Annex-B, each one an intra picture) in order and passes each
    /// one's planes, with its position in `streams`, to `use_planes` as it comes out. Returns
    /// how many came out. A `None` stream (bytes missing) fails.
    fn decode_all(
        &mut self,
        streams: impl Iterator<Item = Option<Vec<u8>>>,
        use_planes: &mut impl FnMut(usize, Planes),
    ) -> Result<usize, String>;
}

/// One coded picture: its HEVC parameter sets and slice data, ready to hand to a decoder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    /// Item id.
    pub id: u32,
    /// Size in pixels (from `ispe`).
    pub width: u32,
    pub height: u32,
}

/// How the primary image's pictures fit together.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Layout {
    /// One picture is the whole image.
    Single(Picture),
    /// `rows` x `cols` pictures of equal size, left to right then top to bottom, cropped to the
    /// image size.
    Grid { rows: u32, cols: u32, tiles: Vec<Picture> },
}

/// YCbCr to RGB: the matrix and range from the `colr` nclx box.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColorMatrix {
    /// Luma weights of red and blue.
    pub kr: f32,
    pub kb: f32,
    pub full_range: bool,
}

impl ColorMatrix {
    pub const BT601: (f32, f32) = (0.299, 0.114);
    pub const BT709: (f32, f32) = (0.2126, 0.0722);
    pub const BT2020: (f32, f32) = (0.2627, 0.0593);

    /// From nclx `matrix_coefficients` and `full_range_flag`.
    pub fn from_nclx(matrix: u16, full_range: bool) -> Self {
        let (kr, kb) = match matrix {
            1 => Self::BT709,
            9 | 10 => Self::BT2020,
            _ => Self::BT601,
        };
        ColorMatrix { kr, kb, full_range }
    }
}

impl Default for ColorMatrix {
    /// No nclx box: BT.601, full range (what iPhone and most HEIF writers mean).
    fn default() -> Self {
        Self::from_nclx(6, true)
    }
}

/// A parsed HEIC: everything needed to decode and show its primary image.
#[derive(Clone, Debug)]
pub struct Heif<'a> {
    data: &'a [u8],
    /// Image size as stored (before `orientation`).
    pub width: u32,
    pub height: u32,
    pub layout: Layout,
    /// `irot`/`imir`, as the EXIF orientation that does the same.
    pub orientation: Orientation,
    pub color: ColorMatrix,
    /// Luma bit depth (8 or 10 in practice).
    pub bit_depth: u8,
    /// HEVC chroma format: 1 = 4:2:0 (the only one a decoder is asked for), 0 = monochrome.
    pub chroma_format: u8,
    /// The `hvcC` of the first picture (all tiles of a grid share it).
    hvcc: &'a [u8],
    items: Vec<Item<'a>>,
    idat: Option<&'a [u8]>,
}

#[derive(Clone, Debug)]
struct Item<'a> {
    id: u32,
    kind: [u8; 4],
    construction: u16,
    extents: Vec<(u64, u64)>,
    props: Vec<(&'a [u8; 4], &'a [u8])>,
}

fn be(b: &[u8], i: usize, n: usize) -> Option<u64> {
    let s = b.get(i..i.checked_add(n)?)?;
    Some(s.iter().fold(0u64, |a, &x| a << 8 | x as u64))
}

/// Cursor over big-endian fields.
struct Rd<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Rd<'a> {
    fn n(&mut self, n: usize) -> Option<u64> {
        let v = be(self.b, self.i, n)?;
        self.i += n;
        Some(v)
    }
    fn u8(&mut self) -> Option<u8> {
        self.n(1).map(|v| v as u8)
    }
    fn u16(&mut self) -> Option<u16> {
        self.n(2).map(|v| v as u16)
    }
    fn u32(&mut self) -> Option<u32> {
        self.n(4).map(|v| v as u32)
    }
    fn bytes(&mut self, n: usize) -> Option<&'a [u8]> {
        let s = self.b.get(self.i..self.i.checked_add(n)?)?;
        self.i += n;
        Some(s)
    }
}

/// The boxes directly inside `b`: (type, body).
fn boxes(b: &[u8]) -> impl Iterator<Item = (&[u8; 4], &[u8])> {
    let mut i = 0usize;
    std::iter::from_fn(move || {
        let size = be(b, i, 4)? as usize;
        let kind: &[u8; 4] = b.get(i + 4..i + 8)?.try_into().ok()?;
        let (size, hdr) = match size {
            0 => (b.len() - i, 8),
            1 => (be(b, i + 8, 8)? as usize, 16),
            s => (s, 8),
        };
        if size < hdr {
            return None;
        }
        let body = b.get(i + hdr..i.checked_add(size)?)?;
        i += size;
        Some((kind, body))
    })
}

fn child<'a>(b: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(b).find(|(k, _)| *k == kind).map(|(_, v)| v)
}

/// Most coded pictures a grid may have (a 100 MP photo in 512 px tiles is ~400).
const MAX_TILES: u32 = 4096;
/// Largest image side accepted.
const MAX_SIDE: u32 = 65_535;

impl<'a> Heif<'a> {
    /// Parses a HEIC whose primary image is HEVC (`hvc1`), alone or as a `grid` of them.
    /// `None` for anything else (AVIF, VVC, JPEG-in-HEIF, corrupt files).
    pub fn parse(data: &'a [u8]) -> Option<Self> {
        Self::parse_image(data, false)
    }

    /// The small HEVC preview image (`thmb`) a camera stores beside the primary image, as a
    /// HEIC of its own, for a photo too big to decode in the memory a decoder is allowed.
    /// `None` if there is none.
    pub fn parse_thumbnail(data: &'a [u8]) -> Option<Self> {
        Self::parse_image(data, true)
    }

    fn parse_image(data: &'a [u8], thumbnail: bool) -> Option<Self> {
        let meta = child(data, b"meta")?.get(4..)?;
        let mut primary = None;
        let mut items: Vec<Item> = Vec::new();
        let mut idat = None;
        let mut dimg: Vec<(u32, Vec<u32>)> = Vec::new();
        let mut thmb: Vec<(u32, Vec<u32>)> = Vec::new();
        let mut props: Vec<(&[u8; 4], &[u8])> = Vec::new();
        let mut assoc: Vec<(u32, Vec<u16>)> = Vec::new();
        let mut locs: Vec<(u32, u16, Vec<(u64, u64)>)> = Vec::new();
        for (kind, b) in boxes(meta) {
            let mut r = Rd { b, i: 0 };
            match kind {
                b"pitm" => primary = Some(if r.u8()? == 0 { r.n(3)?; r.u16()? as u32 } else { r.n(3)?; r.u32()? }),
                b"idat" => idat = Some(b),
                b"iinf" => {
                    let start = if b.first()? == &0 { 6 } else { 8 };
                    for (k, e) in boxes(b.get(start..)?) {
                        if k != b"infe" {
                            continue;
                        }
                        let mut r = Rd { b: e, i: 0 };
                        let ver = r.u8()?;
                        r.n(3)?;
                        if ver < 2 {
                            continue;
                        }
                        let id = if ver >= 3 { r.u32()? } else { r.u16()? as u32 };
                        r.u16()?; // protection index
                        let kind: [u8; 4] = r.bytes(4)?.try_into().ok()?;
                        items.push(Item { id, kind, construction: 0, extents: vec![], props: vec![] });
                    }
                }
                b"iref" => {
                    let ver = r.u8()?;
                    for (k, rb) in boxes(b.get(4..)?) {
                        let mut r = Rd { b: rb, i: 0 };
                        let id = |r: &mut Rd| if ver == 0 { r.u16().map(u32::from) } else { r.u32() };
                        let from = id(&mut r)?;
                        let n = r.u16()?;
                        let to = (0..n).map(|_| id(&mut r)).collect::<Option<Vec<_>>>()?;
                        if k == b"dimg" {
                            dimg.push((from, to));
                        } else if k == b"thmb" {
                            thmb.push((from, to));
                        }
                    }
                }
                b"iloc" => {
                    let ver = r.u8()?;
                    r.n(3)?;
                    let sizes = r.u8()?;
                    let (off_size, len_size) = ((sizes >> 4) as usize, (sizes & 15) as usize);
                    let sizes = r.u8()?;
                    let base_size = (sizes >> 4) as usize;
                    let index_size = if ver >= 1 { (sizes & 15) as usize } else { 0 };
                    let count = if ver < 2 { r.u16()? as u32 } else { r.u32()? };
                    let mut extents = 0usize;
                    for _ in 0..count {
                        let id = if ver < 2 { r.u16()? as u32 } else { r.u32()? };
                        let construction = if ver >= 1 { r.u16()? & 15 } else { 0 };
                        r.u16()?; // data reference index
                        let base = r.n(base_size)?;
                        let n = r.u16()?;
                        let mut ext = Vec::with_capacity(n.min(64) as usize);
                        // Size fields of 0 make an extent cost no bytes: bound the total.
                        extents += n as usize;
                        if extents > MAX_EXTENTS {
                            return None;
                        }
                        for _ in 0..n {
                            r.n(index_size)?;
                            let off = r.n(off_size)?;
                            let len = r.n(len_size)?;
                            ext.push((base.checked_add(off)?, len));
                        }
                        locs.push((id, construction, ext));
                    }
                }
                b"iprp" => {
                    for (k, pb) in boxes(b) {
                        if k == b"ipco" {
                            props.extend(boxes(pb));
                        } else if k == b"ipma" {
                            let mut r = Rd { b: pb, i: 0 };
                            let ver = r.u8()?;
                            let wide = r.n(3)? & 1 == 1;
                            for _ in 0..r.u32()? {
                                let id = if ver < 1 { r.u16()? as u32 } else { r.u32()? };
                                let n = r.u8()?;
                                let mut v = Vec::with_capacity(n as usize);
                                for _ in 0..n {
                                    v.push(if wide { r.u16()? & 0x7FFF } else { (r.u8()? & 0x7F) as u16 });
                                }
                                assoc.push((id, v));
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        for it in &mut items {
            if let Some((_, c, e)) = locs.iter().find(|(id, ..)| *id == it.id) {
                it.construction = *c;
                it.extents.clone_from(e);
            }
            if let Some((_, v)) = assoc.iter().find(|(id, _)| *id == it.id) {
                it.props = v.iter().filter(|&&p| p > 0).filter_map(|&p| props.get(p as usize - 1).copied()).collect();
            }
        }
        let item = |id: u32| items.iter().find(|i| i.id == id);
        let mut primary = primary?;
        if thumbnail {
            // The largest HEVC thumbnail of the primary image.
            let size = |id: u32| {
                let it = item(id)?;
                let p = it.props.iter().find(|(k, _)| *k == b"ispe")?.1;
                (&it.kind == b"hvc1").then(|| be(p, 4, 4).zip(be(p, 8, 4)).map(|(w, h)| w * h)).flatten()
            };
            primary = thmb
                .iter()
                .filter(|(_, to)| to.contains(&primary))
                .filter_map(|(from, _)| Some((size(*from)?, *from)))
                .max()?
                .1;
        }
        let prim = item(primary)?;
        let prop = |it: &Item<'a>, k: &[u8; 4]| it.props.iter().find(|(pk, _)| *pk == k).map(|(_, b)| *b);
        let ispe = |it: &Item<'a>| -> Option<(u32, u32)> {
            let p = prop(it, b"ispe")?;
            let (w, h) = (be(p, 4, 4)? as u32, be(p, 8, 4)? as u32);
            ((1..=MAX_SIDE).contains(&w) && (1..=MAX_SIDE).contains(&h)).then_some((w, h))
        };
        let picture = |id: u32| -> Option<Picture> {
            let it = item(id)?;
            if &it.kind != b"hvc1" || prop(it, b"hvcC").is_none() {
                return None;
            }
            let (width, height) = ispe(it)?;
            Some(Picture { id, width, height })
        };
        let (width, height) = ispe(prim)?;
        let layout = match &prim.kind {
            b"hvc1" => Layout::Single(picture(primary)?),
            b"grid" => {
                let desc = read_item(data, idat, prim)?;
                let mut r = Rd { b: &desc, i: 0 };
                r.u8()?;
                let wide = r.u8()? & 1 == 1;
                let rows = r.u8()? as u32 + 1;
                let cols = r.u8()? as u32 + 1;
                let ids = &dimg.iter().find(|(f, _)| *f == primary)?.1;
                if rows * cols > MAX_TILES || ids.len() != (rows * cols) as usize {
                    return None;
                }
                let (out_w, out_h) = if wide { (r.u32()?, r.u32()?) } else { (r.u16()? as u32, r.u16()? as u32) };
                let tiles = ids.iter().map(|&id| picture(id)).collect::<Option<Vec<_>>>()?;
                let (tw, th) = (tiles[0].width, tiles[0].height);
                if tiles.iter().any(|t| (t.width, t.height) != (tw, th))
                    || tw * cols < out_w
                    || th * rows < out_h
                    || (out_w, out_h) != (width, height)
                {
                    return None;
                }
                Layout::Grid { rows, cols, tiles }
            }
            _ => return None,
        };
        let first = match &layout {
            Layout::Single(p) => p.id,
            Layout::Grid { tiles, .. } => tiles[0].id,
        };
        let first = item(first)?;
        let hvcc = prop(first, b"hvcC")?;
        if hvcc.len() < 23 {
            return None;
        }
        let chroma_format = hvcc[16] & 3;
        let bit_depth = (hvcc[17] & 7) + 8;
        let color = [prim, first]
            .iter()
            .find_map(|it| {
                it.props.iter().find_map(|(k, b)| {
                    (*k == b"colr" && b.get(..4) == Some(b"nclx")).then(|| {
                        let m = be(b, 8, 2).unwrap_or(6) as u16;
                        let full = b.get(10).is_some_and(|f| f & 0x80 != 0);
                        ColorMatrix::from_nclx(m, full)
                    })
                })
            })
            .unwrap_or_default();
        let orientation = orientation(prim.props.iter().filter_map(|(k, b)| match *k {
            b"irot" => Some(Transform::Rotate(b.first()? & 3)),
            b"imir" => Some(Transform::Mirror(b.first()? & 1)),
            _ => None,
        }));
        Some(Heif { data, width, height, layout, orientation, color, bit_depth, chroma_format, hvcc, items, idat })
    }

    /// Size as shown (after rotation).
    pub fn size(&self) -> Size {
        self.orientation.displayed(Size { width: self.width as i32, height: self.height as i32 })
    }

    /// The pictures to decode, in order.
    pub fn pictures(&self) -> &[Picture] {
        match &self.layout {
            Layout::Single(p) => std::slice::from_ref(p),
            Layout::Grid { tiles, .. } => tiles,
        }
    }

    /// Columns of pictures (1 unless a grid).
    pub fn columns(&self) -> u32 {
        match &self.layout {
            Layout::Single(_) => 1,
            Layout::Grid { cols, .. } => *cols,
        }
    }

    /// A picture's bitstream as Annex-B (start codes): the parameter sets from `hvcC`, then the
    /// picture's NAL units. `None` if its bytes are missing.
    pub fn annex_b(&self, picture: &Picture) -> Option<Vec<u8>> {
        let it = self.items.iter().find(|i| i.id == picture.id)?;
        let hvcc = it.props.iter().find(|(k, _)| *k == b"hvcC").map(|(_, b)| *b).unwrap_or(self.hvcc);
        let mut out = Vec::new();
        let mut r = Rd { b: hvcc, i: 21 };
        let nal_len = (r.u8()? & 3) as usize + 1;
        for _ in 0..r.u8()? {
            r.u8()?;
            for _ in 0..r.u16()? {
                let n = r.u16()? as usize;
                out.extend_from_slice(&[0, 0, 0, 1]);
                out.extend_from_slice(r.bytes(n)?);
            }
        }
        let body = read_item(self.data, self.idat, it)?;
        let mut r = Rd { b: &body, i: 0 };
        while r.i < body.len() {
            let n = r.n(nal_len)? as usize;
            out.extend_from_slice(&[0, 0, 0, 1]);
            out.extend_from_slice(r.bytes(n)?);
        }
        Some(out)
    }

    /// The primary image, shrunk to fit `max` and turned upright. `decoder` must take pictures
    /// of `pictures()[0]`'s size. A grid's tiles wholly outside the image are not decoded, and
    /// each output row is converted as soon as the tiles covering it are in, so only those
    /// rows are held.
    pub fn decode(&self, max: Size, decoder: &mut impl PictureDecoder) -> Result<Bitmap, String> {
        let target = self.orientation.displayed(fit_within(self.size(), max));
        let mut shrink =
            Shrink::new((self.width, self.height), (target.width as u32, target.height as u32), self.bit_depth, self.color);
        let pictures = self.pictures();
        let cols = self.columns() as usize;
        let single = pictures.len() == 1;
        let wanted: Vec<usize> = (0..pictures.len())
            .filter(|&i| {
                let p = &pictures[i];
                (i % cols) * (p.width as usize) < self.width as usize && (i / cols) * (p.height as usize) < self.height as usize
            })
            .collect();
        let streams = wanted.iter().map(|&i| self.annex_b(&pictures[i]));
        let mut place = |n: usize, planes: Planes| {
            let Some(&i) = wanted.get(n) else { return };
            let pic = &pictures[i];
            let (x0, y0) = ((i % cols) * pic.width as usize, (i / cols) * pic.height as usize);
            let planes = Planes { width: pic.width as usize, height: (pic.height as usize).min(planes.height), ..planes };
            if single {
                for y in (0..planes.height).step_by(STRIP) {
                    shrink.add(0, y, &planes.rows(y, STRIP));
                    shrink.done_above(y + STRIP);
                }
            } else {
                shrink.add(x0, y0, &planes);
                // The last tile of a row of tiles: the rows it covers are complete.
                if i % cols == cols - 1 || n + 1 == wanted.len() || wanted[n + 1] / cols != i / cols {
                    shrink.done_above(y0 + pic.height as usize);
                }
            }
        };
        let decoded = decoder.decode_all(streams, &mut place)?;
        if decoded != wanted.len() {
            return Err(format!("The HEVC decoder gave {decoded} of {} pictures", wanted.len()));
        }
        let flat = shrink.finish();
        Ok(if self.orientation == Orientation::UPRIGHT { flat } else { self.orientation.apply(&flat) })
    }
}

/// The most item extents read from a file's `iloc` box.
const MAX_EXTENTS: usize = 100_000;

/// An item's bytes, from the file or the `idat` box.
fn read_item(data: &[u8], idat: Option<&[u8]>, it: &Item) -> Option<Vec<u8>> {
    let src = match it.construction {
        0 => data,
        1 => idat?,
        _ => return None,
    };
    let mut out = Vec::new();
    for &(off, len) in &it.extents {
        let off = usize::try_from(off).ok()?;
        let end = if len == 0 { src.len() } else { off.checked_add(usize::try_from(len).ok()?)? };
        out.extend_from_slice(src.get(off..end)?);
        // An item can't be bigger than the data it is cut from; repeated extents are a trick.
        if out.len() > src.len() {
            return None;
        }
    }
    Some(out)
}

#[derive(Clone, Copy, Debug)]
enum Transform {
    /// `irot`: quarter turns anticlockwise.
    Rotate(u8),
    /// `imir`: 0 = about the vertical axis (left and right swap), 1 = about the horizontal axis.
    Mirror(u8),
}

/// The EXIF orientation that does what `irot`/`imir` do, applied in order. Found by applying
/// them to a small labelled image and matching the result.
fn orientation(ops: impl Iterator<Item = Transform>) -> Orientation {
    let (w, h) = (3i32, 2i32);
    let start = Bitmap { alpha: false, width: w, height: h, bgrx: (0..(w * h) as u8).flat_map(|i| [i, 0, 0, 0]).collect() };
    let mut img = Orientation::UPRIGHT.apply(&start);
    for op in ops {
        img = match op {
            // Anticlockwise quarter turn = EXIF 8 (display pixel comes from (w-1-dy, dx)).
            Transform::Rotate(n) => (0..n).fold(img, |i, _| Orientation::from_exif(8).apply(&i)),
            Transform::Mirror(0) => Orientation::from_exif(2).apply(&img),
            Transform::Mirror(_) => Orientation::from_exif(4).apply(&img),
        };
    }
    (1..=8).map(Orientation::from_exif).find(|o| o.apply(&start) == img).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_whole_file_extents_are_refused() {
        let data = vec![7u8; 1000];
        let item = Item { id: 1, kind: *b"hvc1", construction: 0, extents: vec![(0, 0); 65_535], props: vec![] };
        assert!(read_item(&data, None, &item).is_none());
        let ok = Item { id: 1, kind: *b"hvc1", construction: 0, extents: vec![(0, 10), (10, 0)], props: vec![] };
        assert_eq!(read_item(&data, None, &ok).map(|v| v.len()), Some(1000));
    }

    fn bx(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut v = ((body.len() + 8) as u32).to_be_bytes().to_vec();
        v.extend_from_slice(kind);
        v.extend_from_slice(body);
        v
    }

    fn full(kind: &[u8; 4], ver: u8, flags: u32, body: &[u8]) -> Vec<u8> {
        let mut b = vec![ver];
        b.extend_from_slice(&flags.to_be_bytes()[1..]);
        b.extend_from_slice(body);
        bx(kind, &b)
    }

    fn infe(id: u16, kind: &[u8; 4]) -> Vec<u8> {
        let mut b = id.to_be_bytes().to_vec();
        b.extend_from_slice(&[0, 0]);
        b.extend_from_slice(kind);
        b.push(0);
        full(b"infe", 2, 0, &b)
    }

    fn hvcc(bit_depth: u8) -> Vec<u8> {
        let mut b = vec![0u8; 23];
        b[16] = 0xFC | 1;
        b[17] = 0xF8 | (bit_depth - 8);
        b[21] = 3; // 4-byte NAL lengths
        b[22] = 1; // one array: a fake VPS
        b.extend_from_slice(&[0x20, 0, 1, 0, 2, 0x40, 0x01]);
        bx(b"hvcC", &b)
    }

    fn ispe(w: u32, h: u32) -> Vec<u8> {
        let mut b = w.to_be_bytes().to_vec();
        b.extend_from_slice(&h.to_be_bytes());
        full(b"ispe", 0, 0, &b)
    }

    /// A HEIF file with the given items (id, type), properties, associations and payloads (id,
    /// bytes stored in mdat; construction 1 = in idat).
    fn file(
        primary: u16,
        items: &[(u16, &[u8; 4])],
        props: &[Vec<u8>],
        assoc: &[(u16, &[u8])],
        iref: Option<(&[u8; 4], u16, &[u16])>,
        payloads: &[(u16, Vec<u8>, bool)],
    ) -> Vec<u8> {
        let ftyp = bx(b"ftyp", b"heic\0\0\0\0mif1heic");
        let pitm = full(b"pitm", 0, 0, &primary.to_be_bytes());
        let mut iinf = (items.len() as u16).to_be_bytes().to_vec();
        for (id, k) in items {
            iinf.extend(infe(*id, k));
        }
        let iinf = full(b"iinf", 0, 0, &iinf);
        let ipco = bx(b"ipco", &props.concat());
        let mut ipma = (assoc.len() as u32).to_be_bytes().to_vec();
        for (id, ps) in assoc {
            ipma.extend_from_slice(&id.to_be_bytes());
            ipma.push(ps.len() as u8);
            ipma.extend_from_slice(ps);
        }
        let iprp = bx(b"iprp", &[ipco, full(b"ipma", 0, 0, &ipma)].concat());
        let iref = iref.map(|(kind, from, to)| {
            let mut b = from.to_be_bytes().to_vec();
            b.extend_from_slice(&(to.len() as u16).to_be_bytes());
            for t in to {
                b.extend_from_slice(&t.to_be_bytes());
            }
            full(b"iref", 0, 0, &bx(kind, &b))
        });
        let idat_bytes: Vec<u8> = payloads.iter().filter(|p| p.2).flat_map(|p| p.1.clone()).collect();
        let idat = (!idat_bytes.is_empty()).then(|| bx(b"idat", &idat_bytes));
        // iloc v1, 4-byte offsets and lengths, no base offset; mdat offsets patched below.
        let iloc_len = 8 + 4 + payloads.len() * (2 + 2 + 2 + 2 + 8) + 4;
        let mut meta_body = vec![0u8; 4];
        for b in [&pitm, &iinf, &iprp] {
            meta_body.extend_from_slice(b);
        }
        if let Some(r) = &iref {
            meta_body.extend_from_slice(r);
        }
        if let Some(i) = &idat {
            meta_body.extend_from_slice(i);
        }
        let meta_len = 8 + meta_body.len() + iloc_len;
        let mut mdat_off = (ftyp.len() + meta_len + 8) as u32;
        let mut idat_off = 0u32;
        let mut iloc = vec![0x44, 0x00];
        iloc.extend_from_slice(&(payloads.len() as u16).to_be_bytes());
        for (id, bytes, in_idat) in payloads {
            iloc.extend_from_slice(&id.to_be_bytes());
            iloc.extend_from_slice(&(*in_idat as u16).to_be_bytes());
            iloc.extend_from_slice(&[0, 0, 0, 1]);
            let off = if *in_idat { idat_off } else { mdat_off };
            iloc.extend_from_slice(&off.to_be_bytes());
            iloc.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
            if *in_idat {
                idat_off += bytes.len() as u32;
            } else {
                mdat_off += bytes.len() as u32;
            }
        }
        meta_body.extend(full(b"iloc", 1, 0, &iloc));
        let meta = bx(b"meta", &meta_body);
        assert_eq!(meta.len(), meta_len);
        let mdat: Vec<u8> = payloads.iter().filter(|p| !p.2).flat_map(|p| p.1.clone()).collect();
        [ftyp, meta, bx(b"mdat", &mdat)].concat()
    }

    fn slice(tag: u8) -> Vec<u8> {
        vec![0, 0, 0, 3, 0x26, 0x01, tag]
    }

    #[test]
    fn single_picture_with_rotation_and_colour() {
        let nclx = bx(b"colr", &[b'n', b'c', b'l', b'x', 0, 1, 0, 1, 0, 1, 0x80]);
        let f = file(
            1,
            &[(1, b"hvc1")],
            &[hvcc(10), ispe(40, 30), nclx, bx(b"irot", &[3])],
            &[(1, &[1, 2, 3, 4])],
            None,
            &[(1, slice(7), false)],
        );
        let h = Heif::parse(&f).expect("parses");
        assert_eq!((h.width, h.height, h.bit_depth, h.chroma_format), (40, 30, 10, 1));
        assert_eq!(h.size(), Size { width: 30, height: 40 });
        assert_eq!(h.orientation, Orientation::from_exif(6), "270 anticlockwise = 90 clockwise");
        assert_eq!(h.color, ColorMatrix::from_nclx(1, true));
        assert_eq!(h.pictures().len(), 1);
        let ab = h.annex_b(&h.pictures()[0]).unwrap();
        assert_eq!(ab, [0, 0, 0, 1, 0x40, 0x01, 0, 0, 0, 1, 0x26, 0x01, 7]);
    }

    #[test]
    fn grid_of_tiles_from_idat_descriptor() {
        // 2 x 2 tiles of 16 x 8, image 30 x 12.
        let grid = vec![0, 0, 1, 1, 0, 30, 0, 12];
        let f = file(
            10,
            &[(10, b"grid"), (1, b"hvc1"), (2, b"hvc1"), (3, b"hvc1"), (4, b"hvc1")],
            &[hvcc(8), ispe(16, 8), ispe(30, 12)],
            &[(10, &[3]), (1, &[1, 2]), (2, &[1, 2]), (3, &[1, 2]), (4, &[1, 2])],
            Some((b"dimg", 10, &[1, 2, 3, 4])),
            &[(10, grid, true), (1, slice(1), false), (2, slice(2), false), (3, slice(3), false), (4, slice(4), false)],
        );
        let h = Heif::parse(&f).expect("parses");
        assert_eq!((h.width, h.height, h.columns()), (30, 12, 2));
        assert_eq!(h.color, ColorMatrix::default());
        assert_eq!(h.pictures().iter().map(|p| p.id).collect::<Vec<_>>(), [1, 2, 3, 4]);
        assert!(h.annex_b(&h.pictures()[3]).unwrap().ends_with(&[0x26, 0x01, 4]));
    }

    #[test]
    fn mirror_then_rotate() {
        let o = orientation([Transform::Mirror(0)].into_iter());
        assert_eq!(o, Orientation::from_exif(2));
        let o = orientation([Transform::Rotate(1)].into_iter());
        assert_eq!(o, Orientation::from_exif(8));
        let o = orientation([Transform::Rotate(2), Transform::Mirror(1)].into_iter());
        assert_eq!(o, Orientation::from_exif(2));
    }

    #[test]
    fn thumbnail_is_its_own_single_picture() {
        // A 40 x 30 primary with an 8 x 6 thumbnail (item 2) that has its own hvcC.
        let f = file(
            1,
            &[(1, b"hvc1"), (2, b"hvc1")],
            &[hvcc(10), ispe(40, 30), hvcc(8), ispe(8, 6), bx(b"irot", &[1])],
            &[(1, &[1, 2, 5]), (2, &[3, 4, 5])],
            Some((b"thmb", 2, &[1])),
            &[(1, slice(1), false), (2, slice(2), false)],
        );
        let full = Heif::parse(&f).expect("primary parses");
        assert_eq!((full.width, full.bit_depth), (40, 10));
        let t = Heif::parse_thumbnail(&f).expect("thumbnail parses");
        assert_eq!((t.width, t.height, t.bit_depth), (8, 6, 8));
        assert_eq!(t.orientation, full.orientation);
        assert_eq!(t.pictures()[0].id, 2);
        assert!(t.annex_b(&t.pictures()[0]).unwrap().ends_with(&[0x26, 0x01, 2]));
        // No thumbnail.
        let f = file(1, &[(1, b"hvc1")], &[hvcc(8), ispe(8, 8)], &[(1, &[1, 2])], None, &[(1, slice(5), false)]);
        assert!(Heif::parse_thumbnail(&f).is_none());
    }

    /// Hands back each picture as a flat grey tile whose luma is 40 x the tag at the end of its
    /// bitstream (see `slice`), as NV12 or P010, and records the tags it was given.
    struct FakeDecoder {
        width: usize,
        height: usize,
        p010: bool,
        /// Stop after this many pictures (a decoder that drops some).
        give: usize,
        fed: Vec<u8>,
    }

    impl FakeDecoder {
        fn new(width: usize, height: usize) -> Self {
            FakeDecoder { width, height, p010: false, give: usize::MAX, fed: vec![] }
        }
    }

    impl PictureDecoder for FakeDecoder {
        fn decode_all(
            &mut self,
            streams: impl Iterator<Item = Option<Vec<u8>>>,
            use_planes: &mut impl FnMut(usize, Planes),
        ) -> Result<usize, String> {
            let (w, h) = (self.width, self.height);
            let mut out = 0;
            for stream in streams {
                let tag = *stream.ok_or("missing bytes")?.last().unwrap();
                self.fed.push(tag);
                if out == self.give {
                    continue;
                }
                let luma = 40 * tag as u16;
                let (y, uv): (Vec<u8>, Vec<u8>) = if self.p010 {
                    let px = |v: u16| ((v << 2) << 6).to_le_bytes();
                    (px(luma).repeat(w * h), px(128).repeat(w * h / 2))
                } else {
                    (vec![luma as u8; w * h], vec![128; w * h / 2])
                };
                let k = if self.p010 { 2 } else { 1 };
                use_planes(
                    out,
                    Planes { y: &y, y_stride: w * k, uv: &uv, uv_stride: w * k, width: w, height: h, wide: self.p010 },
                );
                out += 1;
            }
            Ok(out)
        }
    }

    const BIG: Size = Size { width: 1000, height: 1000 };

    /// A 2 x 2 grid of 16 x 8 tiles (tags 1-4), shown at `w` x `h`, with `extra` grid properties.
    fn grid_file(w: u16, h: u16, extra: Option<Vec<u8>>) -> Vec<u8> {
        let mut grid = vec![0, 0, 1, 1];
        grid.extend_from_slice(&w.to_be_bytes());
        grid.extend_from_slice(&h.to_be_bytes());
        let grid_props: &[u8] = if extra.is_some() { &[3, 4] } else { &[3] };
        let mut props = vec![hvcc(8), ispe(16, 8), ispe(w as u32, h as u32)];
        props.extend(extra);
        file(
            10,
            &[(10, b"grid"), (1, b"hvc1"), (2, b"hvc1"), (3, b"hvc1"), (4, b"hvc1")],
            &props,
            &[(10, grid_props), (1, &[1, 2]), (2, &[1, 2]), (3, &[1, 2]), (4, &[1, 2])],
            Some((b"dimg", 10, &[1, 2, 3, 4])),
            &[(10, grid, true), (1, slice(1), false), (2, slice(2), false), (3, slice(3), false), (4, slice(4), false)],
        )
    }

    /// The grey level of pixel (x, y).
    fn grey(b: &Bitmap, x: i32, y: i32) -> u8 {
        let i = ((y * b.width + x) * 4) as usize;
        assert_eq!(b.bgrx[i], b.bgrx[i + 2], "grey");
        b.bgrx[i]
    }

    #[test]
    fn grid_tiles_land_in_place_and_padding_is_cropped() {
        let f = grid_file(30, 12, None);
        let h = Heif::parse(&f).unwrap();
        let mut d = FakeDecoder::new(16, 8);
        let b = h.decode(BIG, &mut d).unwrap();
        assert_eq!(d.fed, [1, 2, 3, 4]);
        assert_eq!((b.width, b.height), (30, 12));
        assert_eq!([grey(&b, 0, 0), grey(&b, 15, 7)], [40, 40]);
        assert_eq!([grey(&b, 16, 0), grey(&b, 29, 7)], [80, 80]);
        assert_eq!([grey(&b, 0, 8), grey(&b, 15, 11)], [120, 120]);
        assert_eq!([grey(&b, 16, 8), grey(&b, 29, 11)], [160, 160]);
    }

    #[test]
    fn tiles_wholly_outside_the_image_are_not_decoded() {
        // 14 wide: the second column of tiles starts at x = 16, past the image.
        let f = grid_file(14, 12, None);
        let h = Heif::parse(&f).unwrap();
        let mut d = FakeDecoder::new(16, 8);
        let b = h.decode(BIG, &mut d).unwrap();
        assert_eq!(d.fed, [1, 3]);
        assert_eq!((b.width, b.height), (14, 12));
        assert_eq!([grey(&b, 13, 7), grey(&b, 13, 8)], [40, 120]);
    }

    #[test]
    fn rotated_grid_is_turned_after_shrinking() {
        // irot 3 = 90 degrees clockwise: the stored top-left lands top-right.
        let f = grid_file(30, 12, Some(bx(b"irot", &[3])));
        let h = Heif::parse(&f).unwrap();
        let b = h.decode(Size { width: 6, height: 15 }, &mut FakeDecoder::new(16, 8)).unwrap();
        assert_eq!((b.width, b.height), (6, 15));
        assert_eq!(grey(&b, 5, 0), 40, "stored top-left");
        assert_eq!(grey(&b, 0, 0), 120, "stored bottom-left");
        assert_eq!(grey(&b, 5, 14), 80, "stored top-right");
        assert_eq!(grey(&b, 0, 14), 160, "stored bottom-right");
    }

    #[test]
    fn single_picture_is_shrunk_in_strips() {
        // Taller than one strip, so it goes in pieces.
        let f = file(1, &[(1, b"hvc1")], &[hvcc(8), ispe(20, 150)], &[(1, &[1, 2])], None, &[(1, slice(5), false)]);
        let h = Heif::parse(&f).unwrap();
        let b = h.decode(Size { width: 10, height: 75 }, &mut FakeDecoder::new(20, 150)).unwrap();
        assert_eq!((b.width, b.height), (10, 75));
        assert!(b.bgrx.chunks(4).all(|p| p == [200, 200, 200, 255]));
    }

    #[test]
    fn a_short_decode_is_an_error() {
        let f = grid_file(30, 12, None);
        let h = Heif::parse(&f).unwrap();
        let mut d = FakeDecoder { give: 3, ..FakeDecoder::new(16, 8) };
        assert_eq!(h.decode(BIG, &mut d).unwrap_err(), "The HEVC decoder gave 3 of 4 pictures");
    }

    #[test]
    fn ten_bit_photo_is_right_as_nv12_or_p010() {
        // A decoder may hand back NV12 (8-bit) for a 10-bit picture; it must not come out dark.
        let f = file(1, &[(1, b"hvc1")], &[hvcc(10), ispe(8, 8)], &[(1, &[1, 2])], None, &[(1, slice(5), false)]);
        let h = Heif::parse(&f).unwrap();
        for p010 in [false, true] {
            let b = h.decode(BIG, &mut FakeDecoder { p010, ..FakeDecoder::new(8, 8) }).unwrap();
            // 200 of 255 is 800 of 1023, 199.4 after rounding back.
            assert!(b.bgrx.chunks(4).all(|p| p == [199, 199, 199, 255]), "p010 {p010}: {:?}", &b.bgrx[..4]);
        }
    }

    #[test]
    fn other_codecs_and_garbage_are_refused() {
        let f = file(1, &[(1, b"av01")], &[ispe(4, 4)], &[(1, &[1])], None, &[(1, vec![1, 2], false)]);
        assert!(Heif::parse(&f).is_none());
        for n in 0..f.len() {
            let _ = Heif::parse(&f[..n]);
        }
        assert!(Heif::parse(b"not a heif at all").is_none());
    }
}
