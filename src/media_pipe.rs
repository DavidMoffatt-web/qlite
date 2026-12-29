//! The pipe between a Viewer and a media player in a process of its own: `qlite.exe
//! --play-media`, for files whose decoders a sandboxed Viewer can't run.
//!
//! Some of Windows' decoders write machine code as they run (the Windows Media Video ones:
//! WMV 7 to 9 and VC-1). A sandboxed Viewer forbids that, so those decoders crash it. Rather
//! than let the Viewer make code, such a file plays in a throwaway process that keeps every
//! other sandbox rule, can open no file at all (it reads the one file through this pipe, from
//! the Viewer), starts no process, and ends with the preview. A file that takes the decoder
//! over gets a process that holds nothing and reaches nothing.
//!
//! Nothing here is about Windows Media as such: the child plays any [`Engine`], and the file
//! reader ([`ReadAt`], served over the pipe) suits any decoder that reads a file. Which files
//! go there is the caller's choice (`documents::media::needs_run_time_code`, and on Windows a
//! stream whose codec is known to write code).
//!
//! Both ends live here and are platform-free: [`serve`] is the child's loop and
//! [`ChildEngine`] the Viewer's [`Engine`] that runs one, tested on Linux with a stand-in
//! engine on a thread. Windows supplies the process ([`Pipes`]) and Media Foundation.
//!
//! Every value is little-endian. The Viewer writes, on the child's stdin, a tag byte then:
//! - 0 `Open`: name length (u32), the file's name (UTF-8: its type, for the decoder; never its
//!   folder), the file's length (u64). Sent once, first.
//! - 1 `Step`: a [`Step`] (see `write_step`).
//! - 2 `Data`: request id (u32), length (u32), that many bytes: the answer to a `Read`. Fewer
//!   bytes than asked for is the end of the file; [`READ_FAILED`] as the length, an error.
//!
//! The child writes, on its stdout, a tag byte then:
//! - 0 `Opened`: duration (u8 present, u64 ns), caps (scrub, mute_first, sound: u8 each),
//!   title, artist, album (each u8 present, then a string: u32 length, UTF-8).
//! - 1 `NotOpened`: a string, why.
//! - 2 `Event`: an [`Event`] (see `write_event`).
//! - 3 `Frame`: width, height (i32), the clock (u64 ns), width * height * 4 bytes of BGRX.
//! - 4 `Clock`: u64 ns.
//! - 5 `Read`: request id (u32), position (u64), length (u32).
//! - 6 `Note`: a string, for the Viewer's trace (the player has no log of its own).
//!
//! The child ends when its stdin closes, so it never outlives the Viewer; the Viewer also
//! ends it when the preview closes.

use std::{
    collections::HashMap,
    io::{self, BufReader, Read, Write},
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};

use crate::documents::{
    media::{Caps, Engine, Event, MediaInfo, Speed, Step},
    Bitmap,
};
pub use crate::photo_pipe::{Pipes, Process};

/// Largest side of a frame: anything bigger is refused as a broken pipe.
pub const MAX_SIDE: i32 = 8192;
/// Longest string accepted (a reason, a title).
const MAX_STRING: u32 = 4096;
/// Most bytes one `Read` asks for; a bigger read is asked for in pieces.
pub const MAX_READ: u32 = 1 << 20;
/// A `Data` length that says the read failed.
pub const READ_FAILED: u32 = u32::MAX;
/// How often the child sends the clock while nothing else is said.
const CLOCK_EVERY: Duration = Duration::from_millis(200);

pub const FAILED: &str = "The video player stopped";
pub const TOO_SLOW: &str = "This file took too long to open";

/// A file read at any position, from any thread: the Viewer's own file, or (in the child)
/// the Viewer's file through the pipe.
#[allow(clippy::len_without_is_empty)]
pub trait ReadAt: Send + Sync {
    /// Reads up to `buf.len()` bytes at `pos`; 0 at the end.
    fn read_at(&self, pos: u64, buf: &mut [u8]) -> io::Result<usize>;
    fn len(&self) -> u64;
}

/// Reads the child asked for and is waiting on, by request id.
type Waiting = Arc<Mutex<HashMap<u32, mpsc::Sender<Option<Vec<u8>>>>>>;

