//! One update run: everything between "update this copy" and "the files are swapped (or why
//! not)", for both front ends: Update now in the settings window and an administrator's
//! `qlite.exe --admin-update`. Each front end says where the release comes from (a
//! [`ReleaseSource`]: GitHub, or a zip on disk), shows the [`Progress`] in its own words, and
//! turns the one [`Outcome`] into window text, or console lines, an exit code and a log line.
//! Closing Previews and waiting for the new Helper stay with the settings window (Win32).

use crate::cut::Cut;
use std::path::{Path, PathBuf};

use super::{exit, install_with, latest_step, open_local, rollback as roll_back, Files, InstallError, LatestStep, RollbackError, Version};

/// Where a release comes from.
pub trait ReleaseSource {
    /// What the update log calls it: `GitHub`, or the zip's path.
    fn name(&self) -> String;
    /// A release someone picked (a zip): installed whatever its version, even an older one or
    /// the same one again. Otherwise it is "the latest release", which is installed only if it
    /// is newer than this copy.
    fn chosen(&self) -> bool;
    /// The version it offers.
    fn version(&mut self, progress: &mut dyn FnMut(Progress)) -> Result<Version, String>;
    /// That version's four files, checked against its `SHA256SUMS.txt`.
    fn files(&mut self, version: Version, progress: &mut dyn FnMut(Progress)) -> Result<Files, String>;
}

/// What a front end is told as the run goes; each says it its own way (or not at all).
#[derive(Debug, PartialEq, Eq)]
pub enum Progress<'a> {
    /// The copy being updated: its folder.
    Folder(&'a Path),
    AskingLatest,
    Latest(Version),
    CheckingZip(&'a Path),
    Downloading(Version),
    CheckingDownload,
    /// The release is the version already installed, and is installed again.
    Reinstalling,
    Installing(Version),
    RollingBack,
}

/// The side of a run that belongs to whoever started it.
pub trait FrontEnd {
    fn progress(&mut self, step: Progress);
    /// The files are checked, written beside the old ones and the folder's update lock is
    /// held: the swap is next. Update now closes the Previews here.
    fn before_swap(&mut self) {}
}

/// How a run ended.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// This program isn't a `qlite.exe` in a folder (a renamed copy): nothing to update.
    NotQliteCopy,
    /// The source couldn't give a release (`chosen`: it was a zip, else GitHub).
    NoRelease { chosen: bool, why: String },
    /// The latest release is the one installed: nothing was done.
    UpToDate(Version),
    /// The latest release is older than this copy: nothing was installed.
    Older(Version),
    /// This user can't change the folder. Nothing was changed.
    NotWritable { to: Option<Version> },
    /// Anything else; whatever moved was put back (or the text says it couldn't be).
    Failed { to: Option<Version>, why: String },
    /// Installed; `left_alone` names files that weren't qlite's to replace.
    Installed { to: Version, left_alone: Vec<String> },
    /// Rollback with no previous version beside qlite.exe.
    NoPrevious(String),
    RolledBack,
}

impl Outcome {
    /// What `--admin-update` exits with.
    pub fn exit_code(&self) -> i32 {
        match self {
            Outcome::UpToDate(_) | Outcome::Installed { .. } | Outcome::RolledBack => exit::OK,
            Outcome::NoRelease { chosen: true, .. } => exit::SOURCE,
            Outcome::NoRelease { chosen: false, .. } => exit::DOWNLOAD,
            Outcome::Older(_) => exit::DOWNGRADE,
            Outcome::NotWritable { .. } => exit::NOT_WRITABLE,
            Outcome::NotQliteCopy | Outcome::Failed { .. } => exit::INSTALL,
            Outcome::NoPrevious(_) => exit::NO_PREVIOUS,
        }
    }

    /// The update log's `to` and `result` for it. A rollback goes `to` "previous".
    pub fn log(&self, rollback: bool) -> (String, String) {
        let v = |v: &Option<Version>| v.map_or_else(|| "?".to_string(), |v| v.to_string());
        let (to, result) = match self {
            Outcome::NotQliteCopy => ("?".to_string(), "failed: not a qlite.exe copy".to_string()),
            Outcome::NoRelease { why, .. } => ("?".to_string(), format!("failed: {why}")),
            Outcome::UpToDate(to) => (to.to_string(), "already up to date".to_string()),
            Outcome::Older(to) => (to.to_string(), "failed: latest release is older than the installed one".to_string()),
            Outcome::NotWritable { to } => (v(to), "failed: folder not writable".to_string()),
            Outcome::Failed { to, why } => (v(to), format!("failed: {why}")),
            Outcome::Installed { to, .. } => (to.to_string(), "ok".to_string()),
            Outcome::NoPrevious(why) => ("previous".to_string(), format!("failed: {why}")),
            Outcome::RolledBack => ("previous".to_string(), "ok".to_string()),
        };
        (if rollback { "previous".to_string() } else { to }, result)
    }
}

