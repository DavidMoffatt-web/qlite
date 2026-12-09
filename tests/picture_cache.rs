//! The picture cache flowing documents and slides share: one copy per size and background,
//! each decoded once, and copies off screen dropped past the budget. Its own test binary,
//! because it installs a counting stand-in decoder for the whole process.

use std::{
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant},
};

use qlite::documents::{
    pictures::{Picture, Pictures, BUDGET_BYTES},
    platform::{self, Platform, PORTABLE},
    Bitmap, Color, Size,
};

static DECODES: AtomicUsize = AtomicUsize::new(0);

fn install() {
    platform::install(Platform {
        decode_image: |_, max, bg| {
            DECODES.fetch_add(1, Ordering::SeqCst);
            let px = [bg.b, bg.g, bg.r, 0];
            Ok(Bitmap { alpha: false, width: max.width, height: max.height, bgrx: px.repeat((max.width * max.height) as usize) })
        },
        ..PORTABLE
    });
}

fn size(w: i32, h: i32) -> Size {
    Size { width: w, height: h }
}

fn bytes() -> Option<Vec<u8>> {
    Some(b"FAKEIMG".to_vec())
}

/// `name` at `size` on `bg`, once its decode is done.
fn ready(p: &mut Pictures, name: &str, size: Size, bg: Color) -> std::sync::Arc<Bitmap> {
    let started = Instant::now();
    loop {
        match p.get(name, size, bg, bytes) {
            Picture::Ready(b) => return b,
            Picture::Failed => panic!("{name} failed"),
            Picture::Loading => {}
        }
        assert!(started.elapsed() < Duration::from_secs(5), "{name} never decoded");
        std::thread::sleep(Duration::from_millis(2));
    }
}

// One test, so the decode count is not shared with another test running alongside.
#[test]
fn copies_are_kept_per_size_and_background_and_dropped_past_the_budget() {
    install();

    // One picture shown at two sizes in the same view (a logo used twice) settles after one
    // decode per size instead of each size pushing the other out.
    let mut p = Pictures::new(qlite::documents::Background::INLINE);
    let (small, big) = (size(40, 20), size(400, 200));
    let before = DECODES.load(Ordering::SeqCst);
    let a = ready(&mut p, "logo", small, Color::WHITE);
    let b = ready(&mut p, "logo", big, Color::WHITE);
    p.end_view();
    for _ in 0..20 {
        let (a2, b2) = (ready(&mut p, "logo", small, Color::WHITE), ready(&mut p, "logo", big, Color::WHITE));
        assert!(std::sync::Arc::ptr_eq(&a, &a2) && std::sync::Arc::ptr_eq(&b, &b2), "decoded again");
        p.end_view();
    }
    assert_eq!(DECODES.load(Ordering::SeqCst) - before, 2);
    assert_eq!((a.width, b.width), (40, 400), "each copy at its own size: painted without a stretch");

    // On another paper (dark mode, another slide's background) it is decoded again, with its
    // see-through parts over that colour.
    let dark = Color::hex(0x1E1E1E);
    let d = ready(&mut p, "logo", small, dark);
    assert_eq!(&d.bgrx[..3], &[0x1E, 0x1E, 0x1E]);
    assert_eq!(&ready(&mut p, "logo", small, Color::WHITE).bgrx[..3], &[0xFF, 0xFF, 0xFF], "the white copy is kept");
    assert_eq!(DECODES.load(Ordering::SeqCst) - before, 3);

    // A picture that can't be read fails at every size, without asking for its bytes again.
    assert!(matches!(p.get("gone", small, Color::WHITE, || None), Picture::Failed));
    assert!(matches!(p.get("gone", big, Color::WHITE, || panic!("asked again")), Picture::Failed));

    // Pictures off screen are dropped, those seen longest ago first, once all of them pass the
    // budget; the ones the current view uses stay even when they alone are over it.
    let mut p = Pictures::new(qlite::documents::Background::INLINE);
    let photo = size(512, 512); // 1 MB each
    let names: Vec<String> = (0..8).map(|i| format!("photo{i}")).collect();
    for n in &names {
        ready(&mut p, n, photo, Color::WHITE);
    }
    p.end_view();
    assert_eq!(p.bytes(), 8 << 20, "all used by the view that asked: none dropped");

    // One picture a view, as when scrolling down: the last four fit the budget.
    let mut p = Pictures::new(qlite::documents::Background::INLINE);
    for n in &names {
        ready(&mut p, n, photo, Color::WHITE);
        p.end_view();
    }
    assert!(p.bytes() <= BUDGET_BYTES, "{} bytes kept", p.bytes());
    let before = DECODES.load(Ordering::SeqCst);
    for n in &names[4..] {
        ready(&mut p, n, photo, Color::WHITE);
    }
    assert_eq!(DECODES.load(Ordering::SeqCst), before, "the newest are kept");
    ready(&mut p, &names[0], photo, Color::WHITE);
    assert_eq!(DECODES.load(Ordering::SeqCst), before + 1, "the oldest was dropped and decodes again");
}