impl ReadAt for std::fs::File {
    fn read_at(&self, pos: u64, buf: &mut [u8]) -> io::Result<usize> {
        #[cfg(windows)]
        {
            use std::os::windows::fs::FileExt;
            match self.seek_read(buf, pos) {
                // Windows says end of file this way for a read that starts past it.
                Err(e) if e.raw_os_error() == Some(38) => Ok(0),
                r => r,
            }
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::FileExt;
            FileExt::read_at(self, buf, pos)
        }
    }

    fn len(&self) -> u64 {
        self.metadata().map(|m| m.len()).unwrap_or(0)
    }
}

// ---- the messages -----------------------------------------------------------------------

/// What the Viewer says.
#[derive(Debug, PartialEq)]
pub enum ToChild {
    Open { name: String, len: u64 },
    Step(Step),
    Data { id: u32, bytes: Option<Vec<u8>> },
}

/// What the child says.
#[derive(Debug, PartialEq)]
pub enum FromChild {
    Opened { info: MediaInfo, caps: Caps },
    NotOpened(String),
    Event(Event),
    Frame { bitmap: Bitmap, clock: Duration },
    Clock(Duration),
    Read { id: u32, pos: u64, len: u32 },
    /// A line for the Viewer's trace.
    Note(String),
}

fn bad(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.to_string())
}

fn u8_(r: &mut impl Read) -> io::Result<u8> {
    let mut b = [0u8; 1];
    r.read_exact(&mut b)?;
    Ok(b[0])
}

fn u32_(r: &mut impl Read) -> io::Result<u32> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b)?;
    Ok(u32::from_le_bytes(b))
}

fn u64_(r: &mut impl Read) -> io::Result<u64> {
    let mut b = [0u8; 8];
    r.read_exact(&mut b)?;
    Ok(u64::from_le_bytes(b))
}

fn nanos(d: Duration) -> u64 {
    d.as_nanos().min(u64::MAX as u128) as u64
}

fn put_string(w: &mut Vec<u8>, s: &str) {
    let s = &s.as_bytes()[..s.len().min(MAX_STRING as usize)];
    // Cut at a character boundary.
    let s = match std::str::from_utf8(s) {
        Ok(_) => s,
        Err(e) => &s[..e.valid_up_to()],
    };
    w.extend_from_slice(&(s.len() as u32).to_le_bytes());
    w.extend_from_slice(s);
}

fn string(r: &mut impl Read) -> io::Result<String> {
    let len = u32_(r)?;
    if len > MAX_STRING {
        return Err(bad("string too long"));
    }
    let mut b = vec![0u8; len as usize];
    r.read_exact(&mut b)?;
    String::from_utf8(b).map_err(|_| bad("not UTF-8"))
}

fn put_opt_string(w: &mut Vec<u8>, s: &Option<String>) {
    match s {
        Some(s) => {
            w.push(1);
            put_string(w, s);
        }
        None => w.push(0),
    }
}

fn opt_string(r: &mut impl Read) -> io::Result<Option<String>> {
    Ok(if u8_(r)? != 0 { Some(string(r)?) } else { None })
}

fn put_step(w: &mut Vec<u8>, step: Step) {
    match step {
        Step::Start(at) => {
            w.push(0);
            match at {
                Some(at) => {
                    w.push(1);
                    w.extend_from_slice(&nanos(at).to_le_bytes());
                }
                None => w.push(0),
            }
        }
        Step::Pause => w.push(1),
        Step::Speed(s) => w.extend_from_slice(&[2, (s == Speed::Still) as u8]),
        Step::Mute => w.push(3),
        Step::Volume(v) => w.extend_from_slice(&[4, v]),
    }
}

fn step(r: &mut impl Read) -> io::Result<Step> {
    Ok(match u8_(r)? {
        0 => Step::Start(if u8_(r)? != 0 { Some(Duration::from_nanos(u64_(r)?)) } else { None }),
        1 => Step::Pause,
        2 => Step::Speed(if u8_(r)? != 0 { Speed::Still } else { Speed::Normal }),
        3 => Step::Mute,
        4 => Step::Volume(u8_(r)?),
        _ => return Err(bad("unknown step")),
    })
}

