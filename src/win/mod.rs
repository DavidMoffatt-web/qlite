//! Windows-only: the Viewer window, the Helper, tracing and bench reporting.

pub mod debug;
mod admin_update;
mod admin_watch;
mod admin_window;
mod caption;
mod container;
mod copy_out;
mod copy_path;
mod decoder_broker;
mod directory_opus;
mod cursor;
mod file_managers;
mod fonts;
mod gdiplus;
mod heif_mf;
mod helper;
mod icon;
mod instance;
mod low_spawn;
mod media;
mod mfplat;
mod open_file;
#[cfg(feature = "own-decoders")]
mod own_decoder;
mod package;
mod paint;
mod photo_child;
mod placement;
mod platform;
mod quicklook_pipe;
mod sandbox;
mod self_watch;
mod settings_save;
mod settings_window;
mod test_copy;
mod signature;
mod theme;
mod tray;
mod trust;
mod update;
mod viewer;
mod watch;
mod wic;

use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        OnceLock,
    },
    time::Instant,
};

use qlite::cli::Role;
use qlite::debug::Event;
use qlite::lang::{self, Choice};

pub fn run(role: Role) {
    let _ = T0.set(Instant::now());
    // What the Helper handed this process, read (and its variable cleared) before anything
    // here starts another process.
    qlite::launch::given();
    // A settings file beside qlite.exe is checked before it is used (`trust::open_beside_exe`).
    qlite::settings::check_beside_exe_with(trust::check_beside_exe);
    // DLLs loaded at run time by bare name come from System32 only, never from the exe's or
    // the current folder (DLL planting). pdfium.dll is loaded by its full path, so it is
    // unaffected.
    unsafe {
        use windows::Win32::System::LibraryLoader::{SetDefaultDllDirectories, LOAD_LIBRARY_SEARCH_SYSTEM32};
        let _ = SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32);
    }
    // An administrator's update has no window, settings or log of its own: it talks to the
    // console it was started from.
    if let Role::AdminUpdate(args) = &role {
        std::process::exit(admin_update::run(args));
    }
    // The Helper decides what a file or a flag from the command line does, when one runs.
    let debug_flag = qlite::cli::debug_flag(&std::env::args().skip(1).collect::<Vec<_>>());
    if qlite::cli::request(&role, debug_flag).is_some_and(|r| instance::ask_helper(&r)) {
        return;
    }
    // `--switch` and `--close` only pass a message to the open Preview: no settings, window or log.
    if let Role::Remote(remote) = &role {
        instance::remote(remote);
        return;
    }
    let job = if let Role::Viewer(args) = &role {
        VIEWER.store(true, Ordering::Relaxed);
        // Started in an AppContainer: files come as handles from here on.
        container::viewer_init(&args.file);
        cap_memory(qlite::handover::VIEWER_MEMORY_CAP)
    } else {
        None
    };
    // A photo decoder only decodes: no settings, DPI or debug log of its own.
    if let Role::DecodePhoto(input) = &role {
        sandbox::decoder();
        photo_child::serve(input);
        return;
    }
    // A throwaway player likewise: it plays the one file its Viewer sends it, then ends.
    if let Role::PlayMedia = &role {
        PLAYER.store(true, Ordering::Relaxed);
        sandbox::player();
        cap_memory(qlite::handover::PLAYER_MEMORY_CAP);
        media::serve_player();
        // Media Foundation's threads may hold an orderly exit up: the process just ends.
        unsafe {
            let _ = windows::Win32::System::Threading::TerminateProcess(windows::Win32::System::Threading::GetCurrentProcess(), 0);
        }
        return;
    }
    platform::install();
    // Per-monitor DPI awareness (v2), before any window exists: the Preview gets real device
    // pixels on a scaled display (sharp text) and WM_DPICHANGED when dragged to a monitor
    // with different scaling. Set here rather than in a manifest so the exe needs no
    // resource compiler on either toolchain; the effect is the same.
    unsafe {
        let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        );
    }
    // The Helper's "Copy to..." process: a folder dialog and a copy, then gone.
    if let Role::CopyOut(args) = &role {
        std::process::exit(copy_out::serve(args));
    }
    // Read once per process: a Viewer keeps this copy (Fill/Fit and theme changes are sent
    // to it), so no hand-over reads the file again. Debug mode is `--debug`, or
    // `[debug] enabled = true` in the file.
    let loaded = load_settings();
    let settings = loaded.settings;
    // `--toggle` comes from another file manager's custom command: experimental, so logged.
    let toggled = matches!(&role, Role::Viewer(args) if args.toggle);
    let debug_on = qlite::debug::enabled(
        debug_flag,
        settings.debug_on() || toggled,
    );
    // An administrator who starts a shared copy elevated ("Run as administrator") gets the
    // update window: an elevated tray process isn't what a shared copy is for.
    let admin_window = matches!(role, Role::AdminWindow) || (matches!(role, Role::Helper) && admin_start());
    if admin_window || matches!(role, Role::AdminSettings) {
        ENGLISH_ONLY.store(true, Ordering::Relaxed);
        use_language(Choice::English);
    }
    debug::init(
        match role {
            _ if admin_window => "admin",
            Role::Helper => "helper",
            Role::Settings { .. } => "settings",
            Role::AdminSettings => "admin-settings",
            _ => "viewer",
        },
        debug_on,
    );
    if let Some(why) = qlite::settings::portable_file_ignored() {
        let file = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join(qlite::settings::PORTABLE_FILE))).unwrap_or_default();
        debug::emit(|| Event::BesideExeIgnored { file: &file, reason: why.reason() });
    }
    // Logged by `load_settings` too, but debug mode wasn't on yet for that first read.
    for name in &loaded.unknown_locks {
        debug::emit(|| Event::AdminLockUnknown { name });
    }
    // Windowless exe + panic=abort would otherwise die silently: log panics (see `log_path`).
    std::panic::set_hook(Box::new(|info| {
        if let Ok(mut f) = trust::open_checked(&own_path("qlite-error.log"), trust::How::Replace, trust::Whose::Anyone) {
            let _ = writeln!(f, "{info}");
        }
        debug::emit(|| Event::Panic { message: info });
    }));
    match role {
        _ if admin_window => admin_window::run(),
        Role::Helper => helper::run(),
        Role::Viewer(args) => {
            // With the log open and the panic hook set, and before any file is read.
            // Started at low integrity by the Helper: sandboxed whatever the settings say.
            // Without the low-integrity step the rest protects little: no file is read then.
            if (settings.sandbox || sandbox::already_low()) && !sandbox::viewer(job) {
                qlite::documents::refuse_files();
            }
            viewer::run(args, settings)
        }
        Role::Settings { updated_from } => settings_window::run(updated_from.as_deref()),
        Role::AdminSettings => settings_window::run_admin(),
        Role::DecodePhoto(_) | Role::PlayMedia | Role::AdminUpdate(_) | Role::AdminWindow | Role::Remote(_) | Role::CopyOut(_) => {}
    }
}

