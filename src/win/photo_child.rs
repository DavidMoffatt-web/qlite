//! HEIC and HEIF photos are decoded in a short-lived child process (`qlite.exe --decode-photo`,
//! see `qlite::photo_pipe`, which holds both ends of the conversation). Windows' HEVC decoder
//! holds about 440 MB while it decodes, even for a thumbnail, so the Viewer only ever holds
//! the window-sized result and the decoder's memory goes back to Windows when the child exits.
//! This file is the Windows part: starting the process, and opening the photo with WIC.

use std::{
    io,
    os::windows::process::CommandExt,
    process::{Child, Command, Stdio},
};

use qlite::photo_pipe::{self, Photo, PhotoInput, Pipes, Process};

use super::wic;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// `qlite.exe --decode-photo <path>` or `--decode-photo-stdin`: open, say the size, decode one
/// request, exit.
pub fn serve(input: &PhotoInput) {
    photo_pipe::serve(
        input,
        &mut io::stdin().lock(),
        &mut io::stdout().lock(),
        |photo| match photo {
            Photo::File(path) => Ok(Box::new(wic::Image::from_file(path)?)),
            Photo::Bytes(bytes) => Ok(Box::new(wic::Image::from_bytes(bytes)?)),
        },
        || (super::debug::metrics().peak_working_set / (1024 * 1024)) as u32,
    );
}

/// Starts a decoder: this exe again, with no window and no stderr.
pub fn spawn(input: &PhotoInput) -> io::Result<Pipes> {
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
