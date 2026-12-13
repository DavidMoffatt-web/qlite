//! Disc images: ISO 9660, Joliet and UDF directories listed like an archive. The images are
//! built here, sector by sector.

mod support;

use qlite::documents::{self, Document, FixedMeasure, OpenContext, Viewport};
use support::TempDir;

const S: usize = 2048;

fn open(p: &std::path::Path) -> Box<dyn Document> {
    documents::open(p, &OpenContext { host: documents::Host::INLINE, ..OpenContext::default() })
}

fn texts(doc: &mut Box<dyn Document>) -> Vec<String> {
    doc.view(&Viewport::new(600, 100_000), &FixedMeasure).texts().into_iter().map(str::to_string).collect()
}

fn put(img: &mut Vec<u8>, at: usize, bytes: &[u8]) {
    if img.len() < at + bytes.len() {
        img.resize(at + bytes.len(), 0);
    }
    img[at..at + bytes.len()].copy_from_slice(bytes);
}

fn le32(v: u32) -> [u8; 4] {
    v.to_le_bytes()
}

/// An ISO 9660 directory record.
fn record(name: &[u8], extent: u32, size: u32, dir: bool) -> Vec<u8> {
    let mut r = vec![0u8; 33];
    r[2..6].copy_from_slice(&le32(extent));
    r[10..14].copy_from_slice(&le32(size));
    r[18..25].copy_from_slice(&[124, 5, 17, 9, 30, 0, 0]); // 2024-05-17 09:30
    r[25] = if dir { 2 } else { 0 };
    r[32] = name.len() as u8;
    r.extend_from_slice(name);
    if r.len() % 2 == 1 {
        r.push(0);
    }
    r[0] = r.len() as u8;
    r
}

fn ucs2(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(u16::to_be_bytes).collect()
}

/// Primary and Joliet descriptors: root at 20 (one file, one folder at 21 holding a file).
fn iso(joliet: bool) -> Vec<u8> {
    let mut img = vec![0u8; 24 * S];
    let name = |short: &str, long: &str| if joliet { ucs2(long) } else { short.as_bytes().to_vec() };
    let mut root = record(&[0], 20, S as u32, true);
    root.extend(record(&[1], 20, S as u32, true));
    root.extend(record(&name("README.TXT;1", "Read me first.txt"), 22, 5, false));
    root.extend(record(&name("SOURCES", "sources"), 21, S as u32, true));
    let mut sub = record(&[0], 21, S as u32, true);
    sub.extend(record(&[1], 20, S as u32, true));
    sub.extend(record(&name("INSTALL.WIM;1", "install.wim"), 23, 5000, false));
    put(&mut img, 20 * S, &root);
    put(&mut img, 21 * S, &sub);
    let desc = |typ: u8| {
        let mut d = vec![0u8; S];
        d[0] = typ;
        d[1..6].copy_from_slice(b"CD001");
        d[156..190].copy_from_slice(&record(&[0], 20, S as u32, true)[..34]);
        if typ == 2 {
            d[88..91].copy_from_slice(b"%/E");
        }
        d
    };
    put(&mut img, 16 * S, &desc(1));
    let mut next = 17;
    if joliet {
        put(&mut img, 17 * S, &desc(2));
        next = 18;
    }
    let mut term = vec![0u8; S];
    term[0] = 255;
    term[1..6].copy_from_slice(b"CD001");
    put(&mut img, next * S, &term);
    img
}

#[test]
fn iso_9660_and_joliet_images_list_their_files_under_their_folders() {
    let dir = TempDir::new("iso");
    for (joliet, readme, wim) in [(false, "README.TXT", "SOURCES/INSTALL.WIM"), (true, "Read me first.txt", "sources/install.wim")] {
        let p = dir.join(if joliet { "joliet.iso" } else { "plain.iso" });
        std::fs::write(&p, iso(joliet)).unwrap();
        let mut doc = open(&p);
        assert_eq!(doc.kind(), "iso");
        let t = texts(&mut doc);
        assert!(t.iter().any(|x| x == readme), "{t:?}");
        let (folder, file) = wim.split_once('/').unwrap();
        let at = |name: &str| t.iter().position(|x| x == name).unwrap_or_else(|| panic!("{name}: {t:?}"));
        assert!(at(folder) < at(file), "{t:?}");
        assert!(t.iter().any(|x| x == "2024-05-17 09:30"), "{t:?}");
    }
}

/// A UDF tag: identifier, then a checksum qlite doesn't check.
fn tag(id: u16) -> Vec<u8> {
    let mut t = vec![0u8; 16];
    t[0..2].copy_from_slice(&id.to_le_bytes());
    t
}

