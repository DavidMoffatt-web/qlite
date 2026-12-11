//! Who owns what is under `%ProgramData%\qlite`. Any user may create that folder, and files in
//! it, before an administrator does, so the administrator's settings file and the update log are
//! only used there when the folder and the file are an administrator's (the decision is
//! `qlite::settings::admin_file_trusted`, with the SIDs in `ADMIN_OWNERS`) and neither is a
//! link. Read-only apart from the one call that makes the folder for an elevated update.
//! Also: whether this copy is a shared one (its folder isn't the user's to change) and whether
//! the user is an administrator who could elevate, for the administrator's update window.

use std::{
    ffi::c_void,
    os::windows::{ffi::OsStrExt, fs::MetadataExt},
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
            Authorization::{ConvertSidToStringSidW, GetNamedSecurityInfoW, SE_FILE_OBJECT},
            GetTokenInformation, SecurityIdentification, TokenElevation, TokenElevationType, TokenElevationTypeLimited, TokenLinkedToken, TokenUser,
            DACL_SECURITY_INFORMATION, GENERIC_MAPPING, GROUP_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION, PRIVILEGE_SET, PSECURITY_DESCRIPTOR, PSID,
            TOKEN_DUPLICATE, TOKEN_ELEVATION, TOKEN_ELEVATION_TYPE, TOKEN_LINKED_TOKEN, TOKEN_QUERY, TOKEN_USER,
        },
        Storage::FileSystem::{FILE_ADD_FILE, FILE_ALL_ACCESS, FILE_GENERIC_EXECUTE, FILE_GENERIC_READ, FILE_GENERIC_WRITE},
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    },
};

use super::debug;

const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

/// An owner and a link flag of `path`; None if there is nothing there.
fn look(path: &Path) -> Option<(Option<String>, bool)> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    let reparse = meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0;
    Some((owner_sid(path), reparse))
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
        let mut text = PWSTR::null();
        let sid = ConvertSidToStringSidW(owner, &mut text).ok().map(|()| text.to_string().ok()).flatten();
        if !text.is_null() {
            let _ = LocalFree(HLOCAL(text.0.cast()));
        }
        let _ = LocalFree(HLOCAL(descriptor.0));
        sid
    }
}

/// `%ProgramData%\qlite\settings.toml` if it is there and may be honoured. A file that is
/// there but isn't an administrator's is ignored, and said so once in the debug log.
pub fn admin_settings() -> Option<PathBuf> {
    let dir = settings::admin_dir()?;
    let file = dir.join("settings.toml");
    let (file_owner, file_link) = look(&file)?;
    let (dir_owner, dir_link) = look(&dir).unwrap_or((None, false));
    let (dir_seen, file_seen) = (Seen { owner: dir_owner.as_deref(), reparse: dir_link }, Seen { owner: file_owner.as_deref(), reparse: file_link });
    if settings::admin_file_trusted(dir_seen, file_seen) {
        return Some(file);
    }
    static SAID: AtomicBool = AtomicBool::new(false);
    if !SAID.load(Ordering::Relaxed) {
        debug::emit(|| {
            SAID.store(true, Ordering::Relaxed);
            let why = match (dir_seen.trusted(), file_seen.trusted()) {
                (false, _) => "its folder isn't owned by an administrator or is a link",
                _ => "it isn't owned by an administrator or is a link",
            };
            DebugEvent::AdminSettingsIgnored { reason: why }
        });
    }
    None
}

/// What `%ProgramData%\qlite` is, for [`qlite::update::log_place`].
pub fn admin_folder() -> (Option<PathBuf>, FolderState) {
    let Some(dir) = settings::admin_dir() else { return (None, FolderState::Untrusted) };
    let state = match look(&dir) {
        None => FolderState::Missing,
        Some((owner, reparse)) if (Seen { owner: owner.as_deref(), reparse }).trusted() => FolderState::Trusted,
        Some(_) => FolderState::Untrusted,
    };
    (Some(dir), state)
}

/// Whether the file at `path`, if there is one, is an administrator's and not a link: the
/// update log is appended to only then.
pub fn file_ok(path: &Path) -> bool {
    look(path).is_none_or(|(owner, reparse)| Seen { owner: owner.as_deref(), reparse }.trusted())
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
        let mut text = PWSTR::null();
        let sid = ConvertSidToStringSidW(user.User.Sid, &mut text).ok().and_then(|()| text.to_string().ok());
        if !text.is_null() {
            let _ = LocalFree(HLOCAL(text.0.cast()));
        }
        sid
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
        let token = everyday_token()?;
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        let info = OWNER_SECURITY_INFORMATION | GROUP_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
        let status = GetNamedSecurityInfoW(PCWSTR(wide.as_ptr()), SE_FILE_OBJECT, info, None, None, None, None, &mut descriptor);
        if status != ERROR_SUCCESS || descriptor.0.is_null() {
            let _ = CloseHandle(token);
            return None;
        }
        let mapping = GENERIC_MAPPING {
            GenericRead: FILE_GENERIC_READ.0,
            GenericWrite: FILE_GENERIC_WRITE.0,
            GenericExecute: FILE_GENERIC_EXECUTE.0,
            GenericAll: FILE_ALL_ACCESS.0,
        };
        // PRIVILEGE_SET with room for a few entries: AccessCheck fills it in.
        let mut privileges = [0u64; 8];
        let mut privileges_len = std::mem::size_of_val(&privileges) as u32;
        let (mut granted, mut allowed) = (0u32, windows::Win32::Foundation::BOOL(0));
        let checked = AccessCheck(
            descriptor,
            token,
            FILE_ADD_FILE.0,
            &mapping,
            Some(privileges.as_mut_ptr().cast::<PRIVILEGE_SET>()),
            &mut privileges_len,
            &mut granted,
            &mut allowed,
        );
        let _ = CloseHandle(token);
        let _ = LocalFree(HLOCAL(descriptor.0));
        checked.ok()?;
        Some(!allowed.as_bool())
    }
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
