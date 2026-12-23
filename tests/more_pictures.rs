//! Icons, metafiles, camera RAW, Photoshop and SVG: which format each file goes to, and the
//! parts read in plain Rust (the picture chosen from an icon, the JPEG found inside a RAW
//! file, a PSD's flattened picture, an SVG drawn). Decoding JPEG, PNG and drawing WMF/EMF is
//! Windows' job and isn't run here.

use std::{io::Cursor, path::Path};

use qlite::documents::{self, icon, image, picture_decoding, psd, raw, svg::Svg, Color, Rect, Size};

fn sz(width: i32, height: i32) -> Size {
    Size { width, height }
}

#[test]
fn each_new_kind_of_picture_has_its_format() {
    for (name, format) in [
        ("a.ico", "image"),
        ("a.cur", "image"),
        ("a.emf", "image"),
        ("a.wmf", "image"),
        ("a.jxr", "image"),
        ("a.wdp", "image"),
        ("a.avif", "image"),
        ("a.CR2", "raw"),
        ("a.cr3", "raw"),
        ("a.nef", "raw"),
        ("a.arw", "raw"),
        ("a.dng", "raw"),
        ("a.raf", "raw"),
        ("a.psd", "psd"),
        ("a.psb", "psd"),
        ("a.svg", "svg"),
    ] {
        assert_eq!(documents::type_of(Path::new(name)), format, "{name}");
    }
}

// --- Icons -----------------------------------------------------------------------------------

/// An icon file of `entries` (width, height, bits, data), data placed after the directory.
fn ico(kind: u8, entries: &[(u8, u8, u16, Vec<u8>)]) -> Vec<u8> {
    let mut b = vec![0, 0, kind, 0, entries.len() as u8, 0];
    let mut at = 6 + entries.len() * 16;
    for (w, h, bits, data) in entries {
        b.extend([*w, *h, 0, 0, 1, 0]);
        b.extend(bits.to_le_bytes());
        b.extend((data.len() as u32).to_le_bytes());
        b.extend((at as u32).to_le_bytes());
        at += data.len();
    }
    for (_, _, _, data) in entries {
        b.extend(data);
    }
    b
}

fn dib(w: i32, h: i32, bits: u16) -> Vec<u8> {
    let mut d = vec![0u8; 40];
    d[0] = 40;
    d[4..8].copy_from_slice(&w.to_le_bytes());
    d[8..12].copy_from_slice(&(h * 2).to_le_bytes());
    d[12] = 1;
    d[14..16].copy_from_slice(&bits.to_le_bytes());
    d.extend(vec![0x55; (w * h) as usize * bits as usize / 8]);
    d
}

fn png_header(w: u32, h: u32) -> Vec<u8> {
    let mut p = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    p.extend(w.to_be_bytes());
    p.extend(h.to_be_bytes());
    p.extend([8, 6, 0, 0, 0]);
    p
}

#[test]
fn an_icon_shows_its_biggest_richest_picture() {
    let file = ico(1, &[(16, 16, 32, dib(16, 16, 32)), (0, 0, 32, png_header(256, 256)), (48, 48, 8, dib(48, 48, 8)), (48, 48, 32, dib(48, 48, 32))]);
    assert!(icon::is_icon(&file));
    let best = icon::best(&file).unwrap();
    assert_eq!((best.width, best.height), (256, 256), "the PNG entry is the biggest");
    let (bytes, size) = icon::best_picture(&file).unwrap();
    assert!(bytes.starts_with(b"\x89PNG"), "a PNG entry is handed over as it is");
    assert_eq!(size, sz(256, 256));

    // Without the PNG: 48 x 48 in 32 bits beats 48 x 48 in 8 bits and 16 x 16.
    let file = ico(1, &[(16, 16, 32, dib(16, 16, 32)), (48, 48, 8, dib(48, 48, 8)), (48, 48, 32, dib(48, 48, 32))]);
    let best = icon::best(&file).unwrap();
    assert_eq!((best.width, best.height, best.bits), (48, 48, 32));
}

#[test]
fn a_cursor_or_bitmap_entry_is_handed_over_as_a_one_picture_icon() {
    let data = dib(32, 32, 32);
    let file = ico(2, &[(32, 32, 0, data.clone())]);
    let (bytes, size) = icon::best_picture(&file).unwrap();
    assert_eq!(size, sz(32, 32));
    assert_eq!(&bytes[..6], &[0, 0, 1, 0, 1, 0], "an icon (type 1) with one picture");
    assert_eq!(&bytes[6..8], &[32, 32]);
    assert_eq!(u16::from_le_bytes([bytes[12], bytes[13]]), 32, "bits from the bitmap's header");
    assert_eq!(u32::from_le_bytes(bytes[18..22].try_into().unwrap()), 22, "data right after the directory");
    assert_eq!(&bytes[22..], &data[..]);
}

