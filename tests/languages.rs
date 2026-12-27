//! The translations in `lang/`. `lang/template.toml` lists every phrase qlite shows; each
//! language file has the same phrases, with an empty translation for one still to do.
//!
//! After adding, changing or removing a phrase in the code, run
//! `QLITE_LANG=update cargo test --test languages`: it rewrites the template and every language
//! file, keeping each translation whose English is unchanged.

use std::{
    fs,
    path::{Path, PathBuf},
};

use qlite::lang::{fill, in_use, match_language, t, Choice, LANGUAGES};
use qlite::tf;

#[path = "../src/lang_file.rs"]
mod lang_file;

/// Where phrases are, with the heading each file's go under. A phrase anywhere else fails
/// `every_phrase_is_listed` until its file is added here.
const PLACES: &[(&str, &str)] = &[
    ("win/tray.rs", "The tray icon and its menu"),
    ("win/settings_window.rs", "The settings window"),
    ("settings.rs", "The settings window: File types"),
    ("file_managers.rs", "The settings window: File managers"),
    ("hotkey.rs", "The settings window: why a key can't be the preview key"),
    ("update.rs", "The settings window: updates"),
    ("update/offer.rs", "The settings window: who updates this copy"),
    ("win/update.rs", "The settings window: an update under way"),
    ("helper/mod.rs", "Notices from the tray icon"),
    ("shown.rs", "A preview's title"),
    ("win/viewer.rs", "The window menu (Alt+Space)"),
    ("documents/title_bar.rs", "Hints under the title bar's buttons"),
    ("documents/pin_button.rs", "The Pin button"),
    ("documents/toggle.rs", "The Fill / Fit and Wrap buttons in a preview's corner: there is room for about two characters or five letters"),
    ("documents/shield.rs", "The shield's hint"),
    ("documents/show_all.rs", "The Show all button"),
    ("documents/link_strip.rs", "Pictures on another computer. These are safety warnings: keep their full meaning"),
    ("win/container.rs", "Pictures on another computer: the question. A safety warning too"),
    ("documents/file_card.rs", "The card for a file with no preview"),
];

const TEMPLATE_HEAD: &str = "\
# Every phrase qlite shows that can be translated. To add a language, copy this file to
# lang/<code>.toml (de.toml, pt-BR.toml, ...) and fill it in: see docs/translating.md.

# The language's own name for itself, such as \"Deutsch\".
name = \"\"
# true until someone who speaks the language has checked it.
draft = true
";

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// The phrases in one source file: the literal after `t(`, `tf!(` or `phrase!(`.
fn phrases_in(source: &str) -> Vec<String> {
    let mut out = Vec::new();
    let source = source.split("#[cfg(test)]\nmod ").next().unwrap_or("");
    // Elsewhere `t` is some other function.
    if !["lang::", "tf!", "phrase!"].iter().any(|w| source.contains(w)) {
        return out;
    }
    for (at, _) in source.match_indices('(') {
        let before = &source[..at];
        let word = before.rsplit(|c: char| !(c.is_alphanumeric() || c == '_' || c == '!')).next().unwrap_or("");
        let line = before.rsplit('\n').next().unwrap_or("");
        if !matches!(word, "t" | "tf!" | "phrase!") || line.trim_start().starts_with("//") {
            continue;
        }
        if let Some(body) = source[at + 1..].trim_start().strip_prefix('"') {
            out.push(literal(body));
        }
    }
    out
}

/// A Rust string literal's text, given what follows its opening quote.
fn literal(body: &str) -> String {
    let mut out = String::new();
    let mut chars = body.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => return out,
            '\\' => match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(c @ ('"' | '\\' | '\'')) => out.push(c),
                Some('\n') => while chars.next_if(|c| c.is_whitespace()).is_some() {},
                other => panic!("teach this test the escape \\{other:?}"),
            },
            c => out.push(c),
        }
    }
    panic!("a string literal with no end");
}

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            sources(&p, out);
        } else if p.extension().is_some_and(|e| e == "rs") {
            out.push(p);
        }
    }
}

/// Every phrase in the code, under its heading, each listed once.
fn listed() -> Vec<(&'static str, Vec<String>)> {
    let src = root().join("src");
    let mut files = Vec::new();
    sources(&src, &mut files);
    for f in &files {
        let name = f.strip_prefix(&src).unwrap().to_string_lossy().replace('\\', "/");
        if name != "lang.rs" && !PLACES.iter().any(|(p, _)| *p == name) {
            let found = phrases_in(&fs::read_to_string(f).unwrap());
            assert!(found.is_empty(), "add src/{name} to PLACES in tests/languages.rs: it has {found:?}");
        }
    }
    let mut seen: Vec<String> = Vec::new();
    let mut out = Vec::new();
    for (place, heading) in PLACES {
        let mut mine = phrases_in(&fs::read_to_string(src.join(place)).unwrap());
        mine.retain(|p| !seen.contains(p) && { seen.push(p.clone()); true });
        out.push((*heading, mine));
    }
    out
}

fn write_phrases(translation: impl Fn(&str) -> String) -> String {
    let mut out = String::new();
    for (heading, phrases) in listed() {
        if !phrases.is_empty() {
            out += &format!("\n# {heading}\n");
        }
        for p in phrases {
            out += &format!("{} = {}\n", lang_file::quote(&p), lang_file::quote(&translation(&p)));
        }
    }
    out
}

