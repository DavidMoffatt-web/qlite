//! Opening a file from an archive's listing: it is copied to a temporary file, previewed in
//! the listing's place with a Back button, and the copy is deleted again on Back.

mod support;

use std::io::Write;

use qlite::documents::{self, Document, FixedMeasure, Item, OpenContext, Viewport};
use support::TempDir;

const BACK: &str = "\u{2039}  Back to the archive";

fn open(p: &std::path::Path) -> Box<dyn Document> {
    documents::open(p, &OpenContext { host: documents::Host::INLINE, ..OpenContext::default() })
}

fn vp() -> Viewport {
    Viewport::new(600, 2000)
}

fn texts(doc: &mut Box<dyn Document>) -> Vec<String> {
    doc.view(&vp(), &FixedMeasure).texts().into_iter().map(str::to_string).collect()
}

/// Where the text `name` is drawn, to click on it.
fn spot(doc: &mut Box<dyn Document>, name: &str) -> (i32, i32) {
    let f = doc.view(&vp(), &FixedMeasure);
    f.items
        .iter()
        .find_map(|i| match i {
            Item::Text { rect, text, .. } if text == name => Some((rect.x + 2, rect.y + rect.h / 2)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{name} not shown: {:?}", f.texts()))
}

fn click(doc: &mut Box<dyn Document>, name: &str) -> Option<Viewport> {
    let (x, y) = spot(doc, name);
    doc.click(&vp(), &FixedMeasure, x, y)
}

/// Copies of `name` in this process's temporary folders.
fn copies(name: &str) -> usize {
    let prefix = format!("qlite-archive-{}-", std::process::id());
    let mut n = 0;
    for d in std::fs::read_dir(std::env::temp_dir()).unwrap().flatten() {
        if !d.file_name().to_string_lossy().starts_with(&prefix) {
            continue;
        }
        for sub in std::fs::read_dir(d.path()).into_iter().flatten().flatten() {
            n += usize::from(sub.path().join(name).exists());
        }
    }
    n
}

/// Opens `inner` from the listing, checks its text shows, goes back, and checks the copy is gone.
fn opens_and_comes_back(doc: &mut Box<dyn Document>, kind: &str, inner: &str, shows: &str) {
    assert_eq!(doc.kind(), kind);
    assert!(click(doc, inner).is_some(), "a click on a file repaints");
    assert_eq!(doc.kind(), "text", "{:?}", texts(doc));
    let t = texts(doc);
    assert!(t.iter().any(|s| s.contains(shows)), "{t:?}");
    assert!(t.iter().any(|s| s == BACK), "{t:?}");
    assert_eq!(copies(inner), 1, "copied out once");
    assert!(click(doc, BACK).is_some());
    assert_eq!(doc.kind(), kind, "back in the listing");
    assert!(texts(doc).iter().any(|s| s == inner));
    assert_eq!(copies(inner), 0, "the copy is deleted on Back");
}

#[test]
fn a_file_in_a_zip_opens_in_place_and_back_returns_to_the_listing() {
    let dir = TempDir::new("inside-zip");
    let p = dir.join("bundle.zip");
    let mut z = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
    let opts = zip::write::SimpleFileOptions::default();
    z.start_file("docs/zip-deflated.txt", opts.compression_method(zip::CompressionMethod::Deflated)).unwrap();
    z.write_all("hello from the zip\n".repeat(50).as_bytes()).unwrap();
    z.start_file("zip-stored.txt", opts.compression_method(zip::CompressionMethod::Stored)).unwrap();
    z.write_all(b"stored as is\n").unwrap();
    z.finish().unwrap();
    let mut doc = open(&p);
    opens_and_comes_back(&mut doc, "zip", "zip-deflated.txt", "hello from the zip");
    opens_and_comes_back(&mut doc, "zip", "zip-stored.txt", "stored as is");
}

#[test]
fn the_copy_is_deleted_when_the_preview_closes() {
    let dir = TempDir::new("inside-drop");
    let p = dir.join("bundle.zip");
    let mut z = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
    z.start_file("left-open.txt", zip::write::SimpleFileOptions::default()).unwrap();
    z.write_all(b"still open\n").unwrap();
    z.finish().unwrap();
    let mut doc = open(&p);
    click(&mut doc, "left-open.txt");
    assert_eq!(copies("left-open.txt"), 1);
    drop(doc);
    assert_eq!(copies("left-open.txt"), 0);
}

/// Where this process's copy of `name` is.
fn copy_of(name: &str) -> std::path::PathBuf {
    let prefix = format!("qlite-archive-{}-", std::process::id());
    let own = std::fs::read_dir(std::env::temp_dir()).unwrap().flatten().filter(|d| d.file_name().to_string_lossy().starts_with(&prefix));
    let mut copies = own.flat_map(|d| std::fs::read_dir(d.path()).into_iter().flatten().flatten()).map(|sub| sub.path().join(name));
    copies.find(|p| p.exists()).unwrap_or_else(|| panic!("no copy of {name}"))
}

/// Windows can't delete a copy that is still in use, as a video's is while its player closes.
/// A folder in the copy's place, which can't be deleted as a file either, stands in for it.
#[test]
fn a_copy_in_use_as_the_preview_closes_is_deleted_by_a_later_try() {
    let dir = TempDir::new("inside-in-use");
    let p = dir.join("bundle.zip");
    let mut z = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
    z.start_file("in-use.txt", zip::write::SimpleFileOptions::default()).unwrap();
    z.write_all(b"playing\n").unwrap();
    z.finish().unwrap();
    let mut doc = open(&p);
    click(&mut doc, "in-use.txt");
    let copy = copy_of("in-use.txt");
    std::fs::remove_file(&copy).unwrap();
    std::fs::create_dir(&copy).unwrap();
    drop(doc);
    documents::listing::delete_leftovers();
    assert!(copy.exists(), "still in use");
    std::fs::remove_dir(&copy).unwrap();
    std::fs::write(&copy, b"playing\n").unwrap();
    documents::listing::delete_leftovers();
    let own = copy.parent().unwrap().parent().unwrap();
    assert!(!own.exists(), "the copy, its folder and the preview's folder are gone");
}

#[test]
fn an_encrypted_zip_entry_opens_as_a_card_saying_so() {
    let dir = TempDir::new("inside-locked");
    let p = dir.join("locked.zip");
    let mut z = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
    z.start_file("locked-note.txt", zip::write::SimpleFileOptions::default()).unwrap();
    z.write_all(b"secret").unwrap();
    z.finish().unwrap();
    // Mark it encrypted (general purpose flag bit 0) in the central directory.
    let mut b = std::fs::read(&p).unwrap();
    let at = b.windows(4).position(|w| w == [0x50, 0x4b, 0x01, 0x02]).unwrap();
    b[at + 8] |= 1;
    std::fs::write(&p, b).unwrap();
    let mut doc = open(&p);
    click(&mut doc, "locked-note.txt");
    let t = texts(&mut doc);
    assert!(t.iter().any(|s| s.contains("encrypted")), "{t:?}");
    assert!(t.iter().any(|s| s == BACK), "{t:?}");
    assert_eq!(copies("locked-note.txt"), 0, "nothing left behind");
}

fn tar_header(name: &str, size: u64) -> [u8; 512] {
    let mut h = [0u8; 512];
    h[..name.len()].copy_from_slice(name.as_bytes());
    h[100..108].copy_from_slice(b"0000644\0");
    h[124..136].copy_from_slice(format!("{size:011o}\0").as_bytes());
    h[136..148].copy_from_slice(b"14000000000\0");
    h[148..156].copy_from_slice(b"        ");
    h[156] = b'0';
    h[257..263].copy_from_slice(b"ustar\0");
    let sum: u32 = h.iter().map(|&c| u32::from(c)).sum();
    h[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    h
}

fn tar(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut t = Vec::new();
    for (name, data) in files {
        t.extend_from_slice(&tar_header(name, data.len() as u64));
        t.extend_from_slice(data);
        t.resize(t.len().div_ceil(512) * 512, 0);
    }
    t.extend_from_slice(&[0u8; 1024]);
    t
}

#[test]
fn files_in_tars_and_compressed_tars_open() {
    let dir = TempDir::new("inside-tar");
    let first = vec![b'x'; 3000];
    let data = tar(&[("proj/first.bin", &first), ("proj/tar-inner.txt", b"from the tar\n")]);
    let p = dir.join("src.tar");
    std::fs::write(&p, &data).unwrap();
    opens_and_comes_back(&mut open(&p), "tar", "tar-inner.txt", "from the tar");

    let data = tar(&[("proj/first.bin", &first), ("proj/tgz-inner.txt", b"from the tgz\n")]);
    let gz = dir.join("src.tgz");
    let mut e = flate2::write::GzEncoder::new(std::fs::File::create(&gz).unwrap(), flate2::Compression::default());
    e.write_all(&data).unwrap();
    e.finish().unwrap();
    opens_and_comes_back(&mut open(&gz), "tar", "tgz-inner.txt", "from the tgz");
}

#[test]
fn a_file_too_large_to_copy_out_says_so() {
    let dir = TempDir::new("inside-huge");
    // The header claims 300 MB; the data isn't there, and isn't read.
    let mut t = tar_header("huge-file.txt", 300 << 20).to_vec();
    t.extend_from_slice(&[0u8; 1024]);
    let p = dir.join("huge.tar");
    std::fs::write(&p, t).unwrap();
    let mut doc = open(&p);
    click(&mut doc, "huge-file.txt");
    let t = texts(&mut doc);
    assert!(t.iter().any(|s| s.contains("Too large to preview from inside the archive")), "{t:?}");
    assert_eq!(copies("huge-file.txt"), 0);
}

#[test]
fn a_file_in_a_7z_opens() {
    let dir = TempDir::new("inside-7z");
    let p = dir.join("pack.7z");
    let mut w = sevenz_rust2::ArchiveWriter::create(&p).unwrap();
    w.push_archive_entry(sevenz_rust2::ArchiveEntry::new_file("a-first.txt"), Some(&vec![b'a'; 4000][..])).unwrap();
    w.push_archive_entry(sevenz_rust2::ArchiveEntry::new_file("sevenz-inner.txt"), Some(&b"from the 7z\n"[..])).unwrap();
    w.push_archive_entry(sevenz_rust2::ArchiveEntry::new_file("z-last.txt"), Some(&b"last"[..])).unwrap();
    w.finish().unwrap();
    opens_and_comes_back(&mut open(&p), "7z", "sevenz-inner.txt", "from the 7z");
}

#[test]
fn a_file_on_an_iso_opens() {
    const S: usize = 2048;
    fn record(name: &[u8], extent: u32, size: u32, dir: bool) -> Vec<u8> {
        let mut r = vec![0u8; 33];
        r[2..6].copy_from_slice(&extent.to_le_bytes());
        r[10..14].copy_from_slice(&size.to_le_bytes());
        r[25] = if dir { 2 } else { 0 };
        r[32] = name.len() as u8;
        r.extend_from_slice(name);
        if r.len() % 2 == 1 {
            r.push(0);
        }
        r[0] = r.len() as u8;
        r
    }
    let body = b"from the disc\n";
    let mut img = vec![0u8; 24 * S];
    let mut root = record(&[0], 20, S as u32, true);
    root.extend(record(&[1], 20, S as u32, true));
    root.extend(record(b"ISO-INNER.TXT;1", 22, body.len() as u32, false));
    img[20 * S..20 * S + root.len()].copy_from_slice(&root);
    img[22 * S..22 * S + body.len()].copy_from_slice(body);
    img[16 * S] = 1;
    img[16 * S + 1..16 * S + 6].copy_from_slice(b"CD001");
    img[16 * S + 156..16 * S + 190].copy_from_slice(&record(&[0], 20, S as u32, true)[..34]);
    img[17 * S] = 255;
    img[17 * S + 1..17 * S + 6].copy_from_slice(b"CD001");
    let dir = TempDir::new("inside-iso");
    let p = dir.join("disc.iso");
    std::fs::write(&p, img).unwrap();
    opens_and_comes_back(&mut open(&p), "iso", "ISO-INNER.TXT", "from the disc");
}

#[test]
fn a_single_compressed_file_opens() {
    let dir = TempDir::new("inside-gz");
    // Not text, so it lists as the one file inside rather than opening as text.
    let mut data = vec![0u8, 1, 2, 3, 0xFF, 0xFE];
    data.extend(std::iter::repeat_n(0u8, 2000));
    let p = dir.join("blob-inner.bin.gz");
    let mut e = flate2::write::GzEncoder::new(std::fs::File::create(&p).unwrap(), flate2::Compression::default());
    e.write_all(&data).unwrap();
    e.finish().unwrap();
    let mut doc = open(&p);
    assert_eq!(doc.kind(), "compressed");
    assert!(click(&mut doc, "blob-inner.bin").is_some(), "{:?}", texts(&mut doc));
    let t = texts(&mut doc);
    assert!(t.iter().any(|s| s == BACK), "{t:?}");
    assert!(t.iter().any(|s| s == "blob-inner.bin"), "a File card under the file's own name: {t:?}");
    assert_eq!(copies("blob-inner.bin"), 1);
    click(&mut doc, BACK);
    assert_eq!(copies("blob-inner.bin"), 0);
}

#[test]
fn a_name_windows_cannot_create_is_copied_under_a_safe_one() {
    let dir = TempDir::new("inside-con");
    let p = dir.join("odd.zip");
    let mut z = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
    z.start_file("CON.txt", zip::write::SimpleFileOptions::default()).unwrap();
    z.write_all(b"device name\n").unwrap();
    z.finish().unwrap();
    let mut doc = open(&p);
    click(&mut doc, "CON.txt");
    assert!(texts(&mut doc).iter().any(|s| s.contains("device name")));
    assert_eq!(copies("_CON.txt"), 1);
}

#[test]
fn rows_that_open_or_fold_on_a_click_say_so_for_the_mouse() {
    let dir = TempDir::new("inside-pointer");
    let p = dir.join("bundle.zip");
    let mut z = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
    z.start_file("docs/pointer-note.txt", zip::write::SimpleFileOptions::default()).unwrap();
    z.write_all(b"x").unwrap();
    z.finish().unwrap();
    let mut doc = open(&p);
    for name in ["docs", "pointer-note.txt"] {
        let (x, y) = spot(&mut doc, name);
        assert!(doc.clickable_at(&vp(), &FixedMeasure, x, y), "{name}");
    }
    let (x, y) = spot(&mut doc, "1 file in 1 folder, 1 byte");
    assert!(!doc.clickable_at(&vp(), &FixedMeasure, x, y), "the summary line");
    click(&mut doc, "pointer-note.txt");
    let (x, y) = spot(&mut doc, BACK);
    assert!(doc.clickable_at(&vp(), &FixedMeasure, x, y), "the Back button");
}

// ---------------------------------------------------------------------------------------------
// In a window: what a file does alone, it does when opened from an archive.

use qlite::{
    documents::{
        media::{layout, Step},
        platform::{Platform, PORTABLE},
        Host,
    },
    preview::{Click, Press},
    settings::Settings,
    shown::{Pin, ShownFile},
};
use support::{media_engine::SimEngine, write_xlsx, write_zip, Cell::*};

const SIZE: (i32, i32) = (900, 700);

fn deck(dir: &TempDir, slides: usize) -> Vec<u8> {
    let p = dir.join("made.odp");
    let pages = "<draw:page/>".repeat(slides);
    let content = format!(
        r#"<office:document-content xmlns:office="o" xmlns:draw="d"><office:body><office:presentation>{pages}</office:presentation></office:body></office:document-content>"#
    );
    write_zip(&p, &[("mimetype", b"application/vnd.oasis.opendocument.presentation"), ("content.xml", content.as_bytes())]);
    std::fs::read(&p).unwrap()
}

fn long_sheet(dir: &TempDir) -> Vec<u8> {
    let p = dir.join("made.xlsx");
    let rows = |n: usize| (0..n).map(|r| vec![N(r as f64), S("text")]).collect::<Vec<_>>();
    write_xlsx(&p, &[("Short", rows(3)), ("Long", rows(700))]);
    std::fs::read(&p).unwrap()
}

fn shown(p: &std::path::Path) -> ShownFile {
    let mut s = ShownFile::open(p, OpenContext { host: Host::INLINE, max_rows: 300, ..OpenContext::default() }, false);
    s.preview_mut().set_thumbnails(true);
    s
}

fn paint(s: &mut ShownFile) -> Vec<String> {
    s.preview_mut().paint(SIZE.0, SIZE.1, &FixedMeasure);
    s.preview_mut().paint(SIZE.0, SIZE.1, &FixedMeasure).0.texts().into_iter().map(str::to_string).collect()
}

/// Presses on the text that starts with `name`, as the window does.
fn press(s: &mut ShownFile, name: &str) -> Press {
    paint(s);
    let (f, _) = s.preview_mut().paint(SIZE.0, SIZE.1, &FixedMeasure);
    let (x, y) = f
        .items
        .iter()
        .find_map(|i| match i {
            Item::Text { rect, text, .. } if text.starts_with(name) => Some((rect.x + rect.w.min(20) / 2, rect.y + rect.h / 2)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{name} not shown: {:?}", f.texts()));
    let press = s.preview_mut().press(x, y, Click::Plain, &FixedMeasure);
    s.preview_mut().release();
    press
}

#[test]
fn slides_in_an_archive_have_thumbnails_a_page_count_and_the_saved_view() {
    let dir = TempDir::new("inside-deck");
    let p = dir.join("bundle.zip");
    write_zip(&p, &[("talks/deck-a.odp", &deck(&dir, 5)), ("notes.txt", b"hi")]);
    let mut settings = Settings::default();
    let other = settings.view_mode("pptx").other();
    settings.set_view_mode("pptx", other);
    let mut s = shown(&p).with_settings(settings, None);
    paint(&mut s);
    assert_eq!(press(&mut s, "deck-a.odp"), Press::NewFront);
    s.apply_view_settings();
    assert_eq!(s.preview().viewport().mode, other);
    // The page itself first, as for a file alone; its thumbnails in the next paint.
    s.preview_mut().paint(SIZE.0, SIZE.1, &FixedMeasure);
    assert_eq!(s.preview().repaint(), qlite::documents::thumb_pacing::Repaint::Now);
    paint(&mut s);
    assert_eq!(s.preview().document().page_count(), Some(5));
    assert!(s.preview().strip_width() > 0);
    assert_eq!(press(&mut s, BACK), Press::NewFront);
    paint(&mut s);
    assert_eq!(s.preview().strip_width(), 0);
}

#[test]
fn the_title_names_the_file_and_its_archive() {
    let dir = TempDir::new("inside-title");
    let inner = dir.join("inner.zip");
    write_zip(&inner, &[("deep/title-note.txt", b"deep")]);
    let p = dir.join("bundle.zip");
    write_zip(&p, &[("sub/inner.zip", &std::fs::read(&inner).unwrap())]);
    let mut s = shown(&p);
    assert_eq!(s.title(), "bundle.zip");
    let _ = press(&mut s, "inner.zip");
    assert_eq!(s.window_title(), "inner.zip (in bundle.zip) - qlite");
    let _ = press(&mut s, "title-note.txt");
    assert_eq!(s.title(), "title-note.txt (in bundle.zip)");
    // Read again, both levels come back.
    s.reload();
    assert_eq!(s.title(), "title-note.txt (in bundle.zip)");
    assert!(paint(&mut s).iter().any(|t| t == "deep"));
    drop(s);
    assert_eq!(copies("inner.zip") + copies("title-note.txt"), 0);
}

#[test]
fn show_all_on_a_file_in_an_archive_reads_that_file_again() {
    let dir = TempDir::new("inside-all");
    let p = dir.join("bundle.zip");
    write_zip(&p, &[("all-rows.xlsx", &long_sheet(&dir))]);
    let mut s = shown(&p);
    let _ = press(&mut s, "all-rows.xlsx");
    paint(&mut s);
    assert!(s.preview_mut().document_mut().select_tab(1));
    paint(&mut s);
    assert_eq!(press(&mut s, "Show all"), Press::Repaint, "the archive itself isn't opened again");
    paint(&mut s);
    let doc = s.preview().document();
    assert_eq!((doc.kind(), doc.active_tab(), doc.capped()), ("sheet", 1, false));
    assert_eq!(doc.show_all(), None);
    assert_eq!(copies("all-rows.xlsx"), 1);
    // F5 keeps it.
    s.reload();
    paint(&mut s);
    assert!(!s.preview().document().capped());
    let _ = press(&mut s, BACK);
    assert_eq!(s.preview().document().kind(), "zip");
    assert_eq!(copies("all-rows.xlsx"), 0);
}

#[test]
fn f5_reads_the_file_from_the_archive_as_it_is_now() {
    let dir = TempDir::new("inside-f5");
    let p = dir.join("bundle.zip");
    write_zip(&p, &[("f5-note.txt", b"before")]);
    let mut s = shown(&p);
    let _ = press(&mut s, "f5-note.txt");
    assert!(s.pin(0) != Pin::Refused, "pinned, so the archive isn't held open");
    write_zip(&p, &[("f5-note.txt", b"after")]);
    s.reload();
    assert!(paint(&mut s).iter().any(|t| t == "after"));
    // The file left the archive: a card says so, with the way back to the listing.
    write_zip(&p, &[("other.txt", b"x")]);
    s.reload();
    let t = paint(&mut s);
    assert!(t.iter().any(|t| t.contains("isn't in the archive any more")), "{t:?}");
    let _ = press(&mut s, BACK);
    assert!(paint(&mut s).iter().any(|t| t == "other.txt"));
    // And the archive itself.
    let _ = press(&mut s, "other.txt");
    std::fs::remove_file(&p).unwrap();
    s.reload();
    assert_eq!((s.preview().document().kind(), s.title()), ("file-card", "bundle.zip".to_string()));
    assert_eq!(copies("other.txt"), 0);
}

thread_local! {
    static PLAYERS: std::cell::RefCell<Vec<SimEngine>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[test]
fn a_song_in_an_archive_keeps_its_volume_and_plays_on_when_pinned() {
    static WITH_PLAYER: Platform = Platform {
        open_media: |_| {
            let e = SimEngine::new(60, false);
            PLAYERS.with(|p| p.borrow_mut().push(e.clone()));
            Ok(Box::new(e))
        },
        ..PORTABLE
    };
    let dir = TempDir::new("inside-song");
    let p = dir.join("album.zip");
    write_zip(&p, &[("song-one.mp3", b"not really"), ("song-two.mp3", b"not really")]);
    let ctx = OpenContext { host: Host { platform: &WITH_PLAYER, ..Host::INLINE }, ..OpenContext::default() };
    let mut s = ShownFile::open(&p, ctx, false);
    let _ = press(&mut s, "song-one.mp3");
    paint(&mut s);
    let v = layout(&s.preview().viewport(), true).volume;
    let y = v.y + v.h / 2;
    assert_eq!(s.preview_mut().press(v.x + v.w / 4, y, Click::Plain, &FixedMeasure), Press::Repaint);
    assert!(s.preview_mut().drag(v.x + v.w / 2, y, &FixedMeasure), "the slider follows the mouse");
    let volume = s.take_volume().expect("the window saves it");
    assert!((40..=60).contains(&volume), "{volume}");

    assert_eq!(s.pin(0), Pin::Pinned { reloaded: true });
    paint(&mut s);
    assert_eq!(s.preview().document().kind(), "audio");
    assert_eq!(PLAYERS.with(|p| p.borrow().len()), 1, "the same player plays on");
    assert_eq!(copies("song-one.mp3"), 1);

    let _ = press(&mut s, BACK);
    assert_eq!(copies("song-one.mp3"), 0);
    // A second quick click there does nothing, over a row or not.
    for y in 0..SIZE.1 / 4 {
        let _ = s.preview_mut().press(20, y * 4, Click::Double, &FixedMeasure);
        assert_eq!(s.preview().document().kind(), "zip");
    }
    let _ = press(&mut s, "song-two.mp3");
    paint(&mut s);
    let steps = PLAYERS.with(|p| p.borrow()[1].steps());
    assert!(steps.contains(&Step::Volume(volume)), "the next song is as loud: {steps:?}");
    drop(s);
    assert_eq!(copies("song-two.mp3"), 0);
}

#[test]
fn a_settings_change_reaches_the_next_file_opened_from_the_archive_on_show() {
    let dir = TempDir::new("inside-settings");
    let inner = dir.join("inner.zip");
    write_zip(&inner, &[("deep-data.csv", b"a,b\n1,2\n")]);
    let p = dir.join("bundle.zip");
    write_zip(&p, &[("data.csv", b"a,b\n1,2\n"), ("inner.zip", &std::fs::read(&inner).unwrap())]);
    let off = Settings::parse("[types]\ncsv = false\n").settings;
    let mut s = shown(&p);
    s.apply_settings(off.clone());
    assert_eq!(press(&mut s, "data.csv"), Press::NewFront);
    assert_eq!(s.preview().document().kind(), "file-card");
    // And in an archive open inside that one.
    let mut s = shown(&p);
    assert_eq!(press(&mut s, "inner.zip"), Press::NewFront);
    s.apply_settings(off);
    assert_eq!(press(&mut s, "deep-data.csv"), Press::NewFront);
    assert_eq!(s.preview().document().inside_path().len(), 2);
    assert_eq!(s.preview().document().kind(), "file-card");
}

#[test]
fn pinning_keeps_the_view_of_a_file_open_from_an_archive() {
    let dir = TempDir::new("inside-pin-view");
    let p = dir.join("bundle.zip");
    write_zip(&p, &[("deck-a.odp", &deck(&dir, 5))]);
    let mut s = shown(&p).with_settings(Settings::default(), None);
    assert_eq!(press(&mut s, "deck-a.odp"), Press::NewFront);
    s.apply_view_settings();
    let was = s.preview().viewport().mode;
    let mut settings = Settings::default();
    settings.set_view_mode("pptx", was.other());
    s.apply_settings(settings);
    s.pin(0);
    assert_eq!(s.preview().viewport().mode, was, "only a new hold on the same file");
    s.reload();
    assert_eq!(s.preview().viewport().mode, was.other());
}
