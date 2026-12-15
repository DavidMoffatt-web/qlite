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
    sync::atomic::{AtomicBool, Ordering},
};

use qlite::debug::Event as DebugEvent;
use qlite::settings::{self, Seen};
use qlite::update::FolderState;
use windows::{
    core::{PCWSTR, PWSTR},
    Win32::{
        Foundation::{CloseHandle, LocalFree, ERROR_SUCCESS, HANDLE, HLOCAL},
        Security::{
            AccessCheck, DuplicateToken,
            Authorization::{
                ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetNamedSecurityInfoW, GetSecurityInfo, SDDL_REVISION_1,
                SE_FILE_OBJECT,
            },
            GetTokenInformation, SecurityIdentification, TokenElevation, TokenElevationType, TokenElevationTypeLimited, TokenLinkedToken, TokenUser,
            DACL_SECURITY_INFORMATION, GENERIC_MAPPING, GROUP_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION, PRIVILEGE_SET, PSECURITY_DESCRIPTOR, PSID,
            SECURITY_ATTRIBUTES,
            TOKEN_DUPLICATE, TOKEN_ELEVATION, TOKEN_ELEVATION_TYPE, TOKEN_LINKED_TOKEN, TOKEN_QUERY, TOKEN_USER,
        },
        Storage::FileSystem::{
            CreateDirectoryW, GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_ADD_FILE, FILE_ALL_ACCESS, FILE_APPEND_DATA, FILE_FLAG_BACKUP_SEMANTICS,
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_EXECUTE, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_WRITE_DATA,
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
}

impl Refused {
    /// For the debug log.
    pub fn reason(&self) -> &'static str {
        match self {
            Refused::Io(_) => "it couldn't be opened",
            Refused::Folder => "its folder isn't owned by an administrator or is a link",
            Refused::File => "it is a link, or isn't owned by an administrator",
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
            if !seen_trusted(&folder, true, false) {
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
    // An administrator's file that is read (the settings) must also be one the user's everyday
    // rights can't write; what is only appended to (the log) is judged by its owner.
    if !seen_trusted(&file, whose == Whose::Admin, whose == Whose::Admin && how == How::Read) {
        return Err(Refused::File);
    }
    if how == How::Replace {
        file.set_len(0).map_err(Refused::Io)?;
    }
    Ok(file)
}

/// What [`open_checked`] asks of an open file or folder: [`settings::Seen::trusted`] for an
/// administrator's, else [`settings::Seen::plain`]. The owner is only read when it matters.
/// With `closed_to_user` an administrator's file must also not be writable by the user's
/// everyday rights; the owner and that come from one security read.
fn seen_trusted(file: &File, admin: bool, closed_to_user: bool) -> bool {
    let handle = HANDLE(file.as_raw_handle());
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(handle, &mut info) }.is_err() {
        return false;
    }
    let (owner, writable) = if admin { handle_security(handle, closed_to_user.then_some(&FILE_WRITE_RIGHTS[..])) } else { (None, None) };
    let seen = Seen { owner: owner.as_deref(), reparse: info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0, links: info.nNumberOfLinks };
    if admin {
        seen.trusted() && (!closed_to_user || writable == Some(false))
    } else {
        seen.plain()
    }
}

/// What the user's everyday rights must not hold on an administrator's file: writing to it.
const FILE_WRITE_RIGHTS: [u32; 2] = [FILE_WRITE_DATA.0, FILE_APPEND_DATA.0];

/// The owner of an open file as a string SID and, when `rights` are given, whether the user's
/// everyday token holds any of them on it (None when that can't be told), from one security
/// read.
fn handle_security(handle: HANDLE, rights: Option<&[u32]>) -> (Option<String>, Option<bool>) {
    unsafe {
        let mut owner = PSID::default();
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        let info = if rights.is_some() { OWNER_SECURITY_INFORMATION | GROUP_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION } else { OWNER_SECURITY_INFORMATION };
        let status = GetSecurityInfo(handle, SE_FILE_OBJECT, info, Some(&mut owner), None, None, None, Some(&mut descriptor));
        if status != ERROR_SUCCESS || owner.0.is_null() {
            return (None, None);
        }
        let sid = sid_text(owner);
        let held = rights.and_then(|rights| everyday_holds(descriptor, rights));
        let _ = LocalFree(HLOCAL(descriptor.0));
        (sid, held)
    }
}

unsafe fn sid_text(sid: PSID) -> Option<String> {
    let mut text = PWSTR::null();
    let out = ConvertSidToStringSidW(sid, &mut text).ok().and_then(|()| text.to_string().ok());
    if !text.is_null() {
        let _ = LocalFree(HLOCAL(text.0.cast()));
    }
    out
}

/// Makes `%ProgramData%\qlite` for an elevated update, owned by Administrators and closed to
/// everyone else: Administrators and SYSTEM may do anything in it, Users only read. A folder
/// made there with nothing said would take ProgramData's rules, under which any user may add
/// files to it. A folder that is already there (an administrator's own) is left as it is.
pub fn make_admin_folder(dir: &Path) -> std::io::Result<()> {
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(Some(0)).collect();
    unsafe {
        let mut sd = PSECURITY_DESCRIPTOR::default();
        // Owner Administrators; protected list (nothing from ProgramData): full control for
        // SYSTEM and Administrators, read and list for Users, all inherited by what is made inside.
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            windows::core::w!("O:BAD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)"),
            SDDL_REVISION_1,
            &mut sd,
            None,
        )
        .map_err(std::io::Error::other)?;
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

/// The text of `%ProgramData%\qlite\settings.toml` if it is there and may be honoured (read
/// through [`open_checked`]). A file that is there but isn't an administrator's is ignored,
/// and said so once in the debug log.
pub fn admin_settings() -> Option<String> {
    let path = settings::admin_path()?;
    // Usually there is none: one look, as cheap as before, before opening anything (every
    // Viewer reads settings on its way to the first paint).
    std::fs::symlink_metadata(&path).ok()?;
    let refused = match open_checked(&path, How::Read, Whose::Admin) {
        Ok(mut file) => {
            let mut text = String::new();
            return file.read_to_string(&mut text).ok().map(|_| text);
        }
        Err(Refused::Io(_)) => return None,
        Err(refused) => refused,
    };
    static SAID: AtomicBool = AtomicBool::new(false);
    if !SAID.load(Ordering::Relaxed) {
        debug::emit(|| {
            SAID.store(true, Ordering::Relaxed);
            DebugEvent::AdminSettingsIgnored { reason: refused.reason() }
        });
    }
    None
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
/// or junction), an administrator owns it (Administrators, SYSTEM or TrustedInstaller), and the
/// user's everyday rights can't add files to it. Program Files is one. A test copy, and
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
    let (owner, held) = handle_security(handle, Some(&[FILE_ADD_FILE.0]));
    let seen = Seen { owner: owner.as_deref(), reparse: info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0, links: 1 };
    qlite::test_copy::locked_down(&seen, held.map(|held| !held))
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
