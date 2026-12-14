//! Previews in an AppContainer (`[security] container`, off by default, experimental).
//!
//! A sandboxed Viewer runs at low integrity, which still lets it read the user's files, use the
//! network and end the user's programs. One started in an AppContainer with no capabilities
//! can't: it opens nothing of the user's by name. So whoever hands it a file opens the file
//! and copies the handle in: the Helper when it starts one (an inherited handle), and before
//! each path message to a running one ([`give_file`], `handover::GIVE_FILE`). Documents read
//! through `documents::file_access`, whose opener here looks the path up among the handles
//! given ([`viewer_init`]).
//!
//! Only types whose readers need nothing beside their file go in a container
//! (`file_access::container_ready`); the rest open in a Viewer at low integrity as before.
//! The settings arrive as text, and the ready event as an inherited handle, since the
//! container can't open the user's settings file or the Helper's named event either.

use std::{
    ffi::c_void,
    fs::File,
    io,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, IntoRawHandle},
    },
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex, OnceLock,
    },
};

use qlite::documents::file_access::{self, Want};
use windows::{
    core::{w, HRESULT, PCWSTR, PWSTR},
    Win32::{
        Foundation::{
            CloseHandle, DuplicateHandle, LocalFree, SetHandleInformation, DUPLICATE_CLOSE_SOURCE,
            DUPLICATE_SAME_ACCESS, ERROR_ALREADY_EXISTS, ERROR_SUCCESS, HANDLE, HANDLE_FLAG_INHERIT, HLOCAL, HWND,
        },
        Security::{
            Authorization::{
                GetNamedSecurityInfoW, SetEntriesInAclW, SetNamedSecurityInfoW, EXPLICIT_ACCESS_W, GRANT_ACCESS, NO_MULTIPLE_TRUSTEE,
                SE_FILE_OBJECT, TRUSTEE_IS_SID, TRUSTEE_IS_WELL_KNOWN_GROUP, TRUSTEE_W,
            },
            CopySid, CreateWellKnownSid, FreeSid, WinBuiltinAnyPackageSid, GetLengthSid, GetTokenInformation,
            Isolation::{CreateAppContainerProfile, DeriveAppContainerSidFromAppContainerName, GetAppContainerNamedObjectPath},
            TokenIsAppContainer, ACL, DACL_SECURITY_INFORMATION, NO_INHERITANCE, PSECURITY_DESCRIPTOR, PSID, TOKEN_QUERY,
        },
        Storage::FileSystem::{GetFileType, FILE_TYPE_DISK},
        System::Threading::{
            GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_DUP_HANDLE, PROCESS_QUERY_LIMITED_INFORMATION,
        },
        UI::WindowsAndMessaging::GetWindowThreadProcessId,
    },
};

use super::low_spawn::Started;

/// The AppContainer's name: one per user, made the first time it is needed.
const PROFILE: PCWSTR = w!("qlite.preview");
/// Environment variables a Viewer started here gets: the value of the inherited handle to
/// its file, and to the Helper's ready event.
const FILE_ENV: &str = "QLITE_FILE_HANDLE";
const READY_ENV: &str = "QLITE_READY_HANDLE";
/// Read and execute, for the exe and the DLLs beside it.
const READ_EXECUTE: u32 = 0x0012_00A9;

// ---------------------------------------------------------------------------------------------
// The Helper's part.

/// Set once a Viewer in the container fails to start (the exe or a DLL beside it can't be read
/// from the container): later previews open at low integrity, until the settings are read again.
static BROKEN: AtomicBool = AtomicBool::new(false);

/// Whether previews should still try the container.
pub fn usable() -> bool {
    !BROKEN.load(Ordering::Relaxed)
}

/// The settings were read again: try the container afresh.
pub fn reset() {
    BROKEN.store(false, Ordering::Relaxed);
}

/// A Viewer in the container ended with `code`. True (and the container is given up on) for
/// the codes Windows gives a process that couldn't load: access denied, DLL start failed.
pub fn note_exit(code: u32) -> bool {
    const STATUS_ACCESS_DENIED: u32 = 0xC000_0022;
    const STATUS_DLL_INIT_FAILED: u32 = 0xC000_0142;
    const STATUS_DLL_NOT_FOUND: u32 = 0xC000_0135;
    let failed = matches!(code, STATUS_ACCESS_DENIED | STATUS_DLL_INIT_FAILED | STATUS_DLL_NOT_FOUND);
    if failed {
        BROKEN.store(true, Ordering::Relaxed);
    }
    failed
}

