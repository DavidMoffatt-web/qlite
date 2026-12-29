//! The pipe between a Viewer and its photo decoder: a short-lived `qlite.exe --decode-photo
//! <path>` (or `--decode-photo-stdin`, for a picture held in memory) that opens a photo whose
//! codec is heavy (HEIC's HEVC decoder holds ~440 MB while it works), decodes it once at the
//! size asked for, and exits, so the memory goes with it.
//!
//! Both ends live here and are platform-free: [`serve`] is the decoder's loop and
//! [`ChildPhoto`] the Viewer's [`Source`] that runs one. Windows only supplies how to start the
//! process ([`Pipes`], through `documents::platform`) and how to open a photo with WIC, so the
//! whole conversation, timeouts and kill-on-drop included, is tested on Linux with a decoder
//! on a thread.
//!
//! Which photos go to a child is decided by their first 12 bytes ([`is_heavy`]: an ISO media
//! file with a HEIF brand), not their name, so a HEIC saved as `.jpg`, a picture inside an
//! email body or a Word or PowerPoint file all take the same path.
//!
//! With `--decode-photo-stdin` the Viewer first writes the encoded photo: length (u32), then
//! the bytes. Then, either way, the decoder writes a [`Reply::Size`] (or an error) as soon as
//! the photo is open, reads one [`Request`] from its stdin, writes the [`Reply::Pixels`] and
//! exits. It also exits when its stdin closes, so it never outlives the Viewer.
//!
//! Every value is little-endian. A reply is a tag byte, then:
//! - 0 `Size`: width, height (i32);
//! - 1 `Pixels`: width, height (i32), peak working set in MB (u32), width * height * 4 bytes
//!   of BGRX;
//! - 2 `Error`: length (u32), UTF-8 message.
//!
//! A request is the most width and height (i32) and the background as r, g, b, 0.

use std::{
    io::{self, BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
    sync::{mpsc, Arc},
    time::Duration,
};

use crate::documents::{image::Source, Bitmap, Color, Size};
/// Largest side accepted in a reply: a decoder is only ever asked for a window-sized image.
pub const MAX_SIDE: i32 = 16_384;
/// Longest error message accepted.
const MAX_MESSAGE: u32 = 4096;
/// Largest encoded photo sent over stdin (an email attachment is at most 50 MB).
pub const MAX_PHOTO_BYTES: u32 = crate::documents::picture_decoding::PHOTO_PIPE_BYTES;

#[derive(Debug, PartialEq)]
pub enum Reply {
    /// The photo's size as shown (after EXIF orientation).
    Size(Size),
    /// The photo, upright, fitted within the request's size, over its background.
    Pixels { bitmap: Bitmap, peak_mb: u32 },
    Error(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request {
    pub max: Size,
    pub bg: Color,
}

fn i32_le(r: &mut impl Read) -> io::Result<i32> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b)?;
    Ok(i32::from_le_bytes(b))
}

fn bad(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.to_string())
}

fn side(v: i32) -> io::Result<i32> {
    if (1..=MAX_SIDE).contains(&v) {
        Ok(v)
    } else {
        Err(bad("photo size out of range"))
    }
}

pub fn write_reply(w: &mut impl Write, reply: &Reply) -> io::Result<()> {
    match reply {
        Reply::Size(s) => {
            w.write_all(&[0])?;
            w.write_all(&s.width.to_le_bytes())?;
            w.write_all(&s.height.to_le_bytes())?;
        }
        Reply::Pixels { bitmap, peak_mb } => {
            w.write_all(&[1])?;
            w.write_all(&bitmap.width.to_le_bytes())?;
            w.write_all(&bitmap.height.to_le_bytes())?;
            w.write_all(&peak_mb.to_le_bytes())?;
            w.write_all(&bitmap.bgrx)?;
        }
        Reply::Error(m) => {
            let m = &m.as_bytes()[..m.len().min(MAX_MESSAGE as usize)];
            w.write_all(&[2])?;
            w.write_all(&(m.len() as u32).to_le_bytes())?;
            w.write_all(m)?;
        }
    }
    w.flush()
}

