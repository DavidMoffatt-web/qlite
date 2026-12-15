//! Debug mode's log lines: one JSON object per line, readable by PowerShell's ConvertFrom-Json,
//! in the shape `dist/debug-report.ps1` reads.

use std::path::{Path, PathBuf};

use qlite::debug::{enabled, Event, KeyFocus, Metrics, PaintKind, Stamp, EVENT_NAMES, METRIC_FIELDS, STAMP_FIELDS};
use qlite::handover::ViewerExit;
use qlite::helper::{self, Action, HookCheck, Key, Selection};

const STAMP: Stamp = Stamp { t: 1_700_000_000_123, pid: 42, role: "viewer", ms: 12.345 };
const HEAD: &str = "{\"t\":1700000000123,\"pid\":42,\"role\":\"viewer\",\"ms\":12.3,";

fn metrics() -> Metrics {
    Metrics {
        working_set: 20 * 1_048_576,
        peak_working_set: 24 * 1_048_576 + 524_288,
        private: 3 * 1_048_576,
        page_faults: 5000,
        handles: 120,
        gdi_objects: 30,
        user_objects: 12,
        cpu_ms: 46.0,
    }
}

const METRICS_JSON: &str = ",\"ws_mb\":20.0,\"peak_ws_mb\":24.5,\"private_mb\":3.0,\"faults\":5000,\
                            \"handles\":120,\"gdi\":30,\"user\":12,\"cpu_ms\":46.0";

fn line(e: Event) -> String {
    e.line(&STAMP, Some(&metrics()))
}

fn paint(kind: PaintKind) -> Event<'static> {
    Event::Paint {
        kind,
        view_ms: 3.04,
        draw_ms: 5.06,
        items: 12,
        texts: 9,
        text_ms: 1.0,
        fill_ms: 0.5,
        bitmap_ms: 0.0,
        new_fonts: 2,
        width: 800,
        height: 600,
        scroll_y: -10,
        zoom: 1.25,
        scale: 1.5,
        since_ms: 98.76,
    }
}