fn file_entry(dir: bool, size: u64, data_at: u32) -> Vec<u8> {
    let mut d = tag(261);
    d.resize(S, 0);
    d[16 + 11] = if dir { 4 } else { 5 };
    d[56..64].copy_from_slice(&size.to_le_bytes());
    d[84..96].copy_from_slice(&[0, 0, 0xE8, 0x07, 5, 17, 9, 30, 0, 0, 0, 0]); // 2024-05-17 09:30
    d[172..176].copy_from_slice(&le32(8)); // one short_ad
    d[176..180].copy_from_slice(&le32(size as u32));
    d[180..184].copy_from_slice(&le32(data_at));
    d
}

fn fid(name: &str, icb: u32, dir: bool, parent: bool) -> Vec<u8> {
    let mut f = tag(257);
    f.resize(38, 0);
    f[18] = if parent { 0x0A } else if dir { 0x02 } else { 0 };
    let raw: Vec<u8> = if parent { Vec::new() } else { std::iter::once(16).chain(ucs2(name)).collect() };
    f[19] = raw.len() as u8;
    f[24..28].copy_from_slice(&le32(icb));
    f.extend(raw);
    while f.len() % 4 != 0 {
        f.push(0);
    }
    f
}

/// A UDF volume whose ISO 9660 side is only a README, like a Windows install image.
fn udf() -> Vec<u8> {
    let mut img = iso(false);
    img.resize(300 * S, 0);
    put(&mut img, 17 * S + 1, b"BEA01");
    let part = 270usize; // partition starts here; blocks below are relative to it
    let mut avdp = tag(2);
    avdp.resize(24, 0);
    avdp[16..20].copy_from_slice(&le32(3 * S as u32));
    avdp[20..24].copy_from_slice(&le32(257));
    put(&mut img, 256 * S, &avdp);
    let mut pd = tag(5);
    pd.resize(192, 0);
    pd[188..192].copy_from_slice(&le32(part as u32));
    put(&mut img, 257 * S, &pd);
    let mut lvd = tag(6);
    lvd.resize(446, 0);
    lvd[212..216].copy_from_slice(&le32(S as u32));
    lvd[252..256].copy_from_slice(&le32(0)); // file set descriptor at block 0
    lvd[268..272].copy_from_slice(&le32(1));
    lvd[440] = 1;
    lvd[441] = 6;
    put(&mut img, 258 * S, &lvd);
    put(&mut img, 259 * S, &tag(8));
    let mut fsd = tag(256);
    fsd.resize(408, 0);
    fsd[404..408].copy_from_slice(&le32(1)); // root file entry at block 1
    put(&mut img, part * S, &fsd);
    let mut root = fid("", 1, true, true);
    root.extend(fid("Read me first.txt", 3, false, false));
    root.extend(fid("sources", 4, true, false));
    root.extend(fid("Loop", 1, true, false)); // points back at the root: not entered again
    put(&mut img, (part + 1) * S, &file_entry(true, root.len() as u64, 2));
    put(&mut img, (part + 2) * S, &root);
    put(&mut img, (part + 3) * S, &file_entry(false, 5, 9));
    let mut sub = fid("", 1, true, true);
    sub.extend(fid("install.wim", 6, false, false));
    put(&mut img, (part + 4) * S, &file_entry(true, sub.len() as u64, 5));
    put(&mut img, (part + 5) * S, &sub);
    put(&mut img, (part + 6) * S, &file_entry(false, 6_000_000_000, 9));
    img
}

#[test]
fn a_udf_image_is_listed_from_its_udf_side() {
    let dir = TempDir::new("udf");
    let p = dir.join("win.iso");
    std::fs::write(&p, udf()).unwrap();
    let mut doc = open(&p);
    assert_eq!(doc.kind(), "iso");
    let t = texts(&mut doc);
    assert!(t.iter().any(|x| x == "sources") && t.iter().any(|x| x == "install.wim"), "{t:?}");
    assert!(t.iter().any(|x| x == "5.6 GB"), "sizes over 4 GB come from the file entry: {t:?}");
    assert!(!t.iter().any(|x| x == "README.TXT"), "{t:?}");
    assert_eq!(t.iter().filter(|x| x.as_str() == "Read me first.txt").count(), 1, "the loop is not followed: {t:?}");
}

#[test]
fn an_img_that_is_not_a_disc_image_gets_a_plain_card() {
    let dir = TempDir::new("img");
    let p = dir.join("disk.img");
    std::fs::write(&p, [0xAAu8, 0x00].repeat(32 * 1024)).unwrap();
    let mut doc = open(&p);
    assert_eq!(doc.kind(), "file-card");
    let t = texts(&mut doc).join(" ");
    assert!(!t.contains("archive"), "a plain File card, as before .img was claimed: {t}");
    let p = dir.join("disc.img");
    std::fs::write(&p, iso(true)).unwrap();
    assert_eq!(open(&p).kind(), "iso");
}
