//! The update run both front ends share (Update now and `--admin-update`): which copy it
//! updates, the latest-release gate, when Previews may close, and what each ending exits with
//! and logs. A fake release source stands in for GitHub.

mod support;

use std::path::{Path, PathBuf};

use qlite::update::run::{self, copy_dir, same_folder, FrontEnd, LocalZip, Outcome, Progress, ReleaseSource};
use qlite::update::{exit, program_at, sha256, Files, Version};
use support::{write_zip, TempDir};

fn current() -> Version {
    Version::current().unwrap()
}

fn newer() -> Version {
    let Version(a, b, c, _) = current();
    Version(a, b, c + 1, None)
}

fn older() -> Version {
    let Version(a, b, c, _) = current();
    if c > 0 { Version(a, b, c - 1, None) } else if b > 0 { Version(a, b - 1, 99, None) } else { Version(a - 1, 99, 99, None) }
}

/// A release source with a fixed answer.
struct Fake {
    chosen: bool,
    version: Result<Version, String>,
    files: Result<Files, String>,
    asked_for_files: bool,
}

impl Fake {
    fn latest(version: Version) -> Fake {
        Fake { chosen: false, version: Ok(version), files: Ok(new_files()), asked_for_files: false }
    }
}

impl ReleaseSource for Fake {
    fn name(&self) -> String {
        "fake".to_string()
    }
    fn chosen(&self) -> bool {
        self.chosen
    }
    fn version(&mut self, progress: &mut dyn FnMut(Progress)) -> Result<Version, String> {
        progress(Progress::AskingLatest);
        self.version.clone()
    }
    fn files(&mut self, version: Version, progress: &mut dyn FnMut(Progress)) -> Result<Files, String> {
        self.asked_for_files = true;
        progress(Progress::Downloading(version));
        self.files.clone()
    }
}

/// Records what a front end is told, and what the folder looked like at the swap.
#[derive(Default)]
struct Log {
    steps: Vec<String>,
    swap: Option<Vec<String>>,
    dir: PathBuf,
}

impl FrontEnd for Log {
    fn progress(&mut self, step: Progress) {
        self.steps.push(format!("{step:?}"));
    }
    fn before_swap(&mut self) {
        self.swap = Some(names(&self.dir));
    }
}

fn names(dir: &Path) -> Vec<String> {
    let mut n: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    n.sort();
    n
}

fn new_files() -> Files {
    vec![("qlite.exe", b"MZ new exe".to_vec()), ("pdfium.dll", b"MZ new dll".to_vec())]
}

/// An installed copy: its folder, and its qlite.exe's path.
fn copy(tag: &str) -> (TempDir, PathBuf) {
    let dir = TempDir::new(tag);
    std::fs::write(dir.join("qlite.exe"), "MZ old exe").unwrap();
    std::fs::write(dir.join("pdfium.dll"), "MZ old dll").unwrap();
    let exe = dir.join("qlite.exe");
    (dir, exe)
}

fn front(dir: &TempDir) -> Log {
    Log { dir: dir.path().to_path_buf(), ..Log::default() }
}

fn read(dir: &TempDir, name: &str) -> String {
    std::fs::read_to_string(dir.join(name)).unwrap_or_default()
}

#[test]
fn only_a_program_named_qlite_exe_is_a_copy_to_update() {
    assert_eq!(copy_dir(Path::new("/opt/qlite/qlite.exe")), Some(Path::new("/opt/qlite")));
    assert_eq!(copy_dir(Path::new("/opt/qlite/QLite.EXE")), Some(Path::new("/opt/qlite")));
    assert_eq!(copy_dir(Path::new("/opt/qlite/qlite-test.exe")), None);
    assert_eq!(copy_dir(Path::new("qlite.exe")), Some(Path::new("")));

    let (dir, _) = copy("run-renamed");
    let renamed = dir.join("my-qlite.exe");
    let mut source = Fake::latest(newer());
    assert_eq!(run::install(&renamed, &mut source, &mut front(&dir)), Outcome::NotQliteCopy);
    assert!(!source.asked_for_files, "nothing is downloaded for a copy that can't be updated");
    assert_eq!(run::rollback(&renamed, &mut front(&dir)), Outcome::NotQliteCopy);
}

