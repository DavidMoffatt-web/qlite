//! Running from an MSIX package (the Microsoft Store build). Two things differ there:
//!
//! - Windows starts a packaged app at sign-in through the package's startup task, which the
//!   user turns on and off in Settings > Apps > Startup. A value under the user's `Run` key
//!   would be written to the package's private copy of the registry and never run.
//! - Files the app writes under %APPDATA% and %LOCALAPPDATA% land in the package's own folder
//!   (`%LOCALAPPDATA%\Packages\<family>\LocalCache`). qlite itself sees them at the usual paths,
//!   but Notepad, started to show the settings file or the debug log, runs outside the package
//!   and needs the real path.

use std::{
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    sync::OnceLock,
};

use windows::{
    core::{w, PCWSTR},
    Win32::{
        Foundation::{CloseHandle, APPMODEL_ERROR_NO_PACKAGE},
        Storage::{
            FileSystem::{
                CreateFileW, GetFinalPathNameByHandleW, FILE_FLAG_BACKUP_SEMANTICS, FILE_NAME_NORMALIZED,
                FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
            },
            Packaging::Appx::GetCurrentPackageFullName,
        },
        UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
    },
};

/// Whether this process runs with package identity (installed from an .msix).
pub fn packaged() -> bool {
    static PACKAGED: OnceLock<bool> = OnceLock::new();
    *PACKAGED.get_or_init(|| {
        let mut len = 0u32;
        // With no buffer this reports the length needed, or that there is no package.
        let r = unsafe { GetCurrentPackageFullName(&mut len, windows::core::PWSTR::null()) };
        r != APPMODEL_ERROR_NO_PACKAGE
    })
}

/// Opens Settings > Apps > Startup, where a packaged qlite is switched on or off at sign-in.
pub fn open_startup_settings() {
    unsafe {
        ShellExecuteW(None, w!("open"), w!("ms-settings:startupapps"), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
    }
}

/// Where `path` really is on disk, so a process outside the package can open it. Unpackaged,
/// or if the file can't be opened, `path` itself.
pub fn real_path(path: &Path) -> PathBuf {
    if !packaged() {
        return path.to_path_buf();
    }
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    unsafe {
        // No access rights asked for: only the name is read. BACKUP_SEMANTICS lets a folder open too.
        let Ok(h) = CreateFileW(
            PCWSTR(wide.as_ptr()),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            None,
        ) else {
            return path.to_path_buf();
        };
        let mut buf = vec![0u16; 1024];
        let n = GetFinalPathNameByHandleW(h, &mut buf, FILE_NAME_NORMALIZED) as usize;
        let _ = CloseHandle(h);
        if n == 0 || n >= buf.len() {
            return path.to_path_buf();
        }
        let mut s: &[u16] = &buf[..n];
        // `\\?\C:\...` -> `C:\...`; a `\\?\UNC\...` share keeps its prefix, which Notepad opens.
        let prefix: Vec<u16> = r"\\?\".encode_utf16().collect();
        if s.starts_with(&prefix) && s.get(5) == Some(&(b':' as u16)) {
            s = &s[4..];
        }
        PathBuf::from(std::ffi::OsString::from_wide(s))
    }
}
