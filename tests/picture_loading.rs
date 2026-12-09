//! Pictures in flowing documents are decoded on a background thread: a view never waits for
//! one, the box is empty until it is ready, and the window is woken then. Its own test binary,
//! because it installs a slow stand-in decoder for the whole process.

mod support;

use std::{
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant},
};

use qlite::documents::{
    self, later,
    platform::{self, Platform, PORTABLE},
    Background, Bitmap, FixedMeasure, Frame, Item, OpenContext, Viewport,
};
use support::TempDir;

const DECODE: Duration = Duration::from_millis(300);
static WAKES: AtomicUsize = AtomicUsize::new(0);

fn install() {
    platform::install(Platform {
        decode_image: |_, max, _| {
            std::thread::sleep(DECODE);
            Ok(Bitmap { alpha: false, width: max.width, height: max.height, bgrx: vec![0; (max.width * max.height * 4) as usize] })
        },
        ..PORTABLE
    });
}

fn bitmaps(f: &Frame) -> usize {
    f.items.iter().filter(|i| matches!(i, Item::Bitmap { .. })).count()
}

fn png(w: u32, h: u32) -> Vec<u8> {
    let mut v = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    v.extend(w.to_be_bytes());
    v.extend(h.to_be_bytes());
    v.extend([8, 2, 0, 0, 0, 0, 0, 0, 0]);
    v
}

fn b64(data: &[u8]) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in data.chunks(3) {
        let v = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            out.push(if i <= c.len() { A[(v >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

#[test]
fn an_email_paints_before_its_pictures_decode_and_wakes_the_window_when_they_have() {
    install();
    let dir = TempDir::new("pic-load");
    let eml = format!(
        "From: Ann <ann@example.com>\r\nSubject: Photo\r\nMIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=\"rel\"\r\n\r\n--rel\r\nContent-Type: text/html\r\n\r\n<p>Look at this</p><img src=\"cid:p@x\">\r\n--rel\r\nContent-Type: image/png\r\nContent-ID: <p@x>\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n--rel--\r\n",
        b64(&png(64, 32))
    );
    let path = dir.join("a.eml");
    std::fs::write(&path, eml).unwrap();
    let wake = || {
        WAKES.fetch_add(1, Ordering::SeqCst);
    };
    let background = Background { spawn: later::on_a_thread, wake };
    let mut doc = documents::open(&path, &OpenContext { background, ..OpenContext::default() });
    let vp = Viewport::new(800, 600);

    let started = Instant::now();
    let f = doc.view(&vp, &FixedMeasure);
    assert!(started.elapsed() < DECODE / 2, "the first view waited for the picture: {:?}", started.elapsed());
    assert!(f.texts().iter().any(|t| t.contains("Look at this")), "{:?}", f.texts());
    assert_eq!(bitmaps(&f), 0, "still decoding");
    let wakes = WAKES.load(Ordering::SeqCst);

    let f = support::view_until(|| doc.view(&vp, &FixedMeasure), |f| bitmaps(f) > 0);
    assert_eq!(bitmaps(&f), 1);
    assert!(WAKES.load(Ordering::SeqCst) > wakes, "the window was woken when the picture was ready");
}