fn put_event(w: &mut Vec<u8>, e: &Event) {
    match e {
        Event::Ready => w.push(0),
        Event::Started => w.push(1),
        Event::Paused => w.push(2),
        Event::Stopped => w.push(3),
        Event::ScrubDone => w.push(4),
        Event::SpeedChanged(s) => w.extend_from_slice(&[5, (*s == Speed::Still) as u8]),
        Event::Ended => w.push(6),
        Event::Failed(why) => {
            w.push(7);
            put_string(w, why);
        }
    }
}

fn event(r: &mut impl Read) -> io::Result<Event> {
    Ok(match u8_(r)? {
        0 => Event::Ready,
        1 => Event::Started,
        2 => Event::Paused,
        3 => Event::Stopped,
        4 => Event::ScrubDone,
        5 => Event::SpeedChanged(if u8_(r)? != 0 { Speed::Still } else { Speed::Normal }),
        6 => Event::Ended,
        7 => Event::Failed(string(r)?),
        _ => return Err(bad("unknown event")),
    })
}

pub fn write_to_child(w: &mut impl Write, m: &ToChild) -> io::Result<()> {
    let mut b = Vec::new();
    match m {
        ToChild::Open { name, len } => {
            b.push(0);
            put_string(&mut b, name);
            b.extend_from_slice(&len.to_le_bytes());
        }
        ToChild::Step(s) => {
            b.push(1);
            put_step(&mut b, *s);
        }
        ToChild::Data { id, bytes } => {
            b.push(2);
            b.extend_from_slice(&id.to_le_bytes());
            match bytes {
                Some(bytes) => {
                    b.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
                    b.extend_from_slice(bytes);
                }
                None => b.extend_from_slice(&READ_FAILED.to_le_bytes()),
            }
        }
    }
    w.write_all(&b)?;
    w.flush()
}

/// The next message from the Viewer; `None` when the pipe closed between messages.
pub fn read_to_child(r: &mut impl Read) -> io::Result<Option<ToChild>> {
    let tag = match u8_(r) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    };
    Ok(Some(match tag {
        0 => {
            let name = string(r)?;
            ToChild::Open { name, len: u64_(r)? }
        }
        1 => ToChild::Step(step(r)?),
        2 => {
            let id = u32_(r)?;
            let len = u32_(r)?;
            if len == READ_FAILED {
                ToChild::Data { id, bytes: None }
            } else if len > MAX_READ {
                return Err(bad("data too long"));
            } else {
                let mut bytes = vec![0u8; len as usize];
                r.read_exact(&mut bytes)?;
                ToChild::Data { id, bytes: Some(bytes) }
            }
        }
        _ => return Err(bad("unknown message")),
    }))
}

/// Writes a message from the child.
pub fn write_from_child(w: &mut impl Write, m: &FromChild) -> io::Result<()> {
    let mut b = Vec::new();
    match m {
        FromChild::Opened { info, caps } => {
            b.push(0);
            match info.duration {
                Some(d) => {
                    b.push(1);
                    b.extend_from_slice(&nanos(d).to_le_bytes());
                }
                None => b.push(0),
            }
            b.extend_from_slice(&[caps.scrub as u8, caps.mute_first as u8, caps.sound as u8]);
            put_opt_string(&mut b, &info.title);
            put_opt_string(&mut b, &info.artist);
            put_opt_string(&mut b, &info.album);
        }
        FromChild::NotOpened(why) => {
            b.push(1);
            put_string(&mut b, why);
        }
        FromChild::Event(e) => {
            b.push(2);
            put_event(&mut b, e);
        }
        FromChild::Frame { bitmap, clock } => return write_frame(w, bitmap, *clock),
        FromChild::Clock(c) => {
            b.push(4);
            b.extend_from_slice(&nanos(*c).to_le_bytes());
        }
        FromChild::Note(text) => {
            b.push(6);
            put_string(&mut b, text);
        }
        FromChild::Read { id, pos, len } => {
            b.push(5);
            b.extend_from_slice(&id.to_le_bytes());
            b.extend_from_slice(&pos.to_le_bytes());
            b.extend_from_slice(&len.to_le_bytes());
        }
    }
    w.write_all(&b)?;
    w.flush()
}

