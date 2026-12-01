//! The lazy row index shared by text and CSV, with fake formats: lines of digits where the
//! digit says how many rows the line takes.

use qlite::documents::row_index::{ByteMark, RowIndex, RowMark, Scan};

/// One row per line.
struct OneRow;
impl Scan for OneRow {
    type Mark = ByteMark;
    const EVERY: usize = 4;
    fn item(&self, bytes: &[u8], at: usize) -> (usize, u64) {
        let end = memchr_nl(bytes, at);
        (end, 1)
    }
}

/// Each line takes as many rows as its first digit (0 counts as 1).
struct Wrapped;
impl Scan for Wrapped {
    type Mark = RowMark;
    const EVERY: usize = 4;
    fn item(&self, bytes: &[u8], at: usize) -> (usize, u64) {
        let end = memchr_nl(bytes, at);
        (end, ((bytes[at] - b'0') as u64).max(1))
    }
}

fn memchr_nl(bytes: &[u8], at: usize) -> usize {
    bytes[at..].iter().position(|&b| b == b'\n').map_or(bytes.len(), |i| at + i + 1)
}

fn lines(n: usize, digit: impl Fn(usize) -> u8) -> Vec<u8> {
    (0..n).flat_map(|i| [b'0' + digit(i), b'x', b'\n']).collect()
}

#[test]
fn one_row_items_are_found_directly_from_their_checkpoint() {
    let bytes = lines(50, |_| 1);
    let mut ix = RowIndex::new(OneRow, 0, bytes.len(), u64::MAX);
    for row in [0u64, 3, 4, 5, 17, 49] {
        assert_eq!(ix.locate(&bytes, row), Some((row as usize * 3, 0)), "row {row}");
    }
    assert_eq!(ix.locate(&bytes, 50), None);
    assert!(ix.done());
    assert_eq!(ix.rows_estimate(bytes.len()), 50);
}

#[test]
fn rows_are_scanned_only_as_far_as_asked() {
    let bytes = lines(1000, |_| 1);
    let mut ix = RowIndex::new(OneRow, 0, bytes.len(), u64::MAX);
    ix.locate(&bytes, 10);
    assert_eq!(ix.known_rows(), 11);
    assert!(!ix.done());
}

#[test]
fn a_wrapped_line_is_found_with_the_rows_of_it_above_the_target() {
    // Lines take 1, 2, 3, 1, 2, 3... rows.
    let bytes = lines(30, |i| (i % 3 + 1) as u8);
    let mut ix = RowIndex::new(Wrapped, 0, bytes.len(), u64::MAX);
    // Rows: line 0 = row 0; line 1 = rows 1-2; line 2 = rows 3-5; line 3 = row 6...
    assert_eq!(ix.locate(&bytes, 0), Some((0, 0)));
    assert_eq!(ix.locate(&bytes, 2), Some((3, 1)));
    assert_eq!(ix.locate(&bytes, 5), Some((6, 2)));
    assert_eq!(ix.locate(&bytes, 6), Some((9, 0)));
    // Past several checkpoints: 10 cycles of 6 rows = 60 rows.
    assert_eq!(ix.locate(&bytes, 6 * 7 + 4), Some((3 * (3 * 7 + 2), 1)));
    assert_eq!(ix.locate(&bytes, 60), None);
    assert_eq!(ix.rows_estimate(bytes.len()), 60);
}

#[test]
fn both_mark_kinds_agree_on_one_row_items() {
    struct OneRowMarked;
    impl Scan for OneRowMarked {
        type Mark = RowMark;
        const EVERY: usize = 4;
        fn item(&self, bytes: &[u8], at: usize) -> (usize, u64) {
            (memchr_nl(bytes, at), 1)
        }
    }
    let bytes = lines(97, |_| 1);
    let mut a = RowIndex::new(OneRow, 0, bytes.len(), u64::MAX);
    let mut b = RowIndex::new(OneRowMarked, 0, bytes.len(), u64::MAX);
    for row in (0..100).rev() {
        assert_eq!(a.locate(&bytes, row), b.locate(&bytes, row), "row {row}");
    }
}

#[test]
fn the_estimate_extrapolates_and_never_falls_below_what_is_known() {
    let bytes = lines(1000, |_| 1);
    let mut ix = RowIndex::new(OneRow, 0, bytes.len(), u64::MAX);
    assert_eq!(ix.rows_estimate(bytes.len()), 1, "nothing scanned yet");
    ix.scan_to(&bytes, 99);
    assert_eq!(ix.rows_estimate(bytes.len()), 1000, "a tenth scanned, a tenth of the rows");

    // Short first lines, then long ones: the estimate keeps at least known + 1.
    let mut skewed = lines(10, |_| 1);
    skewed.extend(std::iter::repeat_n(b'z', 10).chain([b'\n']));
    let mut ix = RowIndex::new(OneRow, 0, skewed.len(), u64::MAX);
    ix.scan_to(&skewed, 9);
    assert!(ix.rows_estimate(skewed.len()) >= 11);
}

#[test]
fn max_rows_caps_the_scan_and_the_estimate() {
    let bytes = lines(100, |_| 1);
    let mut ix = RowIndex::new(OneRow, 0, bytes.len(), 40);
    assert_eq!(ix.rows_estimate(bytes.len()), 1);
    ix.scan_to(&bytes, 20);
    assert_eq!(ix.rows_estimate(bytes.len()), 40, "extrapolates to 100, capped");
    assert_eq!(ix.locate(&bytes, 39), Some((39 * 3, 0)));
    assert!(ix.done());
    assert_eq!(ix.locate(&bytes, 40), None);
    assert_eq!(ix.rows_estimate(bytes.len()), 40);
}

#[test]
fn content_after_a_bom_starts_at_its_offset() {
    let mut bytes = b"\xEF\xBB\xBF".to_vec();
    bytes.extend(lines(5, |_| 1));
    let mut ix = RowIndex::new(OneRow, 3, bytes.len(), u64::MAX);
    assert_eq!(ix.locate(&bytes, 0), Some((3, 0)));
    assert_eq!(ix.locate(&bytes, 4), Some((15, 0)));
}

#[test]
fn an_empty_file_has_no_rows() {
    let mut ix = RowIndex::new(OneRow, 0, 0, u64::MAX);
    assert!(ix.done());
    assert_eq!(ix.locate(&[], 0), None);
    assert_eq!(ix.rows_estimate(0), 0);
}
