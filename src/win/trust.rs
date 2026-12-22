//! Who owns what is under `%ProgramData%\qlite`. Any user may create that folder, and files in
//! it, before an administrator does, so the administrator's settings file and the update log are
//! only used there when the folder and the file are an administrator's (the decision is
//! `qlite::settings::admin_file_trusted`, with the SIDs in `ADMIN_OWNERS`) and neither is a
//! link. [`open_checked`] opens a file first and asks the open file, so nothing can be swapped
//! in between the check and the use; every file a process at the user's normal level or
//! above writes (logs) or trusts (the administrator's settings) is opened through it.
//! Also: whether this copy is a shared one (its folder isn't the user's to change) and whether
//! the user is an administrator who could elevate, for the administrator's update window.

use std::{
    ffi::c_void,
    fs::{File, OpenOptions},
    io::Read,
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
};

use qlite::debug::Event as DebugEvent;
use qlite::settings::{self, AdminFileState, Ignored, Seen};
use qlite::update::FolderState;
use windows::{
    core::{PCWSTR, PWSTR},
    Win32::{
        Foundation::{CloseHandle, LocalFree, BOOL, ERROR_SUCCESS, HANDLE, HLOCAL},
        Security::{
            AccessCheck, DuplicateToken, GetAce, GetSecurityDescriptorDacl, ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, PROTECTED_DACL_SECURITY_INFORMATION,
            Authorization::{
                ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetNamedSecurityInfoW, GetSecurityInfo, SetNamedSecurityInfoW,
                SDDL_REVISION_1, SE_FILE_OBJECT,
            },
            GetTokenInformation, SecurityIdentification, TokenElevation, TokenElevationType, TokenElevationTypeLimited, TokenLinkedToken, TokenUser,
            DACL_SECURITY_INFORMATION, GENERIC_MAPPING, GROUP_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION, PRIVILEGE_SET, PSECURITY_DESCRIPTOR, PSID,
            SECURITY_ATTRIBUTES,
            TOKEN_DUPLICATE, TOKEN_ELEVATION, TOKEN_ELEVATION_TYPE, TOKEN_LINKED_TOKEN, TOKEN_QUERY, TOKEN_USER,
        },
        Storage::FileSystem::{
            CreateDirectoryW, GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_ADD_FILE, FILE_ALL_ACCESS, FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_DELETE,
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_EXECUTE, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        },
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    },
};

use super::debug;

const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

/// An owner and a link flag of `path`; None if there is nothing there. Only a first look, to
/// decide where to go: what is then used is opened with [`open_checked`].
fn look(path: &Path) -> Option<(Option<String>, bool)> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    let reparse = meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0;
    Some((owner_sid(path), reparse))
}

/// How [`open_checked`] opens a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    /// Read; it must be there.
    Read,
    /// Add to the end, creating it if need be.
    Append,
    /// Write from the start, creating it if need be; what was there is cut away only once the
    /// file has passed the checks.
    Replace,
}

/// Whose a file must be for [`open_checked`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Whose {
    /// An administrator's, in an administrator's folder (`%ProgramData%\qlite`).
    Admin,
    /// Anyone's: the user's own folders, where only links are a danger.
    Anyone,
}

/// Why [`open_checked`] gave no file.
#[derive(Debug)]
pub enum Refused {
    /// It couldn't be opened (for [`How::Read`], `NotFound` when it isn't there).
    Io(std::io::Error),
    /// The folder isn't an administrator's, or is a link.
    Folder,
    /// The file is a link or a hard link, or (for [`Whose::Admin`]) isn't an administrator's.
    File,
    /// An administrator's file that other users' permissions let them change.
    Writable,
}

impl Refused {
    /// Why, as the administrator's settings file reader says it ([`read_admin_file`]).
    pub fn ignored(self) -> Ignored {
        match self {
            Refused::Io(e) => Ignored::Unreadable(format!("it couldn't be opened ({e})")),
            Refused::Folder => Ignored::Folder,
            Refused::File => Ignored::File,
            Refused::Writable => Ignored::Writable,
        }
    }

    /// For the debug log.
    pub fn reason(&self) -> &'static str {
        match self {
            Refused::Io(_) => "it couldn't be opened",
            Refused::Folder => Ignored::Folder.reason_static(),
            Refused::File => Ignored::File.reason_static(),
            Refused::Writable => Ignored::Writable.reason_static(),
        }
    }
}

