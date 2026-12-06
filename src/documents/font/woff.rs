//! WOFF 1.0 web fonts: an sfnt whose tables are each zlib-compressed. Unpacked here into the
//! plain sfnt that GDI loads. (WOFF 2.0 uses Brotli and transformed glyph tables; Windows'
//! own DirectWrite unpacks those, see `platform::unpack_woff2`.)

use std::io::Read;

use super::sfnt::{u16_at, u32_at};

/// Largest unpacked font: anything claiming more is refused before inflating (RAM budget).
pub const MAX_SFNT: usize = 64 * 1024 * 1024;

/// The sfnt inside a WOFF file.
pub fn unpack(b: &[u8]) -> Result<Vec<u8>, String> {
    const BAD: &str = "This web font is damaged";
    if b.get(..4) != Some(b"wOFF") {
        return Err(BAD.to_string());
    }
    let flavor = u32_at(b, 4).ok_or(BAD)?;
    let n = u16_at(b, 12).ok_or(BAD)? as usize;
    let total = u32_at(b, 16).ok_or(BAD)? as usize;
    if n == 0 || n > 512 || total > MAX_SFNT {
        return Err(BAD.to_string());
    }
    // The sfnt header's search fields, as the spec computes them.
    let pow = 1usize << (usize::BITS - 1 - n.leading_zeros());
    let range = (pow * 16) as u16;
    let mut out = Vec::with_capacity(total.min(MAX_SFNT));
    out.extend_from_slice(&flavor.to_be_bytes());
    out.extend_from_slice(&(n as u16).to_be_bytes());
    out.extend_from_slice(&range.to_be_bytes());
    out.extend_from_slice(&(pow.trailing_zeros() as u16).to_be_bytes());
    out.extend_from_slice(&((n * 16) as u16 - range).to_be_bytes());
    let dir_at = out.len();
    out.resize(dir_at + 16 * n, 0);
    for i in 0..n {
        let e = 44 + 20 * i;
        let tag = b.get(e..e + 4).ok_or(BAD)?;
        let (off, comp, orig, sum) =
            (u32_at(b, e + 4).ok_or(BAD)? as usize, u32_at(b, e + 8).ok_or(BAD)? as usize, u32_at(b, e + 12).ok_or(BAD)? as usize, u32_at(b, e + 16).ok_or(BAD)?);
        let data = b.get(off..off.checked_add(comp).ok_or(BAD)?).ok_or(BAD)?;
        if comp > orig || out.len() + orig > MAX_SFNT {
            return Err(BAD.to_string());
        }
        let at = out.len();
        if comp == orig {
            out.extend_from_slice(data);
        } else {
            let mut z = flate2::read::ZlibDecoder::new(data).take(orig as u64);
            z.read_to_end(&mut out).map_err(|_| BAD)?;
            if out.len() - at != orig {
                return Err(BAD.to_string());
            }
        }
        while out.len() % 4 != 0 {
            out.push(0);
        }
        let d = dir_at + 16 * i;
        out[d..d + 4].copy_from_slice(tag);
        out[d + 4..d + 8].copy_from_slice(&sum.to_be_bytes());
        out[d + 8..d + 12].copy_from_slice(&(at as u32).to_be_bytes());
        out[d + 12..d + 16].copy_from_slice(&(orig as u32).to_be_bytes());
    }
    Ok(out)
}