#[test]
fn the_latest_release_is_installed_only_when_it_is_newer() {
    for (version, want) in [(current(), Outcome::UpToDate(current())), (older(), Outcome::Older(older()))] {
        let (dir, exe) = copy("run-gate");
        let mut source = Fake::latest(version);
        assert_eq!(run::install(&exe, &mut source, &mut front(&dir)), want);
        assert!(!source.asked_for_files);
        assert_eq!(read(&dir, "qlite.exe"), "MZ old exe");
    }
    let (dir, exe) = copy("run-newer");
    let mut log = front(&dir);
    let outcome = run::install(&exe, &mut Fake::latest(newer()), &mut log);
    assert_eq!(outcome, Outcome::Installed { to: newer(), left_alone: vec![] });
    assert_eq!((read(&dir, "qlite.exe").as_str(), read(&dir, "qlite.exe.old").as_str()), ("MZ new exe", "MZ old exe"));
    assert_eq!(
        log.steps,
        [format!("Folder({:?})", dir.path()), "AskingLatest".to_string(), format!("Downloading({:?})", newer()), format!("Installing({:?})", newer())]
    );
}

#[test]
fn a_chosen_release_is_installed_whatever_its_version() {
    for version in [older(), current()] {
        let (dir, exe) = copy("run-chosen");
        let mut source = Fake { chosen: true, ..Fake::latest(version) };
        let mut log = front(&dir);
        assert!(matches!(run::install(&exe, &mut source, &mut log), Outcome::Installed { .. }));
        assert_eq!(log.steps.contains(&"Reinstalling".to_string()), version == current());
    }
}

#[test]
fn previews_close_only_once_the_files_are_written_and_the_lock_is_held() {
    let (dir, exe) = copy("run-swap");
    let mut log = front(&dir);
    run::install(&exe, &mut Fake::latest(newer()), &mut log);
    let pid = std::process::id();
    assert_eq!(
        log.swap.unwrap(),
        ["pdfium.dll".to_string(), format!("pdfium.dll.new-{pid}"), "qlite-update.lock".to_string(), "qlite.exe".to_string(), format!("qlite.exe.new-{pid}")]
    );

    // An update that stops before the swap never closes them.
    let (dir, exe) = copy("run-no-swap");
    std::fs::write(dir.join("qlite.exe.old"), "my notes").unwrap();
    let mut log = front(&dir);
    assert!(matches!(run::install(&exe, &mut Fake::latest(newer()), &mut log), Outcome::Failed { .. }));
    assert!(log.swap.is_none());
    let mut failing = Fake { files: Err("GitHub answered 503".to_string()), ..Fake::latest(newer()) };
    let mut log = front(&dir);
    assert!(matches!(run::install(&exe, &mut failing, &mut log), Outcome::NoRelease { chosen: false, .. }));
    assert!(log.swap.is_none());
}

#[test]
fn each_ending_has_its_exit_code_and_log_line() {
    let v = Version(0, 2, 0, None);
    let cases = [
        (Outcome::NotQliteCopy, exit::INSTALL, "?", "failed: not a qlite.exe copy"),
        (Outcome::NoRelease { chosen: true, why: "bad zip".into() }, exit::SOURCE, "?", "failed: bad zip"),
        (Outcome::NoRelease { chosen: false, why: "offline".into() }, exit::DOWNLOAD, "?", "failed: offline"),
        (Outcome::UpToDate(v), exit::OK, "0.2.0", "already up to date"),
        (Outcome::Older(v), exit::DOWNGRADE, "0.2.0", "failed: latest release is older than the installed one"),
        (Outcome::NotWritable { to: Some(v) }, exit::NOT_WRITABLE, "0.2.0", "failed: folder not writable"),
        (Outcome::Failed { to: Some(v), why: "locked".into() }, exit::INSTALL, "0.2.0", "failed: locked"),
        (Outcome::Installed { to: v, left_alone: vec![] }, exit::OK, "0.2.0", "ok"),
    ];
    for (outcome, code, to, result) in cases {
        assert_eq!(outcome.exit_code(), code, "{outcome:?}");
        assert_eq!(outcome.log(false), (to.to_string(), result.to_string()), "{outcome:?}");
    }
    assert_eq!(Outcome::RolledBack.log(true), ("previous".to_string(), "ok".to_string()));
    assert_eq!(Outcome::NotWritable { to: None }.log(true).0, "previous");
    assert_eq!(Outcome::NoPrevious("none".into()).exit_code(), exit::NO_PREVIOUS);
}

