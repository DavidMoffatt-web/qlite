//! Picture decoding: every picture, from a file or from bytes inside another file, goes to its
//! reader by one table (header first, the name only where the header can't tell), under one
//! set of caps. The OS decoders are fakes here that say they were reached.

use qlite::documents::{
    image::Orientation,
    picture_decoding::{self, install_hint, reader_for, InstallHint, Origin, Reader},
    platform::{self, Platform, PORTABLE},
    Bitmap, Color, Size,
};

fn install() {
    platform::install(Platform {
        open_image: |_| Err("windows file".to_string()),
        decode_image: |b, _, _| Err(format!("windows bytes {}", b.len())),
        draw_metafile: |_, _, _| Err("metafile".to_string()),
        spawn_photo_decoder: |_| Err(std::io::ErrorKind::NotFound.into()),
        ..PORTABLE
    });
}

const MAX: Size = Size { width: 64, height: 64 };
const BG: Color = Color { r: 255, g: 255, b: 255 };

fn heic() -> Vec<u8> {
    let mut b = vec![0, 0, 0, 24];
    b.extend(b"ftypheic\0\0\0\0mif1heic");
    b
}

/// An AVIF whose major brand is the generic `mif1`, as many are.
fn avif_mif1() -> Vec<u8> {
    let mut b = vec![0, 0, 0, 28];
    b.extend(b"ftypmif1\0\0\0\0mif1avifmiaf");
    b
}

const JPEG: &[u8] = b"\xFF\xD8\xFF\xE0\0\x10JFIF\0";
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";
const PSD: &[u8] = b"8BPS\0\x01\0\0\0\0\0\0";
const WEBP: &[u8] = b"RIFF\x10\0\0\0WEBPVP8 ";
const SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><rect width="4" height="4" fill="lime"/></svg>"#;

fn emf() -> Vec<u8> {
    let mut b = vec![0u8; 64];
    b[0] = 1;
    b[40..44].copy_from_slice(b" EMF");
    b
}

/// An icon with a 16 x 16 and a 48 x 48 bitmap entry; each entry's data is a bare
/// BITMAPINFOHEADER plus `extra` bytes, so the two can be told apart by length.
fn icon() -> Vec<u8> {
    let entry = |side: u8, extra: usize| {
        let mut d = vec![0u8; 40 + extra];
        d[0] = 40;
        d[14] = 32;
        (side, d)
    };
    let entries = [entry(16, 10), entry(48, 100)];
    let mut b = vec![0, 0, 1, 0, entries.len() as u8, 0];
    let mut offset = 6 + 16 * entries.len();
    for (side, d) in &entries {
        b.extend([*side, *side, 0, 0, 1, 0, 32, 0]);
        b.extend((d.len() as u32).to_le_bytes());
        b.extend((offset as u32).to_le_bytes());
        offset += d.len();
    }
    for (_, d) in &entries {
        b.extend(d);
    }
    b
}

#[test]
fn the_header_decides_and_the_name_breaks_ties() {
    use Origin::{Bytes, File};
    let cases: &[(&[u8], Option<&str>, Origin, Reader)] = &[
        (&heic(), Some("IMG_1.jpg"), File, Reader::Photo),
        (&heic(), None, Bytes, Reader::Photo),
        (WEBP, Some("a.png"), File, Reader::Webp),
        (&emf(), None, Bytes, Reader::Metafile),
        (&icon(), Some("app.ico"), File, Reader::Icon),
        (&icon(), Some("image3.ico"), Bytes, Reader::Icon),
        (&icon(), Some("pointer.CUR"), Bytes, Reader::Icon),
        (&icon(), None, Bytes, Reader::Windows),
        (&icon(), Some("odd.png"), File, Reader::Windows),
        (PSD, Some("art.png"), File, Reader::Psd),
        (PSD, None, Bytes, Reader::Psd),
        (b"II*\0", Some("IMG_2.CR2"), File, Reader::Raw),
        (b"II*\0", Some("IMG_2.cr2"), Bytes, Reader::Windows),
        (SVG, Some("logo.svg"), File, Reader::Svg),
        (SVG, Some("word/media/image1.svg"), Bytes, Reader::Svg),
        (SVG, None, Bytes, Reader::Windows),
        (JPEG, Some("photo.heic"), File, Reader::Windows),
        (PNG, None, Bytes, Reader::Windows),
        (b"", None, File, Reader::Windows),
    ];
    for (header, name, from, want) in cases {
        assert_eq!(reader_for(header, *name, *from), *want, "{name:?} {from:?}");
    }
}

#[test]
fn each_reader_names_the_switch_that_covers_it() {
    assert_eq!(Reader::Psd.type_name(), "psd");
    assert_eq!(Reader::Raw.type_name(), "raw");
    assert_eq!(Reader::Svg.type_name(), "svg");
    for r in [Reader::Photo, Reader::Webp, Reader::Metafile, Reader::Icon, Reader::Windows] {
        assert_eq!(r.type_name(), "image");
    }
}

