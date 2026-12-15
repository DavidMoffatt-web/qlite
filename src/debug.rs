//! Debug mode: one line of JSON per event in `%LOCALAPPDATA%\qlite\qlite-debug.log`, from
//! the Helper and from every Viewer, so a run on a real machine can be read back afterwards.
//!
//! It is off by default. Turn it on with `[debug] enabled = true` in the settings file (the
//! Helper then passes `--debug` to every Viewer it starts) or by starting qlite.exe with
//! `--debug`. `dist/debug-report.ps1` summarises the log.
//!
//! Every record is one [`Event`]. This module owns the whole line format: the event names,
//! their fields and order, and which events carry the process numbers. `src/win/debug.rs`
//! gathers the stamp and the numbers and appends the lines to the file, and its `emit` builds
//! an event only while debug mode is on.

use std::fmt::{self, Debug, Display, Write as _};
use std::path::Path;

use crate::handover::ViewerExit;
use crate::helper::{self, HookCheck, Key, Selection};

/// Name of the log file in the per-user log folder (`settings::log_dir`).
pub const LOG_FILE: &str = "qlite-debug.log";

/// One process's resource use at one moment, as Windows reports it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Metrics {
    pub working_set: u64,
    pub peak_working_set: u64,
    pub private: u64,
    pub page_faults: u32,
    pub handles: u32,
    pub gdi_objects: u32,
    pub user_objects: u32,
    /// CPU time used so far, user plus kernel.
    pub cpu_ms: f64,
}

/// What every line starts with: when, which process and how long since it started.
#[derive(Clone, Copy, Debug)]
pub struct Stamp<'a> {
    /// Milliseconds since the Unix epoch.
    pub t: u128,
    pub pid: u32,
    /// "helper" or "viewer".
    pub role: &'a str,
    /// Milliseconds since this process started.
    pub ms: f64,
}

/// Which paint a [`Event::Paint`] reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaintKind {
    /// The Viewer's first complete paint (`first_paint`, with `ttfp_ms`).
    First,
    /// The first paint after a file was swapped in (`swap_paint`, with `swap_to_paint_ms`).
    AfterSwap,
    /// Any other paint (`paint`).
    Repeat,
}

/// What the Helper's keyboard hook saw about the focused window when a key came in.
#[derive(Clone, Copy, Debug)]
pub struct KeyFocus<'a> {
    pub check: HookCheck,
    pub foreground: &'a str,
    pub focus: &'a str,
    pub modifier: bool,
}

