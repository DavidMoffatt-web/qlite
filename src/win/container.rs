//! Previews in an AppContainer (`[security] container`, on by default).
//!
//! A sandboxed Viewer runs at low integrity, which still lets it read the user's files, use the
//! network and end the user's programs. One started in an AppContainer with no capabilities
//! can't: it opens nothing of the user's by name. So whoever hands it a file opens the file
//! and copies the handle in: the Helper when it starts one (an inherited handle), and before
//! each path message to a running one ([`give_file`], `handover::GIVE_FILE`). Documents read
//! through `documents::file_access`, whose broker here ([`Contained`], installed by
//! [`viewer_init`]) looks the path up among the handles given.
//!
//! Anything else a reader needs (files beside it, its folder, linked pictures) it asks the
//! Helper's broker for. Which kind of Viewer to start is `qlite::launch::plan`'s choice.
//! The settings arrive as text, and the ready event as an inherited handle, since the
//! container can't open the user's settings file or the Helper's named event either.

use std::{
    ffi::c_void,
    fs::File,
    io,
    os::windows::{
        ffi::OsStrExt,
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, IntoRawHandle},
    },
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        Arc, Mutex, OnceLock,
    },
};

use qlite::{
    documents::{
        file_access::{self, open_shared, Allow, Broker, Entries, FolderEntry, Want},
        linked::{Check, Target, Trusted},
    },
    handover::{self, FileKind, FileRequest},
};
use windows::{
    core::{w, HRESULT, PCWSTR, PWSTR},
    Win32::{
        Foundation::{
            CloseHandle, DuplicateHandle, LocalFree, LPARAM, WPARAM, BOOL, SetHandleInformation, DUPLICATE_CLOSE_SOURCE,
            DUPLICATE_SAME_ACCESS, ERROR_ALREADY_EXISTS, ERROR_SUCCESS, HANDLE, HANDLE_FLAG_INHERIT, HLOCAL, HWND,
        },
        Security::{
            Authorization::{
                ConvertSidToStringSidW, GetNamedSecurityInfoW, SetEntriesInAclW, SetNamedSecurityInfoW, EXPLICIT_ACCESS_W, GRANT_ACCESS, NO_MULTIPLE_TRUSTEE,
                SE_FILE_OBJECT, TRUSTEE_IS_SID, TRUSTEE_IS_WELL_KNOWN_GROUP, TRUSTEE_W,
            },
            CopySid, CreateWellKnownSid, FreeSid, WinBuiltinAnyPackageSid, GetLengthSid, GetTokenInformation,
            Isolation::{CreateAppContainerProfile, GetAppContainerFolderPath, DeriveAppContainerSidFromAppContainerName, GetAppContainerNamedObjectPath},
            TokenIsAppContainer, ACL, DACL_SECURITY_INFORMATION, NO_INHERITANCE, PSECURITY_DESCRIPTOR, PSID, TOKEN_QUERY,
        },
        Storage::FileSystem::{
            FileAttributeTagInfo, FileFullDirectoryInfo, FileFullDirectoryRestartInfo, GetFileInformationByHandleEx, GetFileType,
            GetFinalPathNameByHandleW, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TAG_INFO,
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_FULL_DIR_INFO, FILE_NAME_NORMALIZED, FILE_READ_ATTRIBUTES, FILE_TYPE_DISK,
            GETFINALPATHNAMEBYHANDLE_FLAGS, VOLUME_NAME_DOS, VOLUME_NAME_NONE,
        },
        System::{
            Com::CoTaskMemFree,
            Threading::{GetCurrentProcess, GetCurrentThreadId, OpenProcess, OpenProcessToken, PROCESS_DUP_HANDLE, PROCESS_QUERY_LIMITED_INFORMATION},
        },
        UI::WindowsAndMessaging::{
            EnumThreadWindows, GetWindowThreadProcessId, MessageBoxW, PostMessageW, IDNO, IDYES, MB_DEFBUTTON2, MB_ICONWARNING, MB_SETFOREGROUND,
            MB_TOPMOST, MB_YESNO, WM_COMMAND,
        },
    },
};

use qlite::launch::{Handle, Launch, Reason};

use super::low_spawn::Started;

/// The AppContainer's name: one per user, made the first time it is needed.
const PROFILE: PCWSTR = w!("qlite.preview");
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

