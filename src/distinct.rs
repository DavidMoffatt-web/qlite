//! Numbers that must differ from each other: a window's control ids, its timers, its own
//! messages, the tags of the hand-over protocol. Two of them being the same has broken qlite
//! five times (a note read as a checkbox, a box that acted as Apply, a timer another one
//! stopped), and nothing about such a clash shows in review. Written inside [`distinct!`], a
//! clash doesn't compile. `tests/guardrails.rs` fails for one declared outside it.

/// Declares constants and refuses to compile if any two overlap. `NAME[60]` keeps 60 numbers
/// from its value on, for a control id with a row of controls (`NAME + i`).
#[macro_export]
macro_rules! distinct {
    ($ty:ty; $($(#[$doc:meta])* $vis:vis const $name:ident $([$span:expr])? = $value:expr;)+) => {
        $($(#[$doc])* $vis const $name: $ty = $value;)+
        const _: () = $crate::distinct::check(&[$((stringify!($name), $name as i128, $crate::distinct!(@span $($span)?))),+]);
    };
    (@span) => { 1 };
    (@span $span:expr) => { $span as i128 };
}

/// Panics, which at compile time is an error, if any two (name, first number, how many) overlap.
pub const fn check(all: &[(&str, i128, i128)]) {
    let mut i = 0;
    while i < all.len() {
        let mut j = i + 1;
        while j < all.len() {
            let ((_, a, a_len), (_, b, b_len)) = (all[i], all[j]);
            assert!(a + a_len <= b || b + b_len <= a, "two constants in this distinct! block share a number");
            j += 1;
        }
        i += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::check;

    crate::distinct! { i32;
        /// Four in a row.
        const ROW[4] = 10;
        const NEXT = 14;
    }

    #[test]
    fn neighbours_are_fine() {
        assert_eq!((ROW, NEXT), (10, 14));
    }

    #[test]
    #[should_panic(expected = "share a number")]
    fn the_same_number_twice_is_refused() {
        check(&[("APPLY", 262, 1), ("TAB", 100, 1), ("WRAP", 262, 1)]);
    }

    #[test]
    #[should_panic(expected = "share a number")]
    fn a_number_inside_anothers_row_is_refused() {
        check(&[("TYPES", 200, 31), ("NOTE", 210, 1)]);
    }
}
