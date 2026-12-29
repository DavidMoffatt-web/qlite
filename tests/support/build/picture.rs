//! Builds pictures.
#![allow(dead_code)]

/// A PSD: header, empty sections, then the picture with `compression` and `data`.
pub fn psd_file(channels: u16, w: u32, h: u32, depth: u16, mode: u16, colour: &[u8], compression: u16, data: &[u8]) -> Vec<u8> {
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

/// A PSD with a blank white flattened picture and `layers` (rect top, left, bottom, right;
/// opacity; visible; raw channel rows for R, G, B and optionally transparency).
pub fn psd_with_layers(w: u32, h: u32, layers: &[([i32; 4], u8, bool, Vec<Vec<u8>>)]) -> Vec<u8> {
    let plain: Vec<_> = layers.iter().map(|l| (l.0, l.1, l.2, l.3.clone(), 0u32)).collect();
    psd_with_sections(w, h, &plain)
}

/// [`psd_with_layers`] with a group marker (`lsct` type) per layer.
pub fn psd_with_sections(w: u32, h: u32, layers: &[([i32; 4], u8, bool, Vec<Vec<u8>>, u32)]) -> Vec<u8> {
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

/// A PSB (large document format) 4 x 1 RGB picture, PackBits, with each row's stated
/// length taken from `lens` and `data` after the table.
pub fn psb_file(lens: [u32; 3], data: &[u8]) -> Vec<u8> {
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

/// An icon file of `entries` (width, height, bits, data), data placed after the directory.
pub fn ico(kind: u8, entries: &[(u8, u8, u16, Vec<u8>)]) -> Vec<u8> {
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

pub fn dib(w: i32, h: i32, bits: u16) -> Vec<u8> {
    let mut d = vec![0u8; 40];
    d[0] = 40;
    d[4..8].copy_from_slice(&w.to_le_bytes());
    d[8..12].copy_from_slice(&(h * 2).to_le_bytes());
    d[12] = 1;
    d[14..16].copy_from_slice(&bits.to_le_bytes());
    d.extend(vec![0x55; (w * h) as usize * bits as usize / 8]);
    d
}

pub fn png_header(w: u32, h: u32) -> Vec<u8> {
    let mut p = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    p.extend(w.to_be_bytes());
    p.extend(h.to_be_bytes());
    p.extend([8, 6, 0, 0, 0]);
    p
}

/// A JPEG of `w` x `h` with frame marker `sof` (0xC0 baseline, 0xC3 lossless).
pub fn jpeg(sof: u8, w: u16, h: u16, body: usize) -> Vec<u8> {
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
pub fn tiff(tags: &[(u16, u16, u32, u32)], next: u32) -> Vec<u8> {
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
