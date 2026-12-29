//! Ways qlite has broken that neither the compiler nor a lint can see, looked for in the
//! source, the build workflow and the docs. docs/guardrails.md says which breakage each is for.
//! These read text, so they are kept to plain rules; what fails says what to do instead.

use std::{collections::BTreeMap, path::Path};

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn files(dir: &str, ext: &str, out: &mut Vec<(String, String)>) {
    for e in std::fs::read_dir(root().join(dir)).unwrap().flatten() {
        let rel = format!("{dir}/{}", e.file_name().to_string_lossy());
        if e.path().is_dir() {
            files(&rel, ext, out);
        } else if rel.ends_with(ext) {
            out.push((rel, std::fs::read_to_string(e.path()).unwrap().replace("\r\n", "\n")));
        }
    }
}

/// The app's source, file by file: its lines that are code (no comments, no unit tests).
fn code() -> Vec<(String, Vec<String>)> {
    let mut all = Vec::new();
    files("src", ".rs", &mut all);
    assert!(all.len() > 100, "the scan found the source");
    all.into_iter()
        .map(|(path, text)| {
            let mut lines = Vec::new();
            let mut rest = text.lines().peekable();
            while let Some(l) = rest.next() {
                if l == "#[cfg(test)]" && rest.peek().is_some_and(|n| n.starts_with("mod ") && n.ends_with('{')) {
                    rest.by_ref().find(|l| *l == "}"); // code can follow the unit tests
                } else if !l.trim_start().starts_with("//") {
                    lines.push(l.to_string());
                }
            }
            (path, lines)
        })
        .collect()
}

/// A constant declared here (`const NAME: T = value`, not inside a macro of ours): its name and
/// what it is set to.
fn constant(line: &str) -> Option<(&str, &str)> {
    let l = line.trim_start();
    let l = l.strip_prefix("pub(super) ").or(l.strip_prefix("pub(crate) ")).or(l.strip_prefix("pub ")).unwrap_or(l);
    let (name, rest) = l.strip_prefix("const ")?.split_once(':')?;
    Some((name.trim(), rest.split_once('=')?.1))
}

#[test]
fn window_numbers_are_declared_where_a_clash_does_not_compile() {
    let mut wrong = Vec::new();
    for (path, lines) in code().iter().filter(|(p, _)| p.starts_with("src/win/")) {
        for l in lines {
            let Some((name, value)) = constant(l) else { continue };
            if name.starts_with("ID_") || name.starts_with("IDC_") || name.ends_with("_TIMER") || value.contains("WM_APP") || value.contains("WM_USER") {
                wrong.push(format!("{path}: {name}"));
            }
        }
        for l in lines.iter().filter(|l| l.contains("SetTimer(")) {
            let id = l.split_once("SetTimer(").and_then(|(_, a)| a.split(',').nth(1)).unwrap_or("").trim();
            if !id.ends_with("_TIMER") && !l.contains("fn SetTimer") {
                wrong.push(format!("{path}: a timer numbered {id:?}; name it ..._TIMER"));
            }
        }
        // One block for each kind of number, so that all of a window's are compared.
        let text = lines.join("\n");
        for kind in ["const ID_", "_TIMER ", "WM_APP +"] {
            let blocks = text.split("distinct! {").skip(1).filter(|b| b.split("\n}").next().is_some_and(|b| b.contains(kind))).count();
            if blocks > 1 {
                wrong.push(format!("{path}: {blocks} distinct! blocks hold {kind:?}: put them in one"));
            }
        }
    }
    assert!(wrong.is_empty(), "declare these with qlite::distinct! (src/distinct.rs):\n{}", wrong.join("\n"));
}

