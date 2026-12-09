//! Which pictures go to a photo decoder process: HEIC and HEIF by their header, wherever they
//! come from (a file under any name, or bytes inside an email, Word or PowerPoint file).
//! Everything else is decoded in-process.

use std::io;

use qlite::documents::{
    picture_decoding,
    platform::{self, Platform, PORTABLE},
    Color, Size,
};
use qlite::photo_pipe::FAILED;

const IN_PROCESS: &str = "decoded in-process";

fn install() {
    platform::install(Platform {
        open_image: |_| Err(IN_PROCESS.to_string()),
        decode_image: |_, _, _| Err(IN_PROCESS.to_string()),
        // A decoder that can't start: the Viewer says the photo couldn't be decoded.
        spawn_photo_decoder: |_| Err(io::ErrorKind::NotFound.into()),
        ..PORTABLE
    });
}

fn heic() -> Vec<u8> {
    let mut b = vec![0, 0, 0, 24];
    b.extend(b"ftypheic\0\0\0\0mif1heic");
    b
}

fn decode_file(path: &std::path::Path, max: Size, bg: Color) -> Result<qlite::documents::Bitmap, String> {
    picture_decoding::open(path)?.decode(max, bg)
}

const MAX: Size = Size { width: 100, height: 100 };
const BG: Color = Color { r: 0, g: 0, b: 0 };

#[test]
fn heic_bytes_go_to_a_decoder_and_other_pictures_stay_in_process() {
    install();
    assert_eq!(picture_decoding::decode_bytes(&heic(), None, MAX, BG).err().unwrap(), FAILED);
    assert_eq!(picture_decoding::decode_bytes(b"\xFF\xD8\xFF\xE0\0\x10JFIF\0", None, MAX, BG).err().unwrap(), IN_PROCESS);
}

#[test]
fn a_heic_file_goes_to_a_decoder_whatever_its_name() {
    install();
    let dir = std::env::temp_dir().join(format!("qlite-photo-routing-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let renamed = dir.join("IMG_1.jpg");
    let jpeg = dir.join("real.jpg");
    std::fs::write(&renamed, heic()).unwrap();
    std::fs::write(&jpeg, b"\xFF\xD8\xFF\xE0\0\x10JFIF\0").unwrap();
    assert_eq!(decode_file(&renamed, MAX, BG).err().unwrap(), FAILED);
    assert_eq!(decode_file(&jpeg, MAX, BG).err().unwrap(), IN_PROCESS);
    assert_eq!(decode_file(&dir.join("missing.heic"), MAX, BG).err().unwrap(), IN_PROCESS, "WIC says why");
    let _ = std::fs::remove_file(renamed);
    let _ = std::fs::remove_file(jpeg);
    let _ = std::fs::remove_dir(dir);
}
