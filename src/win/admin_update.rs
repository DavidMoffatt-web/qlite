//! `qlite.exe --admin-update [zip]` and `qlite.exe --admin-update --rollback`: an administrator
//! updating (or rolling back) the one shared copy of qlite, from an administrator command
//! prompt. The decisions and file work are `qlite::update`; the download is the one Update now
//! uses (`update.rs`), through the same update run (`qlite::update::run`). No window, no self-elevation, and no touching a running Helper: each one
//! sees qlite.exe change and moves over by itself (`self_watch.rs`).
//!
//! The administrator's update window (`admin_window.rs`) runs the same [`act`], writing its
//! lines into the window instead of a console, and closing this session's Previews first.
//!
//! qlite.exe is a GUI-subsystem program, so it has no console of its own: it attaches to the
//! one it was started from and writes there (or to the file or pipe its output was redirected
//! to). Note cmd.exe doesn't wait for such a program; the README says how to.

use std::{
    fs::File,
    os::windows::io::AsRawHandle,
    time::{SystemTime, UNIX_EPOCH},
};

use qlite::cli::AdminUpdate;
use qlite::update::run::{self, FrontEnd, LocalZip, Outcome, Progress, ReleaseSource};
use qlite::update::{self, exit, LogEntry};
use windows::Win32::{
    Foundation::{HANDLE, INVALID_HANDLE_VALUE},
    Storage::FileSystem::{GetFileType, WriteFile, FILE_TYPE_UNKNOWN},
    System::Console::{AttachConsole, GetConsoleMode, GetStdHandle, WriteConsoleW, ATTACH_PARENT_PROCESS, CONSOLE_MODE, STD_OUTPUT_HANDLE},
};

/// Where a run's lines go: a console, or the administrator's update window.
pub trait Say {
    fn line(&self, text: &str);
    /// The window: its buttons stand in for the command line's flags in what is said.
    fn window(&self) -> bool {
        false
    }
}

/// Where the output goes.
struct Out {
    handle: Option<HANDLE>,
    /// Keeps `CONOUT$` open when that is where the output goes.
    _console: Option<File>,
}

impl Out {
    /// The handle the parent gave this process if it is usable (output redirected to a file
    /// or a pipe, or a console it passed on); else the parent's console, attached to; else
    /// nowhere (started from Explorer): the log still records what happened.
    fn open() -> Out {
        unsafe {
            if let Ok(h) = GetStdHandle(STD_OUTPUT_HANDLE) {
                if !h.0.is_null() && h != INVALID_HANDLE_VALUE && GetFileType(h) != FILE_TYPE_UNKNOWN {
                    return Out { handle: Some(h), _console: None };
                }
            }
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        }
        match File::options().read(true).write(true).open("CONOUT$") {
            Ok(f) => Out { handle: Some(HANDLE(f.as_raw_handle())), _console: Some(f) },
            Err(_) => Out { handle: None, _console: None },
        }
    }

}

impl Say for Out {
    fn line(&self, text: &str) {
        let Some(h) = self.handle else { return };
        let text = format!("{text}\r\n");
        unsafe {
            let mut mode = CONSOLE_MODE(0);
            if GetConsoleMode(h, &mut mode).is_ok() {
                // A console takes UTF-16, so paths with any letters come out right.
                let wide: Vec<u16> = text.encode_utf16().collect();
                let _ = WriteConsoleW(h, &wide, None, None);
            } else {
                let _ = WriteFile(h, Some(text.as_bytes()), None, None);
            }
        }
    }
}

/// Runs the update or rollback; the exit code (see `qlite::update::exit`).
pub fn run(args: &AdminUpdate) -> i32 {
    act(&Out::open(), args)
}

/// Runs the update or rollback, saying how it goes on `out`, and logs it; the exit code.
pub fn act(out: &dyn Say, args: &AdminUpdate) -> i32 {
    if super::package::packaged() {
        // The Store owns the package's files and updates them; this copy never goes online.
        out.line("This copy of qlite comes from the Microsoft Store, which updates it. Nothing was changed.");
        return exit::NOT_WRITABLE;
    }
    // The folder now: once qlite.exe is renamed aside this process's own path moves with it.
    let folder = this_copy();
    let Some(target) = target(out, args) else { return exit::INSTALL };
    if args.rollback && args.zip.is_some() {
        out.line("Use either --admin-update <zip> or --admin-update --rollback, not both.");
        return exit::USAGE;
    }
    let installed = file_version(&target);
    let (outcome, source) = steps(out, args, &target, installed);
    let (to, result) = outcome.log(args.rollback);
    // One line in the update log for every attempt, however it ended.
    let line = update::log_line(&LogEntry {
        time: SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()),
        user: &std::env::var("USERNAME").unwrap_or_else(|_| "unknown".to_string()),
        action: match (args.rollback, args.test) {
            (true, false) => "rollback",
            (false, false) => "update",
            (true, true) => "rollback test copy",
            (false, true) => "update test copy",
        },
        from: &installed.map_or_else(|| "?".to_string(), |v| v.to_string()),
        to: &to,
        source: &source,
        result: &result,
    });
    write_log(out, folder.as_deref(), &line);
    outcome.exit_code()
}

