//! Builds SQLite databases, page by page.
#![allow(dead_code)]

pub const PAGE: usize = 512;

pub fn varint(mut v: u64, out: &mut Vec<u8>) {
    // Values here stay under 2^14.
    assert!(v < 1 << 14);
    if v >= 0x80 {
        out.push(0x80 | (v >> 7) as u8);
        v &= 0x7F;
    }
    out.push(v as u8);
}

pub enum V<'a> {
    Null,
    Int(i8),
    Text(&'a str),
}

pub fn record(vals: &[V]) -> Vec<u8> {
    let (mut head, mut body) = (Vec::new(), Vec::new());
    for v in vals {
        match v {
            V::Null => varint(0, &mut head),
            V::Int(i) => {
                varint(1, &mut head);
                body.push(*i as u8);
            }
            V::Text(t) => {
                varint(13 + 2 * t.len() as u64, &mut head);
                body.extend_from_slice(t.as_bytes());
            }
        }
    }
    let mut out = vec![(head.len() + 1) as u8];
    out.extend(head);
    out.extend(body);
    out
}

/// A table leaf page holding `rows` (rowid, record), its header at `h` (100 on page 1).
pub fn leaf(rows: &[(u64, Vec<u8>)], h: usize) -> Vec<u8> {
    let mut p = vec![0u8; PAGE];
    p[h] = 0x0D;
    p[h + 3..h + 5].copy_from_slice(&(rows.len() as u16).to_be_bytes());
    let mut end = PAGE;
    for (i, (rowid, rec)) in rows.iter().enumerate() {
        let mut cell = Vec::new();
        varint(rec.len() as u64, &mut cell);
        varint(*rowid, &mut cell);
        cell.extend_from_slice(rec);
        end -= cell.len();
        p[end..end + cell.len()].copy_from_slice(&cell);
        p[h + 8 + 2 * i..h + 10 + 2 * i].copy_from_slice(&(end as u16).to_be_bytes());
    }
    p[h + 5..h + 7].copy_from_slice(&(end as u16).to_be_bytes());
    p
}

pub fn database() -> Vec<u8> {
    let schema = [
        (1, record(&[V::Text("table"), V::Text("people"), V::Text("people"), V::Int(2), V::Text("CREATE TABLE people(id INTEGER PRIMARY KEY, \"full name\" TEXT, age INT, PRIMARY KEY(id))")])),
        (2, record(&[V::Text("table"), V::Text("sqlite_sequence"), V::Text("sqlite_sequence"), V::Int(3), V::Text("CREATE TABLE sqlite_sequence(name,seq)")])),
        (3, record(&[V::Text("view"), V::Text("adults"), V::Text("adults"), V::Int(0), V::Text("CREATE VIEW adults AS SELECT * FROM people")])),
    ];
    let mut db = leaf(&schema, 100);
    db[..16].copy_from_slice(b"SQLite format 3\0");
    db[16..18].copy_from_slice(&(PAGE as u16).to_be_bytes());
    db[56..60].copy_from_slice(&1u32.to_be_bytes());
    let people = [(7, record(&[V::Null, V::Text("Ada"), V::Int(36)])), (9, record(&[V::Null, V::Text("Linus"), V::Int(-5)]))];
    // Page 2 leads to the rows' own pages, 4 and 5.
    let mut inner = vec![0u8; PAGE];
    inner[0] = 0x05;
    inner[4] = 1;
    inner[8..12].copy_from_slice(&5u32.to_be_bytes());
    inner[12..14].copy_from_slice(&(PAGE as u16 - 5).to_be_bytes());
    inner[PAGE - 5..].copy_from_slice(&[0, 0, 0, 4, 7]);
    db.extend(inner);
    db.extend(leaf(&[], 0));
    db.extend(leaf(&people[..1], 0));
    db.extend(leaf(&people[1..], 0));
    db
}
