//! The settings window's About tab, Win32 side: asking GitHub for the newest version, and
//! Update now (download, check, swap, wait for the Helper to move over). The decisions and the
//! file work are `qlite::update`. The download half is also what `--admin-update` uses
//! (`admin_update.rs`).
//!
//! This runs in the settings process (or an administrator's `--admin-update`) only. The Helper
//! never touches the network, and nothing here is linked into it: winhttp.dll is loaded by
//! hand, on the thread that needs it, so no process but a settings window that checks for
//! updates ever has the networking DLL in it.
//! Each job runs on a thread of its own and posts its result to the window as a custom message
//! carrying a boxed value the window takes back (`Box::from_raw`).

use std::{
    ffi::c_void,
    path::{Path, PathBuf},
    process::Command,
    ptr::{null, null_mut},
    sync::OnceLock,
    time::{Duration, Instant},
};

use qlite::lang::t;
use qlite::tf;
use qlite::update::offer::{Copy, Rights};
use qlite::update::run::{self, FrontEnd, Progress, ReleaseSource};
use qlite::update::{self, Channel, Files, Version};
use windows::{
    core::{w, PCSTR, PCWSTR, PWSTR},
    Win32::{
        Foundation::{CloseHandle, GetLastError, HANDLE, HMODULE, HWND, LPARAM, WPARAM},
        Networking::WinHttp::*,
        System::{
            Com::{CoInitializeEx, COINIT_APARTMENTTHREADED},
            LibraryLoader::{GetProcAddress, LoadLibraryW},
            Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION},
        },
        UI::{
            Shell::ShellExecuteW,
            WindowsAndMessaging::{GetWindowThreadProcessId, PostMessageW, SW_SHOWNORMAL},
        },
    },
};

use super::instance;

/// Connect, send and receive timeouts, each.
const TIMEOUT_MS: i32 = 10_000;
/// The longest a whole download may take.
const DOWNLOAD_TIME: Duration = Duration::from_secs(300);
/// More redirects than GitHub's two (release page, then the asset host) is a loop.
const MAX_REDIRECTS: usize = 5;
/// How long the old Helper has to hand over to a new one (it waits for writes to settle first,
/// see `self_watch`, and for the new one to stay up 1.5 s) before the update gives up waiting.
const HELPER_MOVE_WAIT: Duration = Duration::from_secs(30);

/// `WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2` and `_TLS1_3`.
const SECURE_TLS12: u32 = 0x0800;
const SECURE_TLS13: u32 = 0x2000;

/// What an Update now ended in.
#[derive(Debug)]
pub enum Outcome {
    /// Installed, and the new Helper is running.
    Restarted,
    /// Installed. No Helper was running (this was a settings window opened by hand), so none
    /// was started.
    NoHelper,
    /// Installed, but the old Helper didn't move over to the new qlite.exe in time.
    HelperStuck,
    /// Installed in this copy's folder, but the running Helper is another copy's (from another
    /// folder), which doesn't move over.
    OtherCopy,
    /// The folder doesn't let this user replace qlite's files. Nothing was changed.
    CantUpdateHere,
    /// Nothing to install (already this version, or an older one); the text says which.
    Nothing(String),
    /// Anything else; the text says what.
    Failed(String),
}

/// The facts that decide who updates this copy (`qlite::update::offer`). Two token queries and
/// one read of the folder's permissions; no file is made.
pub fn this_copy(checks_off: bool) -> Copy {
    let rights = match () {
        () if super::trust::elevated() => Rights::Elevated,
        () if super::trust::can_elevate() => Rights::CanElevate,
        () => Rights::Everyday,
    };
    let store = super::package::packaged();
    let shared = !store && std::env::current_exe().ok().and_then(|exe| run::copy_dir(&exe).and_then(super::trust::shared_folder)) == Some(true);
    Copy { store, shared, rights, checks_off }
}

