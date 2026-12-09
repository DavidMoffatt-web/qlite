//! The README's "What it previews" table names every file type qlite can preview.
//!
//! Each switch in `settings::SWITCHES` carries a README word; this fails until that word is
//! in the table, so the public format list keeps up with the code.

use qlite::settings::SWITCHES;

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
    for t in SWITCHES.iter().filter(|t| !NOT_LISTED.contains(&t.name)) {
        if t.readme.is_empty() {
            missing.push(format!("{}: give it a README word in settings::SWITCHES and add it to the README table", t.name));
        } else if !words.contains(&t.readme.to_lowercase()) {
            missing.push(format!("{}: the README table doesn't mention \"{}\"", t.name, t.readme));
        }
    }
    assert!(missing.is_empty(), "README \"What it previews\" is behind:\n{}", missing.join("\n"));
}
