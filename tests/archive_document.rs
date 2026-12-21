//! Archives other than plain zips: zip-based packages, 7z, RAR 4 and 5, tar, and tar or a
//! single file inside gzip, xz or bzip2. Inputs are built here, byte by byte where no writer
//! exists (RAR).

mod support;

use std::io::Write;

use qlite::documents::{self, Document, FixedMeasure, OpenContext, Viewport};
use support::TempDir;

/// Opens with every phase of a listing run there and then.
fn open(p: &std::path::Path) -> Box<dyn Document> {
    documents::open(p, &OpenContext { host: documents::Host::INLINE, ..OpenContext::default() })
}

fn texts(doc: &mut Box<dyn Document>) -> Vec<String> {
    doc.view(&Viewport::new(600, 100_000), &FixedMeasure).texts().into_iter().map(str::to_string).collect()
}

fn has(t: &[String], s: &str) -> bool {
    t.iter().any(|x| x == s)
}

// ---- tar ----

fn tar_header(name: &str, size: u64, typ: u8, mtime: u64) -> [u8; 512] {
    let mut h = [0u8; 512];
    h[..name.len()].copy_from_slice(name.as_bytes());
    h[100..108].copy_from_slice(b"0000644\0");
    h[108..116].copy_from_slice(b"0000000\0");
    h[116..124].copy_from_slice(b"0000000\0");
    h[124..136].copy_from_slice(format!("{size:011o}\0").as_bytes());
    h[136..148].copy_from_slice(format!("{mtime:011o}\0").as_bytes());
    h[148..156].copy_from_slice(b"        ");
    h[156] = typ;
    h[257..263].copy_from_slice(b"ustar\0");
    h[263..265].copy_from_slice(b"00");
    let sum: u32 = h.iter().map(|&c| u32::from(c)).sum();
    h[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    h
}

fn tar_entry(out: &mut Vec<u8>, name: &str, data: &[u8], typ: u8) {
    out.extend_from_slice(&tar_header(name, data.len() as u64, typ, 1_600_000_000));
    out.extend_from_slice(data);
    out.resize(out.len().div_ceil(512) * 512, 0);
}

fn sample_tar() -> Vec<u8> {
    let mut t = Vec::new();
    tar_entry(&mut t, "proj/", b"", b'5');
    tar_entry(&mut t, "proj/readme.txt", &vec![b'r'; 2560], b'0');
    let long = format!("proj/{}/deep.rs", "d".repeat(120));
    tar_entry(&mut t, "././@LongLink", format!("{long}\0").as_bytes(), b'L');
    tar_entry(&mut t, "proj/ignored-short-name", b"fn main() {}", b'0');
    let pax = "29 path=proj/pax-name-\u{e9}.txt\n";
    assert_eq!(pax.len(), 29);
    tar_entry(&mut t, "PaxHeaders/x", pax.as_bytes(), b'x');
    tar_entry(&mut t, "proj/short", b"abc", b'0');
    t.extend_from_slice(&[0u8; 1024]);
    t
}

fn assert_sample_tar(t: &[String]) {
    assert!(has(t, "proj") && has(t, "readme.txt"), "{t:?}");
    assert!(has(t, "2.5 KB"), "{t:?}");
    assert!(has(t, &"d".repeat(120)) && has(t, "deep.rs"), "GNU long name: {t:?}");
    assert!(has(t, "pax-name-\u{e9}.txt"), "pax path: {t:?}");
    assert!(!has(t, "ignored-short-name") && !has(t, "short"), "{t:?}");
    assert!(!has(t, "proj/"), "folders are not listed on their own: {t:?}");
}

#[test]
fn a_tar_lists_its_files_with_long_names() {
    let dir = TempDir::new("tar");
    let p = dir.join("src.tar");
    std::fs::write(&p, sample_tar()).unwrap();
    let mut doc = open(&p);
    assert_eq!(doc.kind(), "tar");
    assert_sample_tar(&texts(&mut doc));
}

#[test]
fn a_tar_inside_gzip_xz_and_bzip2_is_listed() {
    let dir = TempDir::new("tgz");
    let tar = sample_tar();

    let gz = dir.join("src.tar.gz");
    let mut e = flate2::write::GzEncoder::new(std::fs::File::create(&gz).unwrap(), flate2::Compression::default());
    e.write_all(&tar).unwrap();
    e.finish().unwrap();

    let xz = dir.join("src.txz");
    let mut e = lzma_rust2::XzWriter::new(std::fs::File::create(&xz).unwrap(), lzma_rust2::XzOptions::with_preset(6)).unwrap();
    e.write_all(&tar).unwrap();
    e.finish().unwrap();

    let bz = dir.join("src.tar.bz2");
    let mut e = bzip2::write::BzEncoder::new(std::fs::File::create(&bz).unwrap(), bzip2::Compression::default());
    e.write_all(&tar).unwrap();
    e.finish().unwrap();

    for p in [gz, xz, bz] {
        let mut doc = open(&p);
        assert_eq!(doc.kind(), "tar", "{p:?}");
        assert_sample_tar(&texts(&mut doc));
    }
}

/// A tar of `n` one-byte files, f0000.txt on.
fn many(n: usize) -> Vec<u8> {
    let mut tar = Vec::new();
    for i in 0..n {
        tar_entry(&mut tar, &format!("f{i:04}.txt"), b"x", b'0');
    }
    tar.extend_from_slice(&[0u8; 1024]);
    tar
}

/// Clicks "Show all" at the end of a listing; false if it has none.
fn show_all(doc: &mut Box<dyn Document>) -> bool {
    let vp = Viewport::new(600, 100_000);
    let f = doc.view(&vp, &FixedMeasure);
    let link = f.items.iter().find_map(|i| match i {
        documents::Item::Text { rect, text, .. } if text == "Show all" => Some(*rect),
        _ => None,
    });
    link.is_some_and(|r| doc.click(&vp, &FixedMeasure, r.x + 2, r.y + 2).is_some())
}

#[test]
fn a_tar_with_many_files_shows_500_and_the_rest_on_show_all() {
    // Plain and compressed: the rest isn't read (a whole .tar.bz2 can be a second of CPU)
    // until "Show all" asks for it.
    let dir = TempDir::new("tgz-big");
    let tar = many(1203);
    let plain = dir.join("big.tar");
    std::fs::write(&plain, &tar).unwrap();
    let gz = dir.join("big.tgz");
    let mut e = flate2::write::GzEncoder::new(std::fs::File::create(&gz).unwrap(), flate2::Compression::fast());
    e.write_all(&tar).unwrap();
    e.finish().unwrap();
    for p in [plain, gz] {
        let mut doc = open(&p);
        let t = texts(&mut doc);
        assert_eq!(t.iter().filter(|s| s.ends_with(".txt")).count(), 500, "{p:?}");
        assert_eq!(t.last().map(String::as_str), Some("Show all"), "{p:?}");
        assert!(has(&t, "and more"), "{p:?}");
        assert!(t[0].starts_with("500+ files"), "{p:?}: {}", t[0]);
        assert!(show_all(&mut doc), "{p:?}");
        let t = texts(&mut doc);
        assert_eq!(t.iter().filter(|s| s.ends_with(".txt")).count(), 1203, "{p:?}");
        assert!(t[0].starts_with("1203 files"), "{p:?}: {}", t[0]);
        assert!(!has(&t, "Show all"), "{p:?}");
    }
}

/// Bytes that don't read as text.
fn binary(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i % 7) as u8).collect()
}