/// Opens `path` without following a link at its last step, then checks the open file itself
/// (see `qlite::settings::Seen`): it must not be a link or junction, nor one of several names
/// (hard links) of a file, and for [`Whose::Admin`] it and its folder must be an
/// administrator's. The folder is checked first and held open, without letting anyone delete
/// or rename it, until the file is open, so it can't be swapped for another in between. What
/// passes is read or written through the same handle, so what was checked is what is used.
/// One or two extra system calls on top of the open.
pub fn open_checked(path: &Path, how: How, whose: Whose) -> Result<File, Refused> {
    let _folder = match whose {
        Whose::Admin => {
            let dir = path.parent().ok_or(Refused::Folder)?;
            let folder = OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
                .open(dir)
                .map_err(|_| Refused::Folder)?;
            if seen_trusted(&folder, true, false) != Trust::Yes {
                return Err(Refused::Folder);
            }
            Some(folder)
        }
        Whose::Anyone => None,
    };
    let mut options = OpenOptions::new();
    match how {
        How::Read => options.read(true),
        How::Append => options.append(true).create(true),
        How::Replace => options.write(true).create(true),
    };
    let file = options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0).open(path).map_err(Refused::Io)?;
    // An administrator's file that is read (the settings) must also be one other users can't
    // change; what is only appended to (the log) is judged by its owner.
    match seen_trusted(&file, whose == Whose::Admin, whose == Whose::Admin && how == How::Read) {
        Trust::Yes => {}
        Trust::No => return Err(Refused::File),
        Trust::OthersMayChange => return Err(Refused::Writable),
    }
    if how == How::Replace {
        file.set_len(0).map_err(Refused::Io)?;
    }
    Ok(file)
}

/// What [`open_checked`] asks of an open file or folder: [`settings::Seen::trusted`] for an
/// administrator's, else [`settings::Seen::plain`]. The owner is only read when it matters.
/// With `closed_to_others` an administrator's file must also not be one other users'
/// permissions let them change; the owner and that come from one security read.
fn seen_trusted(file: &File, admin: bool, closed_to_others: bool) -> Trust {
    let handle = HANDLE(file.as_raw_handle());
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(handle, &mut info) }.is_err() {
        return Trust::No;
    }
    let (owner, open) = if admin { handle_security(handle, closed_to_others) } else { (None, None) };
    let seen = Seen { owner: owner.as_deref(), reparse: info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0, links: info.nNumberOfLinks };
    let ok = if admin { seen.trusted() } else { seen.plain() };
    match (ok, closed_to_others, open) {
        (false, _, _) => Trust::No,
        (true, false, _) | (true, true, Some(false)) => Trust::Yes,
        (true, true, _) => Trust::OthersMayChange,
    }
}

/// What [`seen_trusted`] found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Trust {
    Yes,
    No,
    /// An administrator's, but other users' permissions let them change it.
    OthersMayChange,
}

/// The owner of an open file or folder as a string SID and, with `others`, whether its
/// permissions let other users change it ([`settings::others_may_change`]; None when they
/// couldn't be read), from one security read.
fn handle_security(handle: HANDLE, others: bool) -> (Option<String>, Option<bool>) {
    unsafe {
        let mut owner = PSID::default();
        let mut dacl: *mut ACL = std::ptr::null_mut();
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        let info = if others { OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION } else { OWNER_SECURITY_INFORMATION };
        let status = GetSecurityInfo(handle, SE_FILE_OBJECT, info, Some(&mut owner), None, others.then_some(&mut dacl), None, Some(&mut descriptor));
        if status != ERROR_SUCCESS || owner.0.is_null() {
            if !descriptor.0.is_null() {
                let _ = LocalFree(HLOCAL(descriptor.0));
            }
            return (None, None);
        }
        let sid = sid_text(owner);
        let open = others.then(|| others_may_change(dacl));
        let _ = LocalFree(HLOCAL(descriptor.0));
        (sid, open)
    }
}