pub fn read_reply(r: &mut impl Read) -> io::Result<Reply> {
    let mut tag = [0u8; 1];
    r.read_exact(&mut tag)?;
    match tag[0] {
        0 => Ok(Reply::Size(Size { width: side(i32_le(r)?)?, height: side(i32_le(r)?)? })),
        1 => {
            let (width, height) = (side(i32_le(r)?)?, side(i32_le(r)?)?);
            let peak_mb = i32_le(r)? as u32;
            let mut bgrx = vec![0u8; width as usize * height as usize * 4];
            r.read_exact(&mut bgrx)?;
            Ok(Reply::Pixels { bitmap: Bitmap { alpha: false, width, height, bgrx }, peak_mb })
        }
        2 => {
            let len = i32_le(r)? as u32;
            if len > MAX_MESSAGE {
                return Err(bad("message too long"));
            }
            let mut m = vec![0u8; len as usize];
            r.read_exact(&mut m)?;
            Ok(Reply::Error(String::from_utf8_lossy(&m).into_owned()))
        }
        _ => Err(bad("unknown reply")),
    }
}

pub fn write_request(w: &mut impl Write, req: &Request) -> io::Result<()> {
    w.write_all(&req.max.width.to_le_bytes())?;
    w.write_all(&req.max.height.to_le_bytes())?;
    w.write_all(&[req.bg.r, req.bg.g, req.bg.b, 0])?;
    w.flush()
}

/// The next request, or `None` once the Viewer has closed the pipe.
pub fn read_request(r: &mut impl Read) -> io::Result<Option<Request>> {
    let mut b = [0u8; 12];
    match r.read_exact(&mut b) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let n = |i: usize| i32::from_le_bytes(b[i..i + 4].try_into().expect("4 bytes"));
    let max = Size { width: side(n(0))?, height: side(n(4))? };
    Ok(Some(Request { max, bg: Color { r: b[8], g: b[9], b: b[10] } }))
}

/// The encoded photo, for `--decode-photo-stdin`.
pub fn write_photo(w: &mut impl Write, bytes: &[u8]) -> io::Result<()> {
    let len = u32::try_from(bytes.len()).ok().filter(|&n| n <= MAX_PHOTO_BYTES).ok_or_else(|| bad("photo too large"))?;
    w.write_all(&len.to_le_bytes())?;
    w.write_all(bytes)?;
    w.flush()
}

pub fn read_photo(r: &mut impl Read) -> io::Result<Vec<u8>> {
    let len = i32_le(r)? as u32;
    if len > MAX_PHOTO_BYTES {
        return Err(bad("photo too large"));
    }
    let mut bytes = Vec::new();
    r.take(len as u64).read_to_end(&mut bytes)?;
    if bytes.len() != len as usize {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(bytes)
}

// ---------------------------------------------------------------------------------------------
// Which photos go to a child.

/// HEIF brands (HEIC stills and sequences, and the generic image brands), and AVIF's: an AV1
/// picture goes through the same Windows HEIF extension (with AV1 Video Extension), whose
/// memory is kept out of the Viewer the same way.
const HEAVY_BRANDS: &[&[u8; 4]] =
    &[b"heic", b"heix", b"hevc", b"hevx", b"heim", b"heis", b"hevm", b"hevs", b"mif1", b"msf1", b"avif", b"avis"];

/// Whether an image starting with `header` (its first 12 bytes are enough) needs the HEVC
/// decoder, so must be decoded in a child.
pub fn is_heavy(header: &[u8]) -> bool {
    header.len() >= 12 && &header[4..8] == b"ftyp" && HEAVY_BRANDS.iter().any(|b| &header[8..12] == *b)
}

/// [`is_heavy`] for a file: reads its first 12 bytes. Unreadable files are not heavy (WIC
/// then reports why).
pub fn file_is_heavy(path: &Path) -> bool {
    let mut header = [0u8; 12];
    crate::documents::file_access::open(path).and_then(|mut f| f.read_exact(&mut header)).is_ok() && is_heavy(&header)
}

// ---------------------------------------------------------------------------------------------
// The decoder.

/// What a decoder is told to decode, on its command line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PhotoInput {
    /// `--decode-photo <path>`.
    File(PathBuf),
    /// `--decode-photo-stdin`: the encoded photo comes first on stdin (see [`write_photo`]).
    Stdin,
}