/// Writes a `Frame`: the pixels go straight from `bitmap` to the pipe, with no copy.
pub fn write_frame(w: &mut impl Write, bitmap: &Bitmap, clock: Duration) -> io::Result<()> {
    let mut b = Vec::with_capacity(17);
    b.push(3);
    b.extend_from_slice(&bitmap.width.to_le_bytes());
    b.extend_from_slice(&bitmap.height.to_le_bytes());
    b.extend_from_slice(&nanos(clock).to_le_bytes());
    w.write_all(&b)?;
    w.write_all(&bitmap.bgrx)?;
    w.flush()
}

/// The next message from the child. A frame is read into `reuse` if it is the right size.
pub fn read_from_child(r: &mut impl Read, reuse: Option<Vec<u8>>) -> io::Result<FromChild> {
    Ok(match u8_(r)? {
        0 => {
            let duration = if u8_(r)? != 0 { Some(Duration::from_nanos(u64_(r)?)) } else { None };
            let caps = Caps { scrub: u8_(r)? != 0, mute_first: u8_(r)? != 0, sound: u8_(r)? != 0 };
            let (title, artist, album) = (opt_string(r)?, opt_string(r)?, opt_string(r)?);
            FromChild::Opened { info: MediaInfo { duration, title, artist, album }, caps }
        }
        1 => FromChild::NotOpened(string(r)?),
        2 => FromChild::Event(event(r)?),
        3 => {
            let mut b = [0u8; 4];
            r.read_exact(&mut b)?;
            let width = i32::from_le_bytes(b);
            r.read_exact(&mut b)?;
            let height = i32::from_le_bytes(b);
            if !(1..=MAX_SIDE).contains(&width) || !(1..=MAX_SIDE).contains(&height) {
                return Err(bad("frame size out of range"));
            }
            let clock = Duration::from_nanos(u64_(r)?);
            let len = width as usize * height as usize * 4;
            let mut bgrx = match reuse {
                Some(v) if v.len() == len => v,
                _ => vec![0u8; len],
            };
            r.read_exact(&mut bgrx)?;
            FromChild::Frame { bitmap: Bitmap { alpha: false, width, height, bgrx }, clock }
        }
        4 => FromChild::Clock(Duration::from_nanos(u64_(r)?)),
        5 => FromChild::Read { id: u32_(r)?, pos: u64_(r)?, len: u32_(r)? },
        6 => FromChild::Note(string(r)?),
        _ => return Err(bad("unknown message")),
    })
}

// ---- the child's side ---------------------------------------------------------------------

/// What wakes the child's loop: a step from the Viewer, or news from the engine.
enum Nudge {
    Step(Step),
    /// The engine has a frame or an event ([`Wake`]).
    News,
    /// A line for the Viewer's trace ([`child_note`]).
    Note(String),
    /// The Viewer's pipe closed, or said something broken: time to go.
    Gone,
}

/// Where [`child_note`] sends, while [`serve`] runs in this process.
static NOTES: Mutex<Option<mpsc::Sender<Nudge>>> = Mutex::new(None);

/// A line for the Viewer's trace and debug log, from anywhere in the player (it has no log of
/// its own). Dropped when no [`serve`] runs.
pub fn child_note(text: &str) {
    if let Some(tx) = NOTES.lock().unwrap_or_else(|p| p.into_inner()).as_ref() {
        let _ = tx.send(Nudge::Note(text.chars().take(MAX_STRING as usize / 4).collect()));
    }
}

/// How often the player says how many frames it has passed on.
const FRAMES_NOTE_EVERY: Duration = Duration::from_secs(2);

/// What the engine calls in the child when it has a frame or an event: wakes [`serve`]'s
/// loop, from any thread. A burst of frames sends one nudge.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// The [`Wake`] for [`serve`]'s loop, and the flag that says a nudge from it waits.
fn waker(tx: mpsc::Sender<Nudge>) -> (Wake, Arc<AtomicBool>) {
    let waiting = Arc::new(AtomicBool::new(false));
    let tx = Mutex::new(tx);
    let w = waiting.clone();
    let wake: Wake = Arc::new(move || {
        if !w.swap(true, Ordering::AcqRel) {
            let _ = tx.lock().unwrap_or_else(|p| p.into_inner()).send(Nudge::News);
        }
    });
    (wake, waiting)
}