/// Whether this plain start is an administrator's elevated one of a shared copy (see
/// `qlite::update::offer`). Not a Helper restarting itself, which is
/// never elevated anyway, and not an explicit `--helper`: that is a startup entry, which runs
/// elevated at sign-in for an administrator when UAC is off, and must start the tray then.
/// One token query for everyone else.
fn admin_start() -> bool {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if qlite::cli::restart_flag(&args) || args.iter().any(|a| a == "--helper") || !trust::elevated() {
        return false;
    }
    update::this_copy(false).starts_admin_window()
}

static TRACE_ON: AtomicBool = AtomicBool::new(false);
/// Set in the throwaway media player (`--play-media`).
static PLAYER: AtomicBool = AtomicBool::new(false);
static T0: OnceLock<Instant> = OnceLock::new();

pub fn start_time() -> Instant {
    *T0.get_or_init(Instant::now)
}

pub fn set_trace(on: bool) {
    TRACE_ON.store(on, Ordering::Relaxed);
}

/// Appends "<ms> <msg>" to qlite-trace.log in this process's folder (see [`own_path`]; only
/// with --bench/--trace),
/// and a `trace` record to the debug log in debug mode.
pub fn trace(msg: &str) {
    // The throwaway player has no log: its lines go to its Viewer's.
    if PLAYER.load(Ordering::Relaxed) {
        qlite::media_pipe::child_note(msg);
        return;
    }
    debug::emit(|| Event::Trace { step: msg });
    if !TRACE_ON.load(Ordering::Relaxed) {
        return;
    }
    let ms = start_time().elapsed().as_secs_f64() * 1000.0;
    if let Ok(mut f) = trust::open_checked(&own_path("qlite-trace.log"), trust::How::Append, trust::Whose::Anyone) {
        let _ = writeln!(f, "{ms:8.1} {msg}");
    }
}