#[test]
fn a_gzip_of_one_file_lists_its_stored_name_and_counted_size() {
    let dir = TempDir::new("gz");
    let p = dir.join("download.gz");
    let mut e = flate2::GzBuilder::new().filename("disk.img").write(std::fs::File::create(&p).unwrap(), flate2::Compression::default());
    e.write_all(&binary(3000)).unwrap();
    e.finish().unwrap();
    let mut doc = open(&p);
    assert_eq!(doc.kind(), "compressed");
    let t = texts(&mut doc);
    assert!(has(&t, "disk.img"), "{t:?}");
    assert!(has(&t, "2.9 KB"), "{t:?}");

    let p = dir.join("blob.bin.xz");
    let mut e = lzma_rust2::XzWriter::new(std::fs::File::create(&p).unwrap(), lzma_rust2::XzOptions::with_preset(1)).unwrap();
    e.write_all(&binary(4096)).unwrap();
    e.finish().unwrap();
    let mut doc = open(&p);
    assert_eq!(doc.kind(), "compressed");
    let t = texts(&mut doc);
    assert!(has(&t, "blob.bin") && has(&t, "4.0 KB"), "the name less .xz, and the size from the index: {t:?}");
}

#[test]
fn a_multi_member_gzip_shows_the_size_of_all_its_members() {
    // The trailer of the last member says 1000 bytes; the file holds 3000.
    let dir = TempDir::new("gz-multi");
    let p = dir.join("parts.bin.gz");
    let mut all = Vec::new();
    for _ in 0..3 {
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        e.write_all(&binary(1000)).unwrap();
        all.extend(e.finish().unwrap());
    }
    std::fs::write(&p, all).unwrap();
    let t = texts(&mut open(&p));
    assert!(has(&t, "2.9 KB"), "{t:?}");
}

