//! A picture's width and height from its first bytes, without decoding it: PNG, GIF, BMP, JPEG,
//! WebP and HEIF/HEIC. Used to reserve a picture's box before it scrolls into view.

/// Bytes of a picture that [`size`] needs at most: a HEIC photo's sizes are in its `meta`
/// box, a few KB in; JPEG's frame header comes after its EXIF block (up to 64 KB).
pub const HEAD: usize = 96 * 1024;

/// Width and height in pixels as the header gives them.
pub fn header_size(b: &[u8]) -> Option<(u32, u32)> {
    let be32 = |i: usize| Some(u32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?));
    let be16 = |i: usize| Some(u16::from_be_bytes(b.get(i..i + 2)?.try_into().ok()?) as u32);
    let le16 = |i: usize| Some(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?) as u32);
    let le32 = |i: usize| Some(i32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?));
    if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some((be32(16)?, be32(20)?));
    }
    if b.starts_with(b"GIF8") {
        return Some((le16(6)?, le16(8)?));
    }
    if b.starts_with(b"BM") {
        return Some((le32(18)?.unsigned_abs(), le32(22)?.unsigned_abs()));
    }
    if b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP") {
        return match b.get(12..16)? {
            b"VP8 " => Some((le16(26)? & 0x3FFF, le16(28)? & 0x3FFF)),
            b"VP8L" => {
                let v = u32::from_le_bytes(b.get(21..25)?.try_into().ok()?);
                Some(((v & 0x3FFF) + 1, ((v >> 14) & 0x3FFF) + 1))
            }
            b"VP8X" => {
                let w = u32::from_le_bytes([*b.get(24)?, *b.get(25)?, *b.get(26)?, 0]) + 1;
                let h = u32::from_le_bytes([*b.get(27)?, *b.get(28)?, *b.get(29)?, 0]) + 1;
                Some((w, h))
            }
            _ => None,
        };
    }
    if b.get(4..8) == Some(b"ftyp") {
        return heif_size(b);
    }
    if b.starts_with(b"\xFF\xD8") {
        let mut i = 2;
        while i + 9 < b.len() {
            if b[i] != 0xFF {
                i += 1;
                continue;
            }
            let marker = b[i + 1];
            // Start-of-frame markers, not DHT (C4), JPG (C8) or DAC (CC).
            if (0xC0..=0xCF).contains(&marker) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
                return Some((be16(i + 7)?, be16(i + 5)?));
            }
            if marker == 0xD8 || marker == 0x01 || (0xD0..=0xD7).contains(&marker) || marker == 0xFF {
                i += if marker == 0xFF { 1 } else { 2 };
                continue;
            }
            i += 2 + be16(i + 2)? as usize;
        }
    }
    None
}

/// HEIF (HEIC, AVIF): the largest image spatial extent (`ispe`) property, which is the main
/// picture's (thumbnails and grid tiles are smaller), turned a quarter if an `irot` says so.
/// The boxes are found by their type within the first bytes, without walking the box tree.
fn heif_size(b: &[u8]) -> Option<(u32, u32)> {
    let be32 = |i: usize| Some(u32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?));
    let mut best: Option<(u32, u32)> = None;
    let mut quarter = false;
    let mut i = 8;
    while let Some(at) = memchr::memmem::find(&b[i..], b"ispe").map(|k| i + k) {
        // size(4) "ispe" version+flags(4) width(4) height(4)
        if let (Some(w), Some(h)) = (be32(at + 8), be32(at + 12)) {
            if best.is_none_or(|(bw, bh)| (w as u64) * (h as u64) > (bw as u64) * (bh as u64)) {
                best = Some((w, h));
            }
        }
        i = at + 4;
    }
    if let Some(at) = memchr::memmem::find(b, b"irot") {
        quarter = b.get(at + 4).is_some_and(|a| a & 1 == 1);
    }
    best.map(|(w, h)| if quarter { (h, w) } else { (w, h) })
}

/// Width and height for layout: `None` for an unknown or empty header, and at most
/// 20,000 pixels a side so a damaged header can't ask for a huge box.
pub fn size(b: &[u8]) -> Option<(i32, i32)> {
    let (w, h) = header_size(b)?;
    if w == 0 || h == 0 {
        return None;
    }
    Some((w.min(20_000) as i32, h.min(20_000) as i32))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_and_gif() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend(&40u32.to_be_bytes());
        png.extend(&30u32.to_be_bytes());
        assert_eq!(size(&png), Some((40, 30)));
        assert_eq!(size(b"GIF89a\x05\x00\x07\x00"), Some((5, 7)));
        assert_eq!(size(b"GIF89a\x00\x00\x07\x00"), None);
    }

    fn heic(props: &[(&[u8], &[u8])]) -> Vec<u8> {
        let mut b = vec![0, 0, 0, 24];
        b.extend(b"ftypheic\0\0\0\0mif1heic");
        b.extend(b"\0\0\0\x40meta\0\0\0\0");
        for (kind, body) in props {
            b.extend(((8 + body.len()) as u32).to_be_bytes());
            b.extend(*kind);
            b.extend(*body);
        }
        b
    }

    fn ispe(w: u32, h: u32) -> Vec<u8> {
        let mut v = vec![0; 4];
        v.extend(w.to_be_bytes());
        v.extend(h.to_be_bytes());
        v
    }

    #[test]
    fn heic_takes_the_largest_extent_and_its_rotation() {
        // A grid photo: 512 x 512 tiles, a 320 x 240 thumbnail and the 4032 x 3024 picture.
        let (tile, thumb, main) = (ispe(512, 512), ispe(320, 240), ispe(4032, 3024));
        let b = heic(&[(b"ispe", &tile), (b"ispe", &thumb), (b"ispe", &main)]);
        assert_eq!(size(&b), Some((4032, 3024)));
        let b = heic(&[(b"ispe", &main), (b"irot", &[1])]);
        assert_eq!(size(&b), Some((3024, 4032)), "turned a quarter: portrait");
        let b = heic(&[(b"ispe", &main), (b"irot", &[2])]);
        assert_eq!(size(&b), Some((4032, 3024)), "upside down keeps its shape");
        assert_eq!(size(&heic(&[])), None);
    }
}
