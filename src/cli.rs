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
//!   qlite.exe --admin-update --test-copy [--rollback]   the same for the test copy beside this
//!                                 one (made from this copy first if need be; see `test_copy`)
//!   qlite.exe --admin-window      the administrator's "Update qlite for everyone" window (the
//!                                 About tab starts it elevated; so does an elevated plain start
//!                                 of a shared copy)
//!   qlite.exe --admin-settings    the settings window over the administrator's file
//!                                 (`%ProgramData%\qlite\settings.toml`): settings for every user,
//!                                 opened elevated from the administrator's window
//!   qlite.exe --helper --restart <pid>   the Helper started by the one it replaces, which has process
//!                                 id <pid> (see `qlite::cli::restart_flag`); a bare --restart still works
//!   qlite.exe --toggle <path>     as `qlite.exe <path>`, but closes the Preview if it already
//!                                 shows <path> (for other file managers' custom commands)
//!   qlite.exe --switch <path>     move the open Preview to <path>; nothing if none is open
//!   qlite.exe --close             close the open Preview, if any (pinned windows stay)
//!   ... --host "<spec>"           with --toggle, --switch or a path: show the Preview inside
//!                                 another program's frame (see `qlite::host_frame`)
//!                                 Every one of these, and a plain <path>, is a request to the
//!                                 Helper when one runs (see `qlite::preview_request`)
//!   qlite.exe --from-helper ...   a Viewer the Helper started: it opens its file itself
//!   qlite.exe <path> --failed     a Viewer showing a File card: the last Viewer died on <path>
//!   qlite.exe --refused <why> -- <path>  a Viewer showing a card: <path> wasn't opened
//!                                 because the AppContainer can't start (<why>)
//!   qlite.exe --decode-photo <path>   a Viewer's short-lived photo decoder (see `qlite::photo_pipe`)
//!   qlite.exe --decode-photo-stdin    the same for a photo the Viewer sends on stdin
//!   qlite.exe --preview-pane .<ext>   the preview handler for that type in a preview pane,
//!                                 started by Windows (see `qlite::pane`)
//!   qlite.exe --pane <host> -- <path> the Viewer it starts, whose window goes in the pane
//!   qlite.exe --play-media        a Viewer's throwaway player for a file whose decoder writes
//!                                 code as it runs (see `qlite::media_pipe`); the file comes
//!                                 through stdin
//!   qlite.exe --copy-out <window> <items> -- <staging> <reply> [archive...]   the Helper's
//!                                 short-lived "Copy to..." process: the folder dialog and the
//!                                 copy, then it exits, so the shell dialog's memory goes with it
//!                                 (see `copy_out_args`)
//!   --debug (either role)         log every event and metric to qlite-debug.log (see `qlite::debug`)

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::handover::How;
use crate::helper::intake::is_preview_path;
use crate::photo_pipe::PhotoInput;
use crate::preview_request::PreviewRequest;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Role {
    Helper,
    Viewer(ViewerArgs),
    /// Decode one photo for a Viewer over stdin/stdout, then exit.
    DecodePhoto(PhotoInput),
    /// The preview handler for this extension, for other programs' preview panes (`crate::pane`).
    PreviewPane(String),
    /// Play one file for a Viewer over stdin/stdout (`qlite::media_pipe`), then exit.
    PlayMedia,
    /// An administrator updating (or rolling back) the copy this exe is in; no window.
    AdminUpdate(AdminUpdate),
    /// `--switch <path>` or `--close`: a message to the open Preview, from an app that can't use
    /// QuickLook's pipe (another program holds it). Opens no window of its own.
    Remote(Remote),
    /// The administrator's update window: the same update as `--admin-update`, with buttons.
    AdminWindow,
    /// The settings window over the administrator's file: settings for every user.
    AdminSettings,
    /// The Helper's short-lived "Copy to..." process: asks for a folder over a Preview and
    /// copies its staging folder there, then exits.
    CopyOut(CopyOutArgs),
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

/// What the Helper hands its "Copy to..." process ([`copy_out_args`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CopyOutArgs {
    /// The Preview window that asked: owns the dialog, hears the outcome.
    pub window: isize,
    /// How many files and folders were picked, for the dialog's title.
    pub items: usize,
    /// The staging folder by its real path (the Helper holds it open meanwhile).
    pub staging: PathBuf,
    /// The staging folder as the Preview named it, to answer with.
    pub reply: PathBuf,
    /// The files the Helper handed that Preview: the archive whose zone mark the copies get.
    pub archives: Vec<PathBuf>,
}