#[test]
fn a_rollback_runs_through_the_same_endings() {
    let (dir, exe) = copy("run-rollback");
    assert!(matches!(run::rollback(&exe, &mut front(&dir)), Outcome::NoPrevious(_)));
    std::fs::write(dir.join("qlite.exe.old"), "MZ before exe").unwrap();
    std::fs::write(dir.join("pdfium.dll.old"), "MZ before dll").unwrap();
    let mut log = front(&dir);
    assert_eq!(run::rollback(&exe, &mut log), Outcome::RolledBack);
    assert_eq!(read(&dir, "qlite.exe"), "MZ before exe");
    assert_eq!(log.steps.last().unwrap(), "RollingBack");
}

#[test]
fn a_zip_is_a_chosen_release_checked_against_its_sums() {
    let rel = TempDir::new("run-zip");
    let zip = rel.join("qlite-0.2.0-win-x64.zip");
    write_zip(&zip, &[("qlite-0.2.0/qlite.exe", b"MZ zip exe"), ("qlite-0.2.0/pdfium.dll", b"MZ zip dll")]);
    let digest: String = sha256(&std::fs::read(&zip).unwrap()).iter().map(|b| format!("{b:02x}")).collect();
    std::fs::write(rel.join("SHA256SUMS.txt"), format!("{digest}  qlite-0.2.0-win-x64.zip\n")).unwrap();
    let (dir, exe) = copy("run-zip-copy");
    let mut source = LocalZip::new(zip.clone());
    let mut log = front(&dir);
    assert!(matches!(run::install(&exe, &mut source, &mut log), Outcome::Installed { to: Version(0, 2, 0, None), .. }));
    assert_eq!(read(&dir, "qlite.exe"), "MZ zip exe");
    assert!(log.steps.contains(&format!("CheckingZip({zip:?})")));

    std::fs::write(rel.join("SHA256SUMS.txt"), "").unwrap();
    assert!(matches!(run::install(&exe, &mut LocalZip::new(zip), &mut front(&dir)), Outcome::NoRelease { chosen: true, .. }));
}

#[test]
fn folders_match_whatever_their_letter_case() {
    assert!(same_folder(Path::new(r"C:\Tools\qlite"), Path::new(r"c:\tools\QLITE\")));
    assert!(same_folder(Path::new("C:/Tools/qlite"), Path::new(r"C:\Tools\qlite")));
    assert!(!same_folder(Path::new(r"C:\Tools\qlite"), Path::new(r"D:\qlite")));
}

#[test]
fn a_program_is_a_file_that_starts_with_mz() {
    let dir = TempDir::new("run-mz");
    for (name, body, want) in [("a", "MZ prog", true), ("b", "notes", false), ("c", "M", false), ("d", "", false)] {
        std::fs::write(dir.join(name), body).unwrap();
        assert_eq!(program_at(&dir.join(name)).unwrap(), want, "{name}");
    }
    assert_eq!(program_at(&dir.join("missing")).unwrap_err().kind(), std::io::ErrorKind::NotFound);
}

#[test]
fn nt_folder_names_a_folder_as_the_kernel_does() {
    let device = |d: &str| (d.eq_ignore_ascii_case("C:")).then(|| r"\Device\HarddiskVolume3".to_string());
    assert_eq!(run::nt_folder(Path::new(r"C:\Program Files\qlite\"), device).as_deref(), Some(r"\Device\HarddiskVolume3\Program Files\qlite"));
    assert_eq!(run::nt_folder(Path::new(r"\\?\C:\Program Files\qlite"), device).as_deref(), Some(r"\Device\HarddiskVolume3\Program Files\qlite"));
    assert_eq!(run::nt_folder(Path::new(r"\\srv\apps\qlite"), device).as_deref(), Some(r"\Device\Mup\srv\apps\qlite"));
    assert_eq!(run::nt_folder(Path::new(r"\\?\UNC\srv\apps\qlite"), device).as_deref(), Some(r"\Device\Mup\srv\apps\qlite"));
    assert_eq!(run::nt_folder(Path::new(r"D:\qlite"), device), None);
    assert!(same_folder(Path::new(&run::nt_folder(Path::new(r"c:\program files\QLITE"), device).unwrap()), Path::new(r"\Device\HarddiskVolume3\Program Files\qlite")));
}
