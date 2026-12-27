//! The lazy row index shared by text and CSV: where items (lines, records) start in a
//! memory-mapped file, found only as far as the user has scrolled.
//!
//! The file is never read as a whole. A checkpoint is kept every [`Scan::EVERY`] items, so
//! memory is one [`Mark`] per checkpoint and finding a row walks at most `EVERY` items from
//! the nearest one. Opening costs the same for a 2 KB file and a 2 GB one. Until the end has
//! been seen, the row count is an estimate from the bytes scanned so far.
//!
//! The format plugs in as a [`Scan`], a generic parameter, so the per-item step in the scan
//! loop is a static call the compiler inlines, never a boxed closure.

/// A checkpoint: where an item starts, and enough to know the row it starts on.
pub trait Mark: Copy {
    /// The checkpoint for the item at `byte`, the first of row `row`.
    fn new(byte: usize, row: u64) -> Self;
    fn byte(&self) -> usize;
    /// The row this checkpoint starts, given it is `marks[i]` with `every` items between marks.
    fn row(&self, i: usize, every: usize) -> u64;
    /// The index of the last checkpoint in `marks` at or before row `row`.
    fn find(marks: &[Self], row: u64, every: usize) -> usize;
}

/// A checkpoint for formats where every item is exactly one row (CSV records): the row is
/// implied by the checkpoint's position, so it costs only the byte offset and is found
/// directly, without a search.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ByteMark(usize);

impl Mark for ByteMark {
    #[inline]
    fn new(byte: usize, _row: u64) -> Self {
        ByteMark(byte)
    }
    #[inline]
    fn byte(&self) -> usize {
        self.0
    }
    #[inline]
    fn row(&self, i: usize, every: usize) -> u64 {
        (i * every) as u64
    }
    #[inline]
    fn find(marks: &[Self], row: u64, every: usize) -> usize {
        ((row / every as u64) as usize).min(marks.len() - 1)
    }
}

/// A checkpoint for formats where an item can take several rows (a text line that wraps):
/// the byte offset and the rows above it, found by binary search.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RowMark {
    byte: usize,
    row: u64,
}

impl Mark for RowMark {
    #[inline]
    fn new(byte: usize, row: u64) -> Self {
        RowMark { byte, row }
    }
    #[inline]
    fn byte(&self) -> usize {
        self.byte
    }
    #[inline]
    fn row(&self, _i: usize, _every: usize) -> u64 {
        self.row
    }
    #[inline]
    fn find(marks: &[Self], row: u64, _every: usize) -> usize {
        marks.partition_point(|m| m.row <= row) - 1
    }
}

/// How one format splits its bytes into items and rows.
pub trait Scan {
    /// [`ByteMark`] when every item is one row, [`RowMark`] otherwise.
    type Mark: Mark;
    /// Items between checkpoints.
    const EVERY: usize;

    /// The item starting at `at` (before the end of `bytes`): where the next item starts
    /// (past `at`), and how many rows this one takes. With [`ByteMark`] it must be 1.
    fn item(&self, bytes: &[u8], at: usize) -> (usize, u64);
}

/// How far a file has been split into rows.
pub struct RowIndex<S: Scan> {
    scan: S,
    /// One checkpoint per [`Scan::EVERY`] items, the first at the start of the content.
    marks: Vec<S::Mark>,
    /// The first item not yet scanned, and the rows above it.
    next_byte: usize,
    next_row: u64,
    since_mark: usize,
    /// The end of the file, or `max_rows`, has been reached.
    done: bool,
    max_rows: u64,
}

impl<S: Scan> RowIndex<S> {
    /// An index of content starting at `start` (after any BOM) in a file of `len` bytes,
    /// stopping at `max_rows` rows.
    pub fn new(scan: S, start: usize, len: usize, max_rows: u64) -> Self {
        RowIndex {
            scan,
            marks: vec![S::Mark::new(start, 0)],
            next_byte: start,
            next_row: 0,
            since_mark: 0,
            done: start >= len || max_rows == 0,
            max_rows,
        }
    }

    pub fn scan(&self) -> &S {
        &self.scan
    }

    /// Rows found so far: all of them once [`done`](Self::done).
    pub fn known_rows(&self) -> u64 {
        self.next_row
    }

    pub fn done(&self) -> bool {
        self.done
    }

    /// Scanning stopped at `max_rows` with more of the file after it (only known once
    /// [`done`](Self::done); `len` is the file's length).
    pub fn capped(&self, len: usize) -> bool {
        self.done && self.next_row >= self.max_rows && self.next_byte < len
    }

    /// Where the first unscanned item starts.
    pub fn next_byte(&self) -> usize {
        self.next_byte
    }

    /// Scans forward until row `target` has been reached or the file ends.
    pub fn scan_to(&mut self, bytes: &[u8], target: u64) {
        let len = bytes.len();
        while !self.done && self.next_row <= target {
            let (next, rows) = self.scan.item(bytes, self.next_byte);
            self.next_byte = next;
            self.next_row += rows;
            self.since_mark += 1;
            if next >= len || self.next_row >= self.max_rows {
                self.done = true;
            } else if self.since_mark == S::EVERY {
                self.marks.push(S::Mark::new(next, self.next_row));
                self.since_mark = 0;
            }
        }
    }

    /// The item holding row `target`, and how many of its rows are above `target`.
    /// `None` past the last row.
    pub fn locate(&mut self, bytes: &[u8], target: u64) -> Option<(usize, u64)> {
        self.scan_to(bytes, target);
        if target >= self.next_row.min(self.max_rows) {
            return None;
        }
        let i = S::Mark::find(&self.marks, target, S::EVERY);
        let (mut at, mut row) = (self.marks[i].byte(), self.marks[i].row(i, S::EVERY));
        loop {
            let (next, rows) = self.scan.item(bytes, at);
            if row + rows > target {
                return Some((at, target - row));
            }
            at = next;
            row += rows;
        }
    }

    /// The row that the item starting at `byte` starts on (the reverse of
    /// [`locate`](Self::locate)), scanning up to it.
    pub fn row_at(&mut self, bytes: &[u8], byte: usize) -> u64 {
        while !self.done && self.next_byte <= byte {
            self.scan_to(bytes, self.next_row);
        }
        let i = self.marks.partition_point(|m| m.byte() <= byte).saturating_sub(1);
        let (mut at, mut row) = (self.marks[i].byte(), self.marks[i].row(i, S::EVERY));
        while at < byte && at < self.next_byte {
            let (next, rows) = self.scan.item(bytes, at);
            at = next;
            row += rows;
        }
        row
    }

    /// Total rows: exact once the end has been seen, else extrapolated from the bytes scanned
    /// so far, never less than the rows already known plus one (to keep scrolling), never
    /// more than `max_rows`.
    pub fn rows_estimate(&self, len: usize) -> u64 {
        if self.done {
            return self.next_row.min(self.max_rows);
        }
        let start = self.marks[0].byte();
        let scanned = (self.next_byte - start) as u128;
        let total = (len - start) as u128;
        let guess = (self.next_row as u128 * total).checked_div(scanned).map_or(1, |g| g.min(u64::MAX as u128) as u64);
        guess.max(self.next_row + 1).min(self.max_rows)
    }
}
