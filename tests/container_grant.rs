//! The grant rule for Viewers in an AppContainer: what a `FILE_REQUEST` may reach from the
//! anchor, and which given file the Viewer names as the anchor.

use std::path::{Path, PathBuf};

use qlite::handover::FileKind;
use qlite::helper::grant::{anchor_for, grant, same, Anchor, Given, Grant, Refusal};

fn file(real: &str) -> Option<Anchor<'_>> {
    Some(Anchor { real, is_dir: false, given: true })
}

fn dir(real: &str) -> Option<Anchor<'_>> {
    Some(Anchor { real, is_dir: true, given: true })
}

fn open_beside(p: &str) -> Grant {
    Grant::OpenBeside(PathBuf::from(p))
}

#[test]
fn a_file_reaches_itself_its_mark_and_checksum_files() {
    let a = file(r"C:\Users\d\Downloads\tool.exe");
    assert_eq!(grant(FileKind::File, r"C:\Users\d\Downloads\tool.exe", a, false), open_beside(r"C:\Users\d\Downloads\tool.exe"));
    assert_eq!(
        grant(FileKind::File, r"C:\Users\d\Downloads\tool.exe:Zone.Identifier", a, false),
        open_beside(r"C:\Users\d\Downloads\tool.exe:Zone.Identifier")
    );
    assert_eq!(grant(FileKind::File, r"C:\Users\d\Downloads\SHA256SUMS", a, false), open_beside(r"C:\Users\d\Downloads\SHA256SUMS"));
    assert_eq!(grant(FileKind::File, r"C:\Users\d\Downloads\TOOL.EXE.sha256", a, false), open_beside(r"C:\Users\d\Downloads\TOOL.EXE.sha256"));
}

#[test]
fn a_file_never_reaches_its_neighbours() {
    let a = file(r"C:\Users\d\Downloads\notes.md");
    assert_eq!(grant(FileKind::File, r"C:\Users\d\Downloads\secret.txt", a, false), Grant::Refuse(Refusal::NotBeside));
    assert_eq!(grant(FileKind::File, r"C:\Users\d\Downloads\other.md:Zone.Identifier", a, false), Grant::Refuse(Refusal::NotBeside));
    // A checksum file named after the anchor is beside it, whatever the anchor is.
    assert_eq!(grant(FileKind::File, r"C:\Users\d\Downloads\notes.md.sha256", a, false), open_beside(r"C:\Users\d\Downloads\notes.md.sha256"));
}

#[test]
fn only_the_name_is_taken_from_the_request() {
    // The folder is always the anchor's real one, whatever folder the request names.
    let a = file(r"C:\Users\d\Downloads\tool.exe");
    assert_eq!(grant(FileKind::File, r"C:\Windows\System32\tool.exe", a, false), open_beside(r"C:\Users\d\Downloads\tool.exe"));
    assert_eq!(grant(FileKind::File, r"\\evil\share\tool.exe", a, false), open_beside(r"C:\Users\d\Downloads\tool.exe"));
    // A file in a drive's root stays in that root.
    assert_eq!(grant(FileKind::File, r"D:\x\a.exe.sha256", file(r"D:\a.exe"), false), open_beside(r"D:\a.exe.sha256"));
}

#[test]
fn nothing_without_an_anchor_unless_given_before() {
    for kind in [FileKind::File, FileKind::Folder, FileKind::Any, FileKind::Picture, FileKind::AllowServers] {
        assert_eq!(grant(kind, r"C:\a\b.md", None, false), Grant::Refuse(Refusal::NoAnchor), "{kind:?}");
    }
    assert_eq!(grant(FileKind::File, r"C:\a\b.md", None, true), Grant::Open(PathBuf::from(r"C:\a\b.md")));
    assert_eq!(grant(FileKind::Folder, r"C:\a", None, true), Grant::Open(PathBuf::from(r"C:\a")));
    // Given before covers files and folders only.
    assert_eq!(grant(FileKind::Picture, r"C:\a\b.png", None, true), Grant::Refuse(Refusal::NoAnchor));
}

