//! Disc images: ISO 9660, Joliet and UDF directories listed like an archive. The images are
//! built here, sector by sector.

mod support;
#[path = "support/build/iso.rs"]
mod build;

use qlite::documents::{self, Document, FixedMeasure, OpenContext, Viewport};
use build::*;
use support::TempDir;

fn open(p: &std::path::Path) -> Box<dyn Document> {
    documents::open(p, &OpenContext { host: documents::Host::INLINE, ..OpenContext::default() })
}

fn texts(doc: &mut Box<dyn Document>) -> Vec<String> {
    doc.view(&Viewport::new(600, 100_000), &FixedMeasure).texts().into_iter().map(str::to_string).collect()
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
