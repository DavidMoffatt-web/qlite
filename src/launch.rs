//! How the Helper starts a Viewer, decided in one place, and what it hands that Viewer.
//!
//! [`plan`] picks the Viewer's [`Kind`] (in the AppContainer, at low integrity, or as a plain
//! process) from the security settings and whether the container still works, with a
//! [`Reason`] for the debug log. When a start fails, [`Plan::fallback`] names the next kind to
//! try. [`fits`] says whether a running Viewer of one kind may take a file the plan wants
//! shown by another.
//!
//! [`Launch`] is everything a Viewer is given at start (the settings file's path, the settings'
//! text, the handles it inherits), carried in one environment variable, [`ENV`]. A process
//! reads it once, at start, with [`given`], which also clears the variable so nothing that
//! process starts inherits it; the handles are then taken one time each with [`take_handle`].

use crate::cut::Cut;
use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

// ---------------------------------------------------------------------------------------------
// The plan.

/// The kind of process a Viewer runs as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// In the AppContainer: it opens no file by name, it is given handles.
    Contained,
    /// At low integrity.
    Low,
    /// A normal process (with the sandbox on, it lowers itself once started).
    Plain,
    /// None: `[security] container_only` is on and the container can't be used, so the file
    /// isn't opened. A Viewer at low integrity shows a card saying why, without reading it.
    Refused,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Contained => "contained",
            Kind::Low => "low",
            Kind::Plain => "plain",
            Kind::Refused => "refused",
        }
    }
}

/// Why a Viewer is of its kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// `[security] sandbox` is off.
    SandboxOff,
    /// `[security] container` is off.
    ContainerOff,
    /// A Viewer in the container failed to start since the settings were last read.
    ContainerGaveUp,
    /// The settings ask for the container, and it works.
    Wanted,
    /// `[security] container_only`: nothing opens the file outside the container.
    ContainerOnly,
    /// The settings' text can't be handed to a Viewer in the container (unreadable, or too long).
    SettingsNotPassed,
    /// Starting the Viewer in the container failed.
    ContainerStartFailed,
    /// Starting the Viewer at low integrity failed.
    LowStartFailed,
}

impl Reason {
    pub fn name(self) -> &'static str {
        match self {
            Reason::SandboxOff => "sandbox off",
            Reason::ContainerOff => "container off",
            Reason::ContainerGaveUp => "container gave up",
            Reason::Wanted => "wanted",
            Reason::ContainerOnly => "container only",
            Reason::SettingsNotPassed => "settings can't be passed to the container",
            Reason::ContainerStartFailed => "container start failed",
            Reason::LowStartFailed => "low start failed",
        }
    }

    /// Whether this failure means the container doesn't work here (until the settings are
    /// read again), rather than something about one file.
    pub fn gives_up_container(self) -> bool {
        self == Reason::ContainerStartFailed
    }
}

/// What kind of Viewer to start, and why.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    pub kind: Kind,
    pub reason: Reason,
    /// `[security] container_only`: a failed container start falls back to [`Kind::Refused`].
    pub strict: bool,
}

/// The security settings as the Helper last read them, and whether the container still works.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Security {
    /// `[security] sandbox`.
    pub sandbox: bool,
    /// `[security] container`.
    pub container: bool,
    /// `[security] container_only`: the container or nothing (whatever `sandbox` and
    /// `container` say).
    pub container_only: bool,
    /// False once a Viewer in the container failed to start, until the settings are read again.
    pub container_works: bool,
}

/// The kind of Viewer to start next.
pub fn plan(s: Security) -> Plan {
    let (kind, reason) = match s {
        Security { container_only: true, container_works: true, .. } => (Kind::Contained, Reason::ContainerOnly),
        Security { container_only: true, .. } => (Kind::Refused, Reason::ContainerGaveUp),
        Security { sandbox: false, .. } => (Kind::Plain, Reason::SandboxOff),
        Security { container: false, .. } => (Kind::Low, Reason::ContainerOff),
        Security { container_works: false, .. } => (Kind::Low, Reason::ContainerGaveUp),
        _ => (Kind::Contained, Reason::Wanted),
    };
    Plan { kind, reason, strict: s.container_only }
}