/// The arguments of a [`Role::CopyOut`] process; every path after `--`, so none is a flag.
pub fn copy_out_args(a: &CopyOutArgs) -> Vec<OsString> {
    let mut v: Vec<OsString> = vec!["--copy-out".into(), a.window.to_string().into(), a.items.to_string().into(), "--".into()];
    v.push(a.staging.clone().into());
    v.push(a.reply.clone().into());
    v.extend(a.archives.iter().map(|p| p.clone().into_os_string()));
    v
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdminUpdate {
    /// The release zip, local or on a share. None: the newest release on GitHub.
    pub zip: Option<PathBuf>,
    /// `--rollback`: go back to the previous version instead of installing one.
    pub rollback: bool,
    /// `--test-copy`: the test copy beside this one (see `crate::test_copy`), on the channel
    /// the administrator's file names for it; made from this copy first if it isn't there.
    pub test: bool,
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
    /// `--refused <why>`: `[security] container_only` is on and the AppContainer can't start,
    /// so the file isn't opened: a card says why.
    pub refused: Option<String>,
    /// `--toggle`: if the open Preview already shows `file`, close it instead.
    pub toggle: bool,
    /// `--host <spec>`: inside another program's frame ([`crate::host_frame::HostSpec`]).
    pub host: Option<String>,
    /// `--from-helper`: the Helper started this Viewer, so it never asks the Helper back.
    pub from_helper: bool,
    /// `--pane explorer|outlook`: its window goes in that program's preview pane (`crate::pane`).
    pub pane: Option<crate::pane::Host>,
}

/// What this start asks of the Helper, when it is one the Helper decides: a file to show, or a
/// message for the open Preview. None for a Viewer the Helper started, and for one with a job
/// of its own (a bench, a trace, another pdfium.dll, `--debug`).
pub fn request(role: &Role, debug: bool) -> Option<PreviewRequest> {
    match role {
        Role::Remote(Remote::Close) => Some(PreviewRequest::Close),
        Role::Remote(Remote::Switch(path, host)) => Some(PreviewRequest::File { how: How::Switch, path: path.clone(), host: host.clone() }),
        Role::Viewer(v) if !(debug || v.from_helper || v.bench || v.trace || v.failed) && v.refused.is_none() && v.pdfium.is_none() => {
            let how = if v.toggle { How::Toggle } else { How::Show };
            Some(PreviewRequest::File { how, path: v.file.clone(), host: v.host.clone() })
        }
        _ => None,
    }
}

/// `args` without the program name.
pub fn parse(args: Vec<String>) -> Role {
    let (mut file, mut bench, mut trace, mut pdfium, mut helper) = (None, false, false, None, false);
    let (mut failed, mut bench_scroll, mut toggle) = (false, false, false);
    let mut refused = None;
    let (mut switch, mut close, mut from_helper) = (false, false, false);
    let (mut host, mut hosted) = (None, false);
    let mut decode = None;
    let mut play_media = false;
    let mut settings = false;
    let mut pane = None;
    let mut updated_from = None;
    let (mut admin, mut rollback, mut admin_window, mut admin_settings, mut test_copy) = (false, false, false, false, false);
    let mut copy_out: Option<(Option<isize>, Option<usize>)> = None;
    let mut it = args.into_iter().peekable();
    while let Some(a) = it.next() {
        match a.as_str() {
            // The end of the flags: what follows is the file, whatever it looks like. The
            // Helper always starts a Viewer this way ([`viewer_args`]).
            "--" => {
                if let Some((Some(window), Some(items))) = copy_out {
                    let mut paths = it.map(PathBuf::from);
                    return match (paths.next(), paths.next()) {
                        (Some(staging), Some(reply)) if window != 0 => Role::CopyOut(CopyOutArgs { window, items, staging, reply, archives: paths.collect() }),
                        _ => Role::Remote(Remote::Nothing),
                    };
                }
                file = it.next().map(PathBuf::from);
                break;
            }
            "--copy-out" => copy_out = Some((it.next().and_then(|n| n.parse().ok()), it.next().and_then(|n| n.parse().ok()))),
            // Windows adds `-Embedding` after it: nothing else is read.
            "--preview-pane" => return Role::PreviewPane(it.next().unwrap_or_default()),
            "--pane" => pane = it.next().map(|h| crate::pane::Host::from_name(&h).unwrap_or(crate::pane::Host::Explorer)),
            "--helper" => helper = true,
            "--settings" => settings = true,
            "--bench" => bench = true,
            "--bench-scroll" => bench_scroll = true,
            "--trace" => trace = true,
            "--failed" => failed = true,
            "--refused" => refused = Some(it.next().unwrap_or_default()),
            "--toggle" => toggle = true,
            "--switch" => switch = true,
            "--close" => close = true,
            "--from-helper" => from_helper = true,
            "--host" => {
                // A missing value is no spec: the next flag stays a flag, and the file the file.
                hosted = true;
                if it.peek().is_some_and(|v| !v.starts_with("--") && !is_preview_path(Path::new(v))) {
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
            "--admin-settings" => admin_settings = true,
            "--rollback" => rollback = true,
            "--test-copy" => test_copy = true,
            "--updated-from" => updated_from = it.next(),
            "--pdfium" => pdfium = it.next().map(PathBuf::from),
            "--decode-photo" => decode = it.next().map(|p| PhotoInput::File(PathBuf::from(p))),
            "--decode-photo-stdin" => decode = Some(PhotoInput::Stdin),
            "--play-media" => play_media = true,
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
    if play_media {
        return Role::PlayMedia;
    }
    // A malformed "Copy to..." start does nothing: never a Viewer or a second Helper.
    if copy_out.is_some() {
        return Role::Remote(Remote::Nothing);
    }
    if admin_settings {
        return Role::AdminSettings;
    }
    if admin_window {
        return Role::AdminWindow;
    }
    if admin {
        return Role::AdminUpdate(AdminUpdate { zip: file, rollback, test: test_copy });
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
            Role::Viewer(ViewerArgs { file, bench, bench_scroll, trace: trace || bench, pdfium, failed, refused, toggle, host, from_helper, pane })
        }
        // Asked for a Preview of nothing: never a second Helper.
        None if (toggle || hosted) && !helper => Role::Remote(Remote::Nothing),
        _ => Role::Helper,
    }
}

/// The arguments the Helper starts a Viewer for `file` with: the flags, then `--`, then the
/// file, so no path can be read as a flag (a path a sandboxed Viewer reported, say).
pub fn viewer_args(file: &Path, failed: bool, host: Option<&str>, debug: bool) -> Vec<OsString> {
    viewer_args_refused(file, failed, None, host, debug)
}

/// [`viewer_args`] for a Viewer that shows why `file` wasn't opened (`refused`), if given.
pub fn viewer_args_refused(file: &Path, failed: bool, refused: Option<&str>, host: Option<&str>, debug: bool) -> Vec<OsString> {
    let mut args = vec![OsString::from("--from-helper")];
    if failed {
        args.push(OsString::from("--failed"));
    }
    if let Some(why) = refused {
        args.push(OsString::from("--refused"));
        args.push(OsString::from(why));
    }
    if let Some(spec) = host {
        args.push(OsString::from("--host"));
        args.push(OsString::from(spec));
    }
    if debug {
        args.push(OsString::from("--debug"));
    }
    args.push(OsString::from("--"));
    args.push(file.as_os_str().to_owned());
    args
}

/// [`viewer_args`] for a Viewer in the preview pane of `host`.
pub fn pane_viewer_args(file: &Path, host: crate::pane::Host, debug: bool) -> Vec<OsString> {
    let mut args = viewer_args(file, false, None, debug);
    args.splice(0..0, ["--pane", host.name()].map(OsString::from));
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