/// The settings file, read fresh (created with defaults on first run), with the
/// administrator's `%ProgramData%\qlite\settings.toml` on top (see `qlite::settings::merge_admin`),
/// if an administrator owns that file and its folder (`trust.rs`).
/// Every process reads both itself, a Viewer before it sandboxes, so the administrator's
/// values reach Previews with nothing passed to them. Without %APPDATA% (very unusual) the
/// defaults apply and nothing is written.
pub fn load_settings() -> qlite::settings::Loaded {
    let given = qlite::launch::given();
    let loaded = match given.settings_text.as_deref().filter(|_| container::active()) {
        // A Viewer in an AppContainer can open neither file: the Helper passed their text.
        Some(text) => qlite::settings::load_text(text, given.admin_text.as_deref()),
        None => qlite::settings::load(qlite::settings::default_path().as_deref(), trust::admin_file().text()),
    };
    use_language(loaded.settings.language);
    if let Ok(mut locked) = LOCKED.lock() {
        *locked = loaded.locked.clone();
    }
    for name in &loaded.unknown_locks {
        debug::emit(|| Event::AdminLockUnknown { name });
    }
    loaded
}

/// Set in the administrator's windows, which are in English only.
static ENGLISH_ONLY: AtomicBool = AtomicBool::new(false);

/// Shows qlite's own text in `choice` from now on. True if the language changed.
pub fn use_language(choice: Choice) -> bool {
    let choice = if ENGLISH_ONLY.load(Ordering::Relaxed) { Choice::English } else { choice };
    lang::choose(choice, || vec![windows_language()])
}

/// The language `[view] language = "system"` means: Windows' display language where qlite has
/// it, else `en`. Asked of Windows once per process; the Helper passes its answer on.
fn windows_language() -> String {
    static CODE: OnceLock<String> = OnceLock::new();
    CODE.get_or_init(|| {
        if let Some(code) = &qlite::launch::given().language {
            return code.clone();
        }
        lang::for_windows(&display_languages()).map_or("en", |i| lang::LANGUAGES[i].code).to_string()
    })
    .clone()
}

/// Windows' display languages for this user, best first (`zh-CN`, `en-US`). Empty if Windows
/// won't say.
fn display_languages() -> Vec<String> {
    use windows::{core::PWSTR, Win32::Globalization::{GetUserPreferredUILanguages, MUI_LANGUAGE_NAME}};
    let (mut count, mut buf) = (0u32, [0u16; 512]);
    let mut len = buf.len() as u32;
    if unsafe { GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, PWSTR(buf.as_mut_ptr()), &mut len) }.is_err() {
        return Vec::new();
    }
    // Names one after another, each ending in a 0.
    buf.split(|&c| c == 0).take_while(|name| !name.is_empty()).map(String::from_utf16_lossy).collect()
}

/// The keys the administrator's file set when settings were last loaded in this process.
static LOCKED: std::sync::Mutex<Vec<(&'static str, &'static str)>> = std::sync::Mutex::new(Vec::new());

/// [`load_settings`]'s `locked`, for the code that saves.
pub fn locked_keys() -> Vec<(&'static str, &'static str)> {
    LOCKED.lock().map(|l| l.clone()).unwrap_or_default()
}

/// Where the debug log, and the Helper's and settings window's own logs, go:
/// `%LOCALAPPDATA%\qlite` (created if needed), or next to the exe if there is no such folder.
/// A folder at the user's normal level: a sandboxed Viewer can't write in it (it appends to
/// the debug log through a handle it is given, see `debug`).
pub fn log_path(file: &str) -> PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| match qlite::settings::log_dir() {
        Some(dir) if std::fs::create_dir_all(&dir).is_ok() => dir,
        _ => exe_dir(),
    })
    .join(file)
}