/// One of every event, with the exact line each must produce. This pins the whole format:
/// names, field order and rounding.
#[test]
fn every_event_writes_its_exact_line() {
    let args = ["--debug".to_string(), "C:\\a b.txt".to_string()];
    let file = PathBuf::from("C:\\docs\\Report.PDF");
    let one = Selection::One(PathBuf::from("C:\\x.txt"));
    let space = helper::Event::Key(Key::Space);
    let action = Action::Show(PathBuf::from("C:\\x.txt"));
    let error = "access denied";
    let panic_message = "boom at src\\x.rs:1";
    let focus = KeyFocus { check: HookCheck::Wanted, foreground: "CabinetWClass", focus: "DirectUIHWND", modifier: false };

    let paint_fields = "\"view_ms\":3.0,\"draw_ms\":5.1,\"items\":12,\"texts\":9,\"text_ms\":1.0,\"fill_ms\":0.5,\
                        \"bitmap_ms\":0.0,\"new_fonts\":2,\"width\":800,\"height\":600,\"scroll_y\":-10,\
                        \"zoom\":1.2,\"scale\":1.5";
    let cases: Vec<(Event, String)> = vec![
        (
            Event::Start { version: "0.0.1", args: &args, session: 2, remote_session: true, monitors: 2, exe: "C:\\q.exe" },
            format!(
                "\"event\":\"start\",\"version\":\"0.0.1\",\"args\":\"--debug C:\\\\a b.txt\",\"session\":2,\
                 \"remote_session\":true,\"monitors\":2,\"exe\":\"C:\\\\q.exe\"{METRICS_JSON}"
            ),
        ),
        (Event::Heartbeat, format!("\"event\":\"heartbeat\"{METRICS_JSON}")),
        (
            Event::Panic { message: &panic_message },
            format!("\"event\":\"panic\",\"message\":\"boom at src\\\\x.rs:1\"{METRICS_JSON}"),
        ),
        (Event::Trace { step: "paint begin" }, "\"event\":\"trace\",\"step\":\"paint begin\"".into()),
        (
            Event::Open { swap: false, file: &file, size: Some(1024), folder: false, kind: "pdf", failed: false, open_ms: 7.06 },
            format!(
                "\"event\":\"open\",\"file\":\"C:\\\\docs\\\\Report.PDF\",\"ext\":\"pdf\",\"size\":1024,\
                 \"folder\":false,\"kind\":\"pdf\",\"failed\":false,\"open_ms\":7.1{METRICS_JSON}"
            ),
        ),
        (
            Event::Open { swap: true, file: Path::new("C:\\dir"), size: None, folder: true, kind: "folder", failed: true, open_ms: 1.0 },
            format!(
                "\"event\":\"swap\",\"file\":\"C:\\\\dir\",\"ext\":\"\",\"size\":-1,\
                 \"folder\":true,\"kind\":\"folder\",\"failed\":true,\"open_ms\":1.0{METRICS_JSON}"
            ),
        ),
        (paint(PaintKind::First), format!("\"event\":\"first_paint\",{paint_fields},\"ttfp_ms\":98.8{METRICS_JSON}")),
        (
            paint(PaintKind::AfterSwap),
            format!("\"event\":\"swap_paint\",{paint_fields},\"swap_to_paint_ms\":98.8{METRICS_JSON}"),
        ),
        (paint(PaintKind::Repeat), format!("\"event\":\"paint\",{paint_fields}")),
        (Event::Exit { previews: 3 }, format!("\"event\":\"exit\",\"previews\":3{METRICS_JSON}")),
        (Event::Tray { what: &space }, "\"event\":\"tray\",\"what\":\"Key(Space)\"".into()),
        (Event::Helper { what: &space }, "\"event\":\"event\",\"what\":\"Key(Space)\"".into()),
        (
            Event::Action { action: &action },
            "\"event\":\"action\",\"action\":\"Show(\\\"C:\\\\\\\\x.txt\\\")\"".into(),
        ),
        (Event::HookInstalled, "\"event\":\"hook_installed\"".into()),
        (Event::SelfRestart { child_pid: 77 }, "\"event\":\"self_restart\",\"child_pid\":77".into()),
        (Event::SelfRestartFailed { error: &error }, "\"event\":\"self_restart_failed\",\"error\":\"access denied\"".into()),
        (Event::RestartGaveUp, "\"event\":\"restart_gave_up\"".into()),
        (Event::AdminSettingsIgnored { reason: "not an admin's" }, "\"event\":\"admin_settings_ignored\",\"reason\":\"not an admin's\"".into()),
        (Event::PreviewKey { name: "ctrl+space" }, "\"event\":\"preview_key\",\"key\":\"ctrl+space\"".into()),
        (Event::HookFailed { error: &error }, "\"event\":\"hook_failed\",\"error\":\"access denied\"".into()),
        (
            Event::Selection { selection: &one, lookup_ms: 4.44 },
            "\"event\":\"selection\",\"result\":\"one\",\"path\":\"C:\\\\x.txt\",\"lookup_ms\":4.4".into(),
        ),
        (
            Event::Selection { selection: &Selection::Many, lookup_ms: 1.0 },
            "\"event\":\"selection\",\"result\":\"many\",\"path\":\"\",\"lookup_ms\":1.0".into(),
        ),
        (
            Event::ViewerExit { viewer_pid: 7, code: Some(-1073741819), how: ViewerExit::Crashed },
            "\"event\":\"viewer_exit\",\"viewer_pid\":7,\"code\":-1073741819,\"how\":\"Crashed\"".into(),
        ),
        (
            Event::ViewerExit { viewer_pid: 7, code: None, how: ViewerExit::Killed },
            "\"event\":\"viewer_exit\",\"viewer_pid\":7,\"code\":-1,\"how\":\"Killed\"".into(),
        ),
        (Event::ViewerStuck { viewer_pid: 7 }, "\"event\":\"viewer_stuck\",\"viewer_pid\":7".into()),
        (
            Event::Sandbox { steps: "low_integrity=ok", us: 9 },
            "\"event\":\"sandbox\",\"steps\":\"low_integrity=ok\",\"us\":9".into(),
        ),
        (
            Event::ViewerSpawn { viewer_pid: 7, file: &file, failed: true, spawn_ms: 12.0, kind: "low", reason: "container off" },
            "\"event\":\"viewer_spawn\",\"viewer_pid\":7,\"file\":\"C:\\\\docs\\\\Report.PDF\",\"failed\":true,\"spawn_ms\":12.0,\"container\":false,\"kind\":\"low\",\"reason\":\"container off\""
                .into(),
        ),
        (
            Event::ViewerSpawnError { error: &error },
            "\"event\":\"viewer_spawn_error\",\"error\":\"access denied\"".into(),
        ),
        (Event::Handover { file: &file }, "\"event\":\"handover\",\"file\":\"C:\\\\docs\\\\Report.PDF\"".into()),
        (
            Event::HandoverWaiting { file: &file },
            "\"event\":\"handover_waiting\",\"file\":\"C:\\\\docs\\\\Report.PDF\"".into(),
        ),
        (
            Event::HandoverGaveUp { file: &file },
            "\"event\":\"handover_gave_up\",\"file\":\"C:\\\\docs\\\\Report.PDF\"".into(),
        ),
        (Event::WaitFailed { result: 0xFFFF_FFFF }, "\"event\":\"wait_failed\",\"result\":4294967295".into()),
        (Event::InboxEventFailed, "\"event\":\"inbox_event_failed\"".into()),
        (
            Event::Key { key: Key::Space, waited_ms: 3, focus: Some(focus) },
            "\"event\":\"key\",\"key\":\"Space\",\"waited_ms\":3,\"check\":\"wanted\",\"foreground\":\"CabinetWClass\",\
             \"focus\":\"DirectUIHWND\",\"modifier\":false"
                .into(),
        ),
        (
            Event::Key { key: Key::Arrow, waited_ms: 0, focus: None },
            "\"event\":\"key\",\"key\":\"Arrow\",\"waited_ms\":0,\"check\":\"no focused window\"".into(),
        ),
    ];

    let mut seen: Vec<&str> = Vec::new();
    for (event, body) in &cases {
        assert_eq!(line(*event), format!("{HEAD}{body}}}\n"));
        seen.push(event.name());
    }
    for name in EVENT_NAMES {
        assert!(seen.contains(name), "no case for {name}");
    }
}

