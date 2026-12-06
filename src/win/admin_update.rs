//! `qlite.exe --admin-update [zip]` and `qlite.exe --admin-update --rollback`: an administrator
//! updating (or rolling back) the one shared copy of qlite, from an administrator command
//! prompt. The decisions and file work are `qlite::update`; the download is the one Update now
//! uses (`update.rs`). No window, no self-elevation, and no touching a running Helper: each one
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
use qlite::update::{self, exit, InstallError, LatestStep, LogEntry, RollbackError};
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
    // The folder now: once qlite.exe is renamed aside this process's own path moves with it.
    let folder = this_copy();
    if args.rollback && args.zip.is_some() {
        out.line("Use either --admin-update <zip> or --admin-update --rollback, not both.");
        return exit::USAGE;
    }
    let (code, entry) = if args.rollback { rollback(&out) } else { install(&out, args) };
    // One line in the update log for every attempt, however it ended.
    let line = update::log_line(&LogEntry {
        time: SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()),
        user: &std::env::var("USERNAME").unwrap_or_else(|_| "unknown".to_string()),
        action: if args.rollback { "rollback" } else { "update" },
        from: update::CURRENT,
        to: &entry.to,
        source: &entry.source,
        result: &entry.result,
    });
    match log_target(folder.as_deref()) {
        Some(path) => {
            if let Err(e) = update::append_log(&path, &line) {
                out.line(&format!("Warning: couldn't write {}: {e}", path.display()));
            }
        }
        None => out.line("Warning: there is nowhere safe to write the update log."),
    }
    code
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

/// What goes in the log besides who, when and from which version.
struct Entry {
    to: String,
    source: String,
    result: String,
}

impl Entry {
    fn failed(to: &str, source: &str, why: impl Into<String>) -> Entry {
        Entry { to: to.to_string(), source: source.to_string(), result: format!("failed: {}", why.into()) }
    }
}

fn install(out: &Out, args: &AdminUpdate) -> (i32, Entry) {
    let source = args.zip.as_ref().map_or_else(|| "GitHub".to_string(), |z| z.display().to_string());
    let Some(dir) = this_copy() else {
        out.line("Can't find qlite.exe's folder, or this copy isn't named qlite.exe, so it can't be updated.");
        return (exit::INSTALL, Entry::failed("?", &source, "not a qlite.exe copy"));
    };
    out.line(&format!("qlite {} in {}", update::CURRENT, dir.display()));
    let found = match &args.zip {
        Some(zip) => {
            out.line(&format!("Checking {} against its SHA256SUMS.txt...", zip.display()));
            update::open_local(zip).map_err(|e| (exit::SOURCE, e))
        }
        None => {
            out.line("Asking GitHub for the latest release...");
            let latest = match super::update::latest_version() {
                Ok(v) => v,
                Err(why) => {
                    out.line(&format!("Not installed: {why}"));
                    return (exit::DOWNLOAD, Entry::failed("?", &source, why));
                }
            };
            out.line(&format!("The latest release is qlite {latest}."));
            match update::latest_step(latest, update::Version::current()) {
                LatestStep::UpToDate => {
                    out.line(&format!("qlite {latest} is already installed: nothing to do."));
                    return (exit::OK, Entry { to: latest.to_string(), source, result: "already up to date".to_string() });
                }
                LatestStep::Downgrade => {
                    out.line(&format!("Not installed: the latest release on GitHub, qlite {latest}, is older than the {} installed here.", update::CURRENT));
                    out.line("To go back on purpose, use --admin-update --rollback or --admin-update <zip of that release>.");
                    return (exit::DOWNGRADE, Entry::failed(&latest.to_string(), &source, "latest release is older than the installed one"));
                }
                LatestStep::Install => {}
            }
            super::update::fetch(latest, &|step| out.line(step)).map(|files| (latest, files)).map_err(|e| (exit::DOWNLOAD, e))
        }
    };
    let (version, files) = match found {
        Ok(found) => found,
        Err((code, why)) => {
            out.line(&format!("Not installed: {why}"));
            return (code, Entry::failed("?", &source, why));
        }
    };
    let to = version.to_string();
    if to == update::CURRENT {
        out.line("That is the version already installed; installing it again.");
    }
    out.line(&format!("Installing qlite {version}..."));
    match update::install(&dir, &files) {
        Ok(left_alone) => {
            out.line(&format!("Done. qlite {version} is in {}.", dir.display()));
            for note in left_alone {
                out.line(&format!("Note: {note}."));
            }
            out.line("The previous version is kept as qlite.exe.old and pdfium.dll.old; --admin-update --rollback goes back to it.");
            out.line("Running copies move over by themselves once their previews are closed.");
            (exit::OK, Entry { to, source, result: "ok".to_string() })
        }
        Err(InstallError::NotWritable) => {
            out.line(&format!("Can't write to {}. Run this from an administrator command prompt.", dir.display()));
            (exit::NOT_WRITABLE, Entry::failed(&to, &source, "folder not writable"))
        }
        Err(InstallError::Failed(why)) => {
            out.line(&format!("Not installed: {why}"));
            (exit::INSTALL, Entry::failed(&to, &source, why))
        }
    }
}

fn rollback(out: &Out) -> (i32, Entry) {
    let Some(dir) = this_copy() else {
        out.line("Can't find qlite.exe's folder, or this copy isn't named qlite.exe, so it can't be rolled back.");
        return (exit::INSTALL, Entry::failed("previous", "?", "not a qlite.exe copy"));
    };
    let source = dir.display().to_string();
    out.line(&format!("qlite {} in {}", update::CURRENT, dir.display()));
    out.line("Swapping in the previous version...");
    match update::rollback(&dir) {
        Ok(()) => {
            out.line("Done. qlite.exe and pdfium.dll are the previous version again.");
            out.line("What you rolled back from is kept as .old; --admin-update --rollback again returns to it.");
            out.line("Running copies move over by themselves once their previews are closed.");
            (exit::OK, Entry { to: "previous".to_string(), source, result: "ok".to_string() })
        }
        Err(RollbackError::NoPrevious(why)) => {
            out.line(&format!("Nothing to roll back to: {why}."));
            (exit::NO_PREVIOUS, Entry::failed("previous", &source, why))
        }
        Err(RollbackError::NotWritable) => {
            out.line(&format!("Can't write to {}. Run this from an administrator command prompt.", dir.display()));
            (exit::NOT_WRITABLE, Entry::failed("previous", &source, "folder not writable"))
        }
        Err(RollbackError::Failed(why)) => {
            out.line(&format!("Not rolled back: {why}"));
            (exit::INSTALL, Entry::failed("previous", &source, why))
        }
    }
}

/// This exe's folder, if the exe is a `qlite.exe` (the only name the swap replaces).
fn this_copy() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    exe.file_name().is_some_and(|n| n.eq_ignore_ascii_case("qlite.exe")).then(|| exe.parent().map(std::path::Path::to_path_buf))?
}
