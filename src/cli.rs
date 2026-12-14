//! Command line: one exe, two roles.
//!
//!   qlite.exe                     run the Helper (tray, Space hook)
//!   qlite.exe --helper            same
//!   qlite.exe <path> [--bench] [--trace] [--pdfium <dll>]   run a Viewer for <path>
//!   qlite.exe [flags] -- <path>   the same; after `--` nothing is a flag (how the Helper starts Viewers)
//!   qlite.exe <path> --bench-scroll   as --bench, then time End and Page Up (qlite-bench-scroll.csv)
//!   qlite.exe --settings          the settings window (the tray's "Settings" opens it)
//!   qlite.exe --settings --updated-from <version>   the same, right after an update from <version>
//!   qlite.exe --admin-update [zip]   install a release over this copy (an administrator's, from a
//!                                 zip with its SHA256SUMS.txt beside it, else from GitHub)
//!   qlite.exe --admin-update --rollback   swap the previous version back in
//!   qlite.exe --admin-window      the administrator's "Update qlite for everyone" window (the
//!                                 About tab starts it elevated; so does an elevated plain start
//!                                 of a shared copy)
//!   qlite.exe --helper --restart <pid>   the Helper started by the one it replaces, which has process
//!                                 id <pid> (see `qlite::cli::restart_flag`); a bare --restart still works
//!   qlite.exe --toggle <path>     as `qlite.exe <path>`, but closes the Preview if it already
//!                                 shows <path> (for other file managers' custom commands)
//!   qlite.exe --switch <path>     move the open Preview to <path>; nothing if none is open
//!   qlite.exe --close             close the open Preview, if any (pinned windows stay)
//!   ... --host "<spec>"           with --toggle, --switch or a path: show the Preview inside
//!                                 another program's frame (see `qlite::host_frame`)
//!   qlite.exe <path> --failed     a Viewer showing a File card: the last Viewer died on <path>
//!   qlite.exe --decode-photo <path>   a Viewer's short-lived photo decoder (see `qlite::photo_pipe`)
//!   qlite.exe --decode-photo-stdin    the same for a photo the Viewer sends on stdin
//!   --debug (either role)         log every event and metric to qlite-debug.log (see `qlite::debug`)

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::photo_pipe::PhotoInput;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Role {
    Helper,
    Viewer(ViewerArgs),
    /// Decode one photo for a Viewer over stdin/stdout, then exit.
    DecodePhoto(PhotoInput),
    /// An administrator updating (or rolling back) the copy this exe is in; no window.
    AdminUpdate(AdminUpdate),
    /// `--switch <path>` or `--close`: a message to the open Preview, from an app that can't use
    /// QuickLook's pipe (another program holds it). Opens no window of its own.
    Remote(Remote),
    /// The administrator's update window: the same update as `--admin-update`, with buttons.
    AdminWindow,
    /// The settings window: edits the settings file, then asks the Helper to read it again.
    Settings {
        /// `--updated-from <version>`: the window of an update opens on the About tab.
        updated_from: Option<String>,
    },
}