#[test]
fn paths_and_messages_are_escaped() {
    let message = "line one\nline two\t\u{1}";
    let l = line(Event::Handover { file: Path::new("C:\\Users\\d\\\"odd\".txt") });
    assert!(l.contains(r#""file":"C:\\Users\\d\\\"odd\".txt""#), "{l}");
    let l = line(Event::Panic { message: &message });
    assert!(l.contains(r#""message":"line one\nline two\t\u0001""#), "{l}");
    assert_eq!(l.matches('\n').count(), 1, "only the final newline is raw");
}

#[test]
fn only_milestones_carry_metrics() {
    assert!(line(Event::Exit { previews: 1 }).contains("\"ws_mb\""));
    assert!(!line(paint(PaintKind::Repeat)).contains("\"ws_mb\""));
    assert!(!line(Event::Trace { step: "x" }).contains("\"ws_mb\""));
    // Without numbers to hand (none gathered), a milestone is still a whole line.
    let l = Event::Exit { previews: 1 }.line(&STAMP, None);
    assert!(l.ends_with("\"previews\":1}\n"), "{l}");
}

#[test]
fn a_number_that_is_not_finite_is_null() {
    let l = Event::Heartbeat.line(&Stamp { ms: f64::NAN, ..STAMP }, None);
    assert!(l.contains("\"ms\":null"), "{l}");
}

#[test]
fn debug_is_on_from_the_command_line_or_the_settings_file() {
    assert!(!enabled(false, false));
    assert!(enabled(true, false));
    assert!(enabled(false, true));
}

#[test]
fn the_hook_check_says_why_a_key_was_left_alone() {
    use qlite::file_managers::{by_class, Switches};
    use qlite::helper::{hook_check, hook_wants, Focus, Modifiers};
    let window = |class: &str, focus_class: &str| Focus::inside(by_class(class, Switches::default()), focus_class, || false);
    let explorer = |focus_class| window("CabinetWClass", focus_class);
    let none = Modifiers::default();
    let ctrl = Modifiers { ctrl: true, ..Default::default() };
    let cases = [
        (Key::Space, none, explorer("DirectUIHWND"), HookCheck::Wanted),
        (Key::Space, ctrl, explorer("DirectUIHWND"), HookCheck::Modifier),
        (Key::Space, none, window("Notepad", "Edit"), HookCheck::NotABrowser),
        (Key::Escape, none, explorer("Edit"), HookCheck::RenameBox),
        (Key::Escape, none, explorer("SysTreeView32"), HookCheck::Wanted),
        (Key::Arrow, none, explorer("SysTreeView32"), HookCheck::NotItemsView),
    ];
    for (key, mods, focus, want) in cases {
        assert_eq!(hook_check(key, mods, focus), want, "{key:?} {focus:?}");
        assert_eq!(hook_wants(key, mods, focus), want == HookCheck::Wanted);
    }
}

// --- The report's side of the schema ---------------------------------------------------------

/// The keys of one line (values in these samples never contain `,"`).
fn keys(line: &str) -> Vec<String> {
    line.trim_end()
        .trim_start_matches('{')
        .trim_end_matches('}')
        .split(",\"")
        .map(|kv| kv.trim_start_matches('"').split('"').next().unwrap_or("").to_string())
        .collect()
}

/// One sample of every event, for checking which fields exist.
fn samples(mut each: impl FnMut(Event)) {
    let args = ["--debug".to_string()];
    let file = Path::new("C:\\a.txt");
    let sel = Selection::One(file.to_path_buf());
    let ev = helper::Event::ViewerGone;
    let action = Action::Close;
    let s = "x";
    let focus = KeyFocus { check: HookCheck::Wanted, foreground: "a", focus: "b", modifier: false };
    for e in [
        Event::Start { version: "v", args: &args, session: 1, remote_session: false, monitors: 1, exe: "e" },
        Event::Heartbeat,
        Event::Panic { message: &s },
        Event::Trace { step: "s" },
        Event::Open { swap: false, file, size: Some(1), folder: false, kind: "text", failed: false, open_ms: 1.0 },
        Event::Open { swap: true, file, size: Some(1), folder: false, kind: "text", failed: false, open_ms: 1.0 },
        paint(PaintKind::First),
        paint(PaintKind::AfterSwap),
        paint(PaintKind::Repeat),
        Event::Exit { previews: 1 },
        Event::Tray { what: &ev },
        Event::Helper { what: &ev },
        Event::Action { action: &action },
        Event::HookInstalled,
        Event::SelfRestart { child_pid: 1 },
        Event::SelfRestartFailed { error: &s },
        Event::RestartGaveUp,
        Event::AdminSettingsIgnored { reason: "r" },
        Event::HookFailed { error: &s },
        Event::Selection { selection: &sel, lookup_ms: 1.0 },
        Event::ViewerExit { viewer_pid: 1, code: Some(0), how: ViewerExit::Closed },
        Event::ViewerSpawn { viewer_pid: 1, file, failed: false, spawn_ms: 1.0, kind: "plain", reason: "sandbox off" },
        Event::ViewerSpawnError { error: &s },
        Event::Handover { file },
        Event::HandoverWaiting { file },
        Event::HandoverGaveUp { file },
        Event::WaitFailed { result: 0 },
        Event::InboxEventFailed,
        Event::Key { key: Key::Space, waited_ms: 0, focus: Some(focus) },
    ] {
        each(e);
    }
}

fn fields_of(name: &str) -> Vec<String> {
    let found = std::cell::RefCell::new(None);
    samples(|e| {
        if e.name() == name {
            *found.borrow_mut() = Some(keys(&line(e)));
        }
    });
    found.into_inner().unwrap_or_else(|| panic!("no event named {name}"))
}

/// The fields debug-report.ps1 reads from each event. Keep in step with the script; the test
/// below checks the script reads nothing that is not written.
const REPORT_READS: &[(&str, &[&str])] = &[
    ("open", &["t", "file", "kind", "size", "open_ms"]),
    ("swap", &["t", "file", "kind", "size", "open_ms"]),
    ("first_paint", &["t", "pid", "ttfp_ms", "view_ms", "draw_ms", "peak_ws_mb", "private_mb", "gdi"]),
    ("swap_paint", &["t", "swap_to_paint_ms", "view_ms", "draw_ms", "peak_ws_mb", "private_mb", "gdi"]),
    ("exit", &["t", "pid", "previews", "peak_ws_mb", "private_mb", "handles", "gdi", "cpu_ms"]),
    ("key", &["t", "key", "check", "foreground", "focus", "waited_ms"]),
    ("selection", &["t", "lookup_ms", "result"]),
    ("viewer_spawn", &["viewer_pid"]),
    ("handover", &[]),
    ("viewer_exit", &["t", "code", "viewer_pid", "how"]),
    ("start", &["t", "pid", "private_mb", "ws_mb"]),
    ("heartbeat", &["private_mb", "ws_mb"]),
    ("hook_installed", &[]),
    ("hook_failed", &["error"]),
    ("panic", &["t", "role", "message"]),
    ("viewer_spawn_error", &["t", "role", "error"]),
];

#[test]
fn every_field_the_report_reads_is_written() {
    for (event, fields) in REPORT_READS {
        let have = fields_of(event);
        for f in *fields {
            assert!(have.iter().any(|k| k == f), "debug-report.ps1 reads {f} from {event}, which has {have:?}");
        }
    }
}

fn report_script() -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("dist").join("debug-report.ps1");
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

#[test]
fn the_report_only_asks_for_events_that_exist() {
    // Every single-quoted word in the script is an event name or a role.
    let script = report_script();
    let mut quoted = script.match_indices('\'').filter_map(|(i, _)| {
        let word: &str = script[i + 1..].split(|c: char| !(c.is_ascii_lowercase() || c == '_')).next()?;
        (!word.is_empty() && script[i + 1 + word.len()..].starts_with('\'')).then_some(word)
    });
    let mut events = 0;
    for w in quoted.by_ref() {
        if w == "helper" || w == "viewer" {
            continue;
        }
        assert!(EVENT_NAMES.contains(&w), "debug-report.ps1 looks for event '{w}', which is never written");
        events += 1;
    }
    assert!(events >= 10, "found only {events} event names in the script: has its layout changed?");
    for (event, _) in REPORT_READS {
        assert!(script.contains(&format!("'{event}'")), "REPORT_READS lists {event}, which the script no longer reads");
    }
}

#[test]
fn the_report_only_reads_fields_that_exist() {
    let mut written: Vec<String> = STAMP_FIELDS.iter().chain(METRIC_FIELDS).map(|s| s.to_string()).collect();
    samples(|e| written.extend(keys(&line(e))));

    // PowerShell's own members (.Count, .Group, .Name) are capitalised; log fields are not.
    let script = report_script();
    let mut reads = Vec::new();
    let bytes = script.as_bytes();
    for (i, _) in script.match_indices('.') {
        let before_ok = i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b')' || bytes[i - 1] == b'_');
        let field: String = script[i + 1..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
        let var_before = script[..i].rsplit(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '$')).next().unwrap_or("");
        let is_member = bytes[i - 1] == b')' || var_before.starts_with('$');
        if before_ok && is_member && field.starts_with(|c: char| c.is_ascii_lowercase()) {
            reads.push(field);
        }
    }
    // Where-Object role, Group-Object key, check
    for line in script.lines() {
        for cmd in ["Where-Object ", "Group-Object "] {
            if let Some(rest) = line.split(cmd).nth(1) {
                for f in rest.split(['|', '{', '}', ')']).next().unwrap_or("").split(',') {
                    let f = f.split_whitespace().next().unwrap_or("");
                    if f.starts_with(|c: char| c.is_ascii_lowercase()) {
                        reads.push(f.to_string());
                    }
                }
            }
        }
    }
    assert!(reads.len() >= 20, "found only {} field reads in the script: has its layout changed?", reads.len());
    for f in reads {
        assert!(written.contains(&f), "debug-report.ps1 reads .{f}, which no event writes");
    }
}