/// Opens `url` in the user's browser.
pub fn open_url(url: &str) {
    let url: Vec<u16> = url.encode_utf16().chain(Some(0)).collect();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        ShellExecuteW(None, w!("open"), PCWSTR(url.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
    }
}

/// Posts `value` to `hwnd` as `msg`; the window takes it back with `Box::from_raw`.
fn post<T>(hwnd: isize, msg: u32, value: T) {
    let raw = Box::into_raw(Box::new(value));
    unsafe {
        if PostMessageW(HWND(hwnd as *mut _), msg, WPARAM(0), LPARAM(raw as isize)).is_err() {
            drop(Box::from_raw(raw));
        }
    }
}

/// Asks GitHub for the newest version on a thread of its own; `msg` arrives at `hwnd` carrying
/// a `Box<Result<Version, String>>`.
pub fn spawn_check(hwnd: HWND, msg: u32, channel: Channel) {
    let hwnd = hwnd.0 as isize;
    if let Err(e) = qlite::threads::spawn("update-check", move || post(hwnd, msg, latest_version(channel))) {
        post(hwnd, msg, Err::<Version, String>(e.to_string()));
    }
}

/// Installs `version` on a thread of its own. `status` messages carry a `Box<String>` of what
/// it is doing; `done` carries a `Box<Outcome>`. `debug`: the Helper to start again was
/// running with `--debug`.
pub fn spawn_install(hwnd: HWND, version: Version, debug: bool, status: u32, done: u32) {
    let hwnd = hwnd.0 as isize;
    let started = qlite::threads::spawn("update-install", move || {
        let outcome = install(version, debug, &|text| post(hwnd, status, text.to_string()));
        post(hwnd, done, outcome);
    });
    if let Err(e) = started {
        post(hwnd, done, Outcome::Failed(e.to_string()));
    }
}

// WinHTTP, loaded at run time.

#[allow(clippy::type_complexity)]
struct Api {
    open: unsafe extern "system" fn(PCWSTR, u32, PCWSTR, PCWSTR, u32) -> *mut c_void,
    connect: unsafe extern "system" fn(*mut c_void, PCWSTR, u16, u32) -> *mut c_void,
    open_request: unsafe extern "system" fn(*mut c_void, PCWSTR, PCWSTR, PCWSTR, PCWSTR, *const PCWSTR, u32) -> *mut c_void,
    set_option: unsafe extern "system" fn(*mut c_void, u32, *const c_void, u32) -> i32,
    set_timeouts: unsafe extern "system" fn(*mut c_void, i32, i32, i32, i32) -> i32,
    send: unsafe extern "system" fn(*mut c_void, PCWSTR, u32, *const c_void, u32, u32, usize) -> i32,
    receive: unsafe extern "system" fn(*mut c_void, *mut c_void) -> i32,
    query_headers: unsafe extern "system" fn(*mut c_void, u32, PCWSTR, *mut c_void, *mut u32, *mut u32) -> i32,
    read: unsafe extern "system" fn(*mut c_void, *mut c_void, u32, *mut u32) -> i32,
    close: unsafe extern "system" fn(*mut c_void) -> i32,
}

/// The function `name` (ending in a NUL) from `lib`, as the plain function pointer Windows
/// gives; the caller transmutes it to the type of the field it fills, which the compiler
/// checks is the same size.
unsafe fn symbol(lib: HMODULE, name: &'static str) -> Result<unsafe extern "system" fn() -> isize, String> {
    GetProcAddress(lib, PCSTR(name.as_ptr())).ok_or_else(|| format!("winhttp.dll has no {}", name.trim_end_matches('\0')))
}

#[expect(clippy::disallowed_methods, reason = "SetDefaultDllDirectories limits it to System32 from the start")]
fn api() -> Result<&'static Api, String> {
    static API: OnceLock<Result<Api, String>> = OnceLock::new();
    API.get_or_init(|| unsafe {
        let lib = LoadLibraryW(w!("winhttp.dll")).map_err(|e| format!("can't load winhttp.dll ({e})"))?;
        Ok(Api {
            open: std::mem::transmute(symbol(lib, "WinHttpOpen\0")?),
            connect: std::mem::transmute(symbol(lib, "WinHttpConnect\0")?),
            open_request: std::mem::transmute(symbol(lib, "WinHttpOpenRequest\0")?),
            set_option: std::mem::transmute(symbol(lib, "WinHttpSetOption\0")?),
            set_timeouts: std::mem::transmute(symbol(lib, "WinHttpSetTimeouts\0")?),
            send: std::mem::transmute(symbol(lib, "WinHttpSendRequest\0")?),
            receive: std::mem::transmute(symbol(lib, "WinHttpReceiveResponse\0")?),
            query_headers: std::mem::transmute(symbol(lib, "WinHttpQueryHeaders\0")?),
            read: std::mem::transmute(symbol(lib, "WinHttpReadData\0")?),
            close: std::mem::transmute(symbol(lib, "WinHttpCloseHandle\0")?),
        })
    })
    .as_ref()
    .map_err(Clone::clone)
}

/// A WinHTTP handle, closed on drop.
struct Handle<'a>(&'a Api, *mut c_void);