#[test]
fn hand_over_tags_differ() {
    let mut seen: BTreeMap<String, String> = BTreeMap::new();
    for (path, lines) in code() {
        for l in lines {
            let Some((name, value)) = constant(&l) else { continue };
            let value = value.trim().trim_end_matches(';').split(';').next().unwrap().replace('_', "").to_lowercase();
            if value.starts_with("0x716c") {
                if let Some(other) = seen.insert(value, name.to_string()) {
                    panic!("{path}: {name} has the same tag as {other}: the receiver would take one for the other");
                }
            }
        }
    }
    assert!(seen.len() >= 20, "the scan found the tags: {seen:?}");
}

#[test]
fn window_state_cannot_be_borrowed_twice() {
    let mut wrong = Vec::new();
    for (path, lines) in code().into_iter().filter(|(p, _)| p.starts_with("src/win/")) {
        let mut in_statics = false;
        for l in &lines {
            in_statics |= l.contains("thread_local!");
            if in_statics && l.contains("RefCell") {
                wrong.push(format!("{path}: {}", l.trim()));
            }
            in_statics &= !l.starts_with('}') && l.trim() != "}";
        }
    }
    assert!(wrong.is_empty(), "a message can arrive while a window's state is in use, and a second RefCell borrow ends qlite: use UiCell (src/ui_cell.rs):\n{}", wrong.join("\n"));
}

/// Files of `src/documents` that reach the disk by themselves, how many lines of each do, and
/// what for. Everything else goes through `documents::file_access`: a contained Viewer can't open
/// files by name, and a name from a previewed file can lead to another computer.
const BY_NAME: &[(&str, usize, &str)] = &[
    ("src/documents/file_access.rs", 7, "is that way in"),
    ("src/documents/linked.rs", 2, "follows a link's folders one by one, before anything opens it"),
    ("src/documents/listing.rs", 14, "its own copies of files opened from an archive"),
    ("src/documents/mail/stack.rs", 4, "its own copies of attachments"),
];

#[test]
fn documents_open_files_only_through_file_access() {
    let needles = ["std::fs::", "fs::read", "fs::File", "File::open", "File::options", "File::create", "OpenOptions", ".exists()", ".try_exists()", "canonicalize(", ".read_link(", ".read_dir(", ".symlink_metadata(", "path.metadata()", "path.is_file()", "path.is_dir()"];
    let mut found: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (path, lines) in code().into_iter().filter(|(p, _)| p.starts_with("src/documents/")) {
        for l in lines {
            // A type's name in a signature, or an import, opens nothing.
            let l = l.replace("std::fs::File", "File").replace("std::fs::Metadata", "").replace("std::fs::FileTimes", "").replace("CompoundFile", "Compound").replace("fs::File,", "");
            if needles.iter().any(|n| l.contains(n)) && !l.contains("file_access::") && !l.trim_start().starts_with("use ") {
                found.entry(path.clone()).or_default().push(l.trim().to_string());
            }
        }
    }
    let count = |p: &str| BY_NAME.iter().find(|b| b.0 == p).map_or(0, |b| b.1);
    let mut wrong: Vec<String> = found.iter().filter(|(p, l)| l.len() != count(p)).map(|(p, l)| format!("{p}: {} lines, not {}:\n    {}", l.len(), count(p), l.join("\n    "))).collect();
    wrong.extend(BY_NAME.iter().filter(|b| !found.contains_key(b.0)).map(|b| format!("{}: none any more; take it off the list", b.0)));
    assert!(wrong.is_empty(), "use documents::file_access. Only for qlite's own files, change BY_NAME:\n{}", wrong.join("\n"));
}

#[test]
fn a_lint_is_switched_off_only_with_a_reason() {
    let mut wrong = Vec::new();
    for (path, lines) in code() {
        for (i, l) in lines.iter().enumerate() {
            let lint = ["clippy::string_slice", "clippy::disallowed_methods", "clippy::cast_ptr_alignment", "unused_must_use"].iter().any(|n| l.contains(n));
            if l.contains("allow(") && lint || l.contains("expect(clippy") && !lines[i..(i + 3).min(lines.len())].concat().contains("reason = ") {
                wrong.push(format!("{path}: {}", l.trim()));
            }
        }
    }
    let mut tests = Vec::new();
    files("tests", ".rs", &mut tests);
    let ignore = concat!("#[", "ignore");
    wrong.extend(tests.iter().filter(|(_, t)| t.contains(ignore)).map(|(p, _)| format!("{p}: a test that never runs")));
    assert!(wrong.is_empty(), "write #[expect(the lint, reason = \"...\")], and run every test:\n{}", wrong.join("\n"));
}