#[test]
fn the_install_hint_follows_what_the_photo_is() {
    assert_eq!(install_hint(&heic(), Some("IMG_1.jpg")), Some(InstallHint::Heic), "renamed HEIC");
    assert_eq!(install_hint(&avif_mif1(), Some("x.heic")), Some(InstallHint::Avif), "AVIF by its brands");
    assert_eq!(install_hint(b"not a photo", Some("broken.heic")), Some(InstallHint::Heic), "damaged: by name");
    assert_eq!(install_hint(b"not a photo", Some("broken.AVIF")), Some(InstallHint::Avif));
    assert_eq!(install_hint(JPEG, Some("photo.jpg")), None);
    assert_eq!(install_hint(&heic(), None), Some(InstallHint::Heic));
}

#[test]
fn an_icon_inside_a_document_shows_its_largest_picture() {
    install();
    let err = picture_decoding::decode_bytes(&icon(), Some("image3.ico"), MAX, BG).unwrap_err();
    // The 48 x 48 entry (140 bytes) wrapped as a one-picture icon (22 bytes of header).
    assert_eq!(err, "windows bytes 162");
    let unnamed = picture_decoding::decode_bytes(&icon(), None, MAX, BG).unwrap_err();
    assert_eq!(unnamed, format!("windows bytes {}", icon().len()), "no name: WIC gets the file as it is");
}

#[test]
fn an_svg_inside_a_document_is_drawn() {
    install();
    let b = picture_decoding::decode_bytes(SVG, Some("word/media/image1.svg"), Size { width: 8, height: 8 }, BG).unwrap();
    let i = ((4 * b.width + 4) * 4) as usize;
    assert_eq!([b.bgrx[i + 2], b.bgrx[i + 1], b.bgrx[i]], [0, 255, 0]);
}

#[test]
fn byte_pictures_keep_the_reader_caps() {
    install();
    let mut big = SVG.to_vec();
    big.resize(picture_decoding::SVG_BYTES as usize + 1, b' ');
    let err = picture_decoding::decode_bytes(&big, Some("huge.svg"), MAX, BG).unwrap_err();
    assert!(err.contains("too large"), "{err}");
}

#[test]
fn other_byte_pictures_reach_their_decoders() {
    install();
    assert_eq!(picture_decoding::decode_bytes(&emf(), None, MAX, BG).unwrap_err(), "metafile");
    assert_eq!(picture_decoding::decode_bytes(JPEG, Some("a.jpg"), MAX, BG).unwrap_err(), format!("windows bytes {}", JPEG.len()));
    assert_eq!(picture_decoding::decode_bytes(&heic(), None, MAX, BG).unwrap_err(), qlite::photo_pipe::FAILED);
}

#[test]
fn a_file_opens_with_the_reader_its_header_picks() {
    install();
    let dir = std::env::temp_dir().join(format!("qlite-picture-decoding-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let jpeg_named_heic = dir.join("photo.heic");
    std::fs::write(&jpeg_named_heic, JPEG).unwrap();
    let file = picture_decoding::PictureFile::new(&jpeg_named_heic);
    assert_eq!(file.reader(), Reader::Windows);
    assert_eq!(file.open().err().unwrap(), "windows file");
    let svg = dir.join("d.svg");
    std::fs::write(&svg, SVG).unwrap();
    assert_eq!(picture_decoding::PictureFile::new(&svg).reader(), Reader::Svg);
    assert!(picture_decoding::open(&svg).is_ok());
    let _ = std::fs::remove_dir_all(dir);
}

/// A stored picture whose every pixel is different: (x, y, 0, 255).
fn numbered(w: i32, h: i32) -> Bitmap {
    let mut bgrx = Vec::new();
    for y in 0..h {
        for x in 0..w {
            bgrx.extend([x as u8, y as u8, 0, 255]);
        }
    }
    Bitmap { alpha: false, width: w, height: h, bgrx }
}

#[test]
fn a_turned_photo_placed_band_by_band_matches_turning_it_whole() {
    let (w, h) = (7, 5);
    let stored = numbered(w, h);
    for tag in 1..=8 {
        let o = Orientation::from_exif(tag);
        let whole = o.apply(&stored);
        let mut upright = vec![0u8; stored.bgrx.len()];
        // Bands of 2 rows, the last one short.
        for (i, band) in stored.bgrx.chunks((w * 4 * 2) as usize).enumerate() {
            o.place_rows(band, i as i32 * 2, w, h, &mut upright);
        }
        assert_eq!(upright, whole.bgrx, "orientation {tag}");
    }
}
