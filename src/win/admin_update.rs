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
    if args.rollback && args.zip.is_some() {
        out.line("Use either --admin-update <zip> or --admin-update --rollback, not both.");
        return exit::USAGE;
    }
    let (outcome, source) = steps(out, args);
    let (to, result) = outcome.log(args.rollback);
    // One line in the update log for every attempt, however it ended.
    let line = update::log_line(&LogEntry {
        time: SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()),
        user: &std::env::var("USERNAME").unwrap_or_else(|_| "unknown".to_string()),
        action: if args.rollback { "rollback" } else { "update" },
        from: update::CURRENT,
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

/// The run, and what it ended in on the console. Returns the outcome and the log's source.
fn steps(out: &dyn Say, args: &AdminUpdate) -> (Outcome, String) {
    let exe = std::env::current_exe().unwrap_or_default();
    let mut console = Console(out);
    if args.rollback {
        let source = run::copy_dir(&exe).map_or_else(|| "?".to_string(), |d| d.display().to_string());
        let outcome = run::rollback(&exe, &mut console);
        say_rollback(out, &outcome);
        return (outcome, source);
    }
    let mut source: Box<dyn ReleaseSource> = match &args.zip {
        Some(zip) => Box::new(LocalZip::new(zip.clone())),
        // The channel the administrator's settings file names (or the user's, where it doesn't).
        None => Box::new(super::update::GitHub { known: None, channel: super::load_settings().settings.update_channel }),
    };
    let outcome = run::install(&exe, source.as_mut(), &mut console);
    say_install(out, &outcome, run::copy_dir(&exe));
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