impl Plan {
    /// Starting a Viewer of this plan's kind failed because of `why`: the next kind to try,
    /// or None when there is none left.
    pub fn fallback(self, why: Reason) -> Option<Plan> {
        let kind = match self.kind {
            Kind::Contained if self.strict => Kind::Refused,
            Kind::Contained => Kind::Low,
            Kind::Low => Kind::Plain,
            Kind::Plain | Kind::Refused => return None,
        };
        Some(Plan { kind, reason: why, strict: self.strict })
    }
}

/// Whether a running Viewer of kind `running` may take a file the plan shows in a Viewer of
/// kind `wanted`. Only containment matters: a plain Viewer lowers itself when the sandbox is on.
/// Nothing takes a file the plan refuses: a fresh Viewer shows the refusal.
pub fn fits(running: Kind, wanted: Kind) -> bool {
    wanted != Kind::Refused && (running == Kind::Contained) == (wanted == Kind::Contained)
}

/// Why a Viewer started by `plan` runs outside the AppContainer, in words for its shield's
/// hint; `why_not` is why the container isn't used when it was given up on. None for a
/// Viewer in the container.
pub fn outside_text(plan: Plan, why_not: Option<String>) -> Option<String> {
    let gave_up = || why_not.clone().unwrap_or_else(|| "the AppContainer couldn't start".to_string());
    Some(match plan.reason {
        Reason::Wanted | Reason::ContainerOnly if plan.kind == Kind::Contained => return None,
        Reason::SandboxOff => "the safety lock (Settings, Advanced) is turned off".to_string(),
        Reason::ContainerOff => "the AppContainer is turned off in the settings file ([security] container = false)".to_string(),
        Reason::LowStartFailed => "a locked-down preview couldn't be started".to_string(),
        _ => gave_up(),
    })
}

/// Whether a Viewer in the container that ended with `code` failed to load, so later previews
/// stop using the container: why, in words, or None. `ran` is whether its own code started
/// (it signals that before reading any file). A Viewer that ran can't have failed to load,
/// and code a file smuggled into it must not push later previews out of the sandbox by
/// faking a load failure's exit code.
pub fn load_failure(code: u32, ran: bool) -> Option<&'static str> {
    if ran {
        return None;
    }
    load_failure_text(code)
}

/// What a Windows exit code means for a Viewer in the container that ended while loading
/// (see `win::container::note_exit`), in words for the user. None for any other code.
pub fn load_failure_text(code: u32) -> Option<&'static str> {
    match code {
        0xC000_0022 => Some("the Viewer stopped while loading: a file it needs can't be read from the AppContainer (access denied, 0xC0000022)"),
        0xC000_0135 => Some("the Viewer stopped while loading: a DLL it needs wasn't found (0xC0000135)"),
        0xC000_0142 => Some("the Viewer stopped while loading: a DLL failed to start, often a remote-desktop or security add-in (0xC0000142)"),
        _ => None,
    }
}

/// ALL APPLICATION PACKAGES: every AppContainer.
pub const ALL_PACKAGES_SID: &str = "S-1-15-2-1";
/// Read and execute on a file: what a Viewer in the container needs on qlite.exe and
/// pdfium.dll to load them.
pub const READ_EXECUTE: u32 = 0x0012_00A9;

/// Whether a file's permission list (`None`: no list, anyone may do anything) lets a process
/// in the AppContainer `container_sid` read and run it. Windows checks such a process twice:
/// as its user, and as a package, where only entries for ALL APPLICATION PACKAGES or the
/// container itself count (Everyone or Users don't). The first check is the user's own rights
/// and always passes for qlite's files; this is the second. Without it, a Viewer started there
/// ends before it can open anything (STATUS_ACCESS_DENIED), as in a folder made with its own
/// list that leaves packages out.
pub fn packages_may_run<'a>(aces: Option<impl IntoIterator<Item = crate::settings::Ace<'a>>>, container_sid: &str) -> bool {
    let Some(aces) = aces else { return true };
    let (mut allowed, mut denied) = (0u32, 0u32);
    for a in aces {
        if a.inherit_only || !(a.sid == ALL_PACKAGES_SID || a.sid.eq_ignore_ascii_case(container_sid)) {
            continue;
        }
        let mask = specific_file_rights(a.mask);
        if a.allow {
            allowed |= mask;
        } else {
            denied |= mask;
        }
    }
    allowed & !denied & READ_EXECUTE == READ_EXECUTE
}

