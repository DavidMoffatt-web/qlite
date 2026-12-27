//! What a file that Windows has no decoder for says: the format, and Microsoft's extension
//! that plays it where there is one.

/// Why a video's picture can't be decoded, from the first four bytes of its Media Foundation
/// subtype (a FourCC, for most).
pub fn video(subtype: u32) -> String {
    let code = subtype.to_le_bytes();
    let (name, from) = match &code {
        b"AV01" => ("AV1", "the free AV1 Video Extension"),
        b"VP90" => ("VP9", "the free VP9 Video Extensions"),
        b"VP80" => ("VP8", "the free VP9 Video Extensions"),
        b"HEVC" | b"HEVS" | b"H265" | b"hvc1" | b"hev1" => ("HEVC (H.265)", "the HEVC Video Extensions"),
        // MFVideoFormat_MPEG2 is a GUID of its own.
        _ if subtype == 0xe06d_8026 => ("MPEG-2", "the free MPEG-2 Video Extension"),
        _ if code.iter().all(|b| b.is_ascii_graphic()) => {
            return format!("Windows has no decoder for this file's video ({})", code.map(char::from).iter().collect::<String>());
        }
        _ => return "Windows has no decoder for this file's video".to_string(),
    };
    format!("This video is {name}. To play it, Windows needs {from} from the Microsoft Store.")
}

/// Why a file's sound can't be decoded, from the first four bytes of its subtype (a WAVE
/// format tag, for most).
pub fn audio(subtype: u32) -> String {
    let name = match subtype {
        0x704f => "Opus",
        0x8d2f_d10b => "Vorbis",
        0x2000 | 0xe06d_802c => "Dolby AC-3",
        0xa7fb_87af => "Dolby Digital Plus",
        0x0008 | 0x2001 => "DTS",
        _ => return "Windows has no decoder for this file's sound".to_string(),
    };
    format!("Windows has no decoder for this file's sound ({name})")
}