/// The folder of `exe` if it is a `qlite.exe` (the only name the swap replaces).
pub fn copy_dir(exe: &Path) -> Option<&Path> {
    exe.file_name().is_some_and(|n| n.eq_ignore_ascii_case("qlite.exe")).then(|| exe.parent()).flatten()
}

/// Whether two folders are the same one as Windows names them (letter case and a trailing
/// separator don't count).
pub fn same_folder(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| p.to_string_lossy().trim_end_matches(['\\', '/']).replace('/', "\\").to_lowercase();
    norm(a) == norm(b)
}

/// `dir` as the kernel names it (`\Device\HarddiskVolume3\Program Files\qlite`), the form a
/// process image path takes when it is read without opening the process. `device` gives the
/// device a drive (`C:`) stands for; a share (`\\server\share`) is under `\Device\Mup`.
/// None for a path in neither form.
pub fn nt_folder(dir: &Path, device: impl Fn(&str) -> Option<String>) -> Option<String> {
    let dir = dir.to_string_lossy().replace('/', "\\");
    let dir = dir.trim_end_matches('\\');
    let dir = dir.strip_prefix(r"\\?\UNC\").map(|rest| format!(r"\\{rest}")).unwrap_or_else(|| dir.strip_prefix(r"\\?\").unwrap_or(dir).to_string());
    if let Some(share) = dir.strip_prefix(r"\\") {
        return Some(format!(r"\Device\Mup\{share}"));
    }
    let drive = dir.get(..2).filter(|d| d.ends_with(':') && d.as_bytes()[0].is_ascii_alphabetic())?;
    Some(format!("{}{}", device(drive)?.trim_end_matches('\\'), dir.cut(2..)))
}

/// Updates the copy that `exe` (this program's path, taken before anything moves) is, from
/// `source`.
pub fn install(exe: &Path, source: &mut dyn ReleaseSource, front: &mut dyn FrontEnd) -> Outcome {
    install_over(exe, Version::current(), source, front)
}

/// [`install`] for a copy at `exe` that may not be this program (the administrator's window
/// updating the test copy, say), whose version is `installed` (None when it can't be read:
/// the latest release is then installed whatever its version).
pub fn install_over(exe: &Path, installed: Option<Version>, source: &mut dyn ReleaseSource, front: &mut dyn FrontEnd) -> Outcome {
    let Some(dir) = copy_dir(exe) else { return Outcome::NotQliteCopy };
    front.progress(Progress::Folder(dir));
    let chosen = source.chosen();
    let version = match source.version(&mut |p| front.progress(p)) {
        Ok(v) => v,
        Err(why) => return Outcome::NoRelease { chosen, why },
    };
    if !chosen {
        match latest_step(version, installed) {
            LatestStep::UpToDate => return Outcome::UpToDate(version),
            LatestStep::Downgrade => return Outcome::Older(version),
            LatestStep::Install => {}
        }
    } else if Some(version) == installed {
        front.progress(Progress::Reinstalling);
    }
    let files = match source.files(version, &mut |p| front.progress(p)) {
        Ok(files) => files,
        Err(why) => return Outcome::NoRelease { chosen, why },
    };
    front.progress(Progress::Installing(version));
    match install_with(dir, &files, &mut || front.before_swap()) {
        Ok(left_alone) => Outcome::Installed { to: version, left_alone },
        Err(InstallError::NotWritable) => Outcome::NotWritable { to: Some(version) },
        Err(InstallError::Failed(why)) => Outcome::Failed { to: Some(version), why },
    }
}

/// Goes back to the previous version of the copy that `exe` is.
pub fn rollback(exe: &Path, front: &mut dyn FrontEnd) -> Outcome {
    let Some(dir) = copy_dir(exe) else { return Outcome::NotQliteCopy };
    front.progress(Progress::Folder(dir));
    front.progress(Progress::RollingBack);
    match roll_back(dir) {
        Ok(()) => Outcome::RolledBack,
        Err(RollbackError::NoPrevious(why)) => Outcome::NoPrevious(why),
        Err(RollbackError::NotWritable) => Outcome::NotWritable { to: None },
        Err(RollbackError::Failed(why)) => Outcome::Failed { to: None, why },
    }
}

/// A release zip on disk with its `SHA256SUMS.txt` beside it: an administrator's pick.
pub struct LocalZip {
    path: PathBuf,
    files: Option<Files>,
}

impl LocalZip {
    pub fn new(path: PathBuf) -> LocalZip {
        LocalZip { path, files: None }
    }
}

impl ReleaseSource for LocalZip {
    fn name(&self) -> String {
        self.path.display().to_string()
    }

    fn chosen(&self) -> bool {
        true
    }

    /// Checks and unpacks the zip: its version is the one its top folder names.
    fn version(&mut self, progress: &mut dyn FnMut(Progress)) -> Result<Version, String> {
        progress(Progress::CheckingZip(&self.path));
        let (version, files) = open_local(&self.path)?;
        self.files = Some(files);
        Ok(version)
    }

    fn files(&mut self, _: Version, _: &mut dyn FnMut(Progress)) -> Result<Files, String> {
        self.files.take().ok_or_else(|| "the zip wasn't read".to_string())
    }
}