/// A file access mask with its generic rights spelled out as the file rights they stand for.
fn specific_file_rights(mask: u32) -> u32 {
    const GENERIC_ALL: u32 = 0x1000_0000;
    const GENERIC_EXECUTE: u32 = 0x2000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const GENERIC_READ: u32 = 0x8000_0000;
    let mut out = mask & 0x0FFF_FFFF;
    if mask & GENERIC_ALL != 0 {
        out |= 0x001F_01FF;
    }
    if mask & GENERIC_READ != 0 {
        out |= 0x0012_0089;
    }
    if mask & GENERIC_WRITE != 0 {
        out |= 0x0012_0116;
    }
    if mask & GENERIC_EXECUTE != 0 {
        out |= 0x0012_00A0;
    }
    out
}

// ---------------------------------------------------------------------------------------------
// What a Viewer is given.

/// The one environment variable that carries a [`Launch`].
pub const ENV: &str = "QLITE_LAUNCH";

/// Windows' limit for one environment variable's value, in UTF-16 units, with room to spare.
pub const MAX_LEN: usize = 32_000;

/// Everything the Helper hands a process it starts. Handles are their values in the child.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Launch {
    /// The settings file, as the Helper found it (a Viewer then doesn't look in the exe's
    /// folder, a network share on a Shared host). Left out when it isn't valid Unicode.
    pub settings_path: Option<PathBuf>,
    /// The settings file's text, for a Viewer in the container, which can't open it.
    pub settings_text: Option<String>,
    /// The administrator's settings file's text, when there is one (with `settings_text`).
    pub admin_text: Option<String>,
    /// The file to show, opened by the Helper (a Viewer in the container).
    pub file: Option<usize>,
    /// Why the Helper couldn't open the file to show (a Windows error code), when it couldn't:
    /// the Viewer in the container says so (say "can't be found") instead of guessing.
    pub file_error: Option<i32>,
    /// The Helper's ready event (a Viewer in the container can't open it by name).
    pub ready: Option<usize>,
    /// The events of the host whose frame this Viewer opens in (`ready` and `closed` in its
    /// `--host` spec), for a Viewer in the container, which can't open them by name.
    pub host_ready: Option<usize>,
    pub host_closed: Option<usize>,
    /// The debug log, append only (a sandboxed Viewer can't open it).
    pub log: Option<usize>,
    /// An event the Viewer sets as its own code starts, then closes: a Viewer that set it
    /// loaded (see [`load_failure`]).
    pub started: Option<usize>,
    /// Why this Viewer runs outside the AppContainer ([`outside_text`]), for its shield's hint.
    pub outside: Option<String>,
    /// The language this copy uses for `[view] language = "system"` ([`crate::lang::for_windows`]),
    /// so a Viewer needn't ask Windows, which one in the container may not be able to.
    pub language: Option<String>,
}

/// One of the handles a [`Launch`] carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    File,
    Ready,
    Log,
    Started,
    HostReady,
    HostClosed,
}

impl Launch {
    /// The value of [`ENV`]; None when it would be longer than [`MAX_LEN`]. Each field is
    /// written `<key><length>:<text>`, so text needs no escaping.
    pub fn encode(&self) -> Option<OsString> {
        let mut out = String::from("1;");
        let mut field = |key: char, text: &str| {
            out.push(key);
            out.push_str(&text.len().to_string());
            out.push(':');
            out.push_str(text);
        };
        if let Some(p) = self.settings_path.as_ref().and_then(|p| p.to_str()) {
            field('p', p);
        }
        if let Some(t) = &self.settings_text {
            field('s', t);
        }
        if let Some(t) = &self.admin_text {
            field('a', t);
        }
        for (key, h) in [('f', self.file), ('r', self.ready), ('l', self.log), ('t', self.started), ('h', self.host_ready), ('c', self.host_closed)] {
            if let Some(h) = h {
                field(key, &h.to_string());
            }
        }
        if let Some(e) = self.file_error {
            field('e', &e.to_string());
        }
        if let Some(o) = &self.outside {
            field('o', o);
        }
        if let Some(l) = &self.language {
            field('g', l);
        }
        (out.encode_utf16().count() <= MAX_LEN && !out.contains('\0')).then(|| out.into())
    }

