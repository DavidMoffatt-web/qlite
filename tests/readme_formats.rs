//! The README's "What it previews" table names every file type qlite can preview.
//!
//! A new entry in `settings::TYPES` fails here until it gets a word below and a mention in
//! that table, so the public format list keeps up with the code.

use qlite::settings::TYPES;

/// For each type, one word the README table must contain (whole word, any case).
const README_WORD: &[(&str, &str)] = &[
    ("pdf", "PDF"),
    ("sheet", "xlsx"),
    ("csv", "csv"),
    ("text", "text"),
    ("markdown", "Markdown"),
    ("svg", "SVG"),
    ("image", "png"),
    ("raw", "RAW"),
    ("psd", "psd"),
    ("docx", "docx"),
    ("doc", "doc"),
    ("rtf", "rtf"),
    ("odt", "odt"),
    ("epub", "epub"),
    ("ipynb", "ipynb"),
    ("pptx", "pptx"),
    ("ppt", "ppt"),
    ("odp", "odp"),
    ("mail", "msg"),
    ("zip", "zip"),
    ("ics", "calendar"),
    ("vcf", "contact"),
    ("sqlite", "SQLite"),
    ("font", "fonts"),
    ("program", "exe"),
    ("certificate", "certificates"),
    ("torrent", "torrents"),
    ("audio", "mp3"),
    ("video", "mp4"),
    ("folder", "folders"),
];

/// Types with no README row of their own.
const NOT_LISTED: &[&str] = &["other"];

fn preview_table_words() -> Vec<String> {
    let readme = include_str!("../README.md");
    let start = readme.find("## What it previews").expect("README has a \"What it previews\" section");
    let rest = &readme[start + 2..];
    let section = &rest[..rest.find("\n## ").unwrap_or(rest.len())];
    section.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect()
}

#[test]
fn every_file_type_is_named_in_the_readme_table() {
    let words = preview_table_words();
    let mut missing = Vec::new();
    for ty in TYPES.iter().filter(|t| !NOT_LISTED.contains(t)) {
        match README_WORD.iter().find(|(t, _)| t == ty) {
            None => missing.push(format!("{ty}: add it to README_WORD in this test and to the README table")),
            Some((_, word)) if !words.contains(&word.to_lowercase()) => {
                missing.push(format!("{ty}: the README table doesn't mention \"{word}\""))
            }
            Some(_) => {}
        }
    }
    assert!(missing.is_empty(), "README \"What it previews\" is behind:\n{}", missing.join("\n"));
}

#[test]
fn the_word_list_names_only_real_types() {
    for (ty, _) in README_WORD {
        assert!(TYPES.contains(ty), "{ty} is not in settings::TYPES any more");
    }
}
