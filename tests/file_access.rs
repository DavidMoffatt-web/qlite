//! `documents::file_access::Opened`: copies of one handle read from their own positions.

use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
};

use qlite::documents::file_access::Opened;

#[test]
fn shared_copies_keep_their_own_positions() {
    let path = std::env::temp_dir().join(format!("qlite-opened-{}.bin", std::process::id()));
    std::fs::write(&path, b"0123456789").unwrap();
    let first = File::open(&path).unwrap();
    let mut a = Opened::Shared { file: first.try_clone().unwrap(), pos: 0 };
    let mut b = Opened::Shared { file: first, pos: 0 };
    let mut buf = [0u8; 4];
    a.read_exact(&mut buf).unwrap();
    assert_eq!(&buf, b"0123");
    b.seek(SeekFrom::End(-3)).unwrap();
    let mut rest = Vec::new();
    b.read_to_end(&mut rest).unwrap();
    assert_eq!(rest, b"789");
    a.read_exact(&mut buf).unwrap();
    assert_eq!(&buf, b"4567");
    let _ = std::fs::remove_file(&path);
}