/// Reads the entries of `dacl` (null: no list, anyone may do anything) for
/// [`settings::others_may_change`]. An entry that can't be read counts as one that lets others
/// change the item.
unsafe fn others_may_change(dacl: *mut ACL) -> bool {
    if dacl.is_null() {
        return settings::others_may_change(None::<[settings::Ace; 0]>);
    }
    const ALLOWED: u8 = 0;
    const INHERIT_ONLY: u8 = 0x08;
    let mut texts: Vec<(bool, bool, u32, String)> = Vec::new();
    for i in 0..u32::from((*dacl).AceCount) {
        let mut ace: *mut c_void = std::ptr::null_mut();
        if GetAce(dacl, i, &mut ace).is_err() || ace.is_null() {
            return true;
        }
        let header = &*ace.cast::<ACE_HEADER>();
        if header.AceType != ALLOWED {
            continue;
        }
        // An allow entry: the header, the mask, then the SID.
        let allowed = &*ace.cast::<ACCESS_ALLOWED_ACE>();
        let Some(sid) = sid_text(PSID(std::ptr::addr_of!(allowed.SidStart).cast_mut().cast())) else { return true };
        texts.push((true, header.AceFlags & INHERIT_ONLY != 0, allowed.Mask, sid));
    }
    settings::others_may_change(Some(texts.iter().map(|(allow, inherit_only, mask, sid)| settings::Ace { allow: *allow, inherit_only: *inherit_only, mask: *mask, sid })))
}

/// Whether processes in the AppContainer `container` may read and run the file `path`, by its
/// permission list ([`qlite::launch::packages_may_run`]). True when the list can't be read:
/// then the container is tried as before, and a Viewer that can't load there is noticed by its
/// exit code.
pub fn packages_may_run(path: &Path, container: PSID) -> bool {
    match unsafe { sid_text(container) } {
        Some(container) => rights_let_packages_run(path, &container),
        None => true,
    }
}

/// [`packages_may_run`] for every AppContainer (an entry for ALL APPLICATION PACKAGES), as an
/// administrator's process judges a copy's files for all users.
pub fn packages_may_run_any(path: &Path) -> bool {
    rights_let_packages_run(path, qlite::launch::ALL_PACKAGES_SID)
}

fn rights_let_packages_run(path: &Path, container: &str) -> bool {
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    unsafe {
        let mut dacl: *mut ACL = std::ptr::null_mut();
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        let status = GetNamedSecurityInfoW(PCWSTR(wide.as_ptr()), SE_FILE_OBJECT, DACL_SECURITY_INFORMATION, None, None, Some(&mut dacl), None, &mut descriptor);
        if status != ERROR_SUCCESS {
            return true;
        }
        let may = match package_entries(dacl) {
            Some(None) => true,
            Some(Some(entries)) => qlite::launch::packages_may_run(
                Some(entries.iter().map(|(allow, inherit_only, mask, sid)| settings::Ace { allow: *allow, inherit_only: *inherit_only, mask: *mask, sid })),
                container,
            ),
            None => true,
        };
        let _ = LocalFree(HLOCAL(descriptor.0));
        may
    }
}

/// The allow and deny entries of `dacl` as (allow, inherit only, mask, SID): Some(None) for no
/// list at all, None if an entry can't be read.
#[allow(clippy::type_complexity)]
unsafe fn package_entries(dacl: *mut ACL) -> Option<Option<Vec<(bool, bool, u32, String)>>> {
    if dacl.is_null() {
        return Some(None);
    }
    const ALLOWED: u8 = 0;
    const DENIED: u8 = 1;
    const INHERIT_ONLY: u8 = 0x08;
    let mut entries = Vec::new();
    for i in 0..u32::from((*dacl).AceCount) {
        let mut ace: *mut c_void = std::ptr::null_mut();
        if GetAce(dacl, i, &mut ace).is_err() || ace.is_null() {
            return None;
        }
        let header = &*ace.cast::<ACE_HEADER>();
        if header.AceType != ALLOWED && header.AceType != DENIED {
            continue;
        }
        // Allow and deny entries share a layout: the header, the mask, then the SID.
        let entry = &*ace.cast::<ACCESS_ALLOWED_ACE>();
        let sid = sid_text(PSID(std::ptr::addr_of!(entry.SidStart).cast_mut().cast()))?;
        entries.push((header.AceType == ALLOWED, header.AceFlags & INHERIT_ONLY != 0, entry.Mask, sid));
    }
    Some(Some(entries))
}

unsafe fn sid_text(sid: PSID) -> Option<String> {
    let mut text = PWSTR::null();
    let out = ConvertSidToStringSidW(sid, &mut text).ok().and_then(|()| text.to_string().ok());
    if !text.is_null() {
        let _ = LocalFree(HLOCAL(text.0.cast()));
    }
    out
}

