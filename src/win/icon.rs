//! The app icon embedded by build.rs (assets/qlite.ico), loaded at the exact pixel size a
//! place needs so Windows never scales a different size: the .ico carries hand-snapped 16,
//! 20, 24, 32, 40 and 48 px images for 100% to 300% scaling.

use windows::{
    core::PCWSTR,
    Win32::{
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            HiDpi::GetSystemMetricsForDpi,
            WindowsAndMessaging::{
                LoadImageW, HICON, IMAGE_ICON, LR_DEFAULTCOLOR, SM_CXICON, SM_CXSMICON,
            },
        },
    },
};

/// The icon group's resource id in assets/qlite.rc.
const APP_ICON: u16 = 1;

/// The app icon at `px` x `px`, or None if the exe was built without it.
pub fn load(px: i32) -> Option<HICON> {
    unsafe {
        let hinst = GetModuleHandleW(None).ok()?;
        // MAKEINTRESOURCE: a resource id passed as a pointer.
        let h = LoadImageW(
            hinst,
            PCWSTR(APP_ICON as usize as *const u16),
            IMAGE_ICON,
            px,
            px,
            LR_DEFAULTCOLOR,
        )
        .ok()?;
        Some(HICON(h.0))
    }
}

/// Small-icon size (title bar, tray) at `dpi`.
pub fn small_px(dpi: u32) -> i32 {
    unsafe { GetSystemMetricsForDpi(SM_CXSMICON, dpi) }
}

/// Large-icon size (taskbar, Alt+Tab) at `dpi`.
pub fn big_px(dpi: u32) -> i32 {
    unsafe { GetSystemMetricsForDpi(SM_CXICON, dpi) }
}
