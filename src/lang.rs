//! The language of qlite's own text. The code holds the English; `lang/<code>.toml` holds each
//! translation, which the build script turns into sorted tables in the exe, so the only cost is
//! a look-up when a phrase is shown and nothing is read or allocated at start.
//!
//! [`t`] gives a phrase in the language in use, [`tf!`](crate::tf) one with parts filled in, and
//! [`phrase!`](crate::phrase) marks one kept in a constant for `t` later. A phrase no one has
//! translated shows in English. `tests/languages.rs` finds the phrases by those three names, so
//! each takes the English as a literal.
//!
//! Not translated: the debug log, the command line, the settings file's comments and the
//! administrator's windows.

use std::sync::atomic::{AtomicUsize, Ordering};

pub struct Language {
    /// Windows' name for it, which is also its file's: `zh-CN`.
    pub code: &'static str,
    /// Its own name for itself.
    pub name: &'static str,
    /// Not yet checked by someone who speaks it: only used when picked in Settings.
    pub draft: bool,
    /// (English, translation), sorted by the English.
    phrases: &'static [(&'static str, &'static str)],
}

include!(concat!(env!("OUT_DIR"), "/languages.rs"));

impl Language {
    /// `english` in this language, if it has been translated.
    pub fn phrase(&self, english: &str) -> Option<&'static str> {
        self.phrases.binary_search_by(|(e, _)| (*e).cmp(english)).ok().map(|i| self.phrases[i].1)
    }
}

/// `[view] language`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Choice {
    /// Windows' display language where qlite has it, else English.
    #[default]
    System,
    English,
    /// An index into [`LANGUAGES`].
    Of(usize),
}

impl Choice {
    /// Every choice, in the order Settings lists them.
    pub fn all() -> impl Iterator<Item = Choice> {
        [Choice::System, Choice::English].into_iter().chain((0..LANGUAGES.len()).map(Choice::Of))
    }

    /// As the settings file writes it.
    pub fn name(self) -> &'static str {
        match self {
            Choice::System => "system",
            Choice::English => "en",
            Choice::Of(i) => LANGUAGES[i].code,
        }
    }

    pub fn from_name(name: &str) -> Option<Choice> {
        Choice::all().find(|c| c.name().eq_ignore_ascii_case(name))
    }
}

/// The language in use: 0 for English, else 1 + its index in [`LANGUAGES`].
static IN_USE: AtomicUsize = AtomicUsize::new(0);

/// Uses `choice` from now on; `windows` is asked for Windows' display languages, best first,
/// only when it is needed. True if the language changed.
pub fn choose(choice: Choice, windows: impl FnOnce() -> Vec<String>) -> bool {
    let new = match choice {
        Choice::System => for_windows(&windows()).map_or(0, |i| i + 1),
        Choice::English => 0,
        Choice::Of(i) => i + 1,
    };
    IN_USE.swap(new, Ordering::Relaxed) != new
}

/// The code of the language in use, `en` for English.
pub fn in_use() -> &'static str {
    current().map_or("en", |l| l.code)
}

fn current() -> Option<&'static Language> {
    LANGUAGES.get(IN_USE.load(Ordering::Relaxed).checked_sub(1)?)
}

/// The language to use for a user whose Windows display languages are `wanted`, best first
/// (`de-AT`, `zh-Hans-CN`): the first one that is English (None) or that qlite has. Drafts
/// don't count.
pub fn for_windows(wanted: &[String]) -> Option<usize> {
    let ready = || LANGUAGES.iter().enumerate().filter(|(_, l)| !l.draft).map(|(i, l)| (i, l.code));
    match_language(wanted, &ready().collect::<Vec<_>>())
}

/// [`for_windows`] among `have`, (index, code) each.
pub fn match_language(wanted: &[String], have: &[(usize, &str)]) -> Option<usize> {
    for w in wanted {
        if base(w).eq_ignore_ascii_case("en") {
            return None;
        }
        let exact = have.iter().find(|(_, code)| code.eq_ignore_ascii_case(w));
        let close = || have.iter().find(|(_, code)| base(code).eq_ignore_ascii_case(base(w)) && traditional(code) == traditional(w));
        if let Some((i, _)) = exact.or_else(close) {
            return Some(*i);
        }
    }
    None
}

fn base(code: &str) -> &str {
    code.split('-').next().unwrap_or(code)
}

/// Whether a language code means Chinese in traditional characters, which a reader of
/// simplified ones shouldn't be given, or the other way round.
fn traditional(code: &str) -> bool {
    base(code).eq_ignore_ascii_case("zh") && code.split('-').skip(1).any(|p| ["hant", "tw", "hk", "mo"].iter().any(|t| p.eq_ignore_ascii_case(t)))
}

/// `english` in the language in use.
pub fn t(english: &'static str) -> &'static str {
    current().and_then(|l| l.phrase(english)).unwrap_or(english)
}

/// `phrase` with each `{name}` replaced by its value. What a value holds is never filled in
/// again, so a file named `{size}.txt` stays that.
pub fn fill(phrase: &str, values: &[(&str, &dyn std::fmt::Display)]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(phrase.len() + 32);
    let mut rest = phrase;
    while let Some((before, after)) = rest.split_once('{') {
        out.push_str(before);
        let value = after.split_once('}').and_then(|(name, tail)| values.iter().find(|(n, _)| *n == name).map(|(_, v)| (v, tail)));
        rest = match value {
            Some((v, tail)) => {
                let _ = write!(out, "{v}");
                tail
            }
            None => {
                out.push('{');
                after
            }
        };
    }
    out.push_str(rest);
    out
}

/// A phrase kept in a constant, for [`t`](crate::lang::t) to translate when it is shown.
#[macro_export]
macro_rules! phrase {
    ($english:literal) => {
        $english
    };
}

/// A phrase in the language in use, with its `{parts}` filled in:
/// `tf!("{n} files", n = files.len())`; `tf!("{n} files", n)` for a variable of that name.
#[macro_export]
macro_rules! tf {
    ($english:literal $(, $name:ident $(= $value:expr)?)* $(,)?) => {
        $crate::lang::fill($crate::lang::t($english), &[$((stringify!($name), &$crate::tf!(@value $name $(= $value)?))),*])
    };
    (@value $name:ident = $value:expr) => { $value };
    (@value $name:ident) => { $name };
}