/// What [`settings::beside_exe_usable`] asks of an open file: whether it is a link or has
/// several names, its owner, and whether other users may change it. None if it couldn't be read.
fn beside_exe_seen(file: &File) -> Option<(Option<String>, bool, u32, Option<bool>)> {
    let handle = HANDLE(file.as_raw_handle());
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(handle, &mut info) }.ok()?;
    let (owner, others) = handle_security(handle, true);
    Some((owner, info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0, info.nNumberOfLinks, others))
}

/// qlite.exe as [`settings::beside_exe_usable`] sees it, read once per process.
fn exe_seen() -> &'static Option<(Option<String>, bool, u32, Option<bool>)> {
    static EXE: std::sync::OnceLock<Option<(Option<String>, bool, u32, Option<bool>)>> = std::sync::OnceLock::new();
    EXE.get_or_init(|| {
        let exe = std::env::current_exe().ok()?;
        let file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0 | FILE_SHARE_DELETE.0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(exe)
            .ok()?;
        beside_exe_seen(&file)
    })
}

/// This user's SID, read once per process.
fn user_sid_once() -> Option<&'static str> {
    static USER: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    USER.get_or_init(user_sid).as_deref()
}

/// Opens `path`, a file beside qlite.exe, without following a link, and checks the open file
/// with [`settings::beside_exe_usable`]. With `hold` it is opened for others to read only:
/// while the returned file is open nobody can change, rename or delete it, so what was
/// checked is what a `LoadLibrary` by its path then loads.
pub fn open_beside_exe(path: &Path, hold: bool) -> Result<File, BesideExeRefused> {
    let share = if hold { FILE_SHARE_READ.0 } else { FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0 | FILE_SHARE_DELETE.0 };
    let file = OpenOptions::new()
        .read(true)
        .share_mode(share)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)
        .map_err(BesideExeRefused::Io)?;
    let (owner, reparse, links, others) = beside_exe_seen(&file).ok_or(BesideExeRefused::NotUsed(settings::NotUsed::Unreadable))?;
    fn seen(owner: &Option<String>, reparse: bool, links: u32, others: Option<bool>) -> settings::BesideExe<'_> {
        settings::BesideExe { seen: Seen { owner: owner.as_deref(), reparse, links }, others_may_change: others }
    }
    let exe = exe_seen().as_ref().map(|(o, r, l, m)| seen(o, *r, *l, *m));
    settings::beside_exe_usable(seen(&owner, reparse, links, others), exe, user_sid_once()).map_err(BesideExeRefused::NotUsed)?;
    Ok(file)
}

/// Why [`open_beside_exe`] gave no file.
#[derive(Debug)]
pub enum BesideExeRefused {
    Io(std::io::Error),
    NotUsed(settings::NotUsed),
}

/// For `qlite::settings::default_path`: whether the settings file beside qlite.exe may be used.
pub fn check_beside_exe(path: &Path) -> Result<(), settings::NotUsed> {
    match open_beside_exe(path, false) {
        Ok(_) => Ok(()),
        Err(BesideExeRefused::NotUsed(why)) => Err(why),
        Err(BesideExeRefused::Io(_)) => Err(settings::NotUsed::Unreadable),
    }
}

/// For the document layer (`Platform::hold_beside_exe`): pdfium.dll beside qlite.exe, held
/// until it is loaded.
pub fn hold_beside_exe(path: &Path) -> Result<Box<dyn std::any::Any>, String> {
    match open_beside_exe(path, true) {
        Ok(file) => Ok(Box::new(file)),
        Err(BesideExeRefused::Io(e)) => Err(e.to_string()),
        Err(BesideExeRefused::NotUsed(why)) => {
            let reason = why.reason();
            super::debug::emit(|| DebugEvent::BesideExeIgnored { file: path, reason });
            Err(format!("it isn't used because {reason}"))
        }
    }
}

/// The rights of a folder [`make_admin_folder`] makes: owner Administrators; protected list
/// (nothing from ProgramData): full control for SYSTEM and Administrators, read and list for
/// Users, all inherited by what is made inside.
const ADMIN_FOLDER: PCWSTR = windows::core::w!("O:BAD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)");
/// The same for a folder holding a copy of qlite (the test copy), with read and run for ALL
/// APPLICATION PACKAGES as Program Files gives it: without that, a Viewer in the AppContainer
/// can't load qlite.exe, so the first preview after every start of the Helper there failed
/// ("the Viewer stopped while opening it") and later ones ran outside the container.
const COPY_FOLDER: PCWSTR = windows::core::w!("O:BAD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)(A;OICI;0x1200a9;;;AC)");