#[test]
fn a_folder_is_only_ever_the_anchors_own() {
    let a = file(r"C:\Users\d\Pictures\cat.jpg");
    assert_eq!(grant(FileKind::Folder, r"C:\Users\d\Pictures", a, false), Grant::Open(PathBuf::from(r"C:\Users\d\Pictures")));
    // Reached another way (a mapped drive): same last name, the real folder is opened.
    assert_eq!(grant(FileKind::Folder, r"P:\pictures\", a, false), Grant::Open(PathBuf::from(r"C:\Users\d\Pictures")));
    assert_eq!(grant(FileKind::Folder, r"C:\Users\d", a, false), Grant::Refuse(Refusal::OtherFolder));
    assert_eq!(grant(FileKind::Folder, r"C:\Users\d\Documents", a, false), Grant::Refuse(Refusal::OtherFolder));
    // A folder anchor is its own folder; a drive's root has no name to match.
    assert_eq!(grant(FileKind::Folder, r"C:\Users\d\Pictures", dir(r"C:\Users\d\Pictures\"), false), Grant::Open(PathBuf::from(r"C:\Users\d\Pictures")));
    assert_eq!(grant(FileKind::Folder, r"C:\", dir(r"C:\"), false), Grant::Refuse(Refusal::OtherFolder));
    assert_eq!(grant(FileKind::Folder, r"C:\x", file(r"C:\a.txt"), false), Grant::Refuse(Refusal::OtherFolder));
}

#[test]
fn either_kind_is_the_file_rule_then_the_folder_rule() {
    let a = file(r"C:\Users\d\Pictures\cat.jpg");
    assert_eq!(grant(FileKind::Any, r"C:\Users\d\Pictures\cat.jpg", a, false), open_beside(r"C:\Users\d\Pictures\cat.jpg"));
    assert_eq!(grant(FileKind::Any, r"C:\Users\d\Pictures", a, false), Grant::Open(PathBuf::from(r"C:\Users\d\Pictures")));
    assert_eq!(grant(FileKind::Any, r"C:\Users\d\Pictures\dog.jpg", a, false), Grant::Refuse(Refusal::OtherFolder));
    assert_eq!(grant(FileKind::Any, r"C:\x\y", None, true), Grant::Open(PathBuf::from(r"C:\x\y")));
}

#[test]
fn pictures_only_for_documents_that_link_them() {
    for doc in [r"C:\n\readme.md", r"C:\n\logo.svg", r"C:\n\check.ipynb"] {
        assert_eq!(
            grant(FileKind::Picture, r"C:\n\img\a.png", file(doc), false),
            Grant::Picture { from: PathBuf::from(doc), link: PathBuf::from(r"C:\n\img\a.png") }
        );
    }
    assert_eq!(grant(FileKind::Picture, r"C:\n\a.png", file(r"C:\n\report.pdf"), false), Grant::Refuse(Refusal::LinksNoPictures));
    assert_eq!(grant(FileKind::Picture, r"C:\n\secret.txt", file(r"C:\n\readme.md"), false), Grant::Refuse(Refusal::NotAPicture));
}

#[test]
fn a_document_the_helper_never_gave_reaches_no_pictures() {
    // Say one a Viewer wrote in its own temporary folder.
    let own = Some(Anchor { real: r"C:\Users\d\AppData\Local\Packages\qlite.preview\AC\Temp\x.md", is_dir: false, given: false });
    assert_eq!(grant(FileKind::Picture, r"C:\Users\d\Pictures\a.png", own, false), Grant::Refuse(Refusal::NotGiven));
    assert_eq!(grant(FileKind::AllowServers, r"\\nas", own, false), Grant::Refuse(Refusal::NotGiven));
}

#[test]
fn only_linking_documents_ask_the_user() {
    assert_eq!(grant(FileKind::AllowServers, r"\\nas", file(r"C:\n\readme.md"), false), Grant::AskUser { from: PathBuf::from(r"C:\n\readme.md") });
    assert_eq!(grant(FileKind::AllowServers, r"\\nas", file(r"C:\n\a.pdf"), false), Grant::Refuse(Refusal::LinksNoPictures));
}

#[test]
fn the_viewer_names_the_anchor_the_helper_judges_from() {
    let given = [Path::new(r"C:\a\one.exe"), Path::new(r"C:\b\two.md"), Path::new(r"C:\b\three.md")];
    // The file itself, wherever it is in the list.
    assert_eq!(anchor_for(&given, FileKind::File, Path::new(r"c:\A\ONE.exe")), Some(0));
    // Beside: the newest given in the same folder.
    assert_eq!(anchor_for(&given, FileKind::File, Path::new(r"C:\a\SHA256SUMS")), Some(0));
    assert_eq!(anchor_for(&given, FileKind::File, Path::new(r"C:\b\two.md:Zone.Identifier")), Some(2));
    // A folder: one inside it.
    assert_eq!(anchor_for(&given, FileKind::Folder, Path::new(r"C:\a\")), Some(0));
    // Otherwise the newest.
    assert_eq!(anchor_for(&given, FileKind::File, Path::new(r"Z:\elsewhere\x.exe")), Some(2));
    assert_eq!(anchor_for(&given, FileKind::Picture, Path::new(r"C:\a\p.png")), Some(2));
    assert_eq!(anchor_for(&[], FileKind::File, Path::new(r"C:\a\p.png")), None);
    // Either kind: beside, else inside.
    assert_eq!(anchor_for(&given, FileKind::Any, Path::new(r"C:\a\SHA256SUMS")), Some(0));
    assert_eq!(anchor_for(&given, FileKind::Any, Path::new(r"C:\b")), Some(2));
}

#[test]
fn what_the_viewer_picks_the_helper_grants() {
    // For every file beside a given one, the anchor the Viewer picks is one the Helper accepts.
    let given = [Path::new(r"C:\a\one.exe"), Path::new(r"C:\b\two.exe")];
    for ask in [r"C:\a\one.exe.sha256", r"C:\a\one.exe:Zone.Identifier", r"C:\b\two.exe", r"C:\b\SHA256SUMS"] {
        let i = anchor_for(&given, FileKind::File, Path::new(ask)).unwrap();
        let real = given[i].to_str().unwrap();
        assert!(matches!(grant(FileKind::File, ask, file(real), false), Grant::OpenBeside(_)), "{ask}");
    }
}

#[test]
fn paths_compare_without_case_or_trailing_separator() {
    assert!(same(r"C:\Users\D\", r"c:/users/d"));
    assert!(!same(r"C:\Users\D", r"C:\Users\Dx"));
    assert!(same(r"C:\", r"c:\"));
}

#[test]
fn the_given_list_is_bounded_and_newest_last() {
    let mut g = Given::new();
    for i in 0..Given::CAP + 1 {
        g.note(&format!(r"C:\f\{i}.txt"));
    }
    assert!(!g.contains(r"C:\f\0.txt"));
    assert!(g.contains(r"c:\F\1.TXT"));
    // Noting again moves it to the end instead of adding a second entry.
    g.note(r"C:\f\1.txt");
    g.note(r"C:\f\new.txt");
    assert!(g.contains(r"C:\f\1.txt"));
    assert!(!g.contains(r"C:\f\2.txt"));
}
