//! Builds the parts of media files that hold tags.
#![allow(dead_code)]

pub fn syncsafe(n: usize) -> [u8; 4] {
    [(n >> 21) as u8 & 0x7F, (n >> 14) as u8 & 0x7F, (n >> 7) as u8 & 0x7F, n as u8 & 0x7F]
}

pub fn id3v23(frames: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
    let mut body = Vec::new();
    for (id, data) in frames {
        body.extend_from_slice(*id);
        body.extend((data.len() as u32).to_be_bytes());
        body.extend([0, 0]);
        body.extend(data);
    }
    let mut tag = b"ID3\x03\x00\x00".to_vec();
    tag.extend(syncsafe(body.len()));
    tag.extend(body);
    tag
}

pub fn apic(kind: u8, encoding: u8, picture: &[u8]) -> Vec<u8> {
    let mut b = vec![encoding];
    b.extend(b"image/jpeg\0");
    b.push(kind);
    if encoding == 1 {
        b.extend(b"\xFF\xFEc\0\0\0"); // "c" in UTF-16 with a BOM, then the two-byte end
    } else {
        b.extend(b"cover\0");
    }
    b.extend(picture);
    b
}

pub fn mp4_box(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut b = ((body.len() + 8) as u32).to_be_bytes().to_vec();
    b.extend(kind);
    b.extend(body);
    b
}
