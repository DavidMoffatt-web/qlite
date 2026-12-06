//! The pipe between a Viewer and its short-lived photo decoder: the wire format, which photos
//! go to a decoder, and the whole conversation with a decoder running on a thread.

use std::{
    io,
    path::Path,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

use qlite::documents::image::{fit_within, Source};
use qlite::documents::{Bitmap, Color, Size};
use qlite::photo_pipe::{
    is_heavy, read_photo, read_reply, read_request, serve, write_photo, write_reply, write_request, ChildPhoto,
    Decoder, Photo, PhotoInput, Pipes, Process, Reply, Request, Timeouts, MAX_PHOTO_BYTES, MAX_SIDE, TOO_SLOW,
};

fn round_trip(reply: Reply) -> Reply {
    let mut buf = Vec::new();
    write_reply(&mut buf, &reply).unwrap();
    read_reply(&mut buf.as_slice()).unwrap()
}

#[test]
fn replies_survive_the_pipe() {
    let size = Reply::Size(Size { width: 4032, height: 3024 });
    assert_eq!(round_trip(size), Reply::Size(Size { width: 4032, height: 3024 }));
    let bitmap = || Bitmap { alpha: false, width: 2, height: 1, bgrx: vec![1, 2, 3, 0, 4, 5, 6, 0] };
    let pixels = Reply::Pixels { bitmap: bitmap(), peak_mb: 221 };
    assert_eq!(round_trip(pixels), Reply::Pixels { bitmap: bitmap(), peak_mb: 221 });
    assert_eq!(round_trip(Reply::Error("no codec".into())), Reply::Error("no codec".into()));
}

#[test]
fn a_decoder_reply_and_the_next_one_read_in_order() {
    let mut buf = Vec::new();
    write_reply(&mut buf, &Reply::Size(Size { width: 3, height: 2 })).unwrap();
    write_reply(&mut buf, &Reply::Error("late".into())).unwrap();
    let mut r = buf.as_slice();
    assert!(matches!(read_reply(&mut r).unwrap(), Reply::Size(_)));
    assert!(matches!(read_reply(&mut r).unwrap(), Reply::Error(_)));
}

#[test]
fn requests_survive_the_pipe_and_a_closed_pipe_ends_the_decoder() {
    let req = Request { max: Size { width: 1200, height: 900 }, bg: Color { r: 30, g: 31, b: 32 } };
    let mut buf = Vec::new();
    write_request(&mut buf, &req).unwrap();
    let mut r = buf.as_slice();
    assert_eq!(read_request(&mut r).unwrap(), Some(req));
    assert_eq!(read_request(&mut r).unwrap(), None);
}

#[test]
fn nonsense_from_the_pipe_is_refused_not_allocated() {
    // A huge size must fail before any pixel buffer is made.
    let mut buf = vec![1u8];
    buf.extend((MAX_SIDE + 1).to_le_bytes());
    buf.extend(10i32.to_le_bytes());
    assert!(read_reply(&mut buf.as_slice()).is_err());
    assert!(read_reply(&mut [9u8].as_slice()).is_err());
    assert!(read_reply(&mut [1u8, 2, 0].as_slice()).is_err(), "cut short");
}

#[test]
fn encoded_photos_survive_the_pipe_and_oversized_ones_are_refused() {
    let mut buf = Vec::new();
    write_photo(&mut buf, b"ftypheic and the rest").unwrap();
    assert_eq!(read_photo(&mut buf.as_slice()).unwrap(), b"ftypheic and the rest");
    let mut huge = (MAX_PHOTO_BYTES + 1).to_le_bytes().to_vec();
    huge.extend([0u8; 16]);
    assert!(read_photo(&mut huge.as_slice()).is_err(), "refused before reading");
    let mut short = 10u32.to_le_bytes().to_vec();
    short.extend([0u8; 3]);
    assert!(read_photo(&mut short.as_slice()).is_err(), "cut short");
}

fn header(brand: &[u8; 4]) -> Vec<u8> {
    let mut h = vec![0, 0, 0, 24];
    h.extend(b"ftyp");
    h.extend(brand);
    h.extend([0u8; 12]);
    h
}

#[test]
fn heif_brands_are_heavy_whatever_the_name_and_nothing_else_is() {
    for brand in [b"heic", b"heix", b"hevc", b"mif1", b"msf1"] {
        assert!(is_heavy(&header(brand)), "{}", String::from_utf8_lossy(brand));
    }
    assert!(is_heavy(&header(b"avif")), "AVIF goes to the decoder process too");
    assert!(!is_heavy(&header(b"isom")), "an MP4 is no photo");
    assert!(!is_heavy(b"\xFF\xD8\xFF\xE0\0\x10JFIF\0\x01\x01"), "JPEG");
    assert!(!is_heavy(b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR"), "PNG");
    assert!(!is_heavy(&header(b"heic")[..11]), "too short to tell");
}

// ---------------------------------------------------------------------------------------------
// A decoder on a thread, speaking over real pipes.

/// A photo of a fixed size that paints itself one colour.
struct Flat(Size);

impl Source for Flat {
    fn size(&self) -> Size {
        self.0
    }
    fn decode(&mut self, max: Size, bg: Color) -> Result<Bitmap, String> {
        let s = fit_within(self.0, max);
        Ok(Bitmap { alpha: false, width: s.width, height: s.height, bgrx: [bg.b, bg.g, bg.r, 0].repeat((s.width * s.height) as usize) })
    }
}

#[derive(Default)]
struct Log {
    spawned: AtomicUsize,
    ended: AtomicUsize,
    /// What each decoder was given: a path, or the bytes it read from stdin.
    inputs: Mutex<Vec<String>>,
}

struct Ends(Arc<Log>);

impl Process for Ends {
    fn end(&mut self) {
        self.0.ended.fetch_add(1, Ordering::SeqCst);
    }
}

/// Starts `serve` on a thread, opening any photo as a 400x300 `Flat`, or failing with "no
/// codec" for a path ending in .bad. `silent` decoders never answer.
fn decoder(log: &Arc<Log>, silent: bool) -> Decoder {
    let log = log.clone();
    let spawn = move |input: &PhotoInput| -> io::Result<Pipes> {
        log.spawned.fetch_add(1, Ordering::SeqCst);
        let (mut child_in, viewer_out) = io::pipe()?;
        let (viewer_in, mut child_out) = io::pipe()?;
        let (input, log2) = (input.clone(), log.clone());
        std::thread::spawn(move || {
            if silent {
                // Holds its end open and says nothing.
                std::thread::sleep(Duration::from_secs(5));
                drop(child_out);
                return;
            }
            serve(
                &input,
                &mut child_in,
                &mut child_out,
                |photo| {
                    let seen = match photo {
                        Photo::File(p) => p.display().to_string(),
                        Photo::Bytes(b) => String::from_utf8_lossy(b).into_owned(),
                    };
                    log2.inputs.lock().unwrap().push(seen.clone());
                    if seen.ends_with(".bad") {
                        return Err("no codec".to_string());
                    }
                    Ok(Box::new(Flat(Size { width: 400, height: 300 })))
                },
                || 215,
            );
        });
        Ok(Pipes { stdin: Box::new(viewer_out), stdout: Box::new(viewer_in), process: Box::new(Ends(log.clone())) })
    };
    let timeouts = Timeouts { open: Duration::from_millis(300), decode: Duration::from_millis(300) };
    Decoder { spawn: Arc::new(spawn), timeouts, on_peak: |mb| assert_eq!(mb, 215) }
}

const BG: Color = Color { r: 1, g: 2, b: 3 };

#[test]
fn a_photo_file_is_measured_then_decoded_by_the_same_decoder() {
    let log = Arc::new(Log::default());
    let mut photo = ChildPhoto::open(decoder(&log, false), Path::new("C:/photos/IMG_1.HEIC")).unwrap();
    assert_eq!(photo.size(), Size { width: 400, height: 300 });
    let bitmap = photo.decode(Size { width: 200, height: 200 }, BG).unwrap();
    assert_eq!((bitmap.width, bitmap.height), (200, 150));
    assert_eq!(&bitmap.bgrx[..4], &[3, 2, 1, 0]);
    assert_eq!(log.spawned.load(Ordering::SeqCst), 1, "the measuring decoder decodes too");
    assert_eq!(log.ended.load(Ordering::SeqCst), 1, "ended once it has replied");
    assert_eq!(*log.inputs.lock().unwrap(), ["C:/photos/IMG_1.HEIC"]);
}

#[test]
fn a_picture_in_memory_reaches_the_decoder_over_its_stdin() {
    let log = Arc::new(Log::default());
    let bytes = header(b"heic").into_iter().chain(b"pixels".repeat(100_000)).collect::<Vec<u8>>();
    let mut photo = ChildPhoto::from_bytes(decoder(&log, false), &bytes).unwrap();
    photo.decode(Size { width: 40, height: 30 }, BG).unwrap();
    assert_eq!(log.inputs.lock().unwrap()[0].len(), bytes.len(), "all 600 KB, more than a pipe holds");
}

#[test]
fn a_resize_starts_a_fresh_decoder_and_each_one_ends() {
    let log = Arc::new(Log::default());
    let mut photo = ChildPhoto::from_bytes(decoder(&log, false), &header(b"heic")).unwrap();
    photo.decode(Size { width: 100, height: 100 }, BG).unwrap();
    let again = photo.decode(Size { width: 800, height: 800 }, BG).unwrap();
    assert_eq!((again.width, again.height), (400, 300), "never enlarged");
    assert_eq!(log.spawned.load(Ordering::SeqCst), 2);
    assert_eq!(log.ended.load(Ordering::SeqCst), 2);
    assert_eq!(log.inputs.lock().unwrap().len(), 2, "the bytes are sent again");
}

#[test]
fn a_decoder_that_cannot_open_the_photo_says_why() {
    let log = Arc::new(Log::default());
    let err = ChildPhoto::open(decoder(&log, false), Path::new("x.bad")).err().unwrap();
    assert_eq!(err, "no codec");
    assert_eq!(log.ended.load(Ordering::SeqCst), 1);
}

#[test]
fn a_silent_decoder_costs_a_timeout_not_a_hang_and_is_ended() {
    let log = Arc::new(Log::default());
    let t = Instant::now();
    let err = ChildPhoto::from_bytes(decoder(&log, true), &[0u8; 1 << 20]).err().unwrap();
    assert_eq!(err, TOO_SLOW);
    assert!(t.elapsed() < Duration::from_secs(2), "the stuck write to its stdin is off this thread");
    assert_eq!(log.ended.load(Ordering::SeqCst), 1);
}

#[test]
fn a_photo_shown_and_closed_before_decoding_ends_its_decoder() {
    let log = Arc::new(Log::default());
    let photo = ChildPhoto::open(decoder(&log, false), Path::new("a.heic")).unwrap();
    drop(photo);
    assert_eq!(log.ended.load(Ordering::SeqCst), 1);
}