/// One debug record. Fields borrow from the caller and are only formatted while the line is
/// written, so building an event allocates nothing.
#[derive(Clone, Copy)]
pub enum Event<'a> {
    /// A process started in debug mode, with the machine facts that matter on a Shared host.
    Start { version: &'a str, args: &'a [String], session: u32, remote_session: bool, monitors: i32, exe: &'a str },
    /// The Helper's numbers, once a minute.
    Heartbeat,
    Panic { message: &'a dyn Display },
    /// A `trace` step (the same steps `--trace` writes to qlite-trace.log).
    Trace { step: &'a str },
    /// A document opened: in a new Viewer (`open`) or swapped into the open one (`swap`).
    /// `size` is `None` when the file's metadata could not be read.
    Open { swap: bool, file: &'a Path, size: Option<u64>, folder: bool, kind: &'a str, failed: bool, open_ms: f64 },
    /// A paint. `since_ms` is the time to first pixel for [`PaintKind::First`] and from the
    /// swap for [`PaintKind::AfterSwap`]; it is not written for [`PaintKind::Repeat`].
    Paint {
        kind: PaintKind,
        view_ms: f64,
        draw_ms: f64,
        items: usize,
        texts: u32,
        text_ms: f64,
        fill_ms: f64,
        bitmap_ms: f64,
        new_fonts: u32,
        width: i32,
        height: i32,
        scroll_y: i32,
        zoom: f32,
        scale: f32,
        since_ms: f64,
    },
    /// The Viewer is closing, after showing `previews` files.
    Exit { previews: u32 },
    /// The tray icon sent the Helper an event.
    Tray { what: &'a helper::Event },
    /// An event the Helper handled (`event`).
    Helper { what: &'a helper::Event },
    /// An action the Helper asked for.
    Action { action: &'a helper::Action },
    HookInstalled,
    /// qlite.exe in the Helper's folder was replaced: this Helper started the new one
    /// (`child_pid`) and exits as the tray's Exit does (which logs as `tray`).
    SelfRestart { child_pid: u32 },
    /// It couldn't (the text says why) and carries on as it was.
    SelfRestartFailed { error: &'a dyn Display },
    /// A Helper started by the one it replaces (`--restart`) found the single-instance lock
    /// still taken after waiting, and exits without becoming the Helper.
    RestartGaveUp,
    /// `%ProgramData%\qlite\settings.toml` is there but wasn't made by an administrator (or it
    /// or its folder is a link), so it is ignored. Logged once per process, and by the Helper
    /// each time the file becomes ignored.
    AdminSettingsIgnored { reason: &'a str },
    /// The Helper couldn't read the administrator's file this time and keeps following what it
    /// last honoured.
    AdminSettingsKept { reason: &'a str },
    /// A file beside qlite.exe (the portable settings.toml, pdfium.dll) that isn't used: see
    /// `settings::beside_exe_usable`.
    BesideExeIgnored { file: &'a Path, reason: &'a str },
    /// A name in the administrator's `[admin] lock` that is no section qlite can lock.
    AdminLockUnknown { name: &'a str },
    /// The Helper saw the administrator's file change and read its settings again.
    AdminSettingsChanged,
    /// The Helper can't follow the administrator's file (its folder refuses change
    /// notifications): it is read again when qlite next starts.
    AdminWatchFailed,
    /// The administrator's test users list moves this user to the other copy (the test copy,
    /// or back to the main one): this Helper hands over to the one in `to`.
    CopyMove { to: &'a dyn Display },
    /// A move to the other copy was skipped (the text says why).
    CopyMoveSkipped { reason: &'a str },
    /// The preview key the Helper's hook listens for, as the settings file writes it.
    PreviewKey { name: &'a str },
    HookFailed { error: &'a dyn Display },
    /// The Helper answers on QuickLook's pipe (`[apps] quicklook_apps`).
    PipeListening,
    /// It couldn't, or stopped (QuickLook holds the pipe, say); the text says why.
    PipeFailed { error: &'a dyn Display },
    /// The shell's answer to a selection lookup.
    Selection { selection: &'a Selection, lookup_ms: f64 },
    /// The Viewer the Helper watches has exited, the moment it did; `code` is `None` when
    /// it could not be read. `how` is what the Helper made of the code.
    ViewerExit { viewer_pid: u32, code: Option<i32>, how: ViewerExit },
    /// The Helper ended a Viewer that had stopped answering, before starting a fresh one.
    ViewerStuck { viewer_pid: u32 },
    /// The live Viewer closed but stays, hidden and empty, for the next file (see
    /// [`crate::handover::LINGER_MS`]); no process ended. Logged by that Viewer, with its
    /// memory after the pages were given back.
    Retired,
    /// A Viewer or photo decoder locked itself down. `steps` names each step and how it
    /// went ("ok", or the error), `us` is the time all of them took.
    Sandbox { steps: &'a str, us: u64 },
    /// The Helper put the log folder, which older versions labelled Low, back to the user's
    /// normal level: `restored` items relabelled, `skipped` links (or items that wouldn't
    /// open) left as they were, `us` the time it took.
    FolderRestored { restored: u32, skipped: u32, us: u64 },
    /// `container`: started in the AppContainer (`[security] container`).
    /// `kind` and `reason` are `launch::Kind::name` and `launch::Reason::name`.
    ViewerSpawn { viewer_pid: u32, file: &'a Path, failed: bool, spawn_ms: f64, kind: &'a str, reason: &'a str },
    ViewerSpawnError { error: &'a dyn Display },
    /// A step of starting Viewers in the AppContainer failed ("profile", "grant", "start",
    /// "exit": a Viewer there couldn't load, so later ones start at low integrity).
    ContainerError { step: &'a str, error: &'a dyn Display },
    /// The path was handed to the open Preview instead of starting a Viewer.
    Handover { file: &'a Path },
    /// A Viewer is still starting: the path waits for its ready signal.
    HandoverWaiting { file: &'a Path },
    /// The starting Viewer never signalled ready in time: a fresh one gets the path.
    HandoverGaveUp { file: &'a Path },
    /// The Helper's wait failed (a bad handle); `result` is what it returned.
    WaitFailed { result: u32 },
    /// The Helper could not make its inbox event, so it stops.
    InboxEventFailed,
    /// A key the hook looked at. `focus` is `None` when there was no focused window.
    /// `waited_ms` is how long the key had been in Windows' input queue when the hook saw it
    /// (the input's own timestamp against the clock): on a Shared host that is the wait for
    /// the hook thread to be scheduled, paged back in, or reached through earlier hooks.
    Key { key: Key, waited_ms: u32, focus: Option<KeyFocus<'a>> },
}

/// Every event name the log can contain, for tools and tests that read the log.
pub const EVENT_NAMES: &[&str] = &[
    "start",
    "heartbeat",
    "panic",
    "trace",
    "open",
    "swap",
    "first_paint",
    "swap_paint",
    "paint",
    "exit",
    "tray",
    "event",
    "action",
    "hook_installed",
    "hook_failed",
    "selection",
    "viewer_exit",
    "viewer_stuck",
    "sandbox",
    "viewer_spawn",
    "viewer_spawn_error",
    "handover",
    "handover_waiting",
    "handover_gave_up",
    "wait_failed",
    "inbox_event_failed",
    "key",
];

/// The fields every line has.
pub const STAMP_FIELDS: &[&str] = &["t", "pid", "role", "ms", "event"];

/// The fields [`Metrics`] adds to an event that carries them.
pub const METRIC_FIELDS: &[&str] = &["ws_mb", "peak_ws_mb", "private_mb", "faults", "handles", "gdi", "user", "cpu_ms"];

impl Event<'_> {
    /// The `event` field.
    pub fn name(&self) -> &'static str {
        match self {
            Event::Start { .. } => "start",
            Event::Heartbeat => "heartbeat",
            Event::Panic { .. } => "panic",
            Event::Trace { .. } => "trace",
            Event::Open { swap: false, .. } => "open",
            Event::Open { swap: true, .. } => "swap",
            Event::Paint { kind: PaintKind::First, .. } => "first_paint",
            Event::Paint { kind: PaintKind::AfterSwap, .. } => "swap_paint",
            Event::Paint { kind: PaintKind::Repeat, .. } => "paint",
            Event::Exit { .. } => "exit",
            Event::Tray { .. } => "tray",
            Event::Helper { .. } => "event",
            Event::Action { .. } => "action",
            Event::HookInstalled => "hook_installed",
            Event::SelfRestart { .. } => "self_restart",
            Event::SelfRestartFailed { .. } => "self_restart_failed",
            Event::RestartGaveUp => "restart_gave_up",
            Event::AdminSettingsIgnored { .. } => "admin_settings_ignored",
            Event::AdminSettingsKept { .. } => "admin_settings_kept",
            Event::BesideExeIgnored { .. } => "beside_exe_ignored",
            Event::AdminLockUnknown { .. } => "admin_lock_unknown",
            Event::AdminSettingsChanged => "admin_settings_changed",
            Event::AdminWatchFailed => "admin_watch_failed",
            Event::CopyMove { .. } => "copy_move",
            Event::CopyMoveSkipped { .. } => "copy_move_skipped",
            Event::PreviewKey { .. } => "preview_key",
            Event::HookFailed { .. } => "hook_failed",
            Event::PipeListening => "pipe_listening",
            Event::PipeFailed { .. } => "pipe_failed",
            Event::Selection { .. } => "selection",
            Event::ViewerExit { .. } => "viewer_exit",
            Event::ViewerStuck { .. } => "viewer_stuck",
            Event::Retired => "retired",
            Event::Sandbox { .. } => "sandbox",
            Event::FolderRestored { .. } => "folder_restored",
            Event::ViewerSpawn { .. } => "viewer_spawn",
            Event::ViewerSpawnError { .. } => "viewer_spawn_error",
            Event::ContainerError { .. } => "container_error",
            Event::Handover { .. } => "handover",
            Event::HandoverWaiting { .. } => "handover_waiting",
            Event::HandoverGaveUp { .. } => "handover_gave_up",
            Event::WaitFailed { .. } => "wait_failed",
            Event::InboxEventFailed => "inbox_event_failed",
            Event::Key { .. } => "key",
        }
    }

    /// Whether the line ends with this process's [`Metrics`]: the milestones (start, open,
    /// first paint, exit, panic) and the Helper's heartbeat. Gathering them costs a few
    /// system calls, so busy events (keys, repeat paints, traces) leave them out.
    pub fn carries_metrics(&self) -> bool {
        matches!(
            self,
            Event::Start { .. }
                | Event::Heartbeat
                | Event::Panic { .. }
                | Event::Open { .. }
                | Event::Paint { kind: PaintKind::First | PaintKind::AfterSwap, .. }
                | Event::Exit { .. }
                | Event::Retired
        )
    }

    /// The finished line, with its newline. `metrics` is written only when the event
    /// [carries them](Event::carries_metrics).
    pub fn line(&self, stamp: &Stamp, metrics: Option<&Metrics>) -> String {
        let mut w = Line(String::with_capacity(192));
        let _ = write!(w.0, "{{\"t\":{},\"pid\":{}", stamp.t, stamp.pid);
        w.str("role", stamp.role).num("ms", stamp.ms).str("event", self.name());
        self.fields(&mut w);
        if let (true, Some(m)) = (self.carries_metrics(), metrics) {
            w.metrics(m);
        }
        w.0.push_str("}\n");
        w.0
    }

    fn fields(&self, w: &mut Line) {
        match *self {
            Event::Start { version, args, session, remote_session, monitors, exe } => {
                w.key("version").string(version);
                w.key("args");
                w.0.push('"');
                for (i, a) in args.iter().enumerate() {
                    if i > 0 {
                        w.0.push(' ');
                    }
                    escape_into(&mut w.0, a);
                }
                w.0.push('"');
                w.int("session", session.into())
                    .bool("remote_session", remote_session)
                    .int("monitors", monitors.into())
                    .str("exe", exe);
            }
            Event::Heartbeat | Event::HookInstalled | Event::PipeListening | Event::InboxEventFailed | Event::RestartGaveUp | Event::AdminSettingsChanged | Event::AdminWatchFailed => {}
            Event::CopyMove { to } => {
                w.display("to", to);
            }
            Event::SelfRestart { child_pid } => {
                w.int("child_pid", child_pid.into());
            }
            Event::SelfRestartFailed { error } => {
                w.display("error", error);
            }
            Event::CopyMoveSkipped { reason } => {
                w.str("reason", reason);
            }
            Event::AdminSettingsIgnored { reason } | Event::AdminSettingsKept { reason } => {
                w.str("reason", reason);
            }
            Event::BesideExeIgnored { file, reason } => {
                w.display("file", &file.display());
                w.str("reason", reason);
            }
            Event::AdminLockUnknown { name } => {
                w.str("name", name);
            }
            Event::PreviewKey { name } => {
                w.str("key", name);
            }
            Event::Panic { message } => {
                w.display("message", message);
            }
            Event::Trace { step } => {
                w.str("step", step);
            }
            Event::Open { swap: _, file, size, folder, kind, failed, open_ms } => {
                w.display("file", &file.display());
                w.key("ext");
                w.0.push('"');
                if let Some(ext) = file.extension() {
                    escape_into(&mut w.0, &ext.to_string_lossy().to_lowercase());
                }
                w.0.push('"');
                w.int("size", size.map_or(-1, |s| s as i64))
                    .bool("folder", folder)
                    .str("kind", kind)
                    .bool("failed", failed)
                    .num("open_ms", open_ms);
            }
            Event::Paint {
                kind,
                view_ms,
                draw_ms,
                items,
                texts,
                text_ms,
                fill_ms,
                bitmap_ms,
                new_fonts,
                width,
                height,
                scroll_y,
                zoom,
                scale,
                since_ms,
            } => {
                w.num("view_ms", view_ms)
                    .num("draw_ms", draw_ms)
                    .int("items", items as i64)
                    .int("texts", texts.into())
                    .num("text_ms", text_ms)
                    .num("fill_ms", fill_ms)
                    .num("bitmap_ms", bitmap_ms)
                    .int("new_fonts", new_fonts.into())
                    .int("width", width.into())
                    .int("height", height.into())
                    .int("scroll_y", scroll_y.into())
                    .num("zoom", f64::from(zoom))
                    .num("scale", f64::from(scale));
                match kind {
                    PaintKind::First => {
                        w.num("ttfp_ms", since_ms);
                    }
                    PaintKind::AfterSwap => {
                        w.num("swap_to_paint_ms", since_ms);
                    }
                    PaintKind::Repeat => {}
                }
            }
            Event::Exit { previews } => {
                w.int("previews", previews.into());
            }
            Event::Tray { what } | Event::Helper { what } => {
                w.debug("what", what);
            }
            Event::Action { action } => {
                w.debug("action", action);
            }
            Event::HookFailed { error } | Event::PipeFailed { error } | Event::ViewerSpawnError { error } => {
                w.display("error", error);
            }
            Event::Selection { selection, lookup_ms } => {
                let (result, path) = match selection {
                    Selection::Nothing => ("nothing", None),
                    Selection::Unknown => ("unknown", None),
                    Selection::One(p) => ("one", Some(p)),
                    Selection::Many => ("many", None),
                };
                w.str("result", result);
                match path {
                    Some(p) => w.display("path", &p.display()),
                    None => w.str("path", ""),
                };
                w.num("lookup_ms", lookup_ms);
            }
            Event::ViewerExit { viewer_pid, code, how } => {
                w.int("viewer_pid", viewer_pid.into()).int("code", code.map_or(-1, i64::from)).debug("how", &how);
            }
            Event::Retired => {}
            Event::ViewerStuck { viewer_pid } => {
                w.int("viewer_pid", viewer_pid.into());
            }
            Event::Sandbox { steps, us } => {
                w.str("steps", steps).int("us", us as i64);
            }
            Event::FolderRestored { restored, skipped, us } => {
                w.int("restored", restored.into()).int("skipped", skipped.into()).int("us", us as i64);
            }
            Event::ViewerSpawn { viewer_pid, file, failed, spawn_ms, kind, reason } => {
                w.int("viewer_pid", viewer_pid.into())
                    .display("file", &file.display())
                    .bool("failed", failed)
                    .num("spawn_ms", spawn_ms)
                    .bool("container", kind == "contained")
                    .str("kind", kind)
                    .str("reason", reason);
            }
            Event::ContainerError { step, error } => {
                w.str("step", step).display("error", error);
            }
            Event::WaitFailed { result } => {
                w.int("result", result.into());
            }
            Event::Handover { file } | Event::HandoverWaiting { file } | Event::HandoverGaveUp { file } => {
                w.display("file", &file.display());
            }
            Event::Key { key, waited_ms, focus } => {
                w.debug("key", &key).int("waited_ms", waited_ms.into());
                match focus {
                    Some(f) => {
                        w.str("check", f.check.name())
                            .str("foreground", f.foreground)
                            .str("focus", f.focus)
                            .bool("modifier", f.modifier);
                    }
                    None => {
                        w.str("check", "no focused window");
                    }
                }
            }
        }
    }
}

const MB: f64 = 1_048_576.0;

/// A line being written. Fields come out in the order they are added.
struct Line(String);

impl Line {
    fn key(&mut self, key: &str) -> &mut Line {
        self.0.push_str(",\"");
        self.0.push_str(key);
        self.0.push_str("\":");
        self
    }

    fn string(&mut self, value: &str) -> &mut Line {
        self.0.push('"');
        escape_into(&mut self.0, value);
        self.0.push('"');
        self
    }

    fn str(&mut self, key: &str, value: &str) -> &mut Line {
        self.key(key).string(value)
    }

    /// A string field written straight from `Display`, with no intermediate `String`.
    fn display(&mut self, key: &str, value: &dyn Display) -> &mut Line {
        self.key(key);
        self.0.push('"');
        let _ = write!(Escaper(&mut self.0), "{value}");
        self.0.push('"');
        self
    }

    /// A string field written straight from `Debug`.
    fn debug(&mut self, key: &str, value: &dyn Debug) -> &mut Line {
        self.key(key);
        self.0.push('"');
        let _ = write!(Escaper(&mut self.0), "{value:?}");
        self.0.push('"');
        self
    }

    /// A number with one decimal (milliseconds, megabytes).
    fn num(&mut self, key: &str, value: f64) -> &mut Line {
        self.key(key);
        if value.is_finite() {
            let _ = write!(self.0, "{value:.1}");
        } else {
            self.0.push_str("null");
        }
        self
    }

    fn int(&mut self, key: &str, value: i64) -> &mut Line {
        self.key(key);
        let _ = write!(self.0, "{value}");
        self
    }

    fn bool(&mut self, key: &str, value: bool) -> &mut Line {
        self.key(key);
        self.0.push_str(if value { "true" } else { "false" });
        self
    }

    /// The process numbers, as `ws_mb`, `peak_ws_mb`, `private_mb`, `faults`, `handles`,
    /// `gdi`, `user` and `cpu_ms`.
    fn metrics(&mut self, m: &Metrics) -> &mut Line {
        self.num("ws_mb", m.working_set as f64 / MB)
            .num("peak_ws_mb", m.peak_working_set as f64 / MB)
            .num("private_mb", m.private as f64 / MB)
            .int("faults", m.page_faults.into())
            .int("handles", m.handles.into())
            .int("gdi", m.gdi_objects.into())
            .int("user", m.user_objects.into())
            .num("cpu_ms", m.cpu_ms)
    }
}

/// Escapes whatever is written through it into a JSON string body.
struct Escaper<'a>(&'a mut String);

impl fmt::Write for Escaper<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        escape_into(self.0, s);
        Ok(())
    }
}

fn escape_into(out: &mut String, s: &str) {
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
}

/// Whether debug mode is on: asked for on the command line or in the settings file.
pub fn enabled(cli_flag: bool, setting: bool) -> bool {
    cli_flag || setting
}