/// The container's SID (owned bytes), made and given read access to the exe once per Helper.
/// About 15 ms the first time (the profile), then a few milliseconds a start for the grants;
/// [`prepare`] pays it off the hot path when the setting is on.
fn sid() -> Option<PSID> {
    static SID: OnceLock<Option<Vec<u8>>> = OnceLock::new();
    SID.get_or_init(|| {
        let sid = unsafe { make_sid() };
        match &sid {
            Ok(_) => grant_exe(),
            Err(e) => super::debug::emit(|| qlite::debug::Event::ContainerError { step: "profile", error: e }),
        }
        sid.ok()
    })
    .as_ref()
    .map(|b| PSID(b.as_ptr() as *mut c_void))
}

/// Makes the profile and SID now, on a thread of its own, so the first Space doesn't wait.
pub fn prepare() {
    std::thread::spawn(|| {
        let _ = sid();
    });
}

unsafe fn make_sid() -> Result<Vec<u8>, String> {
    let sid = match CreateAppContainerProfile(PROFILE, w!("qlite preview"), w!("Where qlite shows files in the AppContainer sandbox"), None) {
        Ok(sid) => sid,
        Err(e) if e.code() == HRESULT::from_win32(ERROR_ALREADY_EXISTS.0) => {
            DeriveAppContainerSidFromAppContainerName(PROFILE).map_err(|e| e.to_string())?
        }
        Err(e) => return Err(e.to_string()),
    };
    let len = GetLengthSid(sid);
    let mut bytes = vec![0u8; len as usize];
    let copied = CopySid(len, PSID(bytes.as_mut_ptr().cast()), sid);
    FreeSid(sid);
    copied.map_err(|e| e.to_string())?;
    Ok(bytes)
}

/// Lets AppContainers read and run the exe and the DLLs beside it (pdfium, the HTML renderer),
/// as Program Files already does: the entry is for ALL APPLICATION PACKAGES, the same one
/// Windows puts there. Not the container's own SID: with an entry for it on the exe, Windows
/// refused to start the low-integrity Viewers from that exe (0xC0000022), seen on David's PC.
/// Only these files are changed, each without inheritance; a grant that fails (a shared copy
/// the user can't change) is logged, and if the Viewer then can't start, [`note_exit`] falls
/// back.
fn grant_exe() {
    let Ok(exe) = std::env::current_exe() else { return };
    let mut files = vec![exe.clone()];
    if let Some(dir) = exe.parent() {
        if let Ok(entries) = std::fs::read_dir(dir) {
            files.extend(
                entries
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("dll")) && p.is_file()),
            );
        }
    }
    // S-1-15-2-1: ALL APPLICATION PACKAGES.
    let mut all = [0u8; 16];
    let mut len = all.len() as u32;
    let sid = PSID(all.as_mut_ptr().cast());
    if unsafe { CreateWellKnownSid(WinBuiltinAnyPackageSid, None, sid, &mut len) }.is_err() {
        return;
    }
    for file in files {
        if let Err(e) = unsafe { grant(&file, sid, READ_EXECUTE) } {
            let error = format!("{}: {e}", file.display());
            super::debug::emit(|| qlite::debug::Event::ContainerError { step: "grant", error: &error });
        }
    }
}

/// Adds an allow entry for `sid` with `mask` to the file `path` (no inheritance).
unsafe fn grant(path: &Path, sid: PSID, mask: u32) -> Result<(), String> {
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut sd = PSECURITY_DESCRIPTOR::default();
    let r = GetNamedSecurityInfoW(PCWSTR(wide.as_ptr()), SE_FILE_OBJECT, DACL_SECURITY_INFORMATION, None, None, Some(&mut dacl), None, &mut sd);
    if r != ERROR_SUCCESS {
        return Err(format!("read rights: {}", r.0));
    }
    let entry = EXPLICIT_ACCESS_W {
        grfAccessPermissions: mask,
        grfAccessMode: GRANT_ACCESS,
        grfInheritance: NO_INHERITANCE,
        Trustee: TRUSTEE_W {
            pMultipleTrustee: std::ptr::null_mut(),
            MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_WELL_KNOWN_GROUP,
            ptstrName: PWSTR(sid.0.cast()),
        },
    };
    let mut new: *mut ACL = std::ptr::null_mut();
    let r = SetEntriesInAclW(Some(&[entry]), Some(dacl), &mut new);
    if r != ERROR_SUCCESS {
        let _ = LocalFree(HLOCAL(sd.0));
        return Err(format!("add entry: {}", r.0));
    }
    let r = SetNamedSecurityInfoW(PCWSTR(wide.as_ptr()), SE_FILE_OBJECT, DACL_SECURITY_INFORMATION, PSID::default(), PSID::default(), Some(new), None);
    let _ = LocalFree(HLOCAL(new.cast()));
    let _ = LocalFree(HLOCAL(sd.0));
    if r != ERROR_SUCCESS {
        return Err(format!("write rights: {}", r.0));
    }
    Ok(())
}