/// The photo as the decoder has it, for its opener.
#[derive(Clone, Copy)]
pub enum Photo<'a> {
    File(&'a Path),
    Bytes(&'a [u8]),
}

/// The decoder's whole life: get the photo, open it, say its size, decode one request, reply.
/// `open` is WIC on Windows; `peak_mb` is the process's peak working set, for the Viewer's
/// trace.
pub fn serve(
    input: &PhotoInput,
    stdin: &mut impl Read,
    stdout: &mut impl Write,
    open: impl for<'b> FnOnce(Photo<'b>) -> Result<Box<dyn Source + 'b>, String>,
    peak_mb: impl FnOnce() -> u32,
) {
    let mut out = BufWriter::new(stdout);
    let bytes;
    let photo = match input {
        PhotoInput::File(path) => Photo::File(path),
        PhotoInput::Stdin => match read_photo(stdin) {
            Ok(b) => {
                bytes = b;
                Photo::Bytes(&bytes)
            }
            Err(_) => return,
        },
    };
    let mut image = match open(photo) {
        Ok(i) => i,
        Err(e) => {
            let _ = write_reply(&mut out, &Reply::Error(e));
            return;
        }
    };
    if write_reply(&mut out, &Reply::Size(image.size())).is_err() {
        return;
    }
    // None: the Viewer closed the pipe (it was shut, or showed something else).
    if let Ok(Some(req)) = read_request(stdin) {
        let reply = match image.decode(req.max, req.bg) {
            Ok(bitmap) => Reply::Pixels { bitmap, peak_mb: peak_mb() },
            Err(e) => Reply::Error(e),
        };
        let _ = write_reply(&mut out, &reply);
    }
}

// ---------------------------------------------------------------------------------------------
// The Viewer's side.

/// A started decoder: its stdin and stdout, and the process to end.
pub struct Pipes {
    pub stdin: Box<dyn Write + Send>,
    pub stdout: Box<dyn Read + Send>,
    pub process: Box<dyn Process>,
}

/// A decoder process. Dropped (or [`end`](Process::end)ed) as soon as it is done with or given
/// up on: it must not outlive its use.
pub trait Process {
    /// Kill it, if it is still running, and wait for it.
    fn end(&mut self);
}

/// Starts a decoder for an input: `qlite.exe --decode-photo...` on Windows, a thread in tests.
pub type Spawn = Arc<dyn Fn(&PhotoInput) -> io::Result<Pipes> + Send + Sync>;

/// How long a decoder may take to open the photo, and to decode it.
#[derive(Clone, Copy, Debug)]
pub struct Timeouts {
    pub open: Duration,
    pub decode: Duration,
}

impl Decoder {
    /// The decoder `p` starts (none off Windows: starting one fails).
    pub fn of(p: &crate::documents::platform::Platform) -> Self {
        Decoder { spawn: Arc::new(p.spawn_photo_decoder), timeouts: Timeouts::default(), on_peak: p.photo_decoded }
    }
}

impl Default for Timeouts {
    fn default() -> Self {
        Timeouts { open: Duration::from_secs(15), decode: Duration::from_secs(30) }
    }
}

/// How to run decoders: start one, how long to wait, where the peak memory goes.
#[derive(Clone)]
pub struct Decoder {
    pub spawn: Spawn,
    pub timeouts: Timeouts,
    pub on_peak: fn(u32),
}

pub const FAILED: &str = "This photo couldn't be decoded";
pub const TOO_SLOW: &str = "This photo took too long to decode";

/// The photo a [`ChildPhoto`] shows.
enum Held {
    File(PathBuf),
    Bytes(Arc<[u8]>),
}

/// A running decoder. A writer thread sends the photo (for stdin input) and then the one
/// request; a reader thread passes replies on. Both block on pipes, not timers, and end when
/// the process does.
struct Running {
    process: Box<dyn Process>,
    requests: Option<mpsc::Sender<Request>>,
    replies: mpsc::Receiver<io::Result<Reply>>,
}

impl Running {
    fn start(decoder: &Decoder, held: &Held) -> Result<Self, String> {
        let input = match held {
            Held::File(p) => PhotoInput::File(p.clone()),
            Held::Bytes(_) => PhotoInput::Stdin,
        };
        let Pipes { stdin, stdout, process } = (decoder.spawn)(&input).map_err(|_| FAILED.to_string())?;
        let bytes = match held {
            Held::Bytes(b) => Some(b.clone()),
            Held::File(_) => None,
        };
        let (requests, wanted) = mpsc::channel::<Request>();
        // Off the Viewer's thread: a photo of some MB fills the pipe until the child reads it,
        // and a stuck child must cost a timeout, not a hang.
        crate::threads::spawn("photo-ask", move || {
            let mut stdin = stdin;
            if let Some(b) = bytes {
                if write_photo(&mut stdin, &b).is_err() {
                    return;
                }
            }
            if let Ok(req) = wanted.recv() {
                let _ = write_request(&mut stdin, &req);
            }
        })
        .map_err(|_| FAILED.to_string())?;
        let (tx, replies) = mpsc::channel();
        crate::threads::spawn("photo-replies", move || {
            let mut r = BufReader::new(stdout);
            loop {
                let reply = read_reply(&mut r);
                let end = reply.is_err();
                if tx.send(reply).is_err() || end {
                    break;
                }
            }
        })
        .map_err(|_| FAILED.to_string())?;
        Ok(Running { process, requests: Some(requests), replies })
    }

