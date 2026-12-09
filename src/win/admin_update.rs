//! `qlite.exe --admin-update [zip]` and `qlite.exe --admin-update --rollback`: an administrator
//! updating (or rolling back) the one shared copy of qlite, from an administrator command
//! prompt. The decisions and file work are `qlite::update`; the download is the one Update now
//! uses (`update.rs`), through the same update run (`qlite::update::run`). No window, no self-elevation, and no touching a running Helper: each one
//! sees qlite.exe change and moves over by itself (`self_watch.rs`).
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
    let out = Out::open();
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
    let (outcome, source) = act(&out, args);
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
    match log_target(folder.as_deref()) {
        Some(path) => {
            if let Err(e) = update::append_log(&path, &line) {
                out.line(&format!("Warning: couldn't write {}: {e}", path.display()));
            }
        }
        None => out.line("Warning: there is nowhere safe to write the update log."),
    }
    outcome.exit_code()
}

/// Where the log goes: `%ProgramData%\qlite\update.log` if that folder is an administrator's
/// (made now, when elevated and it isn't there yet), else `qlite-update.log` beside qlite.exe,
/// a folder this run just proved it can write. Never makes `%ProgramData%\qlite` for a
/// process that isn't elevated, since whoever makes it owns it.
fn log_target(exe_dir: Option<&std::path::Path>) -> Option<std::path::PathBuf> {
    let beside = || exe_dir.map(|d| d.join(update::LOG_BESIDE));
    let (dir, state) = super::trust::admin_folder();
    let Some(dir) = dir else { return beside() };
    let place = match update::log_place(state, super::trust::elevated()) {
        update::LogPlace::CreateProgramData => match std::fs::create_dir(&dir) {
            // Made by this elevated process, so an administrator's; look again to be sure.
            Ok(()) if super::trust::admin_folder().1 == update::FolderState::Trusted => update::LogPlace::ProgramData,
            _ => update::LogPlace::BesideExe,
        },
        place => place,
    };
    match place {
        update::LogPlace::ProgramData => Some(dir.join("update.log")).filter(|p| super::trust::file_ok(p)).or_else(beside),
        _ => beside(),
    }
}

/// Shows a run's progress on the console.
struct Console<'a>(&'a Out);

impl FrontEnd for Console<'_> {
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
fn act(out: &Out, args: &AdminUpdate) -> (Outcome, String) {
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
        None => Box::new(super::update::GitHub { known: None }),
    };
    let outcome = run::install(&exe, source.as_mut(), &mut console);
    say_install(out, &outcome, run::copy_dir(&exe));
    (outcome, source.name())
}

fn say_install(out: &Out, outcome: &Outcome, dir: Option<&std::path::Path>) {
    let dir = dir.map_or_else(String::new, |d| d.display().to_string());
    match outcome {
        Outcome::NotQliteCopy => out.line("Can't find qlite.exe's folder, or this copy isn't named qlite.exe, so it can't be updated."),
        Outcome::NoRelease { why, .. } | Outcome::Failed { why, .. } => out.line(&format!("Not installed: {why}")),
        Outcome::UpToDate(v) => out.line(&format!("qlite {v} is already installed: nothing to do.")),
        Outcome::Older(v) => {
            out.line(&format!("Not installed: the latest release on GitHub, qlite {v}, is older than the {} installed here.", update::CURRENT));
            out.line("To go back on purpose, use --admin-update --rollback or --admin-update <zip of that release>.");
        }
        Outcome::NotWritable { .. } => out.line(&format!("Can't write to {dir}. Run this from an administrator command prompt.")),
        Outcome::Installed { to, left_alone } => {
            out.line(&format!("Done. qlite {to} is in {dir}."));
            for note in left_alone {
                out.line(&format!("Note: {note}."));
            }
            out.line("The previous version is kept as qlite.exe.old and pdfium.dll.old; --admin-update --rollback goes back to it.");
            out.line("Running copies move over by themselves once their previews are closed.");
        }
        Outcome::NoPrevious(_) | Outcome::RolledBack => {}
    }
}

fn say_rollback(out: &Out, outcome: &Outcome) {
    match outcome {
        Outcome::NotQliteCopy => out.line("Can't find qlite.exe's folder, or this copy isn't named qlite.exe, so it can't be rolled back."),
        Outcome::RolledBack => {
            out.line("Done. qlite.exe and pdfium.dll are the previous version again.");
            out.line("What you rolled back from is kept as .old; --admin-update --rollback again returns to it.");
            out.line("Running copies move over by themselves once their previews are closed.");
        }
        Outcome::NoPrevious(why) => out.line(&format!("Nothing to roll back to: {why}.")),
        Outcome::NotWritable { .. } => {
            let dir = this_copy().map_or_else(String::new, |d| d.display().to_string());
            out.line(&format!("Can't write to {dir}. Run this from an administrator command prompt."));
        }
        Outcome::Failed { why, .. } => out.line(&format!("Not rolled back: {why}")),
        _ => {}
    }
}

/// This exe's folder, if the exe is a `qlite.exe` (the only name the swap replaces).
fn this_copy() -> Option<std::path::PathBuf> {
    run::copy_dir(&std::env::current_exe().ok()?).map(std::path::Path::to_path_buf)
}
