//! `documents::file_access` as one seam: readers run as a contained Viewer's would through
//! the test broker, which serves one folder, opens nothing by name and logs every request
//! (each would be a wait on the Helper).

mod support;

use std::{
    sync::{
        atomic::{AtomicU8, Ordering},
        Arc,
    },
};

use qlite::documents::{
    self,
    file_access::{self, Asked, TestBroker},
    linked::{Check, Target, Trusted},
    picture_decoding::PictureFile,
    platform::{Platform, PORTABLE},
    FileBytes, FixedMeasure, OpenContext, Viewport,
};
use support::TempDir;

fn contained(dir: &TempDir) -> (Arc<TestBroker>, file_access::Scoped) {
    let broker = Arc::new(TestBroker::new(dir.path()));
    let scope = file_access::scoped(broker.clone());
    (broker, scope)
}

#[test]
fn the_broker_in_use_answers_whether_paths_may_be_handed_on() {
    let dir = TempDir::new("seam-by-name");
    assert!(file_access::by_name() && !file_access::asks_user(), "files by name outside a scope");
    {
        let (_broker, _scope) = contained(&dir);
        assert!(!file_access::by_name());
        assert!(file_access::asks_user(), "the Helper asks about servers, not the document");
    }
    assert!(file_access::by_name(), "the scope ends with its guard");
}

#[test]
fn a_missing_file_is_one_question() {
    let dir = TempDir::new("seam-missing");
    let (broker, _scope) = contained(&dir);
    let missing = dir.join("gone.txt");
    assert!(!file_access::exists(&missing));
    assert_eq!(broker.asked(), vec![Asked::Any(missing.clone())], "not a file and then a folder");
    assert!(!file_access::is_dir(&missing));
    assert_eq!(broker.asked().len(), 2);
}

#[test]
fn nothing_outside_what_the_broker_serves_opens() {
    let dir = TempDir::new("seam-inside");
    let other = TempDir::new("seam-outside");
    std::fs::write(other.join("secret.txt"), b"no").unwrap();
    std::fs::write(dir.join("shown.txt"), b"yes").unwrap();
    let (_broker, _scope) = contained(&dir);
    assert!(file_access::open(&other.join("secret.txt")).is_err());
    assert_eq!(file_access::read(&dir.join("shown.txt")).unwrap(), b"yes");
}

#[test]
fn a_contained_folder_lists_through_the_broker() {
    let dir = TempDir::new("seam-folder");
    std::fs::write(dir.join("apple.txt"), vec![b'x'; 2560]).unwrap();
    std::fs::create_dir(dir.join("zoo")).unwrap();
    let (broker, _scope) = contained(&dir);
    let mut doc = documents::open(dir.path(), &OpenContext { host: documents::Host::INLINE, ..OpenContext::default() });
    assert_eq!(doc.kind(), "folder");
    let t: Vec<String> = doc.view(&Viewport::new(600, 400), &FixedMeasure).texts().into_iter().map(str::to_string).collect();
    assert!(t.iter().any(|s| s == "apple.txt") && t.iter().any(|s| s == "zoo"), "{t:?}");
    assert!(t.iter().any(|s| s == "2.5 KB"), "size: {t:?}");
    assert!(broker.asked().contains(&Asked::List(dir.path().to_path_buf())), "{:?}", broker.asked());
}

#[test]
fn a_linked_picture_is_asked_for_not_walked_to() {
    let dir = TempDir::new("seam-linked");
    let md = dir.join("notes.md");
    std::fs::write(&md, b"![a](pic.png)").unwrap();
    std::fs::write(dir.join("pic.png"), b"\x89PNG").unwrap();
    let (broker, _scope) = contained(&dir);
    let check = Check::for_file(&md, Trusted::default());
    assert_eq!(check.resolve("pic.png"), Target::Open(dir.join("pic.png")));
    assert!(
        broker.asked().contains(&Asked::Picture { from: md.clone(), path: dir.join("pic.png") }),
        "{:?}",
        broker.asked()
    );
}

/// What the fake WIC was handed: 1 = copied bytes, 2 = a map.
static HANDED: AtomicU8 = AtomicU8::new(0);

static FAKE: Platform = Platform {
    open_image: |_| panic!("a contained Viewer never hands WIC a path"),
    open_image_bytes: |_, bytes| {
        HANDED.store(if matches!(bytes, FileBytes::Owned(_)) { 1 } else { 2 }, Ordering::SeqCst);
        Err("seen".into())
    },
    ..PORTABLE
};

#[test]
fn a_contained_windows_picture_is_copied_while_pinned_and_mapped_otherwise() {
    let dir = TempDir::new("seam-wic");
    let bmp = dir.join("a.bmp");
    std::fs::write(&bmp, b"BM-not-really-a-bitmap").unwrap();
    let (_broker, _scope) = contained(&dir);
    let open = |copy_files| {
        let ctx = OpenContext { copy_files, ..OpenContext::default() };
        let _ = PictureFile::new(&bmp, &FAKE).open(&ctx);
        (HANDED.swap(0, Ordering::SeqCst), ctx.mapped.get())
    };
    assert_eq!(open(true), (1, false), "pinned: copied, so the editor can save");
    assert_eq!(open(false), (2, true), "mapped, and the shown file is told");
}

#[test]
fn a_shared_handle_copies_by_offset() {
    let dir = TempDir::new("seam-copy");
    let path = dir.join("a.txt");
    std::fs::write(&path, b"0123456789").unwrap();
    let file = std::fs::File::open(&path).unwrap();
    // Another reader of the same handle moved its position.
    std::io::Seek::seek(&mut &file, std::io::SeekFrom::Start(7)).unwrap();
    let bytes = documents::map_file(&file, &OpenContext { copy_files: true, ..OpenContext::default() }).unwrap();
    assert_eq!(&*bytes, b"0123456789");
}