#[test]
fn icon_entries_pointing_past_the_end_are_ignored() {
    let mut file = ico(1, &[(16, 16, 32, dib(16, 16, 32))]);
    file.truncate(file.len() - 10);
    assert!(icon::best(&file).is_none());
    assert!(!icon::is_icon(b"\0\0\x03\0\x01\0"));
}

// --- Metafiles and drawings ----------------------------------------------------------------

#[test]
fn metafile_sizes_come_from_their_headers() {
    // EMF: rclFrame 0,0 to 5080 x 2540 hundredths of a mm = 2 x 1 inches.
    let mut emf = vec![0u8; 88];
    emf[0] = 1;
    emf[32..36].copy_from_slice(&5080i32.to_le_bytes());
    emf[36..40].copy_from_slice(&2540i32.to_le_bytes());
    emf[40..44].copy_from_slice(b" EMF");
    assert_eq!(image::metafile_size(&emf), Some(sz(192, 96)));
    // Placeable WMF: a 1440 x 720 box at 1440 units an inch = 1 x 0.5 inches.
    let mut wmf = vec![0xD7, 0xCD, 0xC6, 0x9A, 0, 0, 0, 0, 0, 0];
    wmf.extend(1440i16.to_le_bytes());
    wmf.extend(720i16.to_le_bytes());
    wmf.extend(1440u16.to_le_bytes());
    wmf.extend([0; 6]);
    assert_eq!(image::metafile_size(&wmf), Some(sz(96, 48)));
    assert_eq!(image::metafile_size(b"not a metafile at all, not at all, no....."), None);
}

#[test]
fn drawings_are_offered_big_enough_to_fill_a_window() {
    assert_eq!(image::vector_size(sz(24, 12)), sz(image::VECTOR_SIDE, image::VECTOR_SIDE / 2));
    assert_eq!(image::vector_size(sz(5000, 100)), sz(5000, 100), "never made smaller");
}

#[test]
fn an_svg_is_drawn_at_the_size_shown_and_in_tiles() {
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10">
        <rect width="10" height="10" fill="#ff0000"/><rect x="10" width="10" height="10" fill="#0000ff"/></svg>"##;
    let mut s = Svg::from_bytes(svg, None).unwrap();
    use qlite::documents::image::Source;
    assert_eq!(s.size(), sz(image::VECTOR_SIDE, image::VECTOR_SIDE / 2));
    let b = s.decode(sz(40, 40), Color::WHITE).unwrap();
    assert_eq!((b.width, b.height), (40, 20));
    let px = |b: &qlite::documents::Bitmap, x: i32, y: i32| b.bgrx[((y * b.width + x) * 4) as usize..][..3].to_vec();
    assert_eq!(px(&b, 5, 10), vec![0, 0, 255], "red on the left (BGR)");
    assert_eq!(px(&b, 35, 10), vec![255, 0, 0], "blue on the right");
    // The right half's tile of the drawing at 400 x 200.
    let tile = s.render_page(0, sz(400, 200), Rect::new(300, 50, 20, 20), Color::WHITE).unwrap();
    assert_eq!((tile.width, tile.height), (20, 20));
    assert!(tile.bgrx.chunks_exact(4).all(|p| p[..3] == [255, 0, 0]));
}

#[test]
fn pictures_embedded_in_an_svg_are_drawn() {
    // A 2 x 2 red PNG, embedded the way Canva and Figma export pictures.
    let mut pixmap = resvg::tiny_skia::Pixmap::new(2, 2).unwrap();
    pixmap.fill(resvg::tiny_skia::Color::from_rgba8(255, 0, 0, 255));
    let png = pixmap.encode_png().unwrap();
    let b64 = base64_encode(&png);
    for attr in ["href", "xlink:href"] {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="10" height="10"><image {attr}="data:image/png;base64,{b64}" width="10" height="10"/></svg>"#
        );
        let mut s = Svg::from_bytes(svg.as_bytes(), None).unwrap();
        use qlite::documents::image::Source;
        let b = s.decode(sz(20, 20), Color::WHITE).unwrap();
        let i = ((10 * b.width + 10) * 4) as usize;
        assert_eq!(&b.bgrx[i..i + 3], &[0, 0, 255], "{attr}: the picture is drawn, red");
    }
}