/// Opens `path` to read, sharing it as `File::open` does (others may still write, rename or
/// delete it).
fn open_shared(path: &Path) -> io::Result<File> {
    File::open(path)
}

/// Starts `exe args` in the container to show `path`, with the text of the settings (`env`
/// already holds them), the debug log handle `log`, and the Helper's `ready` event. None when
/// `path` can't be opened here (a folder, gone, no access) or the container can't be made:
/// the caller starts a Viewer at low integrity instead.
pub fn start(
    exe: &Path,
    args: &[&std::ffi::OsStr],
    env: &[(&str, &std::ffi::OsStr)],
    path: &Path,
    log: Option<HANDLE>,
    ready: Option<HANDLE>,
) -> Option<Result<Started, String>> {
    let sid = sid()?;
    let file = open_shared(path).ok()?;
    let file = HANDLE(file.into_raw_handle());
    let ready = ready.and_then(inheritable_copy);
    unsafe {
        let _ = SetHandleInformation(file, HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT);
    }
    let file_value = (file.0 as usize).to_string();
    let ready_value = ready.map(|h| (h.0 as usize).to_string());
    let mut env: Vec<(&str, &std::ffi::OsStr)> = env.to_vec();
    env.push((FILE_ENV, std::ffi::OsStr::new(&file_value)));
    if let Some(v) = &ready_value {
        env.push((READY_ENV, std::ffi::OsStr::new(v)));
    }
    let mut inherit = vec![file];
    inherit.extend(log);
    inherit.extend(ready);
    let started = super::low_spawn::start_in_container(sid, exe, args, &env, &inherit);
    unsafe {
        let _ = CloseHandle(file);
        if let Some(r) = ready {
            let _ = CloseHandle(r);
        }
    }
    Some(started)
}

/// An inheritable copy of `h`, to pass to one child.
fn inheritable_copy(h: HANDLE) -> Option<HANDLE> {
    let mut copy = HANDLE::default();
    unsafe {
        let me = GetCurrentProcess();
        DuplicateHandle(me, h, me, &mut copy, 0, true, DUPLICATE_SAME_ACCESS).ok()?;
    }
    Some(copy)
}

/// Whether the process `pid` runs in an AppContainer. A few microseconds.
pub fn is_contained(pid: u32) -> bool {
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return false };
        let contained = token_is_container(process);
        let _ = CloseHandle(process);
        contained
    }
}

unsafe fn token_is_container(process: HANDLE) -> bool {
    let mut token = HANDLE::default();
    if OpenProcessToken(process, TOKEN_QUERY, &mut token).is_err() {
        return false;
    }
    let mut v = 0u32;
    let mut len = 0u32;
    let r = GetTokenInformation(token, TokenIsAppContainer, Some(std::ptr::from_mut(&mut v).cast()), 4, &mut len);
    let _ = CloseHandle(token);
    r.is_ok() && v != 0
}

/// Whether the Viewer behind `hwnd` runs in an AppContainer.
pub fn is_contained_window(hwnd: HWND) -> bool {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid != 0 && pid != std::process::id() && is_contained(pid)
}

/// Before a path message to the Viewer behind `hwnd`: if it runs in an AppContainer, opens
/// `path` (or, in such a Viewer, takes it from the handles given) and copies the handle into
/// it. False only when it is in a container and the file couldn't be given; the path message
/// then fails there the way a missing file does.
pub fn give_file(hwnd: HWND, path: &Path) -> bool {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid == 0 || pid == std::process::id() {
        return true;
    }
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_DUP_HANDLE, false, pid) else {
            return true;
        };
        let given = if token_is_container(process) { give_to(process, hwnd, path) } else { true };
        let _ = CloseHandle(process);
        given
    }
}

unsafe fn give_to(process: HANDLE, hwnd: HWND, path: &Path) -> bool {
    let Ok(file) = file_access::open(path) else { return false };
    let mut theirs = HANDLE::default();
    if DuplicateHandle(GetCurrentProcess(), HANDLE(file.file().as_raw_handle()), process, &mut theirs, 0, false, DUPLICATE_SAME_ACCESS).is_err() {
        return false;
    }
    let data = qlite::handover::give_file_message(theirs.0 as isize, path);
    if super::instance::send(hwnd, qlite::handover::GIVE_FILE, Some(Path::new(&data))) {
        return true;
    }
    // Not taken: close the copy in the Viewer rather than leave it open there.
    let mut none = HANDLE::default();
    let _ = DuplicateHandle(process, theirs, HANDLE::default(), &mut none, 0, false, DUPLICATE_CLOSE_SOURCE);
    false
}

