//! Watches a pinned window's file for saves, renames and deletes, so the window can reload.
//!
//! One small thread per pinned window, asleep in `ReadDirectoryChangesW` on the file's folder
//! until something in that folder changes; it never polls. When a change names the file
//! (written, created, renamed to or away from it, or deleted), or the folder itself goes away,
//! it posts [`WM_FILE_CHANGED`] to the window, which waits for writes to settle and reloads.
//! The folder is opened for listing only, sharing read, write and delete, so it never stands
//! in the way of the user renaming, moving or deleting anything.

use std::{
    os::windows::io::AsRawHandle,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread::JoinHandle,
};

use windows::{
    core::PCWSTR,
    Win32::{
        Foundation::{CloseHandle, HANDLE, HWND, LPARAM, WPARAM},
        Storage::FileSystem::{
            CreateFileW, ReadDirectoryChangesW, FILE_FLAG_BACKUP_SEMANTICS, FILE_LIST_DIRECTORY,
            FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE, FILE_NOTIFY_INFORMATION,
            FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
        },
        System::IO::CancelSynchronousIo,
        UI::WindowsAndMessaging::{PostMessageW, WM_APP},
    },
};

qlite::distinct! { u32;
    /// Posted to the window when its file may have changed.
    pub const WM_FILE_CHANGED = WM_APP + 1;
}

pub struct Watch {
    thread: JoinHandle<()>,
    stop: Arc<AtomicBool>,
}

impl Watch {
    /// Starts watching `path` for `hwnd`. None if its folder can't be opened (a network share
    /// that refuses change notifications, say): F5 still reloads.
    pub fn start(hwnd: HWND, path: &Path) -> Option<Watch> {
        let dir = path.parent()?;
        let name: Vec<u16> = path.file_name()?.to_string_lossy().to_lowercase().encode_utf16().collect();
        // Through file access: a contained Viewer can't open the folder by name.
        let handle = qlite::documents::file_access::open_folder(dir)
            .ok()
            .map(|f| HANDLE(std::os::windows::io::IntoRawHandle::into_raw_handle(f)))?;
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = stop.clone();
        let (hwnd, handle) = (hwnd.0 as isize, handle.0 as isize);
        let thread = std::thread::Builder::new()
            .stack_size(64 * 1024)
            .spawn(move || watch(HWND(hwnd as *mut _), HANDLE(handle as *mut _), &name, &thread_stop))
            .ok()?;
        Some(Watch { thread, stop })
    }

    /// Stops watching (the window was unpinned or is closing). Doesn't wait for the thread.
    pub fn stop(self) {
        self.stop.store(true, Ordering::SeqCst);
        unsafe {
            let _ = CancelSynchronousIo(HANDLE(self.thread.as_raw_handle()));
        }
    }
}

/// `dir` opened for listing only, sharing read, write and delete, so it never stands in the
/// way of anyone renaming, moving or deleting inside it. None if it can't be opened.
pub(super) fn open_dir(dir: &Path) -> Option<HANDLE> {
    let wide: Vec<u16> = dir.as_os_str().to_string_lossy().encode_utf16().chain(Some(0)).collect();
    unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            FILE_LIST_DIRECTORY.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            None,
        )
    }
    .ok()
}

fn watch(hwnd: HWND, dir: HANDLE, name: &[u16], stop: &AtomicBool) {
    // u32-aligned, as FILE_NOTIFY_INFORMATION needs.
    let mut buf = [0u32; 1024];
    let filter = FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_SIZE;
    loop {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        let mut bytes = 0u32;
        let read = unsafe {
            ReadDirectoryChangesW(dir, buf.as_mut_ptr().cast(), (buf.len() * 4) as u32, false, filter, Some(&mut bytes), None, None)
        };
        if stop.load(Ordering::SeqCst) {
            break;
        }
        // An error means the folder went away (or the stop above raced it): let the window
        // look. Zero bytes means too many changes to list: one of them may be ours.
        let ours = read.is_err() || bytes == 0 || names_file(&buf, bytes as usize, name);
        if ours {
            unsafe {
                let _ = PostMessageW(hwnd, WM_FILE_CHANGED, WPARAM(0), LPARAM(0));
            }
        }
        if read.is_err() {
            break;
        }
    }
    unsafe {
        let _ = CloseHandle(dir);
    }
}

/// Whether any record in the buffer names the file (case-insensitively, as Windows does).
#[expect(clippy::cast_ptr_alignment, reason = "Windows aligns each record to 4 bytes, and the buffer is of u32")]
pub(super) fn names_file(buf: &[u32], len: usize, name: &[u16]) -> bool {
    let base = buf.as_ptr() as *const u8;
    let mut offset = 0usize;
    loop {
        if offset + std::mem::size_of::<FILE_NOTIFY_INFORMATION>() > len {
            return false;
        }
        let info = unsafe { &*(base.add(offset) as *const FILE_NOTIFY_INFORMATION) };
        let chars = info.FileNameLength as usize / 2;
        let units = unsafe { std::slice::from_raw_parts(info.FileName.as_ptr(), chars) };
        if String::from_utf16_lossy(units).to_lowercase().encode_utf16().eq(name.iter().copied()) {
            return true;
        }
        if info.NextEntryOffset == 0 {
            return false;
        }
        offset += info.NextEntryOffset as usize;
    }
}
