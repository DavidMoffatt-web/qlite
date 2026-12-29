//! SQLite databases: the table list and each table's rows, read without SQLite. The
//! databases are built here, page by page.

mod support;
#[path = "support/build/sqlite.rs"]
mod build;

use qlite::documents::{self, Document, FixedMeasure, OpenContext, Viewport};
use build::*;
use support::TempDir;

fn texts(doc: &mut Box<dyn Document>) -> Vec<String> {
    doc.view(&Viewport::new(900, 600), &FixedMeasure).texts().into_iter().map(str::to_string).collect()
}

#[test]
fn tables_are_listed_with_row_counts_and_each_has_a_tab_of_rows() {
    let dir = TempDir::new("sqlite");
    let p = dir.join("app.db");
    std::fs::write(&p, database()).unwrap();
    assert_eq!(documents::type_of(&p), "sqlite");
    let mut doc = documents::open(&p, &OpenContext::default());
    assert_eq!(doc.kind(), "sqlite");
    assert_eq!(doc.tabs(), ["Tables", "people", "adults"], "internal sqlite_ tables are left out");
    let t = texts(&mut doc);
    for want in ["people", "2", "id, full name, age", "adults", "view"] {
        assert!(t.iter().any(|x| x == want), "{want} in {t:?}");
    }
    assert!(doc.select_tab(1));
    let t = texts(&mut doc);
    for want in ["id", "full name", "7", "Ada", "36", "9", "Linus", "-5"] {
        assert!(t.iter().any(|x| x == want), "{want} in {t:?}: the INTEGER PRIMARY KEY shows the rowid");
    }
    assert!(!doc.select_tab(3));
}

#[test]
fn damaged_and_foreign_files_get_a_card() {
    let dir = TempDir::new("sqlite-bad");
    // Thumbs.db is an OLE file, not SQLite.
    let p = dir.join("Thumbs.db");
    std::fs::write(&p, [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1].repeat(64)).unwrap();
    let mut doc = documents::open(&p, &OpenContext::default());
    assert_eq!(doc.kind(), "file-card");
    let t = texts(&mut doc).join(" ");
    assert!(!t.contains("SQLite"), "a plain File card, as before .db was claimed: {t}");
    // Pages that point at themselves, or past the end, end the walk.
    let mut db = database();
    db[PAGE] = 0x05; // page 2 becomes an interior page...
    db[PAGE + 8..PAGE + 12].copy_from_slice(&2u32.to_be_bytes()); // ...whose right child is itself
    let p = dir.join("loop.db");
    std::fs::write(&p, &db).unwrap();
    let mut doc = documents::open(&p, &OpenContext::default());
    texts(&mut doc);
    doc.select_tab(1);
    texts(&mut doc);
    let mut cut = database();
    cut.truncate(PAGE + 40);
    let p = dir.join("cut.sqlite");
    std::fs::write(&p, &cut).unwrap();
    let mut doc = documents::open(&p, &OpenContext::default());
    doc.select_tab(1);
    texts(&mut doc);
}

#[test]
fn a_table_past_the_row_cap_offers_show_all_and_then_shows_every_row() {
    let dir = TempDir::new("sqlite-all");
    let p = dir.join("app.db");
    std::fs::write(&p, database()).unwrap();
    let capped = OpenContext { max_rows: 1, ..OpenContext::default() };
    let mut doc = documents::open(&p, &capped);
    assert!(doc.show_all().is_none(), "the table list shows everything");
    assert!(doc.select_tab(1));
    assert!(doc.capped());
    let cost = doc.show_all().expect("a capped table offers Show all");
    assert!(matches!(cost, documents::show_all::AllCost::About(n) if n > 0), "its row count is known: {cost:?}");

    let mut doc = documents::open(&p, &OpenContext { show_all: true, ..capped });
    assert!(doc.select_tab(1));
    assert!(!doc.capped() && doc.show_all().is_none());
    let t = texts(&mut doc);
    assert!(t.iter().any(|x| x == "Linus"), "{t:?}");
}