/// Whether a Viewer in the container holds `name` (a `Local\` mutex): such a Viewer makes its
/// named objects in the container's own namespace, which a normal process reaches by this
/// longer name.
pub fn held_in_container(local_name: &str) -> bool {
    // Nothing to find until a Viewer has started in the container.
    if !CONTAINER_STARTED.load(Ordering::Relaxed) {
        return false;
    }
    static PREFIX: OnceLock<Option<String>> = OnceLock::new();
    let prefix = PREFIX.get_or_init(|| {
        let sid = sid()?;
        let mut buf = vec![0u16; 512];
        let mut len = 0u32;
        unsafe { GetAppContainerNamedObjectPath(None, sid, Some(&mut buf), &mut len) }.ok()?;
        let n = (len as usize).saturating_sub(1).min(buf.len());
        Some(String::from_utf16_lossy(&buf[..n]))
    });
    let Some(prefix) = prefix else { return false };
    let bare = local_name.strip_prefix("Local\\").unwrap_or(local_name);
    super::instance::held(&format!("{prefix}\\{bare}"))
}

/// Set when the Helper first starts a Viewer in the container.
static CONTAINER_STARTED: AtomicBool = AtomicBool::new(false);

/// The Helper started a Viewer in the container.
pub fn note_started() {
    CONTAINER_STARTED.store(true, Ordering::Relaxed);
}

// ---------------------------------------------------------------------------------------------
// The Viewer's part.

/// The files this Viewer was given, newest last.
static GIVEN: Mutex<Vec<(PathBuf, File)>> = Mutex::new(Vec::new());
/// How many given files are kept: the one shown, a pinned window's, and a few just handed.
const MAX_GIVEN: usize = 6;
/// Set when this Viewer runs in an AppContainer and opens files through [`GIVEN`].
static ACTIVE: AtomicBool = AtomicBool::new(false);

/// Whether this Viewer runs in an AppContainer.
pub fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

/// At the start of a Viewer: if the Helper started it in an AppContainer, takes the file it
/// was given for `file` and installs the opener. Before anything reads a file or the settings.
pub fn viewer_init(file: &Path) {
    let Some(handle) = take_env_handle(FILE_ENV) else { return };
    if !unsafe { token_is_container(GetCurrentProcess()) } {
        // Not in a container after all: open files by name as usual.
        drop(unsafe { File::from_raw_handle(handle.0) });
        return;
    }
    if unsafe { GetFileType(handle) } == FILE_TYPE_DISK {
        keep(file.to_path_buf(), unsafe { File::from_raw_handle(handle.0) });
    }
    ACTIVE.store(true, Ordering::Relaxed);
    file_access::set_opener(open_given);
}

/// The ready event's handle the Helper gave this Viewer, if any.
pub fn ready_handle() -> Option<HANDLE> {
    take_env_handle(READY_ENV)
}

/// The handle named by the variable `name`, which is then cleared so no process this one
/// starts sees it.
fn take_env_handle(name: &str) -> Option<HANDLE> {
    let value = std::env::var(name).ok()?;
    std::env::remove_var(name);
    let raw = value.parse::<usize>().ok().filter(|&h| h != 0 && h % 4 == 0)?;
    Some(HANDLE(raw as *mut c_void))
}

fn keep(path: PathBuf, file: File) {
    let mut given = GIVEN.lock().unwrap_or_else(|p| p.into_inner());
    given.retain(|(p, _)| !same(p, &path));
    if given.len() >= MAX_GIVEN {
        given.remove(0);
    }
    given.push((path, file));
}

fn same(a: &Path, b: &Path) -> bool {
    a == b || a.as_os_str().to_string_lossy().to_lowercase() == b.as_os_str().to_string_lossy().to_lowercase()
}

/// A `GIVE_FILE` message reached this Viewer: keep the handle for the path message that follows.
/// Only a handle to a file on a disk is kept, and only in a container Viewer.
pub fn take(data: &str) -> bool {
    let Some((handle, path)) = qlite::handover::parse_give_file(data) else { return false };
    if !active() {
        return false;
    }
    let handle = HANDLE(handle as *mut c_void);
    if unsafe { GetFileType(handle) } != FILE_TYPE_DISK {
        return false;
    }
    keep(path, unsafe { File::from_raw_handle(handle.0) });
    true
}

/// The opener for `file_access` in a container Viewer: a copy of a given handle; or,
/// for a file the container may read by name (one in Program Files), the file itself.
fn open_given(path: &Path, want: Want) -> io::Result<File> {
    if want == Want::Folder {
        return Err(io::Error::from(io::ErrorKind::Unsupported));
    }
    let found = {
        let given = GIVEN.lock().unwrap_or_else(|p| p.into_inner());
        given.iter().rev().find(|(p, _)| same(p, path)).map(|(_, f)| f.try_clone())
    };
    // A copy shares its position with the others; `file_access` reads it at offsets.
    match found {
        Some(copy) => copy,
        None => File::open(path),
    }
}