#[test]
fn a_gzip_still_being_sized_shows_an_ellipsis() {
    let dir = TempDir::new("gz-late");
    let p = dir.join("disk.img.gz");
    let mut e = flate2::write::GzEncoder::new(std::fs::File::create(&p).unwrap(), flate2::Compression::default());
    e.write_all(&binary(3000)).unwrap();
    e.finish().unwrap();
    // A thread starter that never starts the job: the size is never found.
    fn never(_name: &'static str, _job: documents::later::Job) -> std::io::Result<()> {
        Ok(())
    }
    let host = documents::Host { spawn: never, ..documents::Host::INLINE };
    let mut doc = documents::open(&p, &OpenContext { host, ..OpenContext::default() });
    let t = texts(&mut doc);
    assert!(has(&t, "disk.img") && has(&t, "\u{2026}"), "{t:?}");
}

#[test]
fn a_gzipped_log_shows_its_text() {
    let dir = TempDir::new("gz-log");
    let p = dir.join("server.log.gz");
    let mut e = flate2::write::GzEncoder::new(std::fs::File::create(&p).unwrap(), flate2::Compression::default());
    e.write_all(b"10:00 started\n10:01 listening on 8080\n").unwrap();
    e.finish().unwrap();
    let mut doc = open(&p);
    assert_eq!(doc.kind(), "text");
    let t = texts(&mut doc);
    assert!(has(&t, "10:01 listening on 8080"), "{t:?}");
}

#[test]
fn a_big_gzipped_log_shows_the_first_part_and_says_so() {
    let dir = TempDir::new("gz-biglog");
    let p = dir.join("big.log.gz");
    let mut e = flate2::write::GzEncoder::new(std::fs::File::create(&p).unwrap(), flate2::Compression::fast());
    let line = b"0123456789 a log line that repeats\n";
    for _ in 0..(6 << 20) / line.len() {
        e.write_all(line).unwrap();
    }
    e.finish().unwrap();
    let mut doc = open(&p);
    assert_eq!(doc.kind(), "text");
    let vp = Viewport::new(600, 400);
    let extent = doc.view(&vp, &FixedMeasure).extent;
    let t: Vec<String> = doc.view(&vp.scrolled(0, i32::MAX).clamped(extent), &FixedMeasure).texts().into_iter().map(str::to_string).collect();
    assert!(t.iter().any(|s| s.contains("Only the first 4 MB")), "{t:?}");
    assert!(has(&t, "0123456789 a log line that repeats"), "ends on a whole line: {t:?}");
}

#[test]
fn with_text_previews_off_a_gzipped_log_is_listed() {
    let dir = TempDir::new("gz-log-off");
    let p = dir.join("server.log.gz");
    let mut e = flate2::write::GzEncoder::new(std::fs::File::create(&p).unwrap(), flate2::Compression::default());
    e.write_all(b"10:00 started\n").unwrap();
    e.finish().unwrap();
    let doc = documents::open(&p, &OpenContext { host: documents::Host::INLINE, types: qlite::settings::TypeSet::default().without("text"), ..OpenContext::default() });
    assert_eq!(doc.kind(), "compressed");
}

#[test]
fn a_tgz_cut_short_lists_what_it_has_and_says_the_rest_is_damaged() {
    let dir = TempDir::new("tgz-cut");
    let mut tar = Vec::new();
    tar_entry(&mut tar, "a.txt", &[b'a'; 100], b'0');
    tar_entry(&mut tar, "b.txt", &[b'b'; 2000], b'0');
    tar.truncate(512 + 512 + 512 + 300); // into b.txt's data
    let p = dir.join("cut.tgz");
    let mut e = flate2::write::GzEncoder::new(std::fs::File::create(&p).unwrap(), flate2::Compression::default());
    e.write_all(&tar).unwrap();
    e.finish().unwrap();
    let t = texts(&mut open(&p));
    assert!(has(&t, "a.txt"), "{t:?}");
    assert_eq!(t.last().map(String::as_str), Some("The rest of this archive is damaged"), "{t:?}");
}