/// Makes `%ProgramData%\qlite` for an elevated update, owned by Administrators and closed to
/// everyone else: Administrators and SYSTEM may do anything in it, Users only read. A folder
/// made there with nothing said would take ProgramData's rules, under which any user may add
/// files to it. A folder that is already there (an administrator's own) is left as it is.
pub fn make_admin_folder(dir: &Path) -> std::io::Result<()> {
    make_folder(dir, ADMIN_FOLDER)
}

/// Makes `dir` (not there yet) for a copy of qlite: as [`make_admin_folder`], and AppContainers
/// may read and run what is put inside.
pub fn make_copy_folder(dir: &Path) -> std::io::Result<()> {
    make_folder(dir, COPY_FOLDER)
}

fn make_folder(dir: &Path, sddl: PCWSTR) -> std::io::Result<()> {
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(Some(0)).collect();
    unsafe {
        let mut sd = PSECURITY_DESCRIPTOR::default();
        ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl, SDDL_REVISION_1, &mut sd, None).map_err(std::io::Error::other)?;
        let attributes = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0,
            bInheritHandle: false.into(),
        };
        let made = CreateDirectoryW(PCWSTR(wide.as_ptr()), Some(&attributes));
        let _ = LocalFree(HLOCAL(sd.0));
        made.map_err(std::io::Error::other)
    }
}

/// Gives a copy's folder made before [`COPY_FOLDER`] (with [`ADMIN_FOLDER`]'s rights) that
/// list instead, which Windows passes on to the files inside. Needs an elevated administrator.
/// Only the list changes: nothing is moved, renamed or removed.
pub fn let_packages_run(dir: &Path) -> std::io::Result<()> {
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(Some(0)).collect();
    unsafe {
        let mut sd = PSECURITY_DESCRIPTOR::default();
        ConvertStringSecurityDescriptorToSecurityDescriptorW(COPY_FOLDER, SDDL_REVISION_1, &mut sd, None).map_err(std::io::Error::other)?;
        let (mut present, mut defaulted) = (BOOL(0), BOOL(0));
        let mut dacl: *mut ACL = std::ptr::null_mut();
        let read = GetSecurityDescriptorDacl(sd, &mut present, &mut dacl, &mut defaulted);
        let status = match read {
            Ok(()) if present.as_bool() && !dacl.is_null() => {
                SetNamedSecurityInfoW(PCWSTR(wide.as_ptr()), SE_FILE_OBJECT, DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION, PSID::default(), PSID::default(), Some(dacl), None)
            }
            _ => windows::Win32::Foundation::ERROR_INVALID_SECURITY_DESCR,
        };
        let _ = LocalFree(HLOCAL(sd.0));
        if status == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(std::io::Error::from_raw_os_error(status.0 as i32))
        }
    }
}

/// The owner of `path` as a string SID.
fn owner_sid(path: &Path) -> Option<String> {
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    unsafe {
        let mut owner = PSID::default();
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        let status = GetNamedSecurityInfoW(PCWSTR(wide.as_ptr()), SE_FILE_OBJECT, OWNER_SECURITY_INFORMATION, Some(&mut owner), None, None, None, &mut descriptor);
        if status != ERROR_SUCCESS || owner.0.is_null() {
            return None;
        }
        let sid = sid_text(owner);
        let _ = LocalFree(HLOCAL(descriptor.0));
        sid
    }
}

/// The administrator's settings file as the Helper last read it, once [`hold`] is called (the
/// Helper's `admin_watch` keeps it current); None in every other process, which reads it.
static HELD: Mutex<Option<AdminFileState>> = Mutex::new(None);

/// What becomes of `%ProgramData%\qlite\settings.toml` in this process: the Helper's held
/// result while `admin_watch` follows the file, else the file read now ([`read_admin_file`]).
/// The Helper so skips one open and owner check per Viewer it starts.
pub fn admin_file() -> AdminFileState {
    if let Some(held) = HELD.lock().ok().and_then(|h| h.clone()) {
        return held;
    }
    read_admin_file()
}