fn language_files() -> Vec<PathBuf> {
    let mut files: Vec<_> = fs::read_dir(root().join("lang")).unwrap().flatten().map(|e| e.path()).collect();
    files.retain(|p| p.file_name().is_some_and(|n| n != "template.toml"));
    files.sort();
    files
}

#[test]
fn every_phrase_is_listed() {
    let update = std::env::var("QLITE_LANG").is_ok_and(|v| v == "update");
    let template = root().join("lang/template.toml");
    let want = TEMPLATE_HEAD.to_string() + &write_phrases(|_| String::new());
    if update {
        fs::write(&template, &want).unwrap();
    }
    let have = fs::read_to_string(&template).unwrap_or_default().replace("\r\n", "\n");
    assert!(have == want, "lang/template.toml doesn't match the code: run QLITE_LANG=update cargo test --test languages");

    let all: Vec<String> = listed().into_iter().flat_map(|(_, p)| p).collect();
    for path in language_files() {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let text = fs::read_to_string(&path).unwrap().replace("\r\n", "\n");
        let mut file = lang_file::parse(&text).unwrap_or_else(|e| panic!("lang/{name}: {e}"));
        if update {
            // What comes before the first heading (the name, who translated it) stays.
            let head: Vec<&str> = text.lines().take_while(|l| !l.starts_with('"')).collect();
            let head = head.join("\n");
            let first = format!("# {}", PLACES[0].1);
            let head = head.split(&first).next().unwrap().trim_end();
            let body = write_phrases(|p| file.phrases.iter().find(|(_, e, _)| e == p).map_or(String::new(), |(_, _, v)| v.clone()));
            fs::write(&path, format!("{head}\n{body}")).unwrap();
            file = lang_file::parse(&fs::read_to_string(&path).unwrap()).unwrap();
        }
        for (line, english, _) in &file.phrases {
            assert!(all.contains(english), "lang/{name} line {line}: qlite has no phrase {english:?} (any more?)");
        }
    }
}

#[test]
fn language_files_are_named_by_code_and_say_their_own_name() {
    assert_eq!(LANGUAGES.len(), language_files().len());
    for l in LANGUAGES {
        assert!(l.code.split('-').all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric())), "{}", l.code);
        assert_ne!(l.code, "en", "English is the code's own");
        assert_eq!(Choice::from_name(&l.code.to_lowercase()).map(Choice::name), Some(l.code));
    }
}

#[test]
fn a_file_that_would_lose_a_filled_in_part_is_refused() {
    let file = |line: &str| lang_file::parse(&format!("name = \"X\"\n{line}\n"));
    assert!(file(r#""{n} bytes" = "{n} Bytes""#).is_ok());
    assert!(file(r#""{n} bytes" = """#).is_ok(), "still to do");
    assert!(file(r#""{n} bytes" = "Bytes""#).unwrap_err().contains("line 2"));
    assert!(file(r#""{n} bytes" = "{m} Bytes""#).is_err());
    assert!(file(r#""File" = Datei"#).is_err());
    assert!(file("\"File\" = \"a\"\n\"File\" = \"b\"").unwrap_err().contains("twice"));
    assert!(lang_file::parse(r#""File" = "Datei""#).unwrap_err().contains("name"));
    let f = file(r#""a \"b\"\n" = "c = \"d\"" # note"#).unwrap();
    assert_eq!(f.phrases, [(2, "a \"b\"\n".to_string(), "c = \"d\"".to_string())]);
}

#[test]
fn windows_languages_pick_the_first_qlite_has() {
    let have = [(0, "de"), (1, "pt-BR"), (2, "zh-CN")];
    let pick = |wanted: &[&str]| match_language(&wanted.iter().map(|s| s.to_string()).collect::<Vec<_>>(), &have);
    assert_eq!(pick(&["zh-CN"]), Some(2));
    assert_eq!(pick(&["zh-Hans-SG"]), Some(2));
    assert_eq!(pick(&["zh-TW"]), None, "traditional characters aren't simplified ones");
    assert_eq!(pick(&["zh-Hant-HK", "de-AT"]), Some(0));
    assert_eq!(pick(&["pt-PT"]), Some(1));
    assert_eq!(pick(&["en-GB", "de-DE"]), None, "English comes first for this user");
    assert_eq!(pick(&["fr-FR", "de-DE"]), Some(0));
    assert_eq!(pick(&[]), None);
}

#[test]
fn parts_are_filled_in_once_and_in_any_order() {
    assert_eq!(fill("{b} then {a}", &[("a", &1), ("b", &"{a}")]), "{a} then 1");
    assert_eq!(fill("{gone} {", &[]), "{gone} {");
    let n = 3;
    assert_eq!(tf!("{n} bytes", n), "3 bytes");
}

#[test]
fn nothing_is_translated_until_a_language_is_chosen() {
    assert_eq!(in_use(), "en");
    assert_eq!(t("Settings"), "Settings");
}

#[test]
fn a_draft_is_used_only_when_picked() {
    for (i, l) in LANGUAGES.iter().enumerate() {
        let auto = qlite::lang::for_windows(&[l.code.to_string()]);
        assert_eq!(auto, (!l.draft).then_some(i), "{}", l.code);
    }
}