/// Adds `line` to the update log (see [`log_target`]), through a handle checked once open:
/// `%ProgramData%\qlite\update.log` only if it and its folder are an administrator's and it
/// isn't a link, else `qlite-update.log` beside qlite.exe if that isn't a link.
fn write_log(out: &dyn Say, exe_dir: Option<&std::path::Path>, line: &str) {
    use super::trust::{open_checked, How, Refused, Whose};
    let beside = exe_dir.map(|d| (d.join(update::LOG_BESIDE), Whose::Anyone));
    let target = log_target(exe_dir);
    let mut tried = Vec::new();
    for (path, whose) in target.into_iter().chain(beside) {
        if tried.contains(&path) {
            continue;
        }
        match open_checked(&path, How::Append, whose) {
            Ok(mut file) => {
                if let Err(e) = update::append_log(&mut file, line) {
                    out.line(&format!("Warning: couldn't write {}: {e}", path.display()));
                }
                return;
            }
            Err(Refused::Io(e)) => out.line(&format!("Warning: couldn't write {}: {e}", path.display())),
            Err(refused) => out.line(&format!("Warning: not writing {}: {}.", path.display(), refused.reason())),
        }
        tried.push(path);
    }
    out.line("Warning: there is nowhere safe to write the update log.");
}

/// Where the log goes first: `%ProgramData%\qlite\update.log` if that folder is an
/// administrator's (made now, closed to other users, when elevated and it isn't there yet),
/// else `qlite-update.log` beside qlite.exe, a folder this run just proved it can write.
/// Never makes `%ProgramData%\qlite` for a process that isn't elevated, since whoever makes it
/// owns it.
fn log_target(exe_dir: Option<&std::path::Path>) -> Option<(std::path::PathBuf, super::trust::Whose)> {
    use super::trust::Whose;
    let beside = || exe_dir.map(|d| (d.join(update::LOG_BESIDE), Whose::Anyone));
    let (dir, state) = super::trust::admin_folder();
    let Some(dir) = dir else { return beside() };
    let place = match update::log_place(state, super::trust::elevated()) {
        update::LogPlace::CreateProgramData => match super::trust::make_admin_folder(&dir) {
            // Made by this elevated process, so an administrator's; look again to be sure.
            Ok(()) if super::trust::admin_folder().1 == update::FolderState::Trusted => update::LogPlace::ProgramData,
            _ => update::LogPlace::BesideExe,
        },
        place => place,
    };
    match place {
        update::LogPlace::ProgramData => Some((dir.join("update.log"), Whose::Admin)),
        _ => beside(),
    }
}

/// Shows a run's progress on the console (or in the window, which also closes this
/// session's Previews just before the swap, as Update now does: a Preview runs from the old
/// files).
struct Console<'a>(&'a dyn Say);

impl FrontEnd for Console<'_> {
    fn before_swap(&mut self) {
        if self.0.window() {
            for hwnd in super::instance::viewer_window().into_iter().chain(super::instance::pinned_windows()) {
                super::instance::close(hwnd);
            }
        }
    }

    fn progress(&mut self, step: Progress) {
        let out = self.0;
        match step {
            Progress::Folder(dir) => out.line(&format!("qlite {} in {}", update::CURRENT, dir.display())),
            Progress::AskingLatest => out.line("Asking GitHub for the latest release..."),
            Progress::Latest(v) => out.line(&format!("The latest release is qlite {v}.")),
            Progress::CheckingZip(zip) => out.line(&format!("Checking {} against its SHA256SUMS.txt...", zip.display())),
            Progress::Downloading(v) => out.line(&format!("Downloading qlite {v}...")),
            Progress::CheckingDownload => out.line("Checking the download..."),
            Progress::Reinstalling => out.line("That is the version already installed; installing it again."),
            Progress::Installing(v) => out.line(&format!("Installing qlite {v}...")),
            Progress::RollingBack => out.line("Swapping in the previous version..."),
        }
    }
}