/// What `--switch` and `--close` ask of the open Preview. With none open, both do nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Remote {
    /// Show this file instead (QuickLook's pipe Switch), so the Preview follows a selection.
    /// With `--host`, also take that frame and styling.
    Switch(PathBuf, Option<String>),
    /// Close it (QuickLook's pipe Close).
    Close,
    /// `--switch` with no path: nothing to do.
    Nothing,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdminUpdate {
    /// The release zip, local or on a share. None: the newest release on GitHub.
    pub zip: Option<PathBuf>,
    /// `--rollback`: go back to the previous version instead of installing one.
    pub rollback: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewerArgs {
    pub file: PathBuf,
    /// Render the first view, append timings to qlite-bench.csv (in AppData\LocalLow\qlite), exit.
    pub bench: bool,
    /// After the `bench` row, time End and Page Up through the document and append them to
    /// qlite-bench-scroll.csv (see `qlite::bench::scroll_script`). Implies `bench`.
    pub bench_scroll: bool,
    /// Append timestamps to qlite-trace.log (implied by `bench`).
    pub trace: bool,
    pub pdfium: Option<PathBuf>,
    /// The last Viewer died on `file`: show a "couldn't be previewed" File card instead of
    /// opening it again.
    pub failed: bool,
    /// `--toggle`: if the open Preview already shows `file`, close it instead.
    pub toggle: bool,
    /// `--host <spec>`: inside another program's frame ([`crate::host_frame::HostSpec`]).
    pub host: Option<String>,
}

/// `args` without the program name.
pub fn parse(args: Vec<String>) -> Role {
    let (mut file, mut bench, mut trace, mut pdfium, mut helper) = (None, false, false, None, false);
    let (mut failed, mut bench_scroll, mut toggle) = (false, false, false);
    let (mut switch, mut close) = (false, false);
    let mut host = None;
    let mut decode = None;
    let mut settings = false;
    let mut updated_from = None;
    let (mut admin, mut rollback, mut admin_window) = (false, false, false);
    let mut it = args.into_iter().peekable();
    while let Some(a) = it.next() {
        match a.as_str() {
            // The end of the flags: what follows is the file, whatever it looks like. The
            // Helper always starts a Viewer this way ([`viewer_args`]).
            "--" => {
                file = it.next().map(PathBuf::from);
                break;
            }
            "--helper" => helper = true,
            "--settings" => settings = true,
            "--bench" => bench = true,
            "--bench-scroll" => bench_scroll = true,
            "--trace" => trace = true,
            "--failed" => failed = true,
            "--toggle" => toggle = true,
            "--switch" => switch = true,
            "--close" => close = true,
            "--host" => {
                // A missing value is no spec; the next flag stays a flag.
                if it.peek().is_some_and(|v| !v.starts_with("--")) {
                    host = it.next();
                }
            }
            "--debug" => {}
            // Followed by the old Helper's process id (a bare `--restart` is the older form).
            "--restart" => {
                if it.peek().is_some_and(|n| n.parse::<u32>().is_ok()) {
                    it.next();
                }
            }
            "--admin-update" => admin = true,
            "--admin-window" => admin_window = true,
            "--rollback" => rollback = true,
            "--updated-from" => updated_from = it.next(),
            "--pdfium" => pdfium = it.next().map(PathBuf::from),
            "--decode-photo" => decode = it.next().map(|p| PhotoInput::File(PathBuf::from(p))),
            "--decode-photo-stdin" => decode = Some(PhotoInput::Stdin),
            // A flag this version doesn't know (one a newer qlite.exe passes, such as an
            // About tab starting `--admin-window` just after an update put an older
            // version in place) is skipped, never previewed as a file. Paths from a file
            // manager are absolute, so none starts with `--`.
            _ if a.starts_with("--") => {}
            _ => file = Some(PathBuf::from(a)),
        }
    }
    if let Some(input) = decode {
        return Role::DecodePhoto(input);
    }
    if admin_window {
        return Role::AdminWindow;
    }
    if admin {
        return Role::AdminUpdate(AdminUpdate { zip: file, rollback });
    }
    if settings {
        return Role::Settings { updated_from };
    }
    // Never a Viewer or a second Helper: with no file, `--switch` has nothing to show.
    if close {
        return Role::Remote(Remote::Close);
    }
    if switch {
        return Role::Remote(file.map_or(Remote::Nothing, |f| Remote::Switch(f, host)));
    }
    match file {
        Some(file) if !helper => {
            let bench = bench || bench_scroll;
            Role::Viewer(ViewerArgs { file, bench, bench_scroll, trace: trace || bench, pdfium, failed, toggle, host })
        }
        _ => Role::Helper,
    }
}

/// The arguments the Helper starts a Viewer for `file` with: the flags, then `--`, then the
/// file, so no path can be read as a flag (a path a sandboxed Viewer reported, say).
pub fn viewer_args(file: &Path, failed: bool, debug: bool) -> Vec<OsString> {
    let mut args = Vec::new();
    if failed {
        args.push(OsString::from("--failed"));
    }
    if debug {
        args.push(OsString::from("--debug"));
    }
    args.push(OsString::from("--"));
    args.push(file.as_os_str().to_owned());
    args
}

/// The flags in `args`: those before a `--`.
fn flags(args: &[String]) -> &[String] {
    &args[..args.iter().position(|a| a == "--").unwrap_or(args.len())]
}

/// Whether `--debug` is among `args` (either role; see `qlite::debug`).
pub fn debug_flag(args: &[String]) -> bool {
    flags(args).iter().any(|a| a == "--debug")
}

/// Whether `--restart` is among `args`: this Helper was started by the one it replaces, after
/// qlite.exe in its folder changed, so the old one may still hold the single-instance lock
/// for a moment.
pub fn restart_flag(args: &[String]) -> bool {
    flags(args).iter().any(|a| a == "--restart")
}

/// The process id after `--restart`: the Helper being replaced, for the new one to wait for.
/// None for a bare `--restart` (started by an older qlite.exe) or a value that isn't a number.
pub fn restart_pid(args: &[String]) -> Option<u32> {
    let args = flags(args);
    let at = args.iter().position(|a| a == "--restart")?;
    args.get(at + 1)?.parse().ok()
}