impl Drop for Handle<'_> {
    fn drop(&mut self) {
        unsafe { (self.0.close)(self.1) };
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn last_error(what: &str) -> String {
    let code = unsafe { GetLastError().0 };
    let why = match code {
        12002 => "timed out".to_string(),
        12007 | 12163 => "can't find github.com: no network, or a proxy is in the way".to_string(),
        12029 | 12030 => "can't connect to github.com".to_string(),
        12038 | 12175 | 12157 => "the secure connection to github.com failed".to_string(),
        c => format!("Windows error {c}"),
    };
    format!("{what}: {why}")
}

/// A session that finds the proxy by itself (Windows' settings, WPAD), or with the system's
/// default proxy where that isn't supported.
unsafe fn session(api: &Api) -> Result<Handle<'_>, String> {
    let agent = wide(&format!("qlite/{}", update::CURRENT));
    let mut raw = (api.open)(PCWSTR(agent.as_ptr()), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY.0, PCWSTR::null(), PCWSTR::null(), 0);
    if raw.is_null() {
        raw = (api.open)(PCWSTR(agent.as_ptr()), WINHTTP_ACCESS_TYPE_DEFAULT_PROXY.0, PCWSTR::null(), PCWSTR::null(), 0);
    }
    if raw.is_null() {
        return Err(last_error("can't start a network session"));
    }
    let session = Handle(api, raw);
    (api.set_timeouts)(raw, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS);
    // Only TLS 1.2 and 1.3. An older Windows that doesn't know 1.3 refuses that flag: then 1.2
    // alone. If even that is refused the system's default stays.
    for protocols in [SECURE_TLS12 | SECURE_TLS13, SECURE_TLS12] {
        if (api.set_option)(raw, WINHTTP_OPTION_SECURE_PROTOCOLS, std::ptr::from_ref(&protocols).cast(), 4) != 0 {
            break;
        }
    }
    Ok(session)
}

struct Reply {
    status: u32,
    location: Option<String>,
    /// Read only for a 200.
    body: Vec<u8>,
}

/// One GET over https, redirects off: the answer's status, its `Location`, and for a 200 the
/// body, up to `cap` bytes.
unsafe fn get(api: &Api, session: &Handle, url: &str, cap: usize, deadline: Instant) -> Result<Reply, String> {
    let (host, path) = update::split_https(url).ok_or_else(|| "the address isn't a plain https one".to_string())?;
    let (host, path) = (wide(host), wide(path));
    let connection = (api.connect)(session.1, PCWSTR(host.as_ptr()), INTERNET_DEFAULT_HTTPS_PORT, 0);
    if connection.is_null() {
        return Err(last_error("can't connect"));
    }
    let connection = Handle(api, connection);
    let request = (api.open_request)(connection.1, w!("GET"), PCWSTR(path.as_ptr()), PCWSTR::null(), PCWSTR::null(), null(), WINHTTP_FLAG_SECURE.0);
    if request.is_null() {
        return Err(last_error("can't make the request"));
    }
    let request = Handle(api, request);
    // Redirects are followed by hand (see `download`), so none leaves https unseen.
    let disable = WINHTTP_DISABLE_REDIRECTS;
    (api.set_option)(request.1, WINHTTP_OPTION_DISABLE_FEATURE, std::ptr::from_ref(&disable).cast(), 4);
    if (api.send)(request.1, PCWSTR::null(), 0, null(), 0, 0, 0) == 0 || (api.receive)(request.1, null_mut()) == 0 {
        return Err(last_error("the request failed"));
    }
    let mut status = 0u32;
    let mut len = 4u32;
    let flags = WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER;
    if (api.query_headers)(request.1, flags, PCWSTR::null(), std::ptr::from_mut(&mut status).cast(), &mut len, null_mut()) == 0 {
        return Err(last_error("no answer"));
    }
    let mut location = vec![0u16; 4096];
    let mut len = (location.len() * 2) as u32;
    let location = ((api.query_headers)(request.1, WINHTTP_QUERY_LOCATION, PCWSTR::null(), location.as_mut_ptr().cast(), &mut len, null_mut()) != 0)
        .then(|| String::from_utf16_lossy(&location[..len as usize / 2]));
    let mut body = Vec::new();
    if status == 200 {
        let mut chunk = vec![0u8; 64 << 10];
        loop {
            if Instant::now() > deadline {
                return Err("the download took too long".to_string());
            }
            let mut got = 0u32;
            if (api.read)(request.1, chunk.as_mut_ptr().cast(), chunk.len() as u32, &mut got) == 0 {
                return Err(last_error("the download was cut off"));
            }
            if got == 0 {
                break;
            }
            if body.len() + got as usize > cap {
                return Err("the download is larger than expected".to_string());
            }
            body.extend_from_slice(&chunk[..got as usize]);
        }
    }
    Ok(Reply { status, location, body })
}