/// The qlite.exe a run updates: the main copy's (this one's, or the one beside this test
/// copy), or with `--test-copy` the test copy's, which is made from the main copy first if it
/// isn't there yet. None (said why) if there is nothing to update.
fn target(out: &dyn Say, args: &AdminUpdate) -> Option<std::path::PathBuf> {
    let Some(here) = this_copy() else {
        out.line("Can't find qlite.exe's folder, or this copy isn't named qlite.exe, so it can't be updated.");
        return None;
    };
    let main = qlite::test_copy::main_of(&here, qlite::test_copy::has_exe);
    if !args.test {
        return Some(main.join("qlite.exe"));
    }
    let test = qlite::test_copy::test_of(&here, qlite::test_copy::has_exe);
    let exe = test.join("qlite.exe");
    // A test copy is only used from, or made in, a folder only administrators can change, beside
    // a main copy in such a folder.
    if test.exists() {
        if !(super::trust::admin_only_folder(&test) && super::trust::admin_only_folder(&main)) {
            out.line(&format!(
                "Not touching the test copy: {} and {} must both be folders only administrators can change, such as folders in Program Files.",
                test.display(),
                main.display()
            ));
            return None;
        }
        // A test copy made by an earlier qlite has a folder AppContainers can't read from, so
        // every first preview there failed: give it the rights a new one gets.
        if exe.is_file() && !super::trust::packages_may_run_any(&exe) {
            match super::trust::let_packages_run(&test) {
                Ok(()) => out.line("Let previews in the AppContainer read the test copy's files."),
                Err(e) => out.line(&format!("Couldn't let previews in the AppContainer read the test copy's files: {e}")),
            }
        }
        if exe.is_file() || args.rollback {
            return Some(exe);
        }
    } else if args.rollback {
        return Some(exe);
    }
    out.line(&format!("Making the test copy in {} from {}...", test.display(), main.display()));
    if let Err(e) = make_test_copy(&main, &test) {
        out.line(&format!("Couldn't make the test copy: {e}. {}", run_as_admin(out)));
        return None;
    }
    Some(exe)
}

/// Copies the main copy's files into a new test copy folder. The folder is made owned by
/// Administrators with users only reading (as `%ProgramData%\qlite` is) and AppContainers
/// reading and running (as in Program Files), checked once made,
/// and nothing is copied unless the main copy's folder is one only administrators can change
/// too. A folder that is already there is only used if it passes the same check.
fn make_test_copy(main: &std::path::Path, test: &std::path::Path) -> std::io::Result<()> {
    use super::trust::{admin_only_folder, make_copy_folder};
    let refused = || std::io::Error::other("the folders must be ones only administrators can change, such as folders in Program Files");
    if !admin_only_folder(main) {
        return Err(refused());
    }
    if !test.exists() {
        make_copy_folder(test)?;
    }
    if !admin_only_folder(test) {
        return Err(refused());
    }
    for name in ["qlite.exe", "pdfium.dll", "LICENSE.txt", "THIRD-PARTY-NOTICES.txt"] {
        let from = main.join(name);
        if from.is_file() {
            std::fs::copy(&from, test.join(name))?;
        }
    }
    Ok(())
}

/// The version a qlite.exe says it is (its version resource's ProductVersion), read as data
/// without running it or loading it as a program. None if it has none or can't be read.
pub fn file_version(exe: &std::path::Path) -> Option<update::Version> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::System::LibraryLoader::{
        FindResourceW, LoadLibraryExW, LoadResource, LockResource, SizeofResource, LOAD_LIBRARY_AS_DATAFILE, LOAD_LIBRARY_AS_IMAGE_RESOURCE,
    };
    // Always the file on disk, even for this program's own path: once an update has renamed
    // this window's file to qlite.exe.old, Windows still names it qlite.exe, and its own
    // version would make the new one look missing (a second update then failed on the
    // .old this window holds).
    let wide: Vec<u16> = exe.as_os_str().encode_wide().chain(Some(0)).collect();
    unsafe {
        let module = LoadLibraryExW(windows::core::PCWSTR(wide.as_ptr()), None, LOAD_LIBRARY_AS_DATAFILE | LOAD_LIBRARY_AS_IMAGE_RESOURCE).ok()?;
        // RT_VERSION is 16, the resource is id 1.
        let found = FindResourceW(module, windows::core::PCWSTR(1 as *const u16), windows::core::PCWSTR(16 as *const u16));
        let text = (!found.is_invalid())
            .then(|| {
                let data = LoadResource(module, found).ok()?;
                let ptr = LockResource(data) as *const u16;
                let len = SizeofResource(module, found) as usize / 2;
                (!ptr.is_null()).then(|| product_version(std::slice::from_raw_parts(ptr, len))).flatten()
            })
            .flatten();
        let _ = windows::Win32::Foundation::FreeLibrary(module);
        update::Version::parse(&text?)
    }
}