/// Set at start in a Viewer: its files go to [`low_dir`].
static VIEWER: AtomicBool = AtomicBool::new(false);

/// Where this process writes its trace log, error log and bench CSVs: a Viewer in
/// [`low_dir`] (sandboxed or not, so they are always in one place), anyone else in
/// [`log_path`]'s folder.
pub fn own_path(file: &str) -> PathBuf {
    if !VIEWER.load(Ordering::Relaxed) {
        return log_path(file);
    }
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| match low_dir() {
        Some(dir) if std::fs::create_dir_all(&dir).is_ok() => dir,
        _ => log_path(""),
    })
    .join(file)
}

/// `AppData\LocalLow\qlite`: the one folder a Viewer writes in (its logs, bench CSVs and
/// `tmp`, where an email's attachments are copied to be previewed). Windows labels LocalLow
/// Low itself, so a sandboxed Viewer may write there and qlite never labels anything.
/// LocalLow sits beside `%LOCALAPPDATA%` in every profile; only if it isn't there is the
/// shell asked (which costs a DLL load a Viewer otherwise doesn't need).
pub fn low_dir() -> Option<PathBuf> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| {
        let beside = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .filter(|d| d.file_name().is_some_and(|n| n.eq_ignore_ascii_case("Local")))
            .and_then(|d| d.parent().map(|p| p.join("LocalLow")))
            .filter(|d| d.is_dir());
        beside.or_else(known_low_folder).map(|d| d.join("qlite"))
    })
    .clone()
}

fn known_low_folder() -> Option<PathBuf> {
    use windows::Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{FOLDERID_LocalAppDataLow, SHGetKnownFolderPath, KF_FLAG_DEFAULT},
    };
    unsafe {
        let path = SHGetKnownFolderPath(&FOLDERID_LocalAppDataLow, KF_FLAG_DEFAULT, None).ok()?;
        let out = path.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(path.0 as *const _));
        out
    }
}

pub fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_default()
}

/// Puts this process in a job of its own whose only rule is a memory cap (for a Viewer,
/// [`qlite::handover::VIEWER_MEMORY_CAP`]), so an allocation past it fails instead of taking
/// the computer's memory. Processes it starts are left out of the job: the photo decoder caps
/// itself, at its own limit.
/// The job needs no clean-up: it goes when its processes do. If it can't be set up (jobs
/// can be nested since Windows 8, not before) the Viewer runs without the cap. Returns the
/// job, for the sandbox to add its limits to.
pub(crate) fn cap_memory(limit: usize) -> Option<windows::Win32::Foundation::HANDLE> {
    use windows::Win32::System::{
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_PROCESS_MEMORY, JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK,
        },
        Threading::GetCurrentProcess,
    };
    unsafe {
        let job = CreateJobObjectW(None, windows::core::PCWSTR::null()).ok()?;
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_PROCESS_MEMORY | JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK;
        info.ProcessMemoryLimit = limit;
        let size = std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32;
        SetInformationJobObject(job, JobObjectExtendedLimitInformation, std::ptr::from_ref(&info).cast(), size).ok()?;
        AssignProcessToJobObject(job, GetCurrentProcess()).ok()?;
        // The handle stays open for the life of the process.
        Some(job)
    }
}

/// True if `path` is on a network share (`\\server\share`, `\\?\UNC\...`) or a mapped network
/// drive.
pub fn on_network(path: &std::ffi::OsStr) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows::{core::PCWSTR, Win32::Storage::FileSystem::GetDriveTypeW};
    const DRIVE_REMOTE: u32 = 4;
    let w: Vec<u16> = path.encode_wide().collect();
    let s = |t: &str| t.encode_utf16().collect::<Vec<u16>>();
    let rest = if w.starts_with(&s(r"\\?\UNC\")) {
        return true;
    } else if w.starts_with(&s(r"\\?\")) {
        &w[4..]
    } else if w.starts_with(&s(r"\\")) {
        // A share; `\\.\` is a device, which is local.
        return !w.starts_with(&s(r"\\.\"));
    } else {
        &w[..]
    };
    rest.get(1) == Some(&(b':' as u16)) && {
        let root = [rest[0], b':' as u16, b'\\' as u16, 0];
        unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) == DRIVE_REMOTE }
    }
}