    /// Reads a value [`encode`](Self::encode) wrote. Anything unreadable gives what was read
    /// before it; unknown keys are skipped. A handle of 0, or not a multiple of 4, is left out.
    pub fn decode(value: &OsStr) -> Launch {
        let mut launch = Launch::default();
        let Some(mut rest) = value.to_str().and_then(|v| v.strip_prefix("1;")) else { return launch };
        while let Some(key) = rest.chars().next() {
            let after_key = rest.cut(key.len_utf8()..);
            let Some((len, after_len)) = after_key.split_once(':') else { break };
            let Ok(len) = len.parse::<usize>() else { break };
            let Some(text) = after_len.get(..len) else { break };
            rest = after_len.cut(len..);
            let handle = || text.parse::<usize>().ok().filter(|&h| h != 0 && h % 4 == 0);
            match key {
                'p' if !text.is_empty() => launch.settings_path = Some(PathBuf::from(text)),
                's' => launch.settings_text = Some(text.to_owned()),
                'a' => launch.admin_text = Some(text.to_owned()),
                'f' => launch.file = handle(),
                'r' => launch.ready = handle(),
                'l' => launch.log = handle(),
                't' => launch.started = handle(),
                'h' => launch.host_ready = handle(),
                'c' => launch.host_closed = handle(),
                'e' => launch.file_error = text.parse().ok(),
                'o' => launch.outside = Some(text.to_owned()),
                'g' => launch.language = Some(text.to_owned()),
                _ => {}
            }
        }
        launch
    }
}

/// What this process was given at start: read from [`ENV`] the first time, and the variable
/// cleared. Call it early, before this process starts any other.
pub fn given() -> &'static Launch {
    static GIVEN: OnceLock<Launch> = OnceLock::new();
    GIVEN.get_or_init(|| {
        let Some(value) = std::env::var_os(ENV) else { return Launch::default() };
        std::env::remove_var(ENV);
        Launch::decode(&value)
    })
}