fn base64_encode(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for k in 0..4 {
            out.push(if k <= c.len() { A[(n >> (18 - 6 * k) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

#[test]
fn a_broken_svg_says_so() {
    assert!(Svg::from_bytes(b"<svg", None).is_err());
}

// --- Camera RAW --------------------------------------------------------------------------------

/// A JPEG of `w` x `h` with frame marker `sof` (0xC0 baseline, 0xC3 lossless).
fn jpeg(sof: u8, w: u16, h: u16, body: usize) -> Vec<u8> {
    let mut j = vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 4, 0, 0, 0xFF, sof, 0, 11, 8];
    j.extend(h.to_be_bytes());
    j.extend(w.to_be_bytes());
    j.extend([1, 1, 0x11, 0]);
    j.extend([0xFF, 0xDA, 0, 8, 1, 1, 0, 0, 0x3F, 0]);
    // Coded data with a stuffed 0xFF and a restart marker, as real data has.
    for i in 0..body {
        j.push((i % 200) as u8);
        if i % 50 == 0 {
            j.extend([0xFF, 0x00]);
        }
    }
    j.extend([0xFF, 0xD0, 1, 2, 0xFF, 0xD9]);
    j
}

/// A little-endian TIFF whose IFD0 has `tags` (tag, type, count, value), followed by `blobs`.
fn tiff(tags: &[(u16, u16, u32, u32)], next: u32) -> Vec<u8> {
    let mut b = b"II*\0\x08\0\0\0".to_vec();
    b.extend((tags.len() as u16).to_le_bytes());
    for &(tag, kind, count, value) in tags {
        b.extend(tag.to_le_bytes());
        b.extend(kind.to_le_bytes());
        b.extend(count.to_le_bytes());
        b.extend(value.to_le_bytes());
    }
    b.extend(next.to_le_bytes());
    b
}

#[test]
fn a_raw_file_shows_its_biggest_ordinary_jpeg_turned_as_the_camera_says() {
    // Like a cr2: IFD0 a full-size JPEG strip; IFD1 a small thumbnail by offset; the sensor
    // data a bigger lossless JPEG strip, which Windows can't decode and must be passed over.
    let thumb = jpeg(0xC0, 160, 120, 100);
    let full = jpeg(0xC0, 6000, 4000, 3000);
    let sensor = jpeg(0xC3, 6100, 4100, 8000);
    let ifd0_len = 8 + 2 + 4 * 12 + 4;
    let ifd1_at = ifd0_len as u32;
    let ifd1_len = 2 + 2 * 12 + 4;
    let ifd2_at = ifd1_at + ifd1_len;
    let ifd2_len = 2 + 3 * 12 + 4;
    let data_at = ifd2_at + ifd2_len;
    let (thumb_at, full_at) = (data_at, data_at + thumb.len() as u32);
    let sensor_at = full_at + full.len() as u32;
    let mut file = tiff(&[(259, 3, 1, 6), (273, 4, 1, full_at), (274, 3, 1, 6), (279, 4, 1, full.len() as u32)], ifd1_at);
    let entry = |tag: u16, kind: u16, value: u32| {
        let mut e = tag.to_le_bytes().to_vec();
        e.extend(kind.to_le_bytes());
        e.extend(1u32.to_le_bytes());
        e.extend(value.to_le_bytes());
        e
    };
    file.extend(2u16.to_le_bytes());
    file.extend(entry(513, 4, thumb_at));
    file.extend(entry(514, 4, thumb.len() as u32));
    file.extend(ifd2_at.to_le_bytes());
    file.extend(3u16.to_le_bytes());
    file.extend(entry(259, 3, 6));
    file.extend(entry(273, 4, sensor_at));
    file.extend(entry(279, 4, sensor.len() as u32));
    file.extend(0u32.to_le_bytes());
    assert_eq!(file.len() as u32, data_at);
    file.extend(&thumb);
    file.extend(&full);
    file.extend(&sensor);

    let p = raw::find_preview(&mut Cursor::new(&file)).unwrap();
    assert_eq!((p.offset, p.len), (full_at as u64, full.len() as u64));
    assert_eq!((p.width, p.height), (6000, 4000));
    assert_eq!(p.orientation, Some(6), "portrait shot: IFD0's orientation");
}

#[test]
fn a_fujifilm_raf_gives_its_jpeg_in_its_header() {
    let j = jpeg(0xC0, 4000, 3000, 500);
    let mut file = b"FUJIFILMCCD-RAW 0201FF383501".to_vec();
    file.resize(100, 0);
    file[84..88].copy_from_slice(&100u32.to_be_bytes());
    file[88..92].copy_from_slice(&(j.len() as u32).to_be_bytes());
    file.extend(&j);
    let p = raw::find_preview(&mut Cursor::new(&file)).unwrap();
    assert_eq!((p.offset, p.len, p.width, p.height), (100, j.len() as u64, 4000, 3000));
    assert_eq!(p.orientation, None, "the JPEG's own EXIF says");
}

#[test]
fn a_jpeg_no_directory_names_is_found_by_its_markers() {
    // Like a Pentax or Olympus file: the preview is only named inside the maker notes.
    let small = jpeg(0xC0, 640, 480, 200);
    let big = jpeg(0xC2, 3000, 2000, 2000);
    let mut file = tiff(&[(256, 3, 1, 10)], 0);
    file.extend([0xFF, 0xD8, 0xFF, 0x00, 7, 7]); // a false start
    let small_at = file.len() as u64;
    file.extend(&small);
    file.extend([0u8; 33]);
    let big_at = file.len() as u64;
    file.extend(&big);
    file.extend([9u8; 100]);
    let p = raw::find_preview(&mut Cursor::new(&file)).unwrap();
    assert_eq!((p.offset, p.len), (big_at, big.len() as u64), "the biggest, its exact length");
    assert!(small_at < big_at);
}

#[test]
fn a_canon_cr3_offers_its_first_track_and_its_prvw_box() {
    fn boxed(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut b = ((8 + body.len()) as u32).to_be_bytes().to_vec();
        b.extend(kind);
        b.extend(body);
        b
    }
    let full = jpeg(0xC0, 6000, 4000, 1000);
    let prvw = jpeg(0xC0, 1620, 1080, 300);
    let ftyp = boxed(b"ftyp", b"crx \0\0\0\x01crx isom");
    // PRVW holder: uuid, 8 bytes, then the PRVW box.
    let mut holder = vec![0xea, 0xf4, 0x2b, 0x5e, 0x1c, 0x98, 0x4b, 0x88, 0xb9, 0xfb, 0xb7, 0xdc, 0x40, 0x6e, 0x4d, 0x16];
    holder.extend([0u8; 8]);
    let mut p = vec![0, 0, 0, 0, 0, 1];
    p.extend(1620u16.to_be_bytes());
    p.extend(1080u16.to_be_bytes());
    p.extend([0, 1]);
    p.extend((prvw.len() as u32).to_be_bytes());
    p.extend(&prvw);
    holder.extend(boxed(b"PRVW", &p));
    let uuid = boxed(b"uuid", &holder);
    // moov > trak > mdia > minf > stbl > co64 + stsz, pointing at the mdat's first bytes.
    let stbl_for = |offset: u64| {
        let mut co64 = vec![0, 0, 0, 0, 0, 0, 0, 1];
        co64.extend(offset.to_be_bytes());
        let mut stsz = vec![0; 4];
        stsz.extend((full.len() as u32).to_be_bytes());
        stsz.extend(1u32.to_be_bytes());
        let mut body = boxed(b"stsz", &stsz);
        body.extend(boxed(b"co64", &co64));
        boxed(b"moov", &boxed(b"trak", &boxed(b"mdia", &boxed(b"minf", &boxed(b"stbl", &body)))))
    };
    let moov_len = stbl_for(0).len();
    let mdat_at = (ftyp.len() + moov_len + uuid.len() + 8) as u64;
    let mut file = ftyp;
    file.extend(stbl_for(mdat_at));
    file.extend(&uuid);
    file.extend(boxed(b"mdat", &full));
    let p = raw::find_preview(&mut Cursor::new(&file)).unwrap();
    assert_eq!((p.offset, p.len, p.width), (mdat_at, full.len() as u64, 6000), "the full-size one");
}

#[test]
fn no_jpeg_inside_means_no_preview() {
    let file = tiff(&[(259, 3, 1, 1)], 0);
    assert!(raw::find_preview(&mut Cursor::new(&file)).is_none());
    assert!(raw::jpeg_frame(&mut Cursor::new(jpeg(0xC3, 10, 10, 10)), 0, 100).is_none(), "lossless");
}

// --- Photoshop -------------------------------------------------------------------------------

/// A PSD: header, empty sections, then the picture with `compression` and `data`.
fn psd_file(channels: u16, w: u32, h: u32, depth: u16, mode: u16, colour: &[u8], compression: u16, data: &[u8]) -> Vec<u8> {
    let mut b = b"8BPS\0\x01\0\0\0\0\0\0".to_vec();
    b.extend(channels.to_be_bytes());
    b.extend(h.to_be_bytes());
    b.extend(w.to_be_bytes());
    b.extend(depth.to_be_bytes());
    b.extend(mode.to_be_bytes());
    b.extend((colour.len() as u32).to_be_bytes());
    b.extend(colour);
    b.extend([0, 0, 0, 0]); // image resources
    b.extend([0, 0, 0, 0]); // layers
    b.extend(compression.to_be_bytes());
    b.extend(data);
    b
}

fn rgb_at(b: &qlite::documents::Bitmap, x: i32, y: i32) -> [u8; 3] {
    let i = ((y * b.width + x) * 4) as usize;
    [b.bgrx[i + 2], b.bgrx[i + 1], b.bgrx[i]]
}

#[test]
fn a_psd_shows_its_flattened_picture_from_packbits_rows() {
    // 4 x 2 RGB: left half red, right half blue; each row packed as one run of 2 + one of 2.
    let run = |a: u8, b: u8| vec![0xFF, a, 0xFF, b]; // -1: repeat twice
    let rows = [run(255, 0), run(255, 0), run(0, 0), run(0, 0), run(0, 255), run(0, 255)];
    let mut data = Vec::new();
    for r in &rows {
        data.extend((r.len() as u16).to_be_bytes());
    }
    for r in &rows {
        data.extend(r);
    }
    let file = psd_file(3, 4, 2, 8, 3, &[], 1, &data);
    assert!(psd::is_psd(&file));
    let b = psd::decode_bytes(&file, sz(100, 100)).unwrap();
    assert_eq!((b.width, b.height), (4, 2));
    assert_eq!(rgb_at(&b, 0, 0), [255, 0, 0]);
    assert_eq!(rgb_at(&b, 3, 1), [0, 0, 255]);
    // Shrunk to 2 x 1, each pixel the average of the 2 x 2 under it.
    let b = psd::decode_bytes(&file, sz(2, 2)).unwrap();
    assert_eq!((b.width, b.height), (2, 1));
    assert_eq!(rgb_at(&b, 0, 0), [255, 0, 0]);
    assert_eq!(rgb_at(&b, 1, 0), [0, 0, 255]);
}

#[test]
fn psd_raw_sixteen_bit_grey_cmyk_and_indexed_pictures() {
    // 2 x 1 grey, 16-bit raw: high bytes 0x20 and 0xF0.
    let file = psd_file(1, 2, 1, 16, 1, &[], 0, &[0x20, 0x11, 0xF0, 0x22]);
    let b = psd::decode_bytes(&file, sz(10, 10)).unwrap();
    assert_eq!(rgb_at(&b, 0, 0), [0x20; 3]);
    assert_eq!(rgb_at(&b, 1, 0), [0xF0; 3]);
    // 1 x 1 CMYK, stored as 255 minus ink: no cyan/magenta, full yellow, no black = yellow.
    let file = psd_file(4, 1, 1, 8, 4, &[], 0, &[255, 255, 0, 255]);
    assert_eq!(rgb_at(&psd::decode_bytes(&file, sz(10, 10)).unwrap(), 0, 0), [255, 255, 0]);
    // 2 x 1 indexed: colours 0 and 1 of the palette, green and purple.
    let mut palette = vec![0u8; 768];
    (palette[0], palette[256], palette[512]) = (0, 200, 0);
    (palette[1], palette[257], palette[513]) = (128, 0, 128);
    let file = psd_file(1, 2, 1, 8, 2, &palette, 0, &[0, 1]);
    let b = psd::decode_bytes(&file, sz(10, 10)).unwrap();
    assert_eq!(rgb_at(&b, 0, 0), [0, 200, 0]);
    assert_eq!(rgb_at(&b, 1, 0), [128, 0, 128]);
}

#[test]
fn a_psd_whose_packed_rows_are_not_there_is_damaged() {
    // 30,000 x 30,000 of empty rows: 180 KB that would be 2.7 billion samples to average.
    let (w, h) = (30_000u32, 30_000u32);
    let mut file = psd_file(3, w, h, 8, 3, &[], 1, &vec![0; (h * 3 * 2) as usize]);
    let start = std::time::Instant::now();
    assert!(psd::decode_bytes(&file, sz(100, 100)).is_err());
    assert!(start.elapsed().as_secs() < 5);
    // One damaged row among good ones still shows: 1 x 4 grey, the second row empty.
    file = psd_file(1, 1, 4, 8, 1, &[], 1, &[0, 2, 0, 0, 0, 2, 0, 2, 0, 9, 0, 9, 0, 9]);
    assert_eq!(rgb_at(&psd::decode_bytes(&file, sz(10, 10)).unwrap(), 0, 3), [9; 3]);
}

#[test]
fn a_damaged_or_zip_compressed_psd_says_so() {
    let file = psd_file(3, 4, 2, 8, 3, &[], 2, &[1, 2, 3]);
    assert!(psd::decode_bytes(&file, sz(10, 10)).unwrap_err().contains("zip"));
    let file = psd_file(3, 4, 2, 8, 3, &[], 0, &[1, 2, 3]);
    assert!(psd::decode_bytes(&file, sz(10, 10)).is_err(), "rows missing");
    assert!(psd::decode_bytes(b"8BPS\0\x01", sz(10, 10)).is_err());
}

#[test]
fn psd_and_svg_files_open_as_pictures_from_disk() {
    let dir = std::env::temp_dir().join(format!("qlite-more-pictures-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("art.psd");
    std::fs::write(&p, psd_file(3, 2, 1, 8, 3, &[], 0, &[10, 20, 30, 40, 50, 60])).unwrap();
    let b = picture_decoding::open(&p, &qlite::documents::platform::PORTABLE).unwrap().decode(sz(10, 10), Color::WHITE).unwrap();
    assert_eq!(rgb_at(&b, 0, 0), [10, 30, 50]);
    let s = dir.join("d.svg");
    std::fs::write(&s, br#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><rect width="4" height="4" fill="lime"/></svg>"#).unwrap();
    let b = picture_decoding::open(&s, &qlite::documents::platform::PORTABLE).unwrap().decode(sz(8, 8), Color::WHITE).unwrap();
    assert_eq!(rgb_at(&b, 4, 4), [0, 255, 0]);
    let doc = documents::open(&s, &documents::OpenContext::default());
    assert_eq!(doc.kind(), "image");
    let text = documents::open(&s, &documents::OpenContext { types: qlite::settings::TypeSet::default().without("svg"), ..Default::default() });
    assert_eq!(text.kind(), "text", "the svg switch off shows the XML");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_small_raw_preview_is_offered_at_the_photos_size() {
    // Like a DNG with only a 256-pixel preview: the raw directory says 6000 x 4000.
    let preview = jpeg(0xC0, 256, 171, 100);
    let data_at = 8 + 2 + 6 * 12 + 4;
    let file_head = tiff(
        &[(256, 4, 1, 6000), (257, 4, 1, 4000), (259, 3, 1, 7), (273, 4, 1, data_at), (279, 4, 1, preview.len() as u32), (274, 3, 1, 1)],
        0,
    );
    let mut file = file_head;
    file.extend(&preview);
    let p = raw::find_preview(&mut Cursor::new(&file)).unwrap();
    assert_eq!((p.width, p.sensor), (256, Some((6000, 4000))));

    /// Records what it was asked to render.
    struct Stub(std::rc::Rc<std::cell::Cell<Size>>);
    impl image::Source for Stub {
        fn size(&self) -> Size {
            sz(256, 171)
        }
        fn decode(&mut self, _: Size, _: Color) -> Result<qlite::documents::Bitmap, String> {
            Err("never: the enlarged source renders instead".into())
        }
        fn render_page(&mut self, _: usize, full: Size, src: Rect, _: Color) -> Result<qlite::documents::Bitmap, String> {
            self.0.set(full);
            Ok(qlite::documents::Bitmap { alpha: false, width: src.w, height: src.h, bgrx: vec![0; (src.w * src.h * 4) as usize] })
        }
    }
    let asked = std::rc::Rc::new(std::cell::Cell::new(sz(0, 0)));
    let mut s = raw::scaled_to_sensor(Box::new(Stub(asked.clone())), p.sensor);
    assert_eq!(s.size(), sz(6000, 4008));
    let b = s.decode(sz(1200, 800), Color::WHITE).unwrap();
    assert_eq!((b.width, b.height), (1198, 800), "fills the window, not 256 pixels");
    assert_eq!(asked.get(), sz(1198, 800));
    // A preview as big as the photo is left as it is.
    let s = raw::scaled_to_sensor(Box::new(Stub(asked)), Some((256, 100)));
    assert_eq!(s.size(), sz(256, 171));
}

/// A PSD with a blank white flattened picture and `layers` (rect top, left, bottom, right;
/// opacity; visible; raw channel rows for R, G, B and optionally transparency).
fn psd_with_layers(w: u32, h: u32, layers: &[([i32; 4], u8, bool, Vec<Vec<u8>>)]) -> Vec<u8> {
    let plain: Vec<_> = layers.iter().map(|l| (l.0, l.1, l.2, l.3.clone(), 0u32)).collect();
    psd_with_sections(w, h, &plain)
}

/// [`psd_with_layers`] with a group marker (`lsct` type) per layer.
fn psd_with_sections(w: u32, h: u32, layers: &[([i32; 4], u8, bool, Vec<Vec<u8>>, u32)]) -> Vec<u8> {
    let mut records = Vec::new();
    let mut data = Vec::new();
    records.extend((layers.len() as i16).to_be_bytes());
    for (rect, opacity, visible, channels, section) in layers {
        for v in rect {
            records.extend(v.to_be_bytes());
        }
        records.extend((channels.len() as u16).to_be_bytes());
        for (i, c) in channels.iter().enumerate() {
            let id: i16 = if i == 3 { -1 } else { i as i16 };
            records.extend(id.to_be_bytes());
            records.extend(((c.len() + 2) as u32).to_be_bytes());
            data.extend([0, 0]);
            data.extend(c);
        }
        records.extend(b"8BIMnorm");
        records.extend([*opacity, 0, if *visible { 0 } else { 2 }, 0]);
        // Extra data: empty mask and blending ranges, an empty name, then `lsct`.
        let mut extra = vec![0u8; 8];
        extra.extend([0, 0, 0, 0]);
        if *section != 0 {
            extra.extend(b"8BIMlsct");
            extra.extend(4u32.to_be_bytes());
            extra.extend(section.to_be_bytes());
        }
        records.extend((extra.len() as u32).to_be_bytes());
        records.extend(extra);
    }
    records.extend(data);
    let mut layer_section = ((records.len()) as u32).to_be_bytes().to_vec();
    layer_section.extend(records);
    let mut b = b"8BPS\0\x01\0\0\0\0\0\0".to_vec();
    b.extend(3u16.to_be_bytes());
    b.extend(h.to_be_bytes());
    b.extend(w.to_be_bytes());
    b.extend(8u16.to_be_bytes());
    b.extend(3u16.to_be_bytes());
    b.extend([0; 8]); // colour mode data, image resources
    b.extend((layer_section.len() as u32).to_be_bytes());
    b.extend(layer_section);
    b.extend(0u16.to_be_bytes());
    b.extend(vec![255u8; (w * h * 3) as usize]);
    b
}

#[test]
fn a_psd_saved_without_its_flattened_picture_shows_its_layers() {
    // 4 x 2: a red layer on the left half, a half-transparent blue one over the right half,
    // and a hidden green layer over everything.
    let red = ([0, 0, 2, 2], 255, true, vec![vec![255; 4], vec![0; 4], vec![0; 4]]);
    let blue = ([0, 2, 2, 4], 255, true, vec![vec![0; 4], vec![0; 4], vec![255; 4], vec![128; 4]]);
    let green = ([0, 0, 2, 4], 255, false, vec![vec![0; 8], vec![255; 8], vec![0; 8]]);
    let file = psd_with_layers(4, 2, &[red, blue, green]);
    let b = psd::decode_bytes(&file, sz(10, 10)).unwrap();
    assert_eq!(rgb_at(&b, 0, 0), [255, 0, 0]);
    assert_eq!(rgb_at(&b, 3, 1), [127, 127, 255], "half see-through blue over white");
    // A layer at 50% opacity.
    let faded = ([0, 0, 2, 4], 128, true, vec![vec![0; 8], vec![0; 8], vec![0; 8]]);
    let b = psd::decode_bytes(&psd_with_layers(4, 2, &[faded]), sz(10, 10)).unwrap();
    assert_eq!(rgb_at(&b, 1, 1), [127, 127, 127]);
    // A white flattened picture with no layers stays white.
    let b = psd::decode_bytes(&psd_with_layers(4, 2, &[]), sz(10, 10)).unwrap();
    assert_eq!(rgb_at(&b, 0, 0), [255, 255, 255]);
}

#[test]
fn layers_inside_a_hidden_group_stay_hidden() {
    // Bottom first: grey background; a group's end marker, a red layer, the group (hidden).
    let grey = ([0, 0, 1, 2], 255, true, vec![vec![100; 2], vec![100; 2], vec![100; 2]], 0);
    let end = ([0, 0, 0, 0], 255, true, vec![], 3);
    let red = ([0, 0, 1, 2], 255, true, vec![vec![255; 2], vec![0; 2], vec![0; 2]], 0);
    let group = |visible| ([0, 0, 0, 0], 255, visible, vec![], 1);
    let hidden = psd_with_sections(2, 1, &[grey.clone(), end.clone(), red.clone(), group(false)]);
    assert_eq!(rgb_at(&psd::decode_bytes(&hidden, sz(10, 10)).unwrap(), 0, 0), [100, 100, 100]);
    let shown = psd_with_sections(2, 1, &[grey, end, red, group(true)]);
    assert_eq!(rgb_at(&psd::decode_bytes(&shown, sz(10, 10)).unwrap(), 0, 0), [255, 0, 0]);
}

/// A PSB (large document format) 4 x 1 RGB picture, PackBits, with each row's stated
/// length taken from `lens` and `data` after the table.
fn psb_file(lens: [u32; 3], data: &[u8]) -> Vec<u8> {
    let mut b = b"8BPS\0\x02\0\0\0\0\0\0".to_vec();
    b.extend(3u16.to_be_bytes());
    b.extend(1u32.to_be_bytes());
    b.extend(4u32.to_be_bytes());
    b.extend(8u16.to_be_bytes());
    b.extend(3u16.to_be_bytes());
    b.extend([0; 8]); // colour mode data, image resources
    b.extend([0; 8]); // layers (PSB: an 8-byte length)
    b.extend(1u16.to_be_bytes());
    for l in lens {
        b.extend(l.to_be_bytes());
    }
    b.extend(data);
    b
}

#[test]
fn a_psb_row_claiming_gigabytes_is_damaged_not_allocated() {
    let row = [0xFDu8, 7]; // -3: repeat 4 times
    let good = psb_file([2, 2, 2], &[row, row, row].concat());
    assert_eq!(rgb_at(&psd::decode_bytes(&good, sz(10, 10)).unwrap(), 0, 0), [7, 7, 7]);
    // 4 GB stated for the first row: read only as far as PackBits could need, then the rest
    // of the stated length runs past the end of the file.
    let huge = psb_file([0xFFFF_FFF0, 2, 2], &[row, row, row].concat());
    assert!(psd::decode_bytes(&huge, sz(10, 10)).is_err());
}

#[test]
fn padded_packbits_rows_still_read_and_only_colour_rows_are_used() {
    // RGB plus a transparency channel; the red row is padded with 100 junk bytes past its run.
    let mut red = vec![0xFDu8, 200];
    red.extend([0x55; 100]);
    let (g, b, a) = ([0xFDu8, 100], [0xFDu8, 50], [0xFDu8, 0]);
    let mut data = Vec::new();
    for l in [red.len(), 2, 2, 2] {
        data.extend((l as u16).to_be_bytes());
    }
    for r in [&red[..], &g, &b, &a] {
        data.extend(r);
    }
    let file = psd_file(4, 4, 1, 8, 3, &[], 1, &data);
    let pic = psd::decode_bytes(&file, sz(10, 10)).unwrap();
    assert_eq!(rgb_at(&pic, 3, 0), [200, 100, 50]);
}

#[test]
fn a_layer_with_impossible_corners_is_skipped_and_the_rest_drawn() {
    let red = ([0, 0, 1, 2], 255, true, vec![vec![255; 2], vec![0; 2], vec![0; 2]]);
    // Corners 4 billion pixels apart: more than any document, and past i32 when subtracted.
    let wild = ([-2_000_000_000, -2_000_000_000, 2_000_000_000, 2_000_000_000], 255, true, vec![vec![0; 2], vec![255; 2], vec![0; 2]]);
    let tall = ([0, 0, 40_000, 2], 255, true, vec![vec![0; 2], vec![0; 2], vec![255; 2]]);
    let file = psd_with_layers(2, 1, &[red, wild, tall]);
    assert_eq!(rgb_at(&psd::decode_bytes(&file, sz(10, 10)).unwrap(), 0, 0), [255, 0, 0]);
}