#[test]
fn a_tar_without_end_blocks_is_complete() {
    let dir = TempDir::new("tar-noend");
    let mut tar = Vec::new();
    tar_entry(&mut tar, "a.txt", b"hello", b'0');
    let p = dir.join("x.tar");
    std::fs::write(&p, tar).unwrap();
    let t = texts(&mut open(&p));
    assert_eq!(t.iter().filter(|s| s.contains("damaged")).count(), 0, "{t:?}");
    assert!(has(&t, "a.txt"), "{t:?}");
}

#[test]
fn a_tar_whose_first_member_starts_with_pk_is_still_a_tar() {
    let dir = TempDir::new("pk-tar");
    let p = dir.join("pkg.tar");
    let mut tar = Vec::new();
    tar_entry(&mut tar, "PKGBUILD", b"ok", b'0');
    std::fs::write(&p, tar).unwrap();
    let t = texts(&mut open(&p));
    assert!(has(&t, "PKGBUILD"), "{t:?}");
}

// ---- zip-based packages ----

#[test]
fn zip_based_packages_are_listed_and_a_crx_header_is_skipped() {
    let dir = TempDir::new("pkg");
    let z = dir.join("plain.zip");
    support::write_zip(&z, &[("META-INF/MANIFEST.MF", b"Manifest-Version: 1.0\n"), ("com/x/App.class", b"\xca\xfe\xba\xbe")]);
    let zip = std::fs::read(&z).unwrap();
    for name in ["app.jar", "lib.nupkg", "ext.vsix", "pkg.whl", "comic.cbz", "app.apk", "App.msix"] {
        let p = dir.join(name);
        std::fs::write(&p, &zip).unwrap();
        let mut doc = open(&p);
        assert_eq!(doc.kind(), "zip", "{name}");
        let t = texts(&mut doc);
        assert!(has(&t, "com") && has(&t, "x") && has(&t, "App.class"), "{name}: {t:?}");
    }
    // A Chrome extension: "Cr24", version, header length, header, then the zip.
    let mut crx = b"Cr24".to_vec();
    crx.extend_from_slice(&3u32.to_le_bytes());
    crx.extend_from_slice(&40u32.to_le_bytes());
    crx.extend_from_slice(&[7u8; 40]);
    crx.extend_from_slice(&zip);
    let p = dir.join("ext.crx");
    std::fs::write(&p, crx).unwrap();
    let mut doc = open(&p);
    let t = texts(&mut doc);
    assert!(has(&t, "META-INF") && has(&t, "MANIFEST.MF"), "{t:?}");
}

#[test]
fn a_cbr_that_is_really_a_zip_is_listed_by_its_content() {
    let dir = TempDir::new("cbr-zip");
    let p = dir.join("issue1.cbr");
    support::write_zip(&p, &[("page01.jpg", b"jpg")]);
    let mut doc = open(&p);
    assert!(has(&texts(&mut doc), "page01.jpg"));
}

// ---- 7z ----

#[test]
fn a_7z_lists_its_files_sizes_and_dates() {
    let dir = TempDir::new("7z");
    let p = dir.join("photos.7z");
    let mut w = sevenz_rust2::ArchiveWriter::create(&p).unwrap();
    w.push_archive_entry::<&[u8]>(sevenz_rust2::ArchiveEntry::new_directory("trip"), None).unwrap();
    let mut e = sevenz_rust2::ArchiveEntry::new_file("trip/notes.txt");
    e.has_last_modified_date = true;
    e.last_modified_date = std::time::SystemTime::UNIX_EPOCH.checked_add(std::time::Duration::from_secs(1_600_000_000)).unwrap().try_into().unwrap();
    w.push_archive_entry(e, Some(&vec![b'n'; 5120][..])).unwrap();
    w.push_archive_entry(sevenz_rust2::ArchiveEntry::new_file("caf\u{e9}.md"), Some(&b"# hi"[..])).unwrap();
    w.finish().unwrap();

    let mut doc = open(&p);
    assert_eq!(doc.kind(), "7z");
    let t = texts(&mut doc);
    assert!(has(&t, "trip") && has(&t, "notes.txt") && has(&t, "caf\u{e9}.md"), "{t:?}");
    assert!(has(&t, "5.0 KB") && has(&t, "4 bytes"), "{t:?}");
    assert_eq!(t.iter().filter(|s| *s == "trip").count(), 1, "the folder once, though it has an entry of its own: {t:?}");
    assert!(t.iter().any(|s| s.starts_with("2020-09-1")), "a date: {t:?}");
}