/// The newest published version `channel` takes. Stable: the tag in the redirect
/// `releases/latest` answers with, one plain request, the redirect not followed and no page or
/// API read. Beta and Test: the newest fitting release in the releases feed, one plain request
/// for a small page (`releases/latest` skips pre-releases). A newer release whose zip or
/// `SHA256SUMS.txt` isn't attached yet counts as not there: the running version is the latest
/// until it is (two more requests, again without following the redirects).
pub fn latest_version(channel: Channel) -> Result<Version, String> {
    let api = api()?;
    unsafe {
        let session = session(api)?;
        let deadline = Instant::now() + Duration::from_secs(30);
        let latest = if channel == Channel::Stable {
            let reply = get(api, &session, update::LATEST_URL, 0, deadline)?;
            if !(300..400).contains(&reply.status) {
                return Err(format!("GitHub answered {} where a redirect was expected", reply.status));
            }
            reply.location.as_deref().and_then(update::tag_from_location).ok_or_else(|| "GitHub names no release yet".to_string())?
        } else {
            let reply = get(api, &session, update::FEED_URL, update::MAX_FEED, deadline)?;
            if reply.status != 200 {
                return Err(format!("GitHub answered {} for the releases feed", reply.status));
            }
            update::newest_in_feed(&String::from_utf8_lossy(&reply.body), channel).ok_or_else(|| "GitHub lists no release yet".to_string())?
        };
        if !update::is_newer(latest) {
            return Ok(latest);
        }
        for name in update::needed_assets(latest) {
            let url = latest.asset_url(&name);
            let status = get(api, &session, &url, 0, deadline)?.status;
            match update::asset_present(status) {
                Some(true) => {}
                Some(false) => return Version::current().ok_or_else(|| "the running version is unreadable".to_string()),
                None => return Err(format!("GitHub answered {status} for {url}")),
            }
        }
        Ok(latest)
    }
}

/// `url`'s body, following redirects (GitHub hands release files to its asset hosts) but
/// only ever to https addresses.
fn download(api: &Api, session: &Handle, url: &str, cap: usize) -> Result<Vec<u8>, String> {
    let deadline = Instant::now() + DOWNLOAD_TIME;
    let mut url = url.to_string();
    for _ in 0..=MAX_REDIRECTS {
        let reply = unsafe { get(api, session, &url, cap, deadline)? };
        match reply.status {
            200 => return Ok(reply.body),
            301 | 302 | 303 | 307 | 308 => {
                let next = reply.location.as_deref().and_then(|l| update::resolve_location(&url, l));
                url = next.ok_or_else(|| "a redirect led somewhere other than https".to_string())?;
            }
            404 => return Err(format!("{url} isn't on GitHub (is the release still being published?)")),
            s => return Err(format!("GitHub answered {s} for {url}")),
        }
    }
    Err("too many redirects".to_string())
}

// Update now.

/// GitHub's releases: the latest one, or `known`, the version the About tab's check found.
pub struct GitHub {
    pub known: Option<Version>,
    /// Which builds "the latest" means.
    pub channel: Channel,
}

impl ReleaseSource for GitHub {
    fn name(&self) -> String {
        "GitHub".to_string()
    }

    fn chosen(&self) -> bool {
        false
    }

    fn version(&mut self, progress: &mut dyn FnMut(Progress)) -> Result<Version, String> {
        if let Some(v) = self.known {
            return Ok(v);
        }
        progress(Progress::AskingLatest);
        let v = latest_version(self.channel)?;
        progress(Progress::Latest(v));
        Ok(v)
    }

    fn files(&mut self, version: Version, progress: &mut dyn FnMut(Progress)) -> Result<Files, String> {
        fetch(version, progress)
    }
}

/// The settings window's side of an update run: status text, and closing every Preview just
/// before the swap (a pinned Preview runs from the old files).
struct Window<'a>(&'a dyn Fn(&str));

impl FrontEnd for Window<'_> {
    fn progress(&mut self, step: Progress) {
        match step {
            Progress::Downloading(v) => (self.0)(&tf!("Downloading qlite {version}...", version = v)),
            Progress::CheckingDownload => (self.0)(t("Checking the download...")),
            Progress::Installing(_) => (self.0)(t("Installing...")),
            _ => {}
        }
    }

    fn before_swap(&mut self) {
        for hwnd in instance::viewer_window().into_iter().chain(instance::pinned_windows()) {
            instance::close(hwnd);
        }
    }
}

