//! qlite stays lean: every crate it links is on the list below, and adding one is a decision
//! David makes. A new entry in Cargo.toml fails here until it is added to `APPROVED` with
//! his OK, alongside the exe size and memory it costs.

/// Crates the app links (`[dependencies]` and the Windows-only sections).
const APPROVED: &[&str] = &[
    "calamine",
    "memmap2",
    "memchr",
    "cfb",
    "quick-xml",
    "zip",
    "flate2",
    "pulldown-cmark",
    "image-webp",
    "sevenz-rust2",
    "lzma-rust2",
    "bzip2",
    "resvg",
    "pdfium-render",
    "windows-core",
    "windows",
];

/// Names of the crates in every dependency section except `[dev-dependencies]` and
/// `[build-dependencies]`, which never reach the exe.
fn linked_crates(manifest: &str) -> Vec<String> {
    let mut crates = Vec::new();
    let mut in_deps = false;
    for line in manifest.lines().map(str::trim) {
        if let Some(header) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            // `[target.'cfg(windows)'.dependencies.windows]` names its crate in the header.
            if let Some((_, name)) = header.split_once("dependencies.") {
                if !header.contains("dev-dependencies") && !header.contains("build-dependencies") {
                    crates.push(name.to_string());
                }
                in_deps = false;
            } else {
                in_deps = header.ends_with("dependencies")
                    && !header.ends_with("dev-dependencies")
                    && !header.ends_with("build-dependencies");
            }
            continue;
        }
        if in_deps && !line.starts_with('#') {
            if let Some((name, _)) = line.split_once('=') {
                crates.push(name.trim().to_string());
            }
        }
    }
    crates
}

#[test]
fn every_linked_crate_is_approved() {
    let new: Vec<_> = linked_crates(include_str!("../Cargo.toml"))
        .into_iter()
        .filter(|c| !APPROVED.contains(&c.as_str()))
        .collect();
    assert!(new.is_empty(), "new crates need David's OK before joining APPROVED: {new:?}");
}

#[test]
fn the_reader_finds_each_kind_of_section() {
    let manifest = "[dependencies]\na = \"1\"\n# c = \"1\"\n[dev-dependencies]\nb = \"1\"\n\
                    [target.'cfg(windows)'.dependencies]\nw = \"1\"\n\
                    [target.'cfg(windows)'.dependencies.x]\nversion = \"1\"\n";
    assert_eq!(linked_crates(manifest), ["a", "w", "x"]);
}