/// Makes [`admin_file`] answer `file` (Some) or read the file each time (None: the watch stopped).
pub fn hold(file: Option<AdminFileState>) {
    if let Ok(mut held) = HELD.lock() {
        *held = file;
    }
}

/// Reads `%ProgramData%\qlite\settings.toml` through [`open_checked`]: Missing when it isn't
/// there, Honoured when it is an administrator's (see the module notes), else Ignored and why.
/// The only reader of that file; a process that ignores it says so once in the debug log.
pub fn read_admin_file() -> AdminFileState {
    let Some(path) = settings::admin_path() else { return AdminFileState::Missing };
    // Usually there is none: one look, as cheap as before, before opening anything (a Viewer
    // that reads its own settings does so on its way to the first paint).
    if std::fs::symlink_metadata(&path).is_err() {
        return AdminFileState::Missing;
    }
    let ignored = match open_checked(&path, How::Read, Whose::Admin) {
        Ok(mut file) => {
            let mut text = String::new();
            match file.read_to_string(&mut text) {
                Ok(_) => return AdminFileState::Honoured(text),
                Err(e) => Ignored::Unreadable(format!("it couldn't be read ({e})")),
            }
        }
        Err(Refused::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => return AdminFileState::Missing,
        Err(refused) => refused.ignored(),
    };
    static SAID: AtomicBool = AtomicBool::new(false);
    if !SAID.load(Ordering::Relaxed) {
        debug::emit(|| {
            SAID.store(true, Ordering::Relaxed);
            DebugEvent::AdminSettingsIgnored { reason: ignored.reason() }
        });
    }
    AdminFileState::Ignored(ignored)
}

/// What `%ProgramData%\qlite` is, for [`qlite::update::log_place`].
pub fn admin_folder() -> (Option<PathBuf>, FolderState) {
    let Some(dir) = settings::admin_dir() else { return (None, FolderState::Untrusted) };
    let state = match look(&dir) {
        None => FolderState::Missing,
        Some((owner, reparse)) if (Seen { owner: owner.as_deref(), reparse, links: 1 }).trusted() => FolderState::Trusted,
        Some(_) => FolderState::Untrusted,
    };
    (Some(dir), state)
}

/// This process's user as a string SID (`S-1-5-21-...`).
pub fn user_sid() -> Option<String> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).ok()?;
        // TOKEN_USER and the SID it points to, which follows it: well under 256 bytes.
        let mut buf = [0u64; 32];
        let mut len = 0u32;
        let got = GetTokenInformation(token, TokenUser, Some(buf.as_mut_ptr().cast::<c_void>()), std::mem::size_of_val(&buf) as u32, &mut len);
        let _ = CloseHandle(token);
        got.ok()?;
        let user = &*buf.as_ptr().cast::<TOKEN_USER>();
        sid_text(user.User.Sid)
    }
}

/// Whether UAC is on. Off, Windows no longer keeps low integrity from sending messages to other
/// windows. Unreadable counts as on, Windows' default.
pub fn uac_on() -> bool {
    use windows::{
        core::w,
        Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD},
    };
    let (mut on, mut len) = (1u32, 4u32);
    let read = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Policies\\System"),
            w!("EnableLUA"),
            RRF_RT_REG_DWORD,
            None,
            Some(std::ptr::from_mut(&mut on).cast()),
            Some(&mut len),
        )
    };
    read.is_err() || on != 0
}

/// Whether this process runs elevated (an administrator's token with its full rights).
pub fn elevated() -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut info = TOKEN_ELEVATION::default();
        let mut len = 0u32;
        let got = GetTokenInformation(token, TokenElevation, Some(std::ptr::from_mut(&mut info).cast::<c_void>()), std::mem::size_of::<TOKEN_ELEVATION>() as u32, &mut len);
        let _ = CloseHandle(token);
        got.is_ok() && info.TokenIsElevated != 0
    }
}

/// Whether this user is an administrator whose rights are held back until they say yes to a
/// UAC prompt (a split token, not elevated now). Such a user is offered the administrator's
/// update; anyone else isn't, and sees nothing new.
pub fn can_elevate() -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut kind = TOKEN_ELEVATION_TYPE::default();
        let mut len = 0u32;
        let got = GetTokenInformation(token, TokenElevationType, Some(std::ptr::from_mut(&mut kind).cast::<c_void>()), std::mem::size_of::<TOKEN_ELEVATION_TYPE>() as u32, &mut len);
        let _ = CloseHandle(token);
        got.is_ok() && kind == TokenElevationTypeLimited
    }
}

