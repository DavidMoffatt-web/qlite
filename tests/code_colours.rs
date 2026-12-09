//! Source code colouring in the text view: keywords, strings, comments and numbers.

use qlite::documents::syntax::{self, code, State, Syntax};
use qlite::documents::Color;

/// The colour of `needle`'s first byte in `line`, lexed as a file with extension `ext`
/// starting in `state`.
fn colour(ext: &str, line: &str, needle: &str, state: &mut State) -> Option<Color> {
    let at = line.find(needle).unwrap_or_else(|| panic!("{needle:?} not in {line:?}"));
    syntax::spans(Syntax::for_extension(ext), line, state).into_iter().find(|(r, _)| r.contains(&at)).map(|s| s.1)
}

fn one(ext: &str, line: &str, needle: &str) -> Option<Color> {
    colour(ext, line, needle, &mut State::Text)
}

#[test]
fn common_languages_get_keywords_strings_comments_and_numbers() {
    for ext in ["c", "cpp", "cs", "java", "js", "ts", "rs", "go"] {
        let line = "return \"hi\" + 42; // done";
        assert_eq!(one(ext, line, "return"), Some(syntax::LITERAL), "{ext}");
        assert_eq!(one(ext, line, "\"hi\""), Some(syntax::STRING), "{ext}");
        assert_eq!(one(ext, line, "42"), Some(syntax::NUMBER), "{ext}");
        assert_eq!(one(ext, line, "// done"), Some(syntax::COMMENT), "{ext}");
        assert_eq!(one(ext, "let returned = 1", "returned"), None, "{ext}: part of a word is not a keyword");
    }
    assert_eq!(one("py", "def f(x):  # note", "def"), Some(syntax::LITERAL));
    assert_eq!(one("py", "def f(x):  # note", "# note"), Some(syntax::COMMENT));
    assert_eq!(one("sql", "SELECT name FROM t -- all", "SELECT"), Some(syntax::LITERAL), "SQL keywords in any case");
    assert_eq!(one("ps1", "if ($Path -eq $null) {}", "$Path"), Some(syntax::KEY));
    assert_eq!(one("ps1", "if ($Path -eq $null) {}", "-eq"), Some(syntax::LITERAL));
    assert_eq!(one("bat", "REM a comment", "REM"), Some(syntax::COMMENT));
    assert_eq!(one("bat", "echo remove", "remove"), None, "rem inside a line is not a comment");
}

#[test]
fn a_rust_lifetime_is_not_a_string() {
    let line = "fn f<'a>(s: &'a str) -> char { 'x' }";
    assert_eq!(one("rs", line, "a>"), None);
    assert_eq!(one("rs", line, "'x'"), Some(syntax::STRING));
}

#[test]
fn block_comments_and_long_strings_carry_to_the_next_line() {
    let mut st = State::Text;
    assert_eq!(colour("c", "int a; /* start", "/*", &mut st), Some(syntax::COMMENT));
    assert_eq!(colour("c", "still */ int b;", "still", &mut st), Some(syntax::COMMENT));
    assert_eq!(st, State::Text);

    let mut st = State::Text;
    colour("py", "x = \"\"\"doc", "x", &mut st);
    assert_eq!(colour("py", "more\"\"\" + y", "more", &mut st), Some(syntax::STRING));
    assert_eq!(st, State::Text);

    let mut st = State::Text;
    colour("js", "const s = `a", "const", &mut st);
    assert_eq!(colour("js", "b` + 1", "b", &mut st), Some(syntax::STRING));
    assert!(Syntax::for_extension("js").carries_state());
    assert!(!Syntax::for_extension("ini").carries_state());
}

#[test]
fn config_files_colour_sections_keys_and_comments() {
    assert_eq!(one("ini", "[server]", "[server]"), Some(syntax::TAG));
    assert_eq!(one("toml", "port = 8080", "port"), Some(syntax::KEY));
    assert_eq!(one("toml", "port = 8080", "8080"), Some(syntax::NUMBER));
    assert_eq!(one("ini", "; note", "; note"), Some(syntax::COMMENT));
    assert_eq!(one("yaml", "name: qlite # app", "name"), Some(syntax::KEY));
    assert_eq!(one("yaml", "name: qlite # app", "# app"), Some(syntax::COMMENT));
    assert_eq!(one("diff", "+added", "+added"), Some(code::ADDED));
    assert_eq!(one("diff", "-gone", "-gone"), Some(code::REMOVED));
}

#[test]
fn every_language_extension_is_offered_as_text() {
    for lang in code::LANGS {
        for ext in lang.exts {
            let name = format!("a.{ext}");
            let t = qlite::documents::type_of(std::path::Path::new(&name));
            // .mts is AVCHD video before it is a TypeScript module.
            assert!(t == "text" || (*ext == "mts" && t == "video"), "{ext} is {t}");
        }
    }
}
