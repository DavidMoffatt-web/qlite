//! Font files for the font preview: loaded by GDI for this process only, and WOFF2 unpacked
//! by DirectWrite (see `qlite::documents::font`).

use std::any::Any;

use windows::Win32::{
    Foundation::HANDLE,
    Graphics::{
        DirectWrite::{DWriteCreateFactory, IDWriteFactory5, DWRITE_CONTAINER_TYPE_WOFF2, DWRITE_FACTORY_TYPE_ISOLATED},
        Gdi::{AddFontMemResourceEx, RemoveFontMemResourceEx},
    },
};

/// A font GDI holds for this process; removed when dropped.
struct Loaded(HANDLE);

impl Drop for Loaded {
    fn drop(&mut self) {
        unsafe {
            let _ = RemoveFontMemResourceEx(self.0);
        }
    }
}

/// Loads `sfnt` (a TrueType/OpenType face or collection) privately: GDI copies it, so the
/// bytes can go once this returns, and no other program can see or use the font.
pub fn load(sfnt: &[u8]) -> Result<Box<dyn Any>, String> {
    let len = u32::try_from(sfnt.len()).map_err(|_| "it is too big".to_string())?;
    let mut count = 0u32;
    // The count is written through this pointer (the binding declares it `*const`).
    let h = unsafe { AddFontMemResourceEx(sfnt.as_ptr().cast(), len, None, std::ptr::from_mut(&mut count).cast_const()) };
    if h.is_invalid() || count == 0 {
        return Err("Windows doesn't accept it as a font".to_string());
    }
    Ok(Box::new(Loaded(h)))
}

/// The sfnt inside a WOFF2 file, unpacked by DirectWrite (Windows 10 1703 and later). An
/// isolated factory: nothing is shared with, or added to, the system's font cache.
pub fn unpack_woff2(woff2: &[u8]) -> Result<Vec<u8>, String> {
    const MAX: u64 = qlite::documents::font::woff::MAX_SFNT as u64;
    let len = u32::try_from(woff2.len()).map_err(|_| "it is too big".to_string())?;
    unsafe {
        let factory: IDWriteFactory5 = DWriteCreateFactory(DWRITE_FACTORY_TYPE_ISOLATED).map_err(|e| format!("this Windows can't unpack WOFF2 ({e})"))?;
        let stream = factory.UnpackFontFile(DWRITE_CONTAINER_TYPE_WOFF2, woff2.as_ptr().cast(), len).map_err(|e| e.message().to_string())?;
        let size = stream.GetFileSize().map_err(|e| e.message().to_string())?;
        if size == 0 || size > MAX {
            return Err("the font inside is too big".to_string());
        }
        let mut at = std::ptr::null_mut();
        let mut ctx = std::ptr::null_mut();
        stream.ReadFileFragment(&mut at, 0, size, &mut ctx).map_err(|e| e.message().to_string())?;
        let out = std::slice::from_raw_parts(at as *const u8, size as usize).to_vec();
        stream.ReleaseFileFragment(ctx);
        Ok(out)
    }
}