#[test]
fn a_damaged_7z_gets_a_file_card() {
    let dir = TempDir::new("7z-bad");
    let p = dir.join("bad.7z");
    let mut b = vec![b'7', b'z', 0xBC, 0xAF, 0x27, 0x1C, 0, 4];
    b.extend_from_slice(&[0xAB; 64]);
    std::fs::write(&p, b).unwrap();
    assert_eq!(open(&p).kind(), "file-card");
}

// ---- RAR ----

fn vint(mut n: u64) -> Vec<u8> {
    let mut v = Vec::new();
    loop {
        let c = (n & 0x7F) as u8;
        n >>= 7;
        if n == 0 {
            v.push(c);
            return v;
        }
        v.push(c | 0x80);
    }
}

/// A RAR5 block: CRC (not checked), size, then type, flags, extra and data sizes, `body`
/// and `extra`; then `data`.
fn rar5_block(out: &mut Vec<u8>, typ: u64, body: &[u8], extra: &[u8], data: &[u8]) {
    let mut flags = 0;
    if !extra.is_empty() {
        flags |= 1;
    }
    if !data.is_empty() {
        flags |= 2;
    }
    let mut h = vint(typ);
    h.extend(vint(flags));
    if !extra.is_empty() {
        h.extend(vint(extra.len() as u64));
    }
    if !data.is_empty() {
        h.extend(vint(data.len() as u64));
    }
    h.extend_from_slice(body);
    h.extend_from_slice(extra);
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend(vint(h.len() as u64));
    out.extend(h);
    out.extend_from_slice(data);
}

fn rar5_file(out: &mut Vec<u8>, name: &str, size: usize, dir: bool, mtime: Option<u32>, extra: &[u8]) {
    let mut flags = if dir { 1 } else { 0 };
    if mtime.is_some() {
        flags |= 2;
    }
    let mut b = vint(flags);
    b.extend(vint(size as u64));
    b.extend(vint(0x20));
    if let Some(t) = mtime {
        b.extend_from_slice(&t.to_le_bytes());
    }
    b.extend(vint(0)); // compression: stored
    b.extend(vint(0)); // Windows
    b.extend(vint(name.len() as u64));
    b.extend_from_slice(name.as_bytes());
    rar5_block(out, 2, &b, extra, &vec![b'z'; size]);
}

#[test]
fn a_rar5_lists_its_files_without_decompressing() {
    let dir = TempDir::new("rar5");
    let mut r = b"Rar!\x1a\x07\x01\x00".to_vec();
    rar5_block(&mut r, 1, &vint(0), &[], &[]);
    rar5_file(&mut r, "docs", 0, true, None, &[]);
    rar5_file(&mut r, "docs/report.pdf", 3000, false, Some(1_600_000_000), &[]);
    // A high-precision time record: type 3, mtime present, Windows FILETIME.
    let mut rec = vint(3);
    rec.extend(vint(0x2));
    rec.extend_from_slice(&((1_600_000_000u64 + 11_644_473_600) * 10_000_000).to_le_bytes());
    let mut extra = vint(rec.len() as u64);
    extra.extend(rec);
    rar5_file(&mut r, "\u{65e5}\u{672c}.txt", 10, false, None, &extra);
    rar5_block(&mut r, 5, &vint(0), &[], &[]);
    let p = dir.join("docs.rar");
    std::fs::write(&p, r).unwrap();

    let mut doc = open(&p);
    assert_eq!(doc.kind(), "rar");
    let t = texts(&mut doc);
    assert!(has(&t, "docs") && has(&t, "report.pdf") && has(&t, "\u{65e5}\u{672c}.txt"), "{t:?}");
    assert!(has(&t, "2.9 KB") && has(&t, "10 bytes"), "{t:?}");
    assert_eq!(t.iter().filter(|s| *s == "docs").count(), 1, "{t:?}");
    assert_eq!(t.iter().filter(|s| s.starts_with("2020-09-1")).count(), 2, "both kinds of date: {t:?}");
}