/// A Viewer couldn't be started in the container: later previews open at low integrity, until
/// the settings are read again.
pub fn give_up() {
    BROKEN.store(true, Ordering::Relaxed);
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

/// Lets AppContainers read and run the exe and pdfium.dll beside it, as Program Files already
/// does: the entry is for ALL APPLICATION PACKAGES, the same one Windows puts there. Not the
/// container's own SID: with an entry for it on the exe, Windows refused to start the
/// low-integrity Viewers from that exe (0xC0000022), seen on David's PC. Only these two files,
/// by name, each without inheritance (never other DLLs that happen to sit beside a copy in
/// Downloads); a grant that fails (a shared copy the user can't change) is logged, and if the
/// Viewer then can't start, [`note_exit`] falls back.
fn grant_exe() {
    let Ok(exe) = std::env::current_exe() else { return };
    let mut files = vec![exe.clone()];
    if let Some(dir) = exe.parent() {
        let pdfium = dir.join("pdfium.dll");
        if pdfium.is_file() {
            files.push(pdfium);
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


/// The container's own temporary folder (`...\Packages\qlite.preview\AC\Temp`), the one place
/// in the user's profile it may write: a Viewer there copies an archive's file or an email's
/// attachment out to it, as a low-integrity one does to LocalLow.
pub fn temp_folder() -> Option<PathBuf> {
    static TEMP: OnceLock<Option<PathBuf>> = OnceLock::new();
    TEMP.get_or_init(|| unsafe {
        let sid = sid()?;
        let mut text = PWSTR::null();
        ConvertSidToStringSidW(sid, &mut text).ok()?;
        let folder = GetAppContainerFolderPath(PCWSTR(text.0));
        let _ = LocalFree(HLOCAL(text.0.cast()));
        let folder = folder.ok()?;
        let path = folder.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(folder.0 as *const c_void));
        Some(path?.join("Temp"))
    })
    .clone()
}

/// TEMP and TMP for a process in the container: its own temporary folder.
fn with_temp<'a>(env: &[(&'a str, &'a std::ffi::OsStr)], temp: &'a Option<PathBuf>) -> Vec<(&'a str, &'a std::ffi::OsStr)> {
    let mut env = env.to_vec();
    if let Some(t) = temp {
        env.push(("TEMP", t.as_os_str()));
        env.push(("TMP", t.as_os_str()));
    }
    env
}

/// Starts `exe args` in the container to show `path`, with `launch` (which already holds the
/// settings' text and the log handle; the file and ready handles are added here) and the
/// Helper's `ready` event. On failure, why, for the caller's fallback to low integrity:
/// [`Reason::SettingsNotPassed`], or [`Reason::ContainerStartFailed`] when the container can't
/// be made or the process not started.
/// A `path` that can't be opened here (gone, no access) still gets a Viewer in the container,
/// with no file: it says why, and a file that appears meanwhile is never read by a Viewer
/// outside it (one at low integrity could open no more than the Helper anyway).
pub fn start(
    exe: &Path,
    args: &[&std::ffi::OsStr],
    mut launch: Launch,
    path: &Path,
    log: Option<HANDLE>,
    ready: Option<HANDLE>,
) -> Result<Started, (Reason, String)> {
    let sid = sid().ok_or((Reason::ContainerStartFailed, "no AppContainer profile".to_string()))?;
    let file = open_shared(path).ok().map(|f| HANDLE(f.into_raw_handle()));
    let ready = ready.and_then(inheritable_copy);
    launch.file = file.map(|h| h.0 as usize);
    launch.ready = ready.map(|h| h.0 as usize);
    let close = || unsafe {
        if let Some(f) = file {
            let _ = CloseHandle(f);
        }
        if let Some(r) = ready {
            let _ = CloseHandle(r);
        }
    };
    let Some(value) = launch.encode() else {
        close();
        return Err((Reason::SettingsNotPassed, format!("{} UTF-16 units at most", qlite::launch::MAX_LEN)));
    };
    if let Some(f) = file {
        unsafe {
            let _ = SetHandleInformation(f, HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT);
        }
        note_given(path);
    }
    let temp = temp_folder();
    let mut env = with_temp(&[], &temp);
    env.push((qlite::launch::ENV, value.as_os_str()));
    let mut inherit: Vec<HANDLE> = file.into_iter().collect();
    inherit.extend(log);
    inherit.extend(ready);
    let started = super::low_spawn::start_in_container(sid, exe, args, &env, None, &inherit);
    close();
    started.map_err(|e| (Reason::ContainerStartFailed, e))
}

/// Starts a photo decoder in the container on the pipe ends `std`, for a Viewer there. It gets
/// the photo on the pipe, never a path.
pub fn start_decoder(exe: &Path, args: &[&std::ffi::OsStr], env: &[(&str, &std::ffi::OsStr)], std: (HANDLE, HANDLE)) -> Result<Started, String> {
    let sid = sid().ok_or("no AppContainer")?;
    let temp = temp_folder();
    super::low_spawn::start_in_container(sid, exe, args, &with_temp(env, &temp), Some(std), &[])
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

/// Whether the process open in `process` runs in an AppContainer.
pub fn is_contained_process(process: HANDLE) -> bool {
    unsafe { token_is_container(process) }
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

/// [`give_file`] for a Viewer `pid` already known to run in the container (the Helper records
/// the kind of each Viewer it starts). False when the file couldn't be given.
pub fn give_file_to(pid: u32, hwnd: HWND, path: &Path) -> bool {
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_DUP_HANDLE, false, pid) else { return false };
        let given = give_to(process, hwnd, path);
        let _ = CloseHandle(process);
        given
    }
}

unsafe fn give_to(process: HANDLE, hwnd: HWND, path: &Path) -> bool {
    let file = file_access::open_to_pass(path);
    let Ok(file) = file else { return false };
    note_given(path);
    let mut theirs = HANDLE::default();
    if DuplicateHandle(GetCurrentProcess(), HANDLE(file.as_raw_handle()), process, &mut theirs, 0, false, DUPLICATE_SAME_ACCESS).is_err() {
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
// The broker's part: files for Viewers in the container (`handover::FILE_REQUEST`), served on
// the broker's thread. A request names an *anchor*, a handle the Viewer holds; the Helper reads
// where that file really is from the handle, so a Viewer reaches only what lies beside a file
// it was given (see `handover::FileKind` for each kind's rule).

/// Paths given to a Viewer in the container from this process, lower case, newest last: a
/// pinned window's file may be asked for again by name after an editor replaced it (its old
/// handle then points at the old file).
static GIVEN_BY_US: Mutex<Vec<String>> = Mutex::new(Vec::new());
const MAX_GIVEN_BY_US: usize = 32;

fn note_given(path: &Path) {
    let key = path.to_string_lossy().to_lowercase();
    let mut given = GIVEN_BY_US.lock().unwrap_or_else(|p| p.into_inner());
    given.retain(|p| *p != key);
    if given.len() >= MAX_GIVEN_BY_US {
        given.remove(0);
    }
    given.push(key);
}

fn given_by_us(path: &Path) -> bool {
    let key = path.to_string_lossy().to_lowercase();
    GIVEN_BY_US.lock().unwrap_or_else(|p| p.into_inner()).contains(&key)
}

/// `[security] trusted_servers`, as the Helper last read it, for pictures on servers.
static TRUSTED: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Servers the user allowed for one file (lower-case real path), in the Helper's own window.
static ALLOWED: Mutex<Vec<(String, Vec<String>)>> = Mutex::new(Vec::new());

/// The Helper read the settings.
pub fn set_trusted(servers: Vec<String>) {
    *TRUSTED.lock().unwrap_or_else(|p| p.into_inner()) = servers;
}

/// Serves a [`FileRequest`]: the handle's value in the Viewer, or None (refused, or the file
/// isn't there). Only for a Viewer in the container running this exe.
pub fn serve(r: &FileRequest) -> Option<isize> {
    unsafe {
        let viewer = OpenProcess(PROCESS_DUP_HANDLE | PROCESS_QUERY_LIMITED_INFORMATION, false, r.pid).ok()?;
        let out = (|| {
            if r.pid == std::process::id() || !token_is_container(viewer) || !super::instance::same_exe(viewer) {
                return None;
            }
            let anchor = if r.anchor != 0 { take_anchor(viewer, r.anchor) } else { None };
            if r.kind == FileKind::AllowServers {
                let (_, from) = anchor?;
                let (ask, servers) = handover::parse_allow_servers(&r.text)?;
                return ask_user(r.pid, ask, from, servers);
            }
            let file = pick(r.kind, anchor.as_ref(), Path::new(&r.text))?;
            let mut theirs = HANDLE::default();
            DuplicateHandle(GetCurrentProcess(), HANDLE(file.as_raw_handle()), viewer, &mut theirs, 0, false, DUPLICATE_SAME_ACCESS).ok()?;
            Some(theirs.0 as isize)
        })();
        let _ = CloseHandle(viewer);
        out
    }
}

/// The anchor: a copy of handle `value` from the Viewer, if it is a file or folder on a disk,
/// and where that file really is.
unsafe fn take_anchor(viewer: HANDLE, value: isize) -> Option<(File, PathBuf)> {
    let mut ours = HANDLE::default();
    DuplicateHandle(viewer, HANDLE(value as *mut c_void), GetCurrentProcess(), &mut ours, 0, false, DUPLICATE_SAME_ACCESS).ok()?;
    let file = File::from_raw_handle(ours.0);
    if GetFileType(ours) != FILE_TYPE_DISK {
        return None;
    }
    let path = final_path(&file)?;
    Some((file, path))
}

/// Where the file open in `file` really is, as a plain path (`C:\...` or `\\server\share\...`).
fn final_path(file: &File) -> Option<PathBuf> {
    let mut buf = vec![0u16; 1024];
    let flags = GETFINALPATHNAMEBYHANDLE_FLAGS(FILE_NAME_NORMALIZED.0 | VOLUME_NAME_DOS.0);
    let n = unsafe { GetFinalPathNameByHandleW(HANDLE(file.as_raw_handle()), &mut buf, flags) } as usize;
    if n == 0 || n >= buf.len() {
        return None;
    }
    Some(PathBuf::from(plain(&String::from_utf16_lossy(&buf[..n]))))
}

/// The handle's path without its volume (`\\Users\\x\\a.txt`): what an AppContainer can
/// still learn where the volume's DOS name needs the mount manager, which it may not ask.
fn path_on_volume(file: &File) -> Option<PathBuf> {
    let mut buf = vec![0u16; 32768];
    let flags = GETFINALPATHNAMEBYHANDLE_FLAGS(FILE_NAME_NORMALIZED.0 | VOLUME_NAME_NONE.0);
    let n = unsafe { GetFinalPathNameByHandleW(HANDLE(file.as_raw_handle()), &mut buf, flags) } as usize;
    (n != 0 && n < buf.len()).then(|| PathBuf::from(String::from_utf16_lossy(&buf[..n])))
}

/// `\\?\C:\x` as `C:\x`, `\\?\UNC\server\x` as `\\server\x`.
fn plain(path: &str) -> String {
    match path.strip_prefix(r"\\?\UNC\") {
        Some(rest) => format!(r"\\{rest}"),
        None => path.strip_prefix(r"\\?\").unwrap_or(path).to_string(),
    }
}

/// The file the Viewer may have for request `kind` of `path`, opened; None if it may not.
fn pick(kind: FileKind, anchor: Option<&(File, PathBuf)>, path: &Path) -> Option<File> {
    match kind {
        FileKind::File => {
            if given_by_us(path) {
                return open_shared(path).ok();
            }
            let (_, real) = anchor?;
            let (dir, own) = (real.parent()?, real.file_name()?.to_str()?);
            // Only the name is taken from the request: the folder is always the anchor's.
            let name = path.file_name()?.to_str()?;
            let zone = format!("{own}{}", qlite::copy_out::ZONE_STREAM);
            let beside = name.eq_ignore_ascii_case(own) || name.eq_ignore_ascii_case(&zone) || qlite::documents::program::hash::is_sums_file(own, name);
            if !beside {
                return None;
            }
            open_beside(&dir.join(name))
        }
        FileKind::Folder => {
            if given_by_us(path) {
                return open_shared(path).ok();
            }
            let (file, real) = anchor?;
            let folder = if file.metadata().ok()?.is_dir() { real.as_path() } else { real.parent()? };
            // Only ever that folder, and only when it is the one asked for (by its name: the
            // Viewer may reach it by another path, a mapped drive say).
            let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().to_lowercase());
            if name(folder).is_none() || name(folder) != name(path) {
                return None;
            }
            open_shared(folder).ok()
        }
        // One question where a file and then a folder would be two waits.
        FileKind::Any => pick(FileKind::File, anchor, path).or_else(|| pick(FileKind::Folder, anchor, path)),
        FileKind::Picture => {
            let (_, from) = anchor?;
            if !links_pictures(from) || !is_picture(path) {
                return None;
            }
            let trusted = Trusted { servers: TRUSTED.lock().unwrap_or_else(|p| p.into_inner()).clone(), this_file: allowed_for(from) };
            match Check::for_file(from, trusted).resolve(&path.to_string_lossy()) {
                Target::Open(real) if is_picture(&real) => File::open(real).ok(),
                _ => None,
            }
        }
        FileKind::AllowServers => None,
    }
}

/// Opens a file beside an anchor, refusing a symbolic link or junction (it could lead to
/// another computer, which Windows would sign in to). Other reparse points, like OneDrive's,
/// are files.
fn open_beside(path: &Path) -> Option<File> {
    const NAME_SURROGATE: u32 = 0x2000_0000;
    let probe = std::fs::OpenOptions::new().access_mode(FILE_READ_ATTRIBUTES.0).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0).open(path).ok()?;
    let mut tag = FILE_ATTRIBUTE_TAG_INFO::default();
    let size = std::mem::size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32;
    unsafe { GetFileInformationByHandleEx(HANDLE(probe.as_raw_handle()), FileAttributeTagInfo, std::ptr::from_mut(&mut tag).cast(), size) }.ok()?;
    if tag.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 && tag.ReparseTag & NAME_SURROGATE != 0 {
        return None;
    }
    drop(probe);
    File::open(path).ok()
}

/// Whether the file at `path` is a document that links pictures by path.
fn links_pictures(path: &Path) -> bool {
    let ext = qlite::documents::extension(path);
    qlite::documents::markdown::EXTENSIONS.contains(&ext.as_str()) || matches!(ext.as_str(), "svg" | "ipynb")
}

/// Whether `path` names a picture, by its extension.
fn is_picture(path: &Path) -> bool {
    let ext = qlite::documents::extension(path);
    qlite::documents::image::EXTENSIONS.contains(&ext.as_str()) || ext == "svg"
}

fn allowed_for(from: &Path) -> Vec<String> {
    let key = from.to_string_lossy().to_lowercase();
    ALLOWED.lock().unwrap_or_else(|p| p.into_inner()).iter().filter(|(k, _)| *k == key).flat_map(|(_, s)| s.clone()).collect()
}

/// A "Load the pictures?" box the Helper has open for a Viewer.
struct OpenAsk {
    pid: u32,
    /// The box's thread, 0 until it has started.
    thread: Arc<AtomicU32>,
    /// The Viewer moved on to another file: the answer is no, and isn't sent.
    dismissed: Arc<AtomicBool>,
}

static OPEN_ASKS: Mutex<Vec<OpenAsk>> = Mutex::new(Vec::new());

/// Whether the document in `from` may load pictures from `servers` (`\\a`), for Viewer `pid`'s
/// question `ask`: 1 if the user said yes before, None for never (a file from the Internet,
/// or one that links no pictures), or [`handover::ASKING`]: the user is asked in the Helper's
/// own message box, on a thread of its own, and the answer goes to the Viewer's windows as
/// [`handover::SERVERS_ANSWERED`]. The Viewer doesn't wait: it keeps answering, so a hand-over
/// while the box is up shows the next file instead of ending it as stuck.
fn ask_user(pid: u32, ask: u32, from: PathBuf, servers: Vec<String>) -> Option<isize> {
    let servers: Vec<String> = servers.iter().map(|s| s.to_ascii_lowercase()).collect();
    let have = allowed_for(&from);
    if servers.iter().all(|s| have.contains(s)) {
        return Some(1);
    }
    if !links_pictures(&from) || qlite::documents::linked::from_internet(&from) {
        return None;
    }
    let (thread, dismissed) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicBool::new(false)));
    let mine = thread.clone();
    let entry = OpenAsk { pid, thread: thread.clone(), dismissed: dismissed.clone() };
    OPEN_ASKS.lock().unwrap_or_else(|p| p.into_inner()).push(entry);
    let started = std::thread::Builder::new().name("ask-servers".into()).spawn(move || {
        thread.store(unsafe { GetCurrentThreadId() }, Ordering::SeqCst);
        let yes = !dismissed.load(Ordering::SeqCst) && box_says_yes(&from, &servers) && !dismissed.load(Ordering::SeqCst);
        if yes {
            ALLOWED.lock().unwrap_or_else(|p| p.into_inner()).push((from.to_string_lossy().to_lowercase(), servers));
        }
        OPEN_ASKS.lock().unwrap_or_else(|p| p.into_inner()).retain(|a| !Arc::ptr_eq(&a.thread, &thread));
        if !dismissed.load(Ordering::SeqCst) {
            tell_viewer(pid, &handover::servers_answer(ask, yes));
        }
    });
    if started.is_err() {
        OPEN_ASKS.lock().unwrap_or_else(|p| p.into_inner()).retain(|a| !Arc::ptr_eq(&a.thread, &mine));
        return None;
    }
    Some(handover::ASKING as isize)
}

/// The message box itself: true if the user said yes.
fn box_says_yes(from: &Path, servers: &[String]) -> bool {
    let names = servers.join(", ");
    let file = from.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let text = format!(
        "Load the pictures {file} links to on {names}?\n\nLoad only if you trust {names} and whoever sent you this file. \
         Windows will sign in to that computer as you, handing it your Windows sign-in."
    );
    let text: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
    let style = MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2 | MB_TOPMOST | MB_SETFOREGROUND;
    unsafe { MessageBoxW(None, PCWSTR(text.as_ptr()), w!("qlite"), style) == IDYES }
}

/// Sends `data` as [`handover::SERVERS_ANSWERED`] to every Preview window of Viewer `pid`
/// (the one that asked may have been pinned since).
fn tell_viewer(pid: u32, data: &str) {
    for hwnd in super::instance::preview_windows() {
        let mut owner = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut owner)) };
        if owner == pid {
            super::instance::send(hwnd, handover::SERVERS_ANSWERED, Some(Path::new(data)));
        }
    }
}

