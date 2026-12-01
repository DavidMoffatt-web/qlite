//! List labels for every flow format: numbers written as letters or roman numerals, and the
//! bullets drawn for Symbol-font characters and nested lists.
//!
//! Each function returns upper case; formats lower it where their list asks for it.

/// 1 -> A, 26 -> Z, 27 -> AA, 28 -> BB: Word's and ODF's letters, which repeat one letter.
/// Past 30 repeats (and below 1) the number is written in digits, so a hostile start value
/// cannot build a huge label.
pub fn letters(n: i64) -> String {
    if !(1..=26 * 30).contains(&n) {
        return n.to_string();
    }
    let c = (b'A' + ((n - 1) % 26) as u8) as char;
    std::iter::repeat_n(c, ((n - 1) / 26 + 1) as usize).collect()
}

/// 1 -> A, 26 -> Z, 27 -> AA, 28 -> AB: HTML's letters (CSS `upper-alpha`), which count like
/// spreadsheet columns. Below 1 the number is written in digits.
pub fn alpha(mut n: i64) -> String {
    if n < 1 {
        return n.to_string();
    }
    let mut s = Vec::new();
    while n > 0 {
        n -= 1;
        s.push(b'A' + (n % 26) as u8);
        n /= 26;
    }
    s.reverse();
    String::from_utf8(s).unwrap_or_default()
}

/// Upper-case roman numerals for 1 to 3999; anything else in digits.
pub fn roman(mut n: i64) -> String {
    if !(1..4000).contains(&n) {
        return n.to_string();
    }
    const T: [(i64, &str); 13] = [
        (1000, "M"), (900, "CM"), (500, "D"), (400, "CD"), (100, "C"), (90, "XC"), (50, "L"),
        (40, "XL"), (10, "X"), (9, "IX"), (5, "V"), (4, "IV"), (1, "I"),
    ];
    let mut s = String::new();
    for (v, r) in T {
        while n >= v {
            s.push_str(r);
            n -= v;
        }
    }
    s
}

/// The bullet to draw for `c`. Word and ODF lists name Symbol and Wingdings bullets by their
/// private-use code points, which no ordinary font draws: show the bullet they usually are.
/// Any other character is drawn as itself.
pub fn symbol_bullet(c: char) -> char {
    match c as u32 {
        0xF0A7 | 0xF06E => '\u{25AA}',
        0xF0FC => '\u{2713}',
        0xF0D8 => '\u{27A2}',
        0xF076 => '\u{2756}',
        0xF000..=0xF0FF => '\u{2022}',
        _ => c,
    }
}

/// The bullet of an unordered list nested `depth` deep (1 is the outermost): •, ◦, ▪, then
/// round again.
pub fn depth_bullet(depth: usize) -> &'static str {
    ["\u{2022}", "\u{25E6}", "\u{25AA}"][depth.max(1).saturating_sub(1) % 3]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_letters_repeat_and_html_letters_carry() {
        assert_eq!([letters(1), letters(26), letters(27), letters(28)], ["A", "Z", "AA", "BB"]);
        assert_eq!([alpha(1), alpha(26), alpha(27), alpha(28), alpha(702), alpha(703)], ["A", "Z", "AA", "AB", "ZZ", "AAA"]);
    }

    #[test]
    fn numbers_out_of_range_are_digits() {
        assert_eq!([letters(0), letters(26 * 30 + 1), alpha(-2), roman(0), roman(4000)], ["0", "781", "-2", "0", "4000"]);
        assert_eq!(letters(i64::MAX), i64::MAX.to_string());
    }

    #[test]
    fn roman_numerals() {
        assert_eq!([roman(4), roman(9), roman(14), roman(1999), roman(3999)], ["IV", "IX", "XIV", "MCMXCIX", "MMMCMXCIX"]);
    }

    #[test]
    fn bullets() {
        assert_eq!(symbol_bullet('\u{F0B7}'), '\u{2022}');
        assert_eq!(symbol_bullet('\u{F0A7}'), '\u{25AA}');
        assert_eq!(symbol_bullet('-'), '-');
        assert_eq!([depth_bullet(1), depth_bullet(2), depth_bullet(3), depth_bullet(4)], ["\u{2022}", "\u{25E6}", "\u{25AA}", "\u{2022}"]);
        assert_eq!(depth_bullet(0), "\u{2022}");
    }
}
