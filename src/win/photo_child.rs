//! HEIC and HEIF photos are decoded in a short-lived child process (`qlite.exe --decode-photo`,
//! see `qlite::photo_pipe`, which holds both ends of the conversation). Windows' HEVC decoder
//! holds about 440 MB while it decodes, even for a thumbnail, so the Viewer only ever holds
//! the window-sized result and the decoder's memory goes back to Windows when the child exits.
//! This file is the Windows part: starting the process, and opening the photo with WIC.
//!
//! The decoder caps its own memory ([`heif_mf::DECODER_MEMORY_CAP`]), so on a shared host one
//! huge photo can't take gigabytes: a HEIC planned to need more is shown from its embedded
//! thumbnail, and any decode that still runs into the cap fails and falls back to the same.

use std::{
    io,
    os::windows::process::CommandExt,
    process::{Child, Command, Stdio},
};

use std::path::Path;

use qlite::{
    documents::{image::Source, Bitmap, Color, Size},
    photo_pipe::{self, Photo, PhotoInput, Pipes, Process},
};

use super::{
    heif_mf::{self, HeifPhoto, PhotoBytes},
    wic,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// `qlite.exe --decode-photo <path>` or `--decode-photo-stdin`: open, say the size, decode one
/// request, exit.
pub fn serve(input: &PhotoInput) {
    super::cap_memory(heif_mf::DECODER_MEMORY_CAP);
    photo_pipe::serve(
        input,
        &mut io::stdin().lock(),
        &mut io::stdout().lock(),
        |photo| {
            // HEVC straight through Media Foundation first (far less memory), WIC if that
            // can't open it or fails to decode it.
            let data = match photo {
                Photo::File(path) => mapped_file(path).map(PhotoBytes::Mapped),
                Photo::Bytes(bytes) => Some(PhotoBytes::Borrowed(bytes)),
            };
            let wic = move || -> Result<wic::Image<'_>, String> {
                match photo {
                    Photo::File(path) => wic::Image::from_file(path),
                    Photo::Bytes(bytes) => wic::Image::from_bytes(bytes),
                }
            };
            match data.and_then(HeifPhoto::open) {
                Some(heif) => Ok(Box::new(HevcFirst { heif, wic: Box::new(wic) })),
                None => Ok(Box::new(wic()?)),
            }
        },
        || (super::debug::metrics().peak_working_set / (1024 * 1024)) as u32,
    );
}

/// A file mapped, if it is no bigger than any real photo. Mapped rather than read, so the
/// photo's bytes are Windows' file cache, not a second copy in this process's memory.
fn mapped_file(path: &Path) -> Option<memmap2::Mmap> {
    const MAX: u64 = qlite::documents::picture_decoding::PHOTO_FILE_BYTES;
    let file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    if len == 0 || len > MAX {
        return None;
    }
    // SAFETY: the file may change under the map; the parser treats the bytes as untrusted.
    unsafe { memmap2::Mmap::map(&file) }.ok()
}

/// The direct HEVC decode, with WIC to fall back on if it fails.
struct HevcFirst<'a> {
    heif: HeifPhoto<'a>,
    wic: Box<dyn Fn() -> Result<wic::Image<'a>, String> + 'a>,
}

impl Source for HevcFirst<'_> {
    fn size(&self) -> Size {
        self.heif.size()
    }

    fn decode(&mut self, max: Size, bg: Color) -> Result<Bitmap, String> {
        // Too big for the cap: WIC would need even more, so straight to the thumbnail.
        if self.heif.too_big() {
            return self.heif.decode(max, bg);
        }
        self.heif
            .decode(max, bg)
            .or_else(|e| {
                super::trace(&format!("photo decoder: direct HEVC failed ({e}), using WIC"));
                (self.wic)()?.decode(max, bg)
            })
            .or_else(|e| self.heif.thumbnail(max).map_err(|_| e))
    }
}

/// Starts a decoder: this exe again, with no window and no stderr; asked of the Helper by a
/// sandboxed Viewer.
pub fn spawn(input: &PhotoInput) -> io::Result<Pipes> {
    // A sandboxed Viewer may not start processes when a Helper runs: the Helper does it.
    if super::sandbox::active() {
        if let Some(broker) = super::decoder_broker::window() {
            return super::decoder_broker::spawn(broker, input);
        }
    }
    let mut cmd = Command::new(std::env::current_exe()?);
    match input {
        PhotoInput::File(path) => cmd.arg("--decode-photo").arg(path),
        PhotoInput::Stdin => cmd.arg("--decode-photo-stdin"),
    };
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()?;
    let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(io::ErrorKind::BrokenPipe.into());
    };
    Ok(Pipes { stdin: Box::new(stdin), stdout: Box::new(stdout), process: Box::new(Decoder(child)) })
}

/// A decoder's peak memory, in the trace.
pub fn decoded(peak_mb: u32) {
    super::trace(&format!("photo decoder peak {peak_mb} MB"));
}

struct Decoder(Child);

impl Process for Decoder {
    fn end(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
