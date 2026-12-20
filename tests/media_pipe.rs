//! The pipe between a Viewer and a media player in a process of its own: the wire format, and
//! the whole conversation with a player running on a thread (the file read through the pipe,
//! steps one way, events, frames and the clock the other).

use std::{
    io,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

use qlite::documents::{
    media::{Caps, Engine, Event, MediaInfo, Speed, Step},
    Bitmap,
};
use qlite::media_pipe::{
    read_from_child, read_to_child, serve, write_from_child, write_to_child, ChildEngine, FromChild, Pipes, Process, ReadAt,
    ToChild, Wake, FAILED, MAX_READ, MAX_SIDE,
};

fn to_child(m: ToChild) -> ToChild {
    let mut buf = Vec::new();
    write_to_child(&mut buf, &m).unwrap();
    read_to_child(&mut buf.as_slice()).unwrap().unwrap()
}

fn from_child(m: FromChild) -> FromChild {
    let mut buf = Vec::new();
    write_from_child(&mut buf, &m).unwrap();
    read_from_child(&mut buf.as_slice(), None).unwrap()
}

#[test]
fn messages_survive_the_pipe() {
    for m in [
        ToChild::Open { name: "holiday clip.wmv".into(), len: 123_456_789 },
        ToChild::Step(Step::Start(Some(Duration::from_millis(1500)))),
        ToChild::Step(Step::Start(None)),
        ToChild::Step(Step::Pause),
        ToChild::Step(Step::Speed(Speed::Still)),
        ToChild::Step(Step::Mute),
        ToChild::Step(Step::Volume(37)),
        ToChild::Data { id: 9, bytes: Some(b"ASF header".to_vec()) },
        ToChild::Data { id: 10, bytes: None },
    ] {
        let copy = format!("{m:?}");
        assert_eq!(format!("{:?}", to_child(m)), copy);
    }
    let info = MediaInfo { duration: Some(Duration::from_secs(61)), title: Some("Clip".into()), artist: None, album: Some("Ä".into()) };
    let caps = Caps { scrub: true, mute_first: false, sound: true };
    let bitmap = Bitmap { alpha: false, width: 2, height: 1, bgrx: vec![1, 2, 3, 0, 4, 5, 6, 0] };
    for m in [
        FromChild::Opened { info, caps },
        FromChild::NotOpened("no decoder".into()),
        FromChild::Event(Event::SpeedChanged(Speed::Still)),
        FromChild::Event(Event::Failed("gone".into())),
        FromChild::Event(Event::Ended),
        FromChild::Frame { bitmap, clock: Duration::from_millis(40) },
        FromChild::Clock(Duration::from_millis(250)),
        FromChild::Read { id: 3, pos: 1 << 33, len: 65536 },
        FromChild::Note("video WMV3 320x240".into()),
    ] {
        let copy = format!("{m:?}");
        assert_eq!(format!("{:?}", from_child(m)), copy);
    }
    assert!(read_to_child(&mut [].as_slice()).unwrap().is_none(), "a closed pipe ends the child");
}

#[test]
fn nonsense_from_the_pipe_is_refused_not_allocated() {
    let mut frame = vec![3u8];
    frame.extend((MAX_SIDE + 1).to_le_bytes());
    frame.extend(10i32.to_le_bytes());
    assert!(read_from_child(&mut frame.as_slice(), None).is_err());
    let mut data = vec![2u8];
    data.extend(1u32.to_le_bytes());
    data.extend((MAX_READ + 1).to_le_bytes());
    assert!(read_to_child(&mut data.as_slice()).is_err());
    assert!(read_from_child(&mut [9u8].as_slice(), None).is_err());
    assert!(read_to_child(&mut [1u8, 9].as_slice()).is_err(), "unknown step");
}

// ---------------------------------------------------------------------------------------------
// A player on a thread, speaking over real pipes.

/// A file in memory.
struct Bytes(Vec<u8>);

impl ReadAt for Bytes {
    fn read_at(&self, pos: u64, buf: &mut [u8]) -> io::Result<usize> {
        let start = (pos as usize).min(self.0.len());
        let n = buf.len().min(self.0.len() - start);
        buf[..n].copy_from_slice(&self.0[start..start + n]);
        Ok(n)
    }
    fn len(&self) -> u64 {
        self.0.len() as u64
    }
}

/// A stand-in player: on Start it reports Started, shows a frame painted with the first byte
/// of the file and moves its clock on a second; on Pause it reports Paused.
struct Fake {
    first_byte: u8,
    clock: Mutex<Duration>,
    frame: Mutex<Option<Arc<Bitmap>>>,
    events: Mutex<Vec<Event>>,
    wake: Wake,
}

impl Engine for Fake {
    fn info(&self) -> MediaInfo {
        MediaInfo { duration: Some(Duration::from_secs(10)), title: Some("fake".into()), ..MediaInfo::default() }
    }
    fn caps(&self) -> Caps {
        Caps { scrub: true, mute_first: false, sound: false }
    }
    fn clock(&self) -> Duration {
        *self.clock.lock().unwrap()
    }
    fn frame(&self) -> Option<Arc<Bitmap>> {
        self.frame.lock().unwrap().clone()
    }
    fn events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events.lock().unwrap())
    }
    fn run(&mut self, step: Step) -> Result<(), String> {
        match step {
            Step::Start(_) => {
                *self.clock.lock().unwrap() += Duration::from_secs(1);
                let b = self.first_byte;
                *self.frame.lock().unwrap() = Some(Arc::new(Bitmap { alpha: false, width: 3, height: 2, bgrx: [b, b, b, 0].repeat(6) }));
                self.events.lock().unwrap().push(Event::Started);
            }
            Step::Pause => self.events.lock().unwrap().push(Event::Paused),
            Step::Volume(_) => return Err("no volume here".into()),
            _ => {}
        }
        (self.wake)();
        Ok(())
    }
}

