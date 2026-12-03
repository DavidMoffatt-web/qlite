//! Command line: one exe, two roles.
//!
//!   qlite.exe                     run the Helper (tray, Space hook)
//!   qlite.exe --helper            same
//!   qlite.exe <path> [--bench] [--trace] [--pdfium <dll>]   run a Viewer for <path>
//!   qlite.exe <path> --bench-scroll   as --bench, then time End and Page Up (qlite-bench-scroll.csv)
//!   qlite.exe --settings          the settings window (the tray's "Settings" opens it)
//!   qlite.exe --toggle <path>     as `qlite.exe <path>`, but closes the Preview if it already
//!                                 shows <path> (for other file managers' custom commands)
//!   qlite.exe <path> --failed     a Viewer showing a File card: the last Viewer died on <path>
//!   qlite.exe --decode-photo <path>   a Viewer's short-lived photo decoder (see `qlite::photo_pipe`)
//!   qlite.exe --decode-photo-stdin    the same for a photo the Viewer sends on stdin
//!   --debug (either role)         log every event and metric to qlite-debug.log (see `qlite::debug`)

use std::path::PathBuf;

use crate::photo_pipe::PhotoInput;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Role {
    Helper,
    Viewer(ViewerArgs),
    /// Decode one photo for a Viewer over stdin/stdout, then exit.
    DecodePhoto(PhotoInput),
    /// The settings window: edits the settings file, then asks the Helper to read it again.
    Settings,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewerArgs {
    pub file: PathBuf,
    /// Render the first view, append timings to qlite-bench.csv (in %LOCALAPPDATA%\qlite), exit.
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
}

/// `args` without the program name.
pub fn parse(args: Vec<String>) -> Role {
    let (mut file, mut bench, mut trace, mut pdfium, mut helper) = (None, false, false, None, false);
    let (mut failed, mut bench_scroll, mut toggle) = (false, false, false);
    let mut decode = None;
    let mut settings = false;
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--helper" => helper = true,
            "--settings" => settings = true,
            "--bench" => bench = true,
            "--bench-scroll" => bench_scroll = true,
            "--trace" => trace = true,
            "--failed" => failed = true,
            "--toggle" => toggle = true,
            "--debug" => {}
            "--pdfium" => pdfium = it.next().map(PathBuf::from),
            "--decode-photo" => decode = it.next().map(|p| PhotoInput::File(PathBuf::from(p))),
            "--decode-photo-stdin" => decode = Some(PhotoInput::Stdin),
            _ => file = Some(PathBuf::from(a)),
        }
    }
    if let Some(input) = decode {
        return Role::DecodePhoto(input);
    }
    if settings {
        return Role::Settings;
    }
    match file {
        Some(file) if !helper => {
            let bench = bench || bench_scroll;
            Role::Viewer(ViewerArgs { file, bench, bench_scroll, trace: trace || bench, pdfium, failed, toggle })
        }
        _ => Role::Helper,
    }
}

/// Whether `--debug` is among `args` (either role; see `qlite::debug`).
pub fn debug_flag(args: &[String]) -> bool {
    args.iter().any(|a| a == "--debug")
}