/// Viewer `pid` was handed another file: any "Load the pictures?" box open for it closes as
/// no, since the file it asks about is no longer shown there.
pub fn dismiss_asks(pid: u32) {
    let threads: Vec<u32> = {
        let asks = OPEN_ASKS.lock().unwrap_or_else(|p| p.into_inner());
        asks.iter()
            .filter(|a| a.pid == pid)
            .map(|a| {
                a.dismissed.store(true, Ordering::SeqCst);
                a.thread.load(Ordering::SeqCst)
            })
            .collect()
    };
    unsafe extern "system" fn press_no(hwnd: HWND, _: LPARAM) -> BOOL {
        // The box's only window on its thread: No ends it.
        let _ = unsafe { PostMessageW(hwnd, WM_COMMAND, WPARAM(IDNO.0 as usize), LPARAM(0)) };
        BOOL(1)
    }
    for thread in threads.into_iter().filter(|&t| t != 0) {
        unsafe {
            let _ = EnumThreadWindows(thread, Some(press_no), LPARAM(0));
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The Viewer's part.

/// The files this Viewer was given, newest last.
static GIVEN: Mutex<Vec<(PathBuf, File)>> = Mutex::new(Vec::new());
/// How many given files are kept: the one shown, a pinned window's, and a few just handed.
const MAX_GIVEN: usize = 6;
/// Whether this Viewer runs in an AppContainer: then it reaches files only through
/// [`Contained`], the file access [`viewer_init`] installs, which opens nothing by name.
pub fn active() -> bool {
    !file_access::by_name()
}

/// At the start of a Viewer: if the Helper started it in an AppContainer, takes the file it
/// was given for `file` (none when the Helper couldn't open it: the Viewer then says why) and
/// installs the broker. Before anything reads a file or the settings.
pub fn viewer_init(file: &Path) {
    let handle = given_handle(Handle::File);
    // The Helper passes the settings' text only to a Viewer it starts in the container.
    if handle.is_none() && qlite::launch::given().settings_text.is_none() {
        return;
    }
    if !unsafe { token_is_container(GetCurrentProcess()) } {
        // Not in a container after all: open files by name as usual.
        if let Some(h) = handle {
            drop(unsafe { File::from_raw_handle(h.0) });
        }
        return;
    }
    if let Some(h) = handle.filter(|h| unsafe { GetFileType(*h) } == FILE_TYPE_DISK) {
        keep(file.to_path_buf(), unsafe { File::from_raw_handle(h.0) });
    }
    file_access::set_broker(Box::new(Contained));
}

/// The ready event's handle the Helper gave this Viewer, if any.
pub fn ready_handle() -> Option<HANDLE> {
    given_handle(Handle::Ready)
}

/// The handle the Helper gave this Viewer for `which`, once.
fn given_handle(which: Handle) -> Option<HANDLE> {
    qlite::launch::take_handle(which).map(|raw| HANDLE(raw as *mut c_void))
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
/// Only in a container Viewer, and only a handle that is new here (one this Viewer already
/// keeps would then be closed twice), to a file on a disk with the name `path` gives.
pub fn take(data: &str) -> bool {
    let Some((value, path)) = qlite::handover::parse_give_file(data) else { return false };
    if !active() {
        return false;
    }
    let handle = HANDLE(value as *mut c_void);
    let refused = |why: &str| {
        let error = format!("{why}: {}", path.display());
        super::debug::emit(|| qlite::debug::Event::ContainerError { step: "take", error: &error });
        false
    };
    let mine = GIVEN.lock().unwrap_or_else(|p| p.into_inner()).iter().any(|(_, f)| f.as_raw_handle() == handle.0);
    if mine {
        return refused("handle already kept");
    }
    if unsafe { GetFileType(handle) } != FILE_TYPE_DISK {
        return refused("not a disk file");
    }
    // Ours from here: closed on drop if it isn't the file named. The path may reach the file
    // another way (a mapped drive, a link), which can't be looked up from in here, so the names
    // must agree.
    let file = unsafe { File::from_raw_handle(handle.0) };
    let Some(real) = final_path(&file).or_else(|| path_on_volume(&file)) else { return refused("no name for the handle") };
    let named = real.file_name().zip(path.file_name()).is_some_and(|(a, b)| a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy()));
    if !same(&real, &path) && !named {
        return refused("names differ");
    }
    keep(path, file);
    true
}

/// A copy of the handle given for `path`, if there is one.
fn given(path: &Path) -> Option<File> {
    let given = GIVEN.lock().unwrap_or_else(|p| p.into_inner());
    given.iter().rev().find(|(p, _)| same(p, path)).and_then(|(_, f)| f.try_clone().ok())
}

/// A copy of the given handle best placed to vouch for `path`: the file (or folder) itself,
/// else one directly inside `path` (a folder to watch), else one beside it; else the newest.
fn anchor_near(path: &Path) -> Option<File> {
    let given = GIVEN.lock().unwrap_or_else(|p| p.into_inner());
    let parent = path.parent();
    let itself = given.iter().rev().find(|(p, _)| same(p, path));
    let inside = || given.iter().rev().find(|(p, _)| p.parent().is_some_and(|d| same(d, path)));
    let beside = || given.iter().rev().find(|(p, _)| p.parent().zip(parent).is_some_and(|(a, b)| same(a, b)));
    itself.or_else(inside).or_else(beside).or(given.last()).and_then(|(_, f)| f.try_clone().ok())
}

/// File access in a container Viewer: the handles it was given, and the Helper, which opens
/// what it may for it and asks the user about other computers.
struct Contained;

impl Broker for Contained {
    fn by_name(&self) -> bool {
        false
    }

    fn open(&self, path: &Path, want: Want<'_>) -> io::Result<File> {
        open_given(path, want)
    }

    fn list(&self, path: &Path) -> io::Result<Entries> {
        list_folder(open_given(path, Want::Folder)?)
    }

    fn asks_user(&self) -> bool {
        true
    }

    fn allow_servers(&self, from: &Path, servers: &[String]) -> Allow {
        allow_servers(from, servers)
    }

    fn refresh(&self, path: &Path) {
        refresh(path)
    }
}

/// Opens `path` in a container Viewer: a copy of a given handle; a file the container may
/// read by name itself (its own temporary folder, Program Files); or one the Helper opens
/// for it, beside a given file.
fn open_given(path: &Path, want: Want<'_>) -> io::Result<File> {
    // Never a server by name from in here: only the Helper reaches other computers.
    let by_name = || match path.as_os_str().to_string_lossy().starts_with(r"\\") {
        true => None,
        false => File::open(path).ok(),
    };
    match want {
        Want::File => match given(path).or_else(by_name) {
            Some(f) => Ok(f),
            None => ask_file(FileKind::File, anchor_near(path), path),
        },
        Want::OwnFile => match by_name() {
            Some(f) => Ok(f),
            None => ask_file(FileKind::File, anchor_near(path), path),
        },
        // A folder the container may open itself (its temporary folder) is opened by name; it
        // may also be a file there (an archive's file copied out), which is no folder.
        Want::Folder => match given(path).or_else(|| by_name_dir(path)) {
            Some(f) => Ok(f),
            None => ask_file(FileKind::Folder, anchor_near(path), path),
        },
        Want::Any => match given(path).or_else(|| by_name_dir(path)) {
            Some(f) => Ok(f),
            None => ask_file(FileKind::Any, anchor_near(path), path),
        },
        Want::Picture(from) => match by_name() {
            Some(f) => Ok(f),
            None => ask_file(FileKind::Picture, given(from), path),
        },
    }
}

/// `path` opened by name the way a folder must be, if the container may (never a server).
fn by_name_dir(path: &Path) -> Option<File> {
    if path.as_os_str().to_string_lossy().starts_with(r"\\") {
        return None;
    }
    open_shared(path).ok()
}

/// A pinned window's file changed: asks the Helper for it afresh (an editor may have replaced
/// it, leaving the old handle on the old file). If it can't be had, the old handle goes, so
/// the reload says the file is gone.
fn refresh(path: &Path) {
    match ask_file(FileKind::File, given(path), path) {
        Ok(f) => keep(path.to_path_buf(), f),
        Err(_) => GIVEN.lock().unwrap_or_else(|p| p.into_inner()).retain(|(p, _)| !same(p, path)),
    }
}

/// `file_access::allow_servers` here: the Helper asks the user, in a window of its own, and
/// answers at once that it is asking (see `ask_user`); this Viewer never waits for the user.
fn allow_servers(from: &Path, servers: &[String]) -> Allow {
    static NEXT: AtomicU32 = AtomicU32::new(1);
    let Some(anchor) = given(from) else { return Allow::No };
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    match ask(FileKind::AllowServers, Some(anchor), &handover::allow_servers_text(n, servers), 10_000) {
        Some(1) => Allow::Yes,
        Some(handover::ASKING) => Allow::Asking(n),
        _ => Allow::No,
    }
}

fn ask_file(kind: FileKind, anchor: Option<File>, path: &Path) -> io::Result<File> {
    let denied = || io::Error::new(io::ErrorKind::PermissionDenied, "the Helper didn't open it");
    let value = ask(kind, anchor, &path.to_string_lossy(), 10_000).ok_or_else(denied)?;
    let file = unsafe { File::from_raw_handle(value as *mut c_void) };
    if unsafe { GetFileType(HANDLE(file.as_raw_handle())) } != FILE_TYPE_DISK {
        return Err(denied());
    }
    Ok(file)
}

/// Sends a `FILE_REQUEST` to the Helper's broker naming `anchor` (kept open until the answer
/// comes) and waits up to `timeout_ms` for it: the answer, or None for none or 0.
fn ask(kind: FileKind, anchor: Option<File>, text: &str, timeout_ms: u32) -> Option<usize> {
    let broker = super::decoder_broker::window()?;
    let value = anchor.as_ref().map_or(0, |f| f.as_raw_handle() as isize);
    let data = qlite::handover::file_request(std::process::id(), kind, value, text);
    let answer = super::decoder_broker::ask(broker, qlite::handover::FILE_REQUEST, &data, timeout_ms);
    drop(anchor);
    answer.filter(|&v| v != 0)
}

/// Lists the folder open in `dir` through its handle (a container can't list it by name).
fn list_folder(dir: File) -> io::Result<Entries> {
    Ok(Box::new(Listing { dir, buf: vec![0u64; 8 * 1024], at: None, first: true, done: false }))
}

/// A folder's entries, read a buffer (64 KB) at a time as they are wanted.
struct Listing {
    dir: File,
    buf: Vec<u64>,
    /// Where the next entry is in `buf`, if the buffer holds more.
    at: Option<usize>,
    first: bool,
    done: bool,
}

impl Listing {
    /// Fills the buffer with the next entries; false at the end.
    fn fill(&mut self) -> bool {
        // The first read starts over: the handle may be a copy of one listed before.
        let class = if self.first { FileFullDirectoryRestartInfo } else { FileFullDirectoryInfo };
        self.first = false;
        let size = (self.buf.len() * 8) as u32;
        unsafe { GetFileInformationByHandleEx(HANDLE(self.dir.as_raw_handle()), class, self.buf.as_mut_ptr().cast(), size) }.is_ok()
    }
}

impl Iterator for Listing {
    type Item = FolderEntry;

    fn next(&mut self) -> Option<FolderEntry> {
        loop {
            if self.done {
                return None;
            }
            let at = match self.at {
                Some(at) => at,
                None => {
                    if !self.fill() {
                        self.done = true;
                        return None;
                    }
                    0
                }
            };
            // SAFETY: Windows wrote whole, aligned records; `at` is a record's start.
            let info = unsafe { &*((self.buf.as_ptr() as *const u8).add(at) as *const FILE_FULL_DIR_INFO) };
            let chars = info.FileNameLength as usize / 2;
            let name = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(info.FileName.as_ptr(), chars) });
            self.at = (info.NextEntryOffset != 0).then(|| at + info.NextEntryOffset as usize);
            if name == "." || name == ".." {
                continue;
            }
            let is_dir = info.FileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0;
            // 100 ns ticks since 1601.
            let since_1970 = u64::try_from(info.LastWriteTime).ok().and_then(|t| t.checked_sub(116_444_736_000_000_000));
            let modified = since_1970.and_then(|t| std::time::SystemTime::UNIX_EPOCH.checked_add(std::time::Duration::from_nanos(t.saturating_mul(100))));
            let size = if is_dir { 0 } else { u64::try_from(info.EndOfFile).unwrap_or(0) };
            return Some(FolderEntry { name, is_dir, size: Some(size), modified });
        }
    }
}
