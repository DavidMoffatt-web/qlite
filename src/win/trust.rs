//! Who owns what is under `%ProgramData%\qlite`. Any user may create that folder, and files in
//! it, before an administrator does, so the administrator's settings file and the update log are
//! only used there when the folder and the file are an administrator's (the decision is
//! `qlite::settings::admin_file_trusted`, with the SIDs in `ADMIN_OWNERS`) and neither is a
//! link. Read-only apart from the one call that makes the folder for an elevated update.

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
            Authorization::{ConvertSidToStringSidW, GetNamedSecurityInfoW, SE_FILE_OBJECT},
            GetTokenInformation, TokenElevation, TokenUser, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, TOKEN_ELEVATION, TOKEN_QUERY, TOKEN_USER,
        },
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
