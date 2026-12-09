//! A WebP file opened from disk: fitted to the window, and tiles of it zoomed in.

use qlite::documents::{image::Source, webp::Webp, Color, Rect, Size};

#[test]
fn a_webp_file_is_shown_fitted_and_zoomed() {
    let rgb: Vec<u8> = (0..40 * 20).flat_map(|_| [0u8, 128, 255]).collect();
    let mut file = Vec::new();
    image_webp::WebPEncoder::new(&mut file).encode(&rgb, 40, 20, image_webp::ColorType::Rgb8).unwrap();
    let dir = std::env::temp_dir().join(format!("qlite-webp-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // Named .jpg: a WebP is known by its header, not its name.
    let path = dir.join("picture.jpg");
    std::fs::write(&path, &file).unwrap();

    let mut w = Webp::open(&path).unwrap();
    assert_eq!(w.size(), Size { width: 40, height: 20 });
    let fitted = w.decode(Size { width: 10, height: 10 }, Color::WHITE).unwrap();
    assert_eq!((fitted.width, fitted.height), (10, 5));
    assert_eq!(&fitted.bgrx[..3], &[255, 128, 0]);
    let tile = w.render_page(0, Size { width: 80, height: 40 }, Rect::new(70, 30, 10, 10), Color::WHITE).unwrap();
    assert_eq!((tile.width, tile.height), (10, 10));
    assert!(tile.bgrx.chunks_exact(4).all(|p| p[..3] == [255, 128, 0]));

    let opened = qlite::documents::picture_decoding::open(&path, &qlite::documents::platform::PORTABLE).unwrap().decode(Size { width: 20, height: 20 }, Color::WHITE).unwrap();
    assert_eq!((opened.width, opened.height), (20, 10));
}
