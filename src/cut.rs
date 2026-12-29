//! Cutting text without the panic. `&text[a..b]` panics when either end falls inside a
//! character or past the end, and a panic ends the process: a Japanese file name in an
//! email, a "Ã" in a number format and an accent in a calendar's date each crashed the
//! Viewer that way. `clippy::string_slice` refuses `&text[a..b]`; write `text.cut(a..b)`.

use std::slice::SliceIndex;

pub trait Cut {
    /// The part of the text in `range`, or nothing if the range isn't one of whole characters
    /// inside it.
    fn cut(&self, range: impl SliceIndex<str, Output = str>) -> &str;
}

impl Cut for str {
    fn cut(&self, range: impl SliceIndex<str, Output = str>) -> &str {
        self.get(range).unwrap_or("")
    }
}

#[cfg(test)]
mod tests {
    use super::Cut;

    #[test]
    fn a_bad_range_is_empty_text() {
        assert_eq!("naïve".cut(1..), "aïve");
        assert_eq!("naïve".cut(..3), "");
        assert_eq!("abc".cut(2..9), "");
        #[allow(clippy::reversed_empty_ranges)]
        let backwards = 2..1;
        assert_eq!("abc".cut(backwards), "");
    }
}