#[derive(Default)]
struct Log {
    ended: AtomicUsize,
    /// What the child read of the file, and the name it was given.
    seen: Mutex<Vec<String>>,
}

struct Ends(Arc<Log>);

impl Process for Ends {
    fn end(&mut self) {
        self.0.ended.fetch_add(1, Ordering::SeqCst);
    }
}

/// Starts `serve` on a thread. A name ending in .bad fails to open.
fn child(log: &Arc<Log>) -> Pipes {
    let (child_in, viewer_out) = io::pipe().unwrap();
    let (viewer_in, child_out) = io::pipe().unwrap();
    let log2 = log.clone();
    std::thread::spawn(move || {
        serve(child_in, child_out, |name, file, wake| {
            // Reads across more than one piece, as a decoder does.
            let mut head = vec![0u8; MAX_READ as usize + 10];
            let n = file.read_at(0, &mut head).map_err(|e| e.to_string())?;
            log2.seen.lock().unwrap().push(format!("{name} {n} of {}", file.len()));
            if name.ends_with(".bad") {
                return Err("no decoder for this".into());
            }
            let fake = Box::new(Fake {
                first_byte: head[0],
                clock: Mutex::new(Duration::ZERO),
                frame: Mutex::new(None),
                events: Mutex::new(vec![Event::Ready]),
                wake: wake.clone(),
            });
            wake();
            Ok(fake)
        });
    });
    Pipes { stdin: Box::new(viewer_out), stdout: Box::new(viewer_in), process: Box::new(Ends(log.clone())) }
}

fn file() -> Arc<dyn ReadAt> {
    let mut bytes = vec![7u8; MAX_READ as usize + 100];
    bytes[0] = 42;
    Arc::new(Bytes(bytes))
}

fn no_wake() -> Wake {
    Arc::new(|| {})
}