// ---- the build ---------------------------------------------------------------------------------

/// The jobs of the build workflow: (name, its lines).
fn jobs() -> Vec<(String, String)> {
    let text = std::fs::read_to_string(root().join(".github/workflows/build.yml")).unwrap().replace("\r\n", "\n");
    let mut out: Vec<(String, String)> = Vec::new();
    for l in text.split_once("\njobs:\n").expect("jobs").1.lines() {
        match l.strip_prefix("  ").filter(|n| !n.starts_with([' ', '#']) && n.ends_with(':')) {
            Some(name) => out.push((name.trim_end_matches(':').to_string(), String::new())),
            None => {
                if let Some(j) = out.last_mut() {
                    j.1 += l;
                    j.1 += "\n";
                }
            }
        }
    }
    out
}

#[test]
fn nothing_is_published_that_failed_the_checks() {
    let jobs = jobs();
    let job = |n: &str| &jobs.iter().find(|j| j.0 == n).unwrap_or_else(|| panic!("no {n} job")).1;
    assert!(job("checks").contains("run: tools/check.sh\n"), "the checks job runs what a commit runs");
    for (name, body) in &jobs {
        // A mirror that hung once held up a release for hours.
        assert!(body.contains("\n    timeout-minutes: ") || body.starts_with("    timeout-minutes: "), "the {name} job needs a timeout-minutes");
        assert!(!body.contains("continue-on-error"), "the {name} job may not go on after an error");
        if body.contains("contents: write") {
            let needs = body.lines().find(|l| l.trim_start().starts_with("needs:")).unwrap_or("");
            for n in ["build", "audit", "checks"] {
                assert!(needs.contains(n), "the {name} job publishes, so it needs {n}");
            }
        }
    }
    assert!(job("build").contains("tools/exe-imports.txt"), "the build compares the DLLs qlite.exe needs with that list");
}

#[test]
fn the_exe_may_need_only_dlls_every_windows_has() {
    // Media Foundation is missing from Windows N: linked at start-up, qlite didn't start there.
    // These are loaded when first used instead.
    let list = include_str!("../tools/exe-imports.txt").to_lowercase();
    for dll in ["mf.dll", "mfplat.dll", "mfreadwrite.dll", "mfplay.dll", "evr.dll", "pdfium.dll", "libgcc", "libstdc", "libwinpthread"] {
        assert!(!list.lines().any(|l| l.starts_with(dll)), "{dll} may not be needed at start-up");
    }
}

#[test]
fn links_in_the_docs_lead_somewhere() {
    let mut docs = Vec::new();
    files("docs", ".md", &mut docs);
    for f in std::fs::read_dir(root()).unwrap().flatten() {
        let name = f.file_name().to_string_lossy().into_owned();
        if name.ends_with(".md") {
            docs.push((name, std::fs::read_to_string(f.path()).unwrap()));
        }
    }
    let mut broken = Vec::new();
    for (path, text) in &docs {
        let dir = Path::new(path).parent().unwrap();
        for target in text.split("](").skip(1).filter_map(|t| t.split(')').next()) {
            let target = target.split(['#', ' ']).next().unwrap();
            if target.is_empty() || target.contains("://") || target.starts_with("mailto:") || target.starts_with("../../") {
                continue; // elsewhere, or a page of the repo's site (../../releases)
            }
            if !root().join(dir).join(target).exists() {
                broken.push(format!("{path}: {target}"));
            }
        }
    }
    assert!(broken.is_empty(), "links to files that aren't there:\n{}", broken.join("\n"));
}