fn install(version: Version, debug: bool, status: &dyn Fn(&str)) -> Outcome {
    // The exe's path now: once qlite.exe is renamed aside this process's own name moves.
    let Ok(exe) = std::env::current_exe() else { return Outcome::Failed("can't find qlite.exe".to_string()) };
    // This is the user's own update, so the Helper that takes over deletes the `.old` files
    // (`update_cleanup`). It sees this named object, held until we return (that is, until
    // the new Helper has been seen, or the wait below has ended), and no administrator's
    // update ever makes one.
    let _clean = Hold(instance::claim(qlite::update_cleanup::INTENT).0);
    let old_helper = helper_pid();
    let outcome = run::install(&exe, &mut GitHub { known: Some(version), channel: Channel::Stable }, &mut Window(status));
    match outcome {
        // What it left alone (a LICENSE.txt that isn't qlite's) is no failure.
        run::Outcome::Installed { .. } => {}
        run::Outcome::NotQliteCopy | run::Outcome::NotWritable { .. } => return Outcome::CantUpdateHere,
        run::Outcome::UpToDate(v) => return Outcome::Nothing(tf!("qlite {version} is already installed.", version = v)),
        run::Outcome::Older(v) => return Outcome::Nothing(tf!("qlite {version} is older than this copy, so it wasn't installed.", version = v)),
        run::Outcome::NoRelease { why, .. } | run::Outcome::Failed { why, .. } | run::Outcome::NoPrevious(why) => return Outcome::Failed(why),
        run::Outcome::RolledBack => {}
    }
    // The Helper sees qlite.exe change and starts the new one itself (`self_watch`); all that is
    // left is to wait for it, so there is one restart, never two. A Helper from another folder
    // never sees this one change.
    let Some(old_helper) = old_helper else { return Outcome::NoHelper };
    let ours = run::copy_dir(&exe);
    if !helper_folder(old_helper).zip(ours).is_some_and(|(theirs, ours)| run::same_folder(&theirs, ours)) {
        return Outcome::OtherCopy;
    }
    status(t("Restarting..."));
    if !wait_for_new_helper(old_helper) {
        return Outcome::HelperStuck;
    }
    open_about(&exe, debug)
}

/// A kernel handle closed when dropped.
struct Hold(Option<HANDLE>);

impl Drop for Hold {
    fn drop(&mut self) {
        if let Some(h) = self.0 {
            unsafe {
                let _ = CloseHandle(h);
            }
        }
    }
}

/// The release's four files, downloaded and checked against `SHA256SUMS.txt`.
pub fn fetch(version: Version, progress: &mut dyn FnMut(Progress)) -> Result<Files, String> {
    let api = api()?;
    let session = unsafe { session(api)? };
    progress(Progress::Downloading(version));
    let zip_name = version.zip_name();
    let zip = download(api, &session, &version.asset_url(&zip_name), update::MAX_DOWNLOAD)?;
    let sums = download(api, &session, &version.asset_url("SHA256SUMS.txt"), update::MAX_SUMS)?;
    progress(Progress::CheckingDownload);
    update::verify(&zip, &zip_name, &String::from_utf8_lossy(&sums))?;
    update::extract(&zip, version)
}

/// The folder of the program process `pid` runs, if it can be read.
fn helper_folder(pid: u32) -> Option<PathBuf> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let _close = Hold(Some(process));
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).ok()?;
        let exe = PathBuf::from(String::from_utf16_lossy(&buf[..len as usize]));
        exe.parent().map(Path::to_path_buf)
    }
}

/// The process id of the Helper in this session, if one is running.
fn helper_pid() -> Option<u32> {
    let helper = instance::helper_window()?;
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(helper, Some(&mut pid)) };
    (pid != 0).then_some(pid)
}

/// Waits for a Helper other than process `old` to own the Helper window, which the new one
/// makes once it holds the single-instance lock. False if none does in time.
fn wait_for_new_helper(old: u32) -> bool {
    let deadline = Instant::now() + HELPER_MOVE_WAIT;
    loop {
        if helper_pid().is_some_and(|pid| pid != old) {
            return true;
        }
        if Instant::now() > deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Starts the new settings window on its About tab, with `--debug` if this one has it. The
/// Helper is what matters: no window is no failure.
fn open_about(exe: &Path, debug: bool) -> Outcome {
    let mut settings = Command::new(exe);
    settings.args(["--settings", "--updated-from", update::CURRENT]);
    if debug {
        settings.arg("--debug");
    }
    {
        let _spawning = super::low_spawn::spawn_lock();
        let _ = settings.spawn();
    }
    Outcome::Restarted
}