/// Whether the folder `dir` is one the user's everyday (not elevated) rights can't add files
/// to: a shared copy, such as one in Program Files. Asked of the folder's permissions, so no
/// file is made. In an elevated process it asks for the same user's unelevated token. None
/// when it can't tell.
pub fn shared_folder(dir: &Path) -> Option<bool> {
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(Some(0)).collect();
    unsafe {
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        let info = OWNER_SECURITY_INFORMATION | GROUP_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
        let status = GetNamedSecurityInfoW(PCWSTR(wide.as_ptr()), SE_FILE_OBJECT, info, None, None, None, None, &mut descriptor);
        if status != ERROR_SUCCESS || descriptor.0.is_null() {
            return None;
        }
        let held = everyday_holds(descriptor, &[FILE_ADD_FILE.0]);
        let _ = LocalFree(HLOCAL(descriptor.0));
        held.map(|held| !held)
    }
}

/// Whether `dir` is a folder only administrators can change: it is a real folder (not a link
/// or junction), an administrator owns it (Administrators, SYSTEM or TrustedInstaller), and its
/// permissions don't let other users (everyone, signed-in users, Users) add files to it or
/// change it. Program Files is one. A test copy, and
/// starting qlite for every user, are only used from such folders, since anyone who can change
/// a folder's files would be running their own program as every user. The folder is opened
/// once without following a link and the open folder is asked: one open, one security read.
pub fn admin_only_folder(dir: &Path) -> bool {
    let Ok(folder) = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(dir)
    else {
        return false;
    };
    let handle = HANDLE(folder.as_raw_handle());
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(handle, &mut info) }.is_err() {
        return false;
    }
    let (owner, open) = handle_security(handle, true);
    let seen = Seen { owner: owner.as_deref(), reparse: info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0, links: 1 };
    qlite::test_copy::locked_down(&seen, open.map(|open| !open))
}

/// Whether the user's everyday token (see [`everyday_token`]) is granted any of `rights` by a
/// security descriptor holding owner, group and DACL. None when it can't be told.
unsafe fn everyday_holds(descriptor: PSECURITY_DESCRIPTOR, rights: &[u32]) -> Option<bool> {
    let token = everyday_token()?;
    let mapping = GENERIC_MAPPING {
        GenericRead: FILE_GENERIC_READ.0,
        GenericWrite: FILE_GENERIC_WRITE.0,
        GenericExecute: FILE_GENERIC_EXECUTE.0,
        GenericAll: FILE_ALL_ACCESS.0,
    };
    let mut any = false;
    let mut told = true;
    for &right in rights {
        // PRIVILEGE_SET with room for a few entries: AccessCheck fills it in.
        let mut privileges = [0u64; 8];
        let mut privileges_len = std::mem::size_of_val(&privileges) as u32;
        let (mut granted, mut allowed) = (0u32, windows::Win32::Foundation::BOOL(0));
        let checked = AccessCheck(
            descriptor,
            token,
            right,
            &mapping,
            Some(privileges.as_mut_ptr().cast::<PRIVILEGE_SET>()),
            &mut privileges_len,
            &mut granted,
            &mut allowed,
        );
        if checked.is_err() {
            told = false;
        } else if allowed.as_bool() {
            any = true;
        }
    }
    let _ = CloseHandle(token);
    // One right granted is an answer whatever happened to the others.
    (any || told).then_some(any)
}

/// A token AccessCheck takes, for this user without elevation: the linked (filtered) token
/// when this process is elevated, else a copy of its own.
unsafe fn everyday_token() -> Option<HANDLE> {
    let mut token = HANDLE::default();
    OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY | TOKEN_DUPLICATE, &mut token).ok()?;
    let out = if elevated() {
        let mut linked = TOKEN_LINKED_TOKEN::default();
        let mut len = 0u32;
        let got = GetTokenInformation(token, TokenLinkedToken, Some(std::ptr::from_mut(&mut linked).cast::<c_void>()), std::mem::size_of::<TOKEN_LINKED_TOKEN>() as u32, &mut len);
        got.ok().map(|()| linked.LinkedToken)
    } else {
        let mut copy = HANDLE::default();
        DuplicateToken(token, SecurityIdentification, &mut copy).ok().map(|()| copy)
    };
    let _ = CloseHandle(token);
    out
}
