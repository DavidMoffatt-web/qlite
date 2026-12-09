//! Torrent files: a card with the name, size, info hash and magnet link, then trackers, web
//! seeds and files, read from the bencoded bytes. Nothing is downloaded or contacted.

mod support;

use qlite::documents::{
    self,
    cert::hash,
    flow::{FlowDocument, NoPictures},
    theme::Palette,
    torrent::{self, Value, MAX_DEPTH, MAX_FILES},
    FixedMeasure, OpenContext, Viewport,
};
use support::TempDir;

/// A bencoded value, built by the tests.
enum B {
    I(i64),
    S(Vec<u8>),
    L(Vec<B>),
    D(Vec<(&'static str, B)>),
}

fn s(t: &str) -> B {
    B::S(t.as_bytes().to_vec())
}

fn enc(v: &B) -> Vec<u8> {
    let mut out = Vec::new();
    put(v, &mut out);
    out
}

fn put(v: &B, out: &mut Vec<u8>) {
    match v {
        B::I(n) => out.extend(format!("i{n}e").bytes()),
        B::S(b) => {
            out.extend(format!("{}:", b.len()).bytes());
            out.extend(b);
        }
        B::L(items) => {
            out.push(b'l');
            items.iter().for_each(|i| put(i, out));
            out.push(b'e');
        }
        B::D(entries) => {
            let mut sorted: Vec<&(&str, B)> = entries.iter().collect();
            sorted.sort_by_key(|(k, _)| *k);
            out.push(b'd');
            for (k, v) in sorted {
                put(&s(k), out);
                put(v, out);
            }
            out.push(b'e');
        }
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The card's text, a line per item. Long values (hashes, magnet links) wrap; [`joined`]
/// puts them back together.
fn text(bytes: &[u8]) -> String {
    let cards = torrent::parse(bytes, &Palette::default()).unwrap();
    let mut doc = FlowDocument::boxed("torrent", cards.into_flowed(), NoPictures, qlite::documents::Background::INLINE);
    doc.view(&Viewport::new(1200, 1_000_000), &FixedMeasure).texts().join(" | ")
}

fn joined(t: &str) -> String {
    t.replace(" | ", "")
}

fn multi_file_info() -> B {
    B::D(vec![
        ("name", s("Holiday photos")),
        ("piece length", B::I(262_144)),
        ("pieces", B::S(vec![7; 20 * 3])),
        (
            "files",
            B::L(vec![
                B::D(vec![("length", B::I(500_000)), ("path", B::L(vec![s("day 1"), s("beach.jpg")]))]),
                B::D(vec![("length", B::I(12_000)), ("path", B::L(vec![s("notes.txt")]))]),
                B::D(vec![("length", B::I(1_000)), ("path", B::L(vec![s(".pad"), s("1000")])), ("attr", s("p"))]),
            ]),
        ),
    ])
}

#[test]
fn a_multi_file_torrent_shows_its_name_size_hash_trackers_and_files() {
    let info = multi_file_info();
    let file = enc(&B::D(vec![
        ("announce", s("udp://tracker.example.test:6969/announce")),
        (
            "announce-list",
            B::L(vec![B::L(vec![s("udp://tracker.example.test:6969/announce"), s("udp://backup.example.test:1337")]), B::L(vec![s("https://tier2.example.test/announce")])]),
        ),
        ("comment", s("Summer 2026")),
        ("created by", s("qBittorrent v5.0")),
        ("creation date", B::I(1_780_000_000)),
        ("url-list", B::L(vec![s("https://mirror.example.test/photos/")])),
        ("info", multi_file_info()),
    ]));
    let t = text(&file);
    let h = hex(&hash::sha1(&enc(&info)));
    for want in [
        "Torrent",
        "Holiday photos",
        "500.0 KB (512,000 bytes)",
        "Files | 2",
        "3 of 256.0 KB",
        "Summer 2026",
        "qBittorrent v5.0",
        "2026-05-28",
        "Tier 1",
        "Tier 2",
        "udp://backup.example.test:1337",
        "https://tier2.example.test/announce",
        "Web seeds",
        "https://mirror.example.test/photos/",
        "Holiday photos\\day 1\\beach.jpg",
        "Holiday photos\\notes.txt",
        "11.7 KB",
    ] {
        assert!(t.contains(want), "{want:?} missing from {t}");
    }
    assert!(joined(&t).contains(&format!("Info hash{h}")), "{t}");
    assert!(joined(&t).contains(&format!("magnet:?xt=urn:btih:{h}&dn=Holiday%20photos")), "{t}");
    assert!(!t.contains(".pad"), "padding files are left out: {t}");
    assert!(!t.contains("Private"), "{t}");
}

#[test]
fn a_single_file_private_torrent_says_it_is_private() {
    let file = enc(&B::D(vec![
        ("announce", s("https://private.example.test/announce?passkey=abc")),
        ("info", B::D(vec![("name", s("linux.iso")), ("length", B::I(3_000_000_000)), ("piece length", B::I(4 << 20)), ("pieces", B::S(vec![1; 20 * 716])), ("private", B::I(1))])),
    ]));
    let t = text(&file);
    for want in ["Private torrent", "linux.iso", "2.8 GB (3,000,000,000 bytes)", "716 of 4.0 MB", "Tracker", "Yes: peers come only from its trackers"] {
        assert!(t.contains(want), "{want:?} missing from {t}");
    }
    assert!(!t.contains("Files"), "a single file has no file list: {t}");
}

#[test]
fn a_v2_torrent_lists_its_file_tree_and_shows_the_sha256_hash() {
    let leaf = |n: i64| B::D(vec![("", B::D(vec![("length", B::I(n)), ("pieces root", B::S(vec![0; 32]))]))]);
    let info = || {
        B::D(vec![
            ("name", s("album")),
            ("meta version", B::I(2)),
            ("piece length", B::I(65_536)),
            ("file tree", B::D(vec![("cd1", B::D(vec![("01.flac", leaf(40_000_000))])), ("cover.jpg", leaf(300_000))])),
        ])
    };
    let file = enc(&B::D(vec![("info", info())]));
    let raw = enc(&info());
    let t = text(&file);
    let h2 = hex(&hash::sha256(&raw));
    for want in ["album\\cd1\\01.flac", "album\\cover.jpg", "64.0 KB each", h2.as_str(), &format!("xt=urn:btmh:1220{h2}")] {
        assert!(joined(&t).contains(want), "{want:?} missing from {t}");
    }
    assert!(!t.contains("btih"), "a v2-only torrent has no v1 hash: {t}");
}

#[test]
fn a_hybrid_torrent_shows_both_hashes() {
    let mut info = match multi_file_info() {
        B::D(e) => e,
        _ => unreachable!(),
    };
    info.push(("meta version", B::I(2)));
    info.push(("file tree", B::D(vec![])));
    let raw = enc(&B::D(info));
    let mut file = b"d4:info".to_vec();
    file.extend(&raw);
    file.push(b'e');
    let t = text(&file);
    for want in ["Info hash v1", "Info hash v2", &hex(&hash::sha1(&raw)), &hex(&hash::sha256(&raw)), "Holiday photos\\notes.txt"] {
        assert!(joined(&t).contains(want), "{want:?} missing from {t}");
    }
}

#[test]
fn a_torrent_with_many_files_lists_the_first_and_counts_the_rest() {
    let files = (0..MAX_FILES + 25).map(|i| B::D(vec![("length", B::I(10)), ("path", B::L(vec![B::S(format!("f{i}").into_bytes())]))])).collect();
    let file = enc(&B::D(vec![("info", B::D(vec![("name", s("many")), ("piece length", B::I(16_384)), ("pieces", B::S(vec![0; 20])), ("files", B::L(files))]))]));
    let t = text(&file);
    assert!(t.contains("and 25 more files"), "{t}");
    assert!(t.contains("10,250 bytes") && t.contains("1,025"), "{t}");
}

#[test]
fn damaged_or_hostile_files_are_refused_without_panicking() {
    let deep = format!("d4:info{}{}e", "l".repeat(MAX_DEPTH + 5), "e".repeat(MAX_DEPTH + 5));
    let huge_len = b"d4:infod4:name99999999999:xee".to_vec();
    let cases: Vec<Vec<u8>> = vec![
        Vec::new(),
        b"not a torrent".to_vec(),
        b"d".to_vec(),
        b"le".to_vec(),
        b"d4:infoe".to_vec(),
        b"d4:infodee".to_vec(),
        b"d4:infod4:name1:xi5e".to_vec(),
        b"d4:infod6:lengthi99999999999999999999999ee".to_vec(),
        deep.into_bytes(),
        huge_len,
    ];
    for bytes in cases {
        assert!(torrent::parse(&bytes, &Palette::default()).is_err(), "{:?}", String::from_utf8_lossy(&bytes));
    }
    // Every prefix of a good file is refused or read, never a panic.
    let good = enc(&B::D(vec![("info", multi_file_info())]));
    for n in 0..good.len() {
        let _ = torrent::parse(&good[..n], &Palette::default());
    }
}

#[test]
fn nesting_is_checked_without_recursion() {
    let ok = format!("{}{}", "l".repeat(MAX_DEPTH), "e".repeat(MAX_DEPTH));
    assert_eq!(torrent::value_len(ok.as_bytes()), Some(ok.len()));
    let deep = format!("{}{}", "l".repeat(MAX_DEPTH + 1), "e".repeat(MAX_DEPTH + 1));
    assert_eq!(torrent::value_len(deep.as_bytes()), None);
    let very_deep = "l".repeat(1_000_000);
    assert_eq!(torrent::value_len(very_deep.as_bytes()), None);
    assert_eq!(torrent::decode(b"i5e"), None, "the top must be a dictionary");
    assert_eq!(torrent::decode(b"de"), Some(Value::Dict(b"")));
}

#[test]
fn the_hashes_match_the_published_test_vectors() {
    let abc = b"abc";
    let two_blocks = b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";
    assert_eq!(hex(&hash::sha1(b"")), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
    assert_eq!(hex(&hash::sha1(abc)), "a9993e364706816aba3e25717850c26c9cd0d89d");
    assert_eq!(hex(&hash::sha1(two_blocks)), "84983e441c3bd26ebaae4aa1f95129e5e54670f1");
    assert_eq!(hex(&hash::sha256(abc)), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    assert_eq!(hex(&hash::sha256(two_blocks)), "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1");
    let million_a = vec![b'a'; 1_000_000];
    assert_eq!(hex(&hash::sha1(&million_a)), "34aa973cd4c4daa4f61eeb2bdbad27316534016f");
}

#[test]
fn torrent_files_open_through_the_registry() {
    let dir = TempDir::new("torrent");
    let path = dir.join("photos.torrent");
    std::fs::write(&path, enc(&B::D(vec![("info", multi_file_info())]))).unwrap();
    assert_eq!(documents::type_of(&path), "torrent");
    let doc = documents::open(&path, &OpenContext::default());
    assert_eq!(doc.kind(), "torrent");
}

#[test]
fn a_creation_date_in_milliseconds_or_past_9999_is_handled() {
    let with_date = |n: i64| {
        let file = enc(&B::D(vec![
            ("creation date", B::I(n)),
            ("info", B::D(vec![("name", s("a.bin")), ("length", B::I(10)), ("piece length", B::I(16384)), ("pieces", B::S(vec![1; 20]))])),
        ]));
        text(&file)
    };
    let ms = with_date(1_780_000_000_000);
    assert!(ms.contains("2026-05-28"), "milliseconds read as seconds: {ms}");
    let far = with_date(300_000_000_000_000);
    assert!(!far.contains("Created"), "{far}");
}