    fn next(&mut self, timeout: Duration) -> Result<Reply, String> {
        match self.replies.recv_timeout(timeout) {
            Ok(Ok(reply)) => Ok(reply),
            Ok(Err(_)) | Err(mpsc::RecvTimeoutError::Disconnected) => Err(FAILED.to_string()),
            Err(mpsc::RecvTimeoutError::Timeout) => Err(TOO_SLOW.to_string()),
        }
    }

    /// The size the child reports once the photo is open.
    fn size(&mut self, timeouts: Timeouts) -> Result<Size, String> {
        match self.next(timeouts.open)? {
            Reply::Size(s) => Ok(s),
            Reply::Error(e) => Err(e),
            Reply::Pixels { .. } => Err(FAILED.to_string()),
        }
    }

    fn decode(&mut self, req: Request, timeouts: Timeouts) -> Result<(Bitmap, u32), String> {
        let sent = self.requests.take().is_some_and(|tx| tx.send(req).is_ok());
        if !sent {
            return Err(FAILED.to_string());
        }
        match self.next(timeouts.decode)? {
            Reply::Pixels { bitmap, peak_mb } => Ok((bitmap, peak_mb)),
            Reply::Error(e) => Err(e),
            Reply::Size(_) => Err(FAILED.to_string()),
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.requests = None;
        self.process.end();
    }
}

/// A photo decoded by a child process. The child that measured the size stays open for the
/// first decode; later decodes (a resize) each start a fresh one.
pub struct ChildPhoto {
    decoder: Decoder,
    held: Held,
    size: Size,
    waiting: Option<Running>,
}

impl ChildPhoto {
    /// A photo file on disk.
    pub fn open(decoder: Decoder, path: &Path) -> Result<Self, String> {
        // Where the decoder can't open the photo by name (a contained Viewer's), it is read
        // here and sent.
        if !crate::documents::file_access::by_name() {
            let len = crate::documents::file_access::metadata(path)
                .map_err(|_| FAILED.to_string())?
                .len();
            if len > u64::from(MAX_PHOTO_BYTES) {
                return Err(FAILED.to_string());
            }
            let bytes =
                crate::documents::file_access::read(path).map_err(|_| FAILED.to_string())?;
            return Self::from_bytes(decoder, &bytes);
        }
        Self::start(decoder, Held::File(path.to_path_buf()))
    }

    /// An encoded photo in memory (an email's inline picture, a Word or PowerPoint picture).
    pub fn from_bytes(decoder: Decoder, bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > MAX_PHOTO_BYTES as usize {
            return Err(FAILED.to_string());
        }
        Self::start(decoder, Held::Bytes(bytes.into()))
    }

    fn start(decoder: Decoder, held: Held) -> Result<Self, String> {
        let mut run = Running::start(&decoder, &held)?;
        let size = run.size(decoder.timeouts)?;
        Ok(ChildPhoto { decoder, held, size, waiting: Some(run) })
    }
}

impl Source for ChildPhoto {
    fn size(&self) -> Size {
        self.size
    }

    fn decode(&mut self, max: Size, bg: Color) -> Result<Bitmap, String> {
        let mut run = match self.waiting.take() {
            Some(r) => r,
            None => {
                let mut r = Running::start(&self.decoder, &self.held)?;
                r.size(self.decoder.timeouts)?;
                r
            }
        };
        let side = |v: i32| v.clamp(1, MAX_SIDE);
        let max = Size { width: side(max.width), height: side(max.height) };
        let (bitmap, peak_mb) = run.decode(Request { max, bg }, self.decoder.timeouts)?;
        (self.decoder.on_peak)(peak_mb);
        Ok(bitmap)
    }
}