#[test]
fn a_rar5_with_encrypted_names_says_so() {
    let dir = TempDir::new("rar5-enc");
    let mut r = b"Rar!\x1a\x07\x01\x00".to_vec();
    rar5_block(&mut r, 4, &[0, 0, 15], &[], &[]);
    r.extend_from_slice(&[0x55; 64]);
    let p = dir.join("secret.rar");
    std::fs::write(&p, r).unwrap();
    let mut doc = open(&p);
    assert_eq!(doc.kind(), "file-card");
    assert!(texts(&mut doc).iter().any(|s| s.contains("encrypted")));
}

fn rar4_file(out: &mut Vec<u8>, name: &[u8], size: u32, flags: u16) {
    let head = 32 + name.len();
    out.extend_from_slice(&[0, 0, 0x74]);
    out.extend_from_slice(&(flags | 0x8000).to_le_bytes());
    out.extend_from_slice(&(head as u16).to_le_bytes());
    out.extend_from_slice(&size.to_le_bytes()); // packed
    out.extend_from_slice(&size.to_le_bytes()); // unpacked
    out.push(2); // Windows
    out.extend_from_slice(&[0; 4]); // CRC
    // 2021-03-04 12:30 as a DOS date and time.
    let date: u32 = ((2021 - 1980) << 9) | (3 << 5) | 4;
    let time: u32 = (12 << 11) | (30 << 5);
    out.extend_from_slice(&((date << 16) | time).to_le_bytes());
    out.extend_from_slice(&[29, 0x30]);
    out.extend_from_slice(&(name.len() as u16).to_le_bytes());
    out.extend_from_slice(&0x20u32.to_le_bytes());
    out.extend_from_slice(name);
    out.extend(std::iter::repeat_n(b'q', size as usize));
}

#[test]
fn a_rar4_lists_oem_and_unicode_names() {
    let dir = TempDir::new("rar4");
    let mut r = b"Rar!\x1a\x07\x00".to_vec();
    r.extend_from_slice(&[0, 0, 0x73, 0, 0, 13, 0, 0, 0, 0, 0, 0, 0]);
    rar4_file(&mut r, b"old\\notes.txt", 2048, 0);
    // "café.txt": the OEM name, a NUL, then the packed Unicode: high byte 0, then for each
    // group of four characters a flags byte of four 2-bit "two bytes follow" codes.
    let mut name = b"caf?.txt\0".to_vec();
    name.push(0);
    for chunk in "caf\u{e9}.txt".encode_utf16().collect::<Vec<_>>().chunks(4) {
        name.push(0b1010_1010);
        for u in chunk {
            name.extend_from_slice(&u.to_le_bytes());
        }
    }
    rar4_file(&mut r, &name, 5, 0x200);
    rar4_file(&mut r, b"old", 0, 0xE0);
    r.extend_from_slice(&[0, 0, 0x7b, 0, 0x40, 7, 0]);
    let p = dir.join("old.rar");
    std::fs::write(&p, r).unwrap();

    let mut doc = open(&p);
    assert_eq!(doc.kind(), "rar");
    let t = texts(&mut doc);
    assert!(has(&t, "old") && has(&t, "notes.txt"), "a backslash is a folder: {t:?}");
    assert!(has(&t, "caf\u{e9}.txt"), "{t:?}");
    assert!(has(&t, "2.0 KB") && has(&t, "2021-03-04 12:30"), "{t:?}");
    assert_eq!(t.iter().filter(|s| *s == "old").count(), 1, "{t:?}");
}

#[test]
fn a_truncated_rar_lists_what_it_has() {
    let dir = TempDir::new("rar-cut");
    let mut r = b"Rar!\x1a\x07\x01\x00".to_vec();
    rar5_block(&mut r, 1, &vint(0), &[], &[]);
    rar5_file(&mut r, "a.txt", 100, false, None, &[]);
    rar5_file(&mut r, "b.txt", 100, false, None, &[]);
    r.truncate(r.len() - 150);
    let p = dir.join("cut.rar");
    std::fs::write(&p, r).unwrap();
    let mut doc = open(&p);
    let t = texts(&mut doc);
    assert!(has(&t, "a.txt") && !has(&t, "b.txt"), "{t:?}");
    assert_eq!(t.last().map(String::as_str), Some("The rest of this archive is damaged"), "{t:?}");
}

#[test]
fn something_that_is_no_archive_gets_a_file_card() {
    let dir = TempDir::new("arch-bad");
    for name in ["x.rar", "x.7z", "x.tgz", "x.tar"] {
        let p = dir.join(name);
        std::fs::write(&p, vec![0x42u8; 2000]).unwrap();
        assert_eq!(open(&p).kind(), "file-card", "{name}");
    }
}