/// The Viewer's file, read through the pipe: each read writes a `Read` and waits for its
/// `Data`, which [`serve`]'s reader thread hands back by id.
struct PipeFile<W: Write + Send> {
    out: Arc<Mutex<W>>,
    len: u64,
    next_id: AtomicU32,
    waiting: Waiting,
}

impl<W: Write + Send> ReadAt for PipeFile<W> {
    fn read_at(&self, pos: u64, buf: &mut [u8]) -> io::Result<usize> {
        let mut done = 0;
        while done < buf.len() {
            let want = (buf.len() - done).min(MAX_READ as usize);
            let id = self.next_id.fetch_add(1, Ordering::Relaxed);
            let (tx, rx) = mpsc::channel();
            self.waiting.lock().unwrap_or_else(|p| p.into_inner()).insert(id, tx);
            let sent = write_from_child(
                &mut *self.out.lock().unwrap_or_else(|p| p.into_inner()),
                &FromChild::Read { id, pos: pos + done as u64, len: want as u32 },
            );
            if let Err(e) = sent {
                self.waiting.lock().unwrap_or_else(|p| p.into_inner()).remove(&id);
                return Err(e);
            }
            let bytes = rx.recv().map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))?;
            let Some(bytes) = bytes else { return Err(io::Error::other("the Viewer couldn't read the file")) };
            let n = bytes.len().min(want);
            buf[done..done + n].copy_from_slice(&bytes[..n]);
            done += n;
            if n < want {
                break;
            }
        }
        Ok(done)
    }

    fn len(&self) -> u64 {
        self.len
    }
}