/// The handle given for `which`, once: later calls get None, so it is never owned twice.
pub fn take_handle(which: Handle) -> Option<usize> {
    static TAKEN: Mutex<[bool; 6]> = Mutex::new([false; 6]);
    let i = which as usize;
    let mut taken = TAKEN.lock().unwrap_or_else(|p| p.into_inner());
    if std::mem::replace(&mut taken[i], true) {
        return None;
    }
    let g = given();
    match which {
        Handle::File => g.file,
        Handle::Ready => g.ready,
        Handle::Log => g.log,
        Handle::Started => g.started,
        Handle::HostReady => g.host_ready,
        Handle::HostClosed => g.host_closed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sec(sandbox: bool, container: bool, container_works: bool) -> Security {
        Security { sandbox, container, container_only: false, container_works }
    }

    fn only(container_works: bool) -> Security {
        Security { sandbox: false, container: false, container_only: true, container_works }
    }

    #[test]
    fn container_only_is_the_container_or_a_refusal() {
        assert_eq!(plan(only(true)), Plan { kind: Kind::Contained, reason: Reason::ContainerOnly, strict: true });
        assert_eq!(plan(only(false)).kind, Kind::Refused);
        let refused = plan(only(true)).fallback(Reason::ContainerStartFailed).unwrap();
        assert_eq!(refused, Plan { kind: Kind::Refused, reason: Reason::ContainerStartFailed, strict: true });
        assert_eq!(refused.fallback(Reason::LowStartFailed), None);
        // A running Viewer never takes a refused file, whatever it is.
        for k in [Kind::Contained, Kind::Low, Kind::Plain, Kind::Refused] {
            assert!(!fits(k, Kind::Refused), "{k:?}");
        }
    }

    #[test]
    fn outside_says_why_or_nothing_when_contained() {
        assert_eq!(outside_text(plan(sec(true, true, true)), None), None);
        assert_eq!(outside_text(plan(only(true)), None), None);
        assert!(outside_text(plan(sec(false, true, true)), None).unwrap().contains("safety lock"));
        assert!(outside_text(plan(sec(true, false, true)), None).unwrap().contains("turned off"));
        let gave_up = plan(sec(true, true, false));
        assert_eq!(outside_text(gave_up, Some("x can't read".into())).as_deref(), Some("x can't read"));
    }

    #[test]
    fn load_failures_are_named() {
        assert!(load_failure_text(0xC000_0022).unwrap().contains("can't be read"));
        assert!(load_failure_text(0xC000_0142).is_some());
        assert_eq!(load_failure_text(0xC000_0005), None);
    }

    #[test]
    fn a_viewer_whose_own_code_ran_never_counts_as_failing_to_load() {
        assert!(load_failure(0xC000_0142, false).is_some());
        assert_eq!(load_failure(0xC000_0142, true), None);
        assert_eq!(load_failure(0xC000_0022, true), None);
        assert_eq!(load_failure(0xC000_0005, false), None);
    }

    #[test]
    fn plan_by_settings() {
        assert_eq!(plan(sec(false, true, true)), Plan { kind: Kind::Plain, reason: Reason::SandboxOff, strict: false });
        assert_eq!(plan(sec(true, false, true)), Plan { kind: Kind::Low, reason: Reason::ContainerOff, strict: false });
        assert_eq!(plan(sec(true, true, false)), Plan { kind: Kind::Low, reason: Reason::ContainerGaveUp, strict: false });
        assert_eq!(plan(sec(true, true, true)), Plan { kind: Kind::Contained, reason: Reason::Wanted, strict: false });
        assert_eq!(plan(Security::default()).kind, Kind::Plain);
    }

    #[test]
    fn fallbacks_go_down_one_kind() {
        let p = plan(sec(true, true, true));
        let low = p.fallback(Reason::SettingsNotPassed).unwrap();
        assert_eq!(low, Plan { kind: Kind::Low, reason: Reason::SettingsNotPassed, strict: false });
        assert_eq!(low.fallback(Reason::LowStartFailed).unwrap().kind, Kind::Plain);
        assert_eq!(Plan { kind: Kind::Plain, reason: Reason::SandboxOff, strict: false }.fallback(Reason::LowStartFailed), None);
    }

    #[test]
    fn only_a_failed_start_gives_up_the_container() {
        assert!(Reason::ContainerStartFailed.gives_up_container());
        for r in [Reason::SettingsNotPassed, Reason::ContainerOff, Reason::LowStartFailed, Reason::Wanted] {
            assert!(!r.gives_up_container(), "{r:?}");
        }
    }

    /// Bug A: once the container has given up, a Viewer that fell back to low integrity takes
    /// every hand-over instead of being closed and started again each time.
    #[test]
    fn fallen_back_viewer_keeps_taking_hand_overs() {
        let first = plan(sec(true, true, true));
        let started = first.fallback(Reason::ContainerStartFailed).unwrap();
        let after = plan(sec(true, true, !started.reason.gives_up_container()));
        assert!(fits(started.kind, after.kind));
    }

    #[test]
    fn fits_by_containment() {
        assert!(fits(Kind::Contained, Kind::Contained));
        assert!(fits(Kind::Low, Kind::Plain));
        assert!(fits(Kind::Plain, Kind::Low));
        assert!(!fits(Kind::Low, Kind::Contained));
        assert!(!fits(Kind::Contained, Kind::Low));
    }

    #[test]
    fn launch_round_trips() {
        let l = Launch {
            settings_path: Some(PathBuf::from(r"C:\Users\Ann\AppData\Roaming\qlite\settings.toml")),
            settings_text: Some("[security]\ncontainer = true\n# ünï 1:2;p3:\n".into()),
            admin_text: Some(String::new()),
            file: Some(0x1a4),
            file_error: Some(2),
            ready: Some(8),
            log: None,
            started: Some(0x2c),
            host_ready: Some(0x40),
            host_closed: None,
            outside: Some("the AppContainer is turned off: 12:3;".into()),
            language: Some("zh-CN".into()),
        };
        assert_eq!(Launch::decode(&l.encode().unwrap()), l);
        assert_eq!(Launch::decode(&Launch::default().encode().unwrap()), Launch::default());
    }

    #[test]
    fn launch_too_long_is_refused() {
        let l = Launch { settings_text: Some("x".repeat(20_000)), admin_text: Some("y".repeat(13_000)), ..Launch::default() };
        assert_eq!(l.encode(), None);
        let ok = Launch { settings_text: Some("x".repeat(20_000)), ..Launch::default() };
        assert!(ok.encode().is_some());
        let nul = Launch { settings_text: Some("a\0b".into()), ..Launch::default() };
        assert_eq!(nul.encode(), None);
    }

    #[test]
    fn decode_survives_junk() {
        for junk in ["", "2;p3:abc", "1;", "1;p", "1;p9:abc", "1;pX:abc", "1;f3:abc", "1;f1:7", "1;f1:0"] {
            let l = Launch::decode(OsStr::new(junk));
            assert_eq!(l.file, None, "{junk}");
            assert_eq!(l.settings_path, None, "{junk}");
        }
        let partial = Launch::decode(OsStr::new("1;r1:8z2:hip9:short"));
        assert_eq!(partial.ready, Some(8));
        assert_eq!(partial.settings_path, None);
    }
}
