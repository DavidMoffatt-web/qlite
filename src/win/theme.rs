//! Win32 side of the theme: Windows' app mode, the dark title bar, and dark popup menus.
//! What is drawn in each mode is decided in `qlite::documents::theme`.

use windows::{
    core::{w, PCSTR, PCWSTR},
    Win32::{
        Foundation::{BOOL, HMODULE, HWND, LPARAM},
        Graphics::Dwm::{DwmSetWindowAttribute, DWMWINDOWATTRIBUTE},
        System::{
            LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW},
            Registry::{RegGetValueW, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ},
        },
    },
};

use qlite::documents::theme::Choice;

/// Whether Windows' apps are in dark mode ("Choose your default app mode"). Light when the
/// value is missing (Windows before 10 1607, or never set).
pub fn system_dark() -> bool {
    let mut value = 1u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    let ok = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut value as *mut u32).cast()),
            Some(&mut size),
        )
        .is_ok()
    };
    ok && value == 0
}

/// Whether `choice` means dark right now.
pub fn resolve(choice: Choice) -> bool {
    choice.is_dark(choice == Choice::System && system_dark())
}

/// True if a WM_SETTINGCHANGE's `lparam` says the app mode (or accent) changed.
///
/// # Safety
/// `lparam` must be the LPARAM of a WM_SETTINGCHANGE being handled.
pub unsafe fn is_color_change(lparam: LPARAM) -> bool {
    if lparam.0 == 0 {
        return false;
    }
    PCWSTR(lparam.0 as *const u16).to_string().is_ok_and(|s| s == "ImmersiveColorSet")
}

/// Dark or light title bar and borders for `hwnd`. Windows 10 20H1 and later take attribute
/// 20; 1809 to 1909 took 19. Older Windows ignores both.
pub fn title_bar(hwnd: HWND, dark: bool) {
    let on = BOOL::from(dark);
    for attr in [20, 19] {
        let set = unsafe {
            DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(attr), (&on as *const BOOL).cast(), std::mem::size_of::<BOOL>() as u32)
        };
        if set.is_ok() {
            return;
        }
    }
}

/// Windows' build number, 0 if it can't be read.
pub(super) fn build() -> u32 {
    let mut buf = [0u16; 16];
    let mut size = std::mem::size_of_val(&buf) as u32;
    let ok = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion"),
            w!("CurrentBuildNumber"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
        .is_ok()
    };
    if !ok {
        return 0;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len]).trim().parse().unwrap_or(0)
}

/// Popup menus (the tray menu) in this process: dark, light, or as Windows is.
///
/// Windows has no documented switch for this. Explorer and Notepad use uxtheme's
/// SetPreferredAppMode (ordinal 135) and FlushMenuThemes (ordinal 136), present since
/// Windows 10 1903 (build 18362); on older Windows, or if they are missing, menus stay light.
#[expect(clippy::disallowed_methods, reason = "SetDefaultDllDirectories limits it to System32 from the start")]
pub fn menus(choice: Choice) {
    if build() < 18362 {
        return;
    }
    // PreferredAppMode: 1 follows Windows, 2 forces dark, 3 forces light.
    let mode: i32 = match choice {
        Choice::System => 1,
        Choice::Dark => 2,
        Choice::Light => 3,
    };
    unsafe {
        let module = match GetModuleHandleW(w!("uxtheme.dll")) {
            Ok(m) => m,
            Err(_) => match LoadLibraryW(w!("uxtheme.dll")) {
                Ok(m) => m,
                Err(_) => return,
            },
        };
        let ordinal = |n: usize| GetProcAddress(module, PCSTR(n as *const u8));
        if let Some(set) = ordinal(135) {
            let set: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(set);
            set(mode);
        }
        flush_menus_in(module);
    }
}

/// Makes open and future menus pick up a changed app mode.
pub fn flush_menus() {
    if build() < 18362 {
        return;
    }
    unsafe {
        if let Ok(module) = GetModuleHandleW(w!("uxtheme.dll")) {
            flush_menus_in(module);
        }
    }
}

unsafe fn flush_menus_in(module: HMODULE) {
    if let Some(flush) = GetProcAddress(module, PCSTR(136 as *const u8)) {
        let flush: unsafe extern "system" fn() = std::mem::transmute(flush);
        flush();
    }
}