/// The child's loop: reads `Open`, opens the file with `open` (its name and the file through
/// the pipe), says whether that worked, then takes steps and passes on events, frames and the
/// clock until the Viewer goes. `open` gets the [`Wake`] to call when the engine has news.
pub fn serve<R, W>(input: R, output: W, open: impl FnOnce(&str, Arc<dyn ReadAt>, Wake) -> Result<Box<dyn Engine>, String>)
where
    R: Read + Send + 'static,
    W: Write + Send + 'static,
{
    let out = Arc::new(Mutex::new(output));
    let (tx, nudges) = mpsc::channel();
    let (wake, news_waiting) = waker(tx.clone());
    *NOTES.lock().unwrap_or_else(|p| p.into_inner()) = Some(tx.clone());
    let waiting: Waiting = Arc::default();
    let (open_tx, opened) = mpsc::channel();
    {
        let waiting = waiting.clone();
        let reading = crate::threads::spawn("media-steps", move || {
            let mut r = BufReader::new(input);
            let mut open_tx = Some(open_tx);
            loop {
                match read_to_child(&mut r) {
                    Ok(Some(ToChild::Open { name, len })) => {
                        if let Some(o) = open_tx.take() {
                            let _ = o.send((name, len));
                        }
                    }
                    Ok(Some(ToChild::Step(s))) => {
                        let _ = tx.send(Nudge::Step(s));
                    }
                    Ok(Some(ToChild::Data { id, bytes })) => {
                        if let Some(w) = waiting.lock().unwrap_or_else(|p| p.into_inner()).remove(&id) {
                            let _ = w.send(bytes);
                        }
                    }
                    Ok(None) | Err(_) => break,
                }
            }
            // Reads waiting for an answer fail; the loop ends.
            waiting.lock().unwrap_or_else(|p| p.into_inner()).clear();
            let _ = tx.send(Nudge::Gone);
        });
        if reading.is_err() {
            return; // the Viewer sees the pipe close
        }
    }
    let say = |m: &FromChild| write_from_child(&mut *out.lock().unwrap_or_else(|p| p.into_inner()), m).is_ok();
    let Ok((name, len)) = opened.recv() else { return };
    let file: Arc<dyn ReadAt> = Arc::new(PipeFile { out: out.clone(), len, next_id: AtomicU32::new(0), waiting });
    let mut engine = match open(&name, file, wake) {
        Ok(e) => e,
        Err(why) => {
            say(&FromChild::NotOpened(why));
            return;
        }
    };
    if !say(&FromChild::Opened { info: engine.info(), caps: engine.caps() }) {
        return;
    }
    let mut last_frame: Option<Arc<Bitmap>> = None;
    let mut last_count = 0u64;
    let (mut sent_frames, mut noted_frames, mut noted) = (0u64, 0u64, Instant::now());
    let mut last_clock = None;
    let mut clock_sent = Instant::now();
    loop {
        let nudge = nudges.recv_timeout(CLOCK_EVERY);
        news_waiting.store(false, Ordering::Release);
        match nudge {
            Ok(Nudge::Step(s)) => {
                if let Err(why) = engine.run(s) {
                    if !say(&FromChild::Event(Event::Failed(why))) {
                        return;
                    }
                }
            }
            Ok(Nudge::Note(text)) => {
                if !say(&FromChild::Note(text)) {
                    return;
                }
            }
            Ok(Nudge::Gone) | Err(mpsc::RecvTimeoutError::Disconnected) => return,
            Ok(Nudge::News) | Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        for e in engine.events() {
            if !say(&FromChild::Event(e)) {
                return;
            }
        }
        let clock = engine.clock();
        let count = engine.frame_count();
        let new = match count {
            Some(n) => n != last_count,
            None => true,
        };
        if let Some(frame) = engine.frame().filter(|f| new && !last_frame.as_ref().is_some_and(|l| Arc::ptr_eq(l, f))) {
            if write_frame(&mut *out.lock().unwrap_or_else(|p| p.into_inner()), &frame, clock).is_err() {
                return;
            }
            // An engine that counts frames gets its memory back for the next one.
            last_frame = if count.is_some() { None } else { Some(frame) };
            last_count = count.unwrap_or(0);
            sent_frames += 1;
        }
        if sent_frames != noted_frames && noted.elapsed() >= FRAMES_NOTE_EVERY {
            let made = count.map_or(String::new(), |n| format!(" of {n} made"));
            let text = format!("passed on {sent_frames} frames{made} by {:.1} s", clock.as_secs_f64());
            if !say(&FromChild::Note(text)) {
                return;
            }
            noted_frames = sent_frames;
            noted = Instant::now();
        }
        if last_clock != Some(clock) && clock_sent.elapsed() >= CLOCK_EVERY {
            if !say(&FromChild::Clock(clock)) {
                return;
            }
            last_clock = Some(clock);
            clock_sent = Instant::now();
        }
    }
}

// ---- the Viewer's side --------------------------------------------------------------------

/// What the reader thread shares with the [`ChildEngine`].
#[derive(Default)]
struct Latest {
    events: Vec<Event>,
    frame: Option<Arc<Bitmap>>,
    clock: Duration,
}

/// A file played by a child process: the [`Engine`] the Viewer's media preview drives.
pub struct ChildEngine {
    process: Box<dyn Process>,
    to_child: Arc<Mutex<Box<dyn Write + Send>>>,
    latest: Arc<Mutex<Latest>>,
    info: MediaInfo,
    caps: Caps,
}

impl ChildEngine {
    /// Starts playing `file` (named `name`, for its type) in the child behind `pipes`; `wake`
    /// repaints the preview when a frame or an event comes. Waits up to `open_limit` for the
    /// child to open it.
    /// `note` gets the player's [`child_note`] lines.
    pub fn open(pipes: Pipes, name: &str, file: Arc<dyn ReadAt>, wake: Wake, note: fn(&str), open_limit: Duration) -> Result<ChildEngine, String> {
        let Pipes { stdin, stdout, mut process } = pipes;
        let to_child = Arc::new(Mutex::new(stdin));
        let latest = Arc::new(Mutex::new(Latest::default()));
        let (opened_tx, opened) = mpsc::channel();
        let len = file.len();
        {
            let to_child = to_child.clone();
            let latest = latest.clone();
            if crate::threads::spawn("media-replies", move || reader(stdout, file, to_child, latest, opened_tx, wake, note)).is_err() {
                process.end();
                return Err(FAILED.to_string());
            }
        }
        let sent = write_to_child(&mut *to_child.lock().unwrap_or_else(|p| p.into_inner()), &ToChild::Open { name: name.to_string(), len });
        if sent.is_err() {
            process.end();
            return Err(FAILED.to_string());
        }
        match opened.recv_timeout(open_limit) {
            Ok(Ok((info, caps))) => Ok(ChildEngine { process, to_child, latest, info, caps }),
            Ok(Err(why)) => {
                process.end();
                Err(why)
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                process.end();
                Err(TOO_SLOW.to_string())
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                process.end();
                Err(FAILED.to_string())
            }
        }
    }
}

/// The Viewer's reader thread: answers the child's reads from `file`, keeps the newest frame,
/// the clock and the events, and wakes the preview.
fn reader(
    stdout: Box<dyn Read + Send>,
    file: Arc<dyn ReadAt>,
    to_child: Arc<Mutex<Box<dyn Write + Send>>>,
    latest: Arc<Mutex<Latest>>,
    opened: mpsc::Sender<Result<(MediaInfo, Caps), String>>,
    wake: Wake,
    note: fn(&str),
) {
    let mut r = BufReader::with_capacity(1 << 16, stdout);
    let mut opened = Some(opened);
    // Memory for the next frame: the one before the shown one, once the preview let it go.
    let mut spare: Option<Vec<u8>> = None;
    while let Ok(m) = read_from_child(&mut r, spare.take()) {
        match m {
            FromChild::Opened { info, caps } => {
                if let Some(o) = opened.take() {
                    let _ = o.send(Ok((info, caps)));
                }
            }
            FromChild::NotOpened(why) => {
                if let Some(o) = opened.take() {
                    let _ = o.send(Err(why));
                }
                return;
            }
            FromChild::Event(e) => {
                latest.lock().unwrap_or_else(|p| p.into_inner()).events.push(e);
                wake();
            }
            FromChild::Frame { bitmap, clock } => {
                let mut l = latest.lock().unwrap_or_else(|p| p.into_inner());
                let old = l.frame.replace(Arc::new(bitmap));
                l.clock = clock;
                drop(l);
                spare = old.and_then(|f| Arc::try_unwrap(f).ok()).map(|b| b.bgrx);
                wake();
            }
            FromChild::Clock(c) => latest.lock().unwrap_or_else(|p| p.into_inner()).clock = c,
            FromChild::Note(text) => note(&text),
            FromChild::Read { id, pos, len } => {
                let len = len.min(MAX_READ) as usize;
                let mut buf = vec![0u8; len];
                let mut done = 0;
                let bytes = loop {
                    match file.read_at(pos + done as u64, &mut buf[done..]) {
                        Ok(0) => {
                            buf.truncate(done);
                            break Some(buf);
                        }
                        Ok(n) => {
                            done += n;
                            if done == len {
                                break Some(buf);
                            }
                        }
                        Err(_) => break None,
                    }
                };
                let sent = write_to_child(&mut *to_child.lock().unwrap_or_else(|p| p.into_inner()), &ToChild::Data { id, bytes });
                if sent.is_err() {
                    break;
                }
            }
        }
    }
    // The child is gone: before it opened the file, or while it played.
    match opened.take() {
        Some(o) => {
            let _ = o.send(Err(FAILED.to_string()));
        }
        None => {
            latest.lock().unwrap_or_else(|p| p.into_inner()).events.push(Event::Failed(FAILED.to_string()));
            wake();
        }
    }
}

impl ChildEngine {
    /// Has the transport mute before the first start where the file has sound: the Viewer's
    /// test mode (`QLITE_MUTE`), which the player, started by the Helper, doesn't inherit.
    pub fn mute_first(mut self, on: bool) -> Self {
        self.caps.mute_first |= on && self.caps.sound;
        self
    }
}

impl Engine for ChildEngine {
    fn info(&self) -> MediaInfo {
        self.info.clone()
    }

    fn caps(&self) -> Caps {
        self.caps
    }

    fn clock(&self) -> Duration {
        self.latest.lock().unwrap_or_else(|p| p.into_inner()).clock
    }

    fn frame(&self) -> Option<Arc<Bitmap>> {
        self.latest.lock().unwrap_or_else(|p| p.into_inner()).frame.clone()
    }

    fn events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.latest.lock().unwrap_or_else(|p| p.into_inner()).events)
    }

    fn run(&mut self, step: Step) -> Result<(), String> {
        write_to_child(&mut *self.to_child.lock().unwrap_or_else(|p| p.into_inner()), &ToChild::Step(step)).map_err(|_| FAILED.to_string())
    }
}

impl Drop for ChildEngine {
    fn drop(&mut self) {
        self.process.end();
    }
}