/// Waits until `f` gives something, or a second passes.
fn soon<T>(mut f: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(start.elapsed() < Duration::from_secs(2), "nothing came");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_file_plays_in_the_child_reading_through_the_pipe() {
    let log = Arc::new(Log::default());
    let woken = Arc::new(AtomicUsize::new(0));
    let w = woken.clone();
    let wake: Wake = Arc::new(move || {
        w.fetch_add(1, Ordering::SeqCst);
    });
    let mut engine = ChildEngine::open(child(&log), "clip.wmv", file(), wake, |_| {}, Duration::from_secs(2)).unwrap();
    assert_eq!(engine.info().title.as_deref(), Some("fake"));
    assert!(engine.caps().scrub);
    assert_eq!(*log.seen.lock().unwrap(), [format!("clip.wmv {} of {}", MAX_READ + 10, MAX_READ + 100)], "two pieces, all read");
    assert_eq!(soon(|| Some(engine.events()).filter(|e| !e.is_empty())), [Event::Ready]);

    engine.run(Step::Start(None)).unwrap();
    let frame = soon(|| engine.frame());
    assert_eq!((frame.width, frame.height), (3, 2));
    assert_eq!(&frame.bgrx[..4], &[42, 42, 42, 0], "painted from the file's first byte");
    assert_eq!(soon(|| Some(engine.events()).filter(|e| !e.is_empty())), [Event::Started]);
    assert_eq!(engine.clock(), Duration::from_secs(1), "the clock comes with the frame");
    assert!(woken.load(Ordering::SeqCst) >= 2, "the preview is woken for the frame and the event");

    // A step the player refuses comes back as a failure event.
    engine.run(Step::Volume(10)).unwrap();
    assert_eq!(soon(|| Some(engine.events()).filter(|e| !e.is_empty())), [Event::Failed("no volume here".into())]);

    drop(engine);
    assert_eq!(log.ended.load(Ordering::SeqCst), 1, "the child ends with the preview");
}

#[test]
fn a_file_the_child_cant_open_says_why_and_ends_it() {
    let log = Arc::new(Log::default());
    let err = ChildEngine::open(child(&log), "clip.bad", file(), no_wake(), |_| {}, Duration::from_secs(2)).err().unwrap();
    assert_eq!(err, "no decoder for this");
    assert_eq!(log.ended.load(Ordering::SeqCst), 1);
}

#[test]
fn a_child_that_goes_away_while_playing_is_a_failure_the_preview_sees() {
    let log = Arc::new(Log::default());
    let (child_in, viewer_out) = io::pipe().unwrap();
    let (viewer_in, child_out) = io::pipe().unwrap();
    // Opens, then its whole process ends: the pipes close.
    std::thread::spawn(move || {
        let mut r = io::BufReader::new(child_in);
        let _ = read_to_child(&mut r);
        let mut w = child_out;
        write_from_child(&mut w, &FromChild::Opened { info: MediaInfo::default(), caps: Caps::default() }).unwrap();
        std::thread::sleep(Duration::from_millis(30));
    });
    let pipes = Pipes { stdin: Box::new(viewer_out), stdout: Box::new(viewer_in), process: Box::new(Ends(log.clone())) };
    let mut engine = ChildEngine::open(pipes, "clip.wmv", file(), no_wake(), |_| {}, Duration::from_secs(2)).unwrap();
    assert_eq!(soon(|| Some(engine.events()).filter(|e| !e.is_empty())), [Event::Failed(FAILED.into())]);
}

#[test]
fn a_child_that_never_answers_costs_the_open_limit_not_a_hang() {
    let log = Arc::new(Log::default());
    let (_child_in, viewer_out) = io::pipe().unwrap();
    let (viewer_in, child_out) = io::pipe().unwrap();
    let pipes = Pipes { stdin: Box::new(viewer_out), stdout: Box::new(viewer_in), process: Box::new(Ends(log.clone())) };
    let start = Instant::now();
    let err = ChildEngine::open(pipes, "clip.wmv", file(), no_wake(), |_| {}, Duration::from_millis(200)).err().unwrap();
    assert_eq!(err, qlite::media_pipe::TOO_SLOW);
    assert!(start.elapsed() < Duration::from_secs(1));
    assert_eq!(log.ended.load(Ordering::SeqCst), 1);
    drop(child_out);
}