/// The ProductVersion string in a version resource's UTF-16 words: the key, its end, the
/// padding, then the value up to its end.
fn product_version(words: &[u16]) -> Option<String> {
    let key: Vec<u16> = "ProductVersion\0".encode_utf16().collect();
    let at = words.windows(key.len()).position(|w| w == key.as_slice())? + key.len();
    let rest = &words[at..];
    let start = rest.iter().position(|&c| c != 0)?;
    let value = &rest[start..];
    let end = value.iter().position(|&c| c == 0).unwrap_or(value.len());
    Some(String::from_utf16_lossy(&value[..end]))
}

/// The run, and what it ended in on the console. Returns the outcome and the log's source.
fn steps(out: &dyn Say, args: &AdminUpdate, exe: &std::path::Path, installed: Option<update::Version>) -> (Outcome, String) {
    let mut console = Console(out);
    if args.rollback {
        let source = run::copy_dir(exe).map_or_else(|| "?".to_string(), |d| d.display().to_string());
        let outcome = run::rollback(exe, &mut console);
        say_rollback(out, &outcome);
        return (outcome, source);
    }
    let channel = if args.test {
        // The test copy's own channel, from the administrator's file (beta unless it says test).
        qlite::test_copy::channel(super::trust::admin_file().text().unwrap_or_default())
    } else {
        // The channel the administrator's settings file names (or the user's, where it doesn't).
        super::load_settings().settings.update_channel
    };
    let mut source: Box<dyn ReleaseSource> = match &args.zip {
        Some(zip) => Box::new(LocalZip::new(zip.clone())),
        None => Box::new(super::update::GitHub { known: None, channel }),
    };
    let outcome = run::install_over(exe, installed, source.as_mut(), &mut console);
    say_install(out, &outcome, run::copy_dir(exe));
    (outcome, source.name())
}

fn say_install(out: &dyn Say, outcome: &Outcome, dir: Option<&std::path::Path>) {
    let dir = dir.map_or_else(String::new, |d| d.display().to_string());
    match outcome {
        Outcome::NotQliteCopy => out.line("Can't find qlite.exe's folder, or this copy isn't named qlite.exe, so it can't be updated."),
        Outcome::NoRelease { why, .. } | Outcome::Failed { why, .. } => out.line(&format!("Not installed: {why}")),
        Outcome::UpToDate(v) => out.line(&format!("qlite {v} is already installed: nothing to do.")),
        Outcome::Older(v) => {
            out.line(&format!("Not installed: the latest release on GitHub, qlite {v}, is older than the {} installed here.", update::CURRENT));
            out.line(if out.window() {
                "To go back on purpose, use Roll back or Install from zip with that release."
            } else {
                "To go back on purpose, use --admin-update --rollback or --admin-update <zip of that release>."
            });
        }
        Outcome::NotWritable { .. } => out.line(&format!("Can't write to {dir}. {}", run_as_admin(out))),
        Outcome::Installed { to, left_alone } => {
            out.line(&format!("Done. qlite {to} is in {dir}."));
            for note in left_alone {
                out.line(&format!("Note: {note}."));
            }
            out.line(if out.window() {
                "The previous version is kept as qlite.exe.old and pdfium.dll.old; Roll back goes back to it."
            } else {
                "The previous version is kept as qlite.exe.old and pdfium.dll.old; --admin-update --rollback goes back to it."
            });
            out.line("Running copies move over by themselves once their previews are closed.");
        }
        Outcome::NoPrevious(_) | Outcome::RolledBack => {}
    }
}

fn say_rollback(out: &dyn Say, outcome: &Outcome) {
    match outcome {
        Outcome::NotQliteCopy => out.line("Can't find qlite.exe's folder, or this copy isn't named qlite.exe, so it can't be rolled back."),
        Outcome::RolledBack => {
            out.line("Done. qlite.exe and pdfium.dll are the previous version again.");
            out.line(if out.window() {
                "What you rolled back from is kept as .old; Roll back again returns to it."
            } else {
                "What you rolled back from is kept as .old; --admin-update --rollback again returns to it."
            });
            out.line("Running copies move over by themselves once their previews are closed.");
        }
        Outcome::NoPrevious(why) => out.line(&format!("Nothing to roll back to: {why}.")),
        Outcome::NotWritable { .. } => {
            let dir = this_copy().map_or_else(String::new, |d| d.display().to_string());
            out.line(&format!("Can't write to {dir}. {}", run_as_admin(out)));
        }
        Outcome::Failed { why, .. } => out.line(&format!("Not rolled back: {why}")),
        _ => {}
    }
}

fn run_as_admin(out: &dyn Say) -> &'static str {
    if out.window() {
        "Close this window and open it again with Run as administrator."
    } else {
        "Run this from an administrator command prompt."
    }
}

/// This exe's folder, if the exe is a `qlite.exe` (the only name the swap replaces).
fn this_copy() -> Option<std::path::PathBuf> {
    run::copy_dir(&std::env::current_exe().ok()?).map(std::path::Path::to_path_buf)
}
