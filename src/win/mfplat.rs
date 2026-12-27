//! The few mfplat.dll functions qlite calls, found at run time instead of linked.
//!
//! Windows N editions without the Media Feature Pack, and Windows Server without its Media
//! Foundation feature, have no mfplat.dll. Linked statically, qlite.exe wouldn't start there
//! at all; loaded here, only a HEIC photo (which then falls back to WIC) or an audio or video
//! file (which says why it can't play) notices. The DLL is loaded the first time one of those
//! is opened, so other previews never map it.

use std::{ffi::c_void, sync::OnceLock};

use windows::{
    core::{s, w, Interface, Result, GUID, HRESULT},
    Win32::{
        Foundation::ERROR_MOD_NOT_FOUND,
        Media::MediaFoundation::{IMFActivate, IMFByteStream, IMFMediaBuffer, IMFMediaType, IMFSample, IMFSourceResolver, MFT_ENUM_FLAG_LOCALMFT, MFT_ENUM_FLAG_SORTANDFILTER, MFT_ENUM_FLAG_SYNCMFT, MFT_REGISTER_TYPE_INFO},
        System::Com::CoTaskMemFree,
        System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32},
    },
};

type Out = unsafe extern "system" fn(*mut *mut c_void) -> HRESULT;

struct Mfplat {
    startup: unsafe extern "system" fn(u32, u32) -> HRESULT,
    shutdown: unsafe extern "system" fn() -> HRESULT,
    create_media_type: Out,
    create_sample: Out,
    create_memory_buffer: unsafe extern "system" fn(u32, *mut *mut c_void) -> HRESULT,
    create_source_resolver: Out,
    byte_stream_on_stream: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
    #[allow(clippy::type_complexity)]
    tenum_ex: unsafe extern "system" fn(GUID, u32, *const MFT_REGISTER_TYPE_INFO, *const MFT_REGISTER_TYPE_INFO, *mut *mut Option<IMFActivate>, *mut u32) -> HRESULT,
}

fn lib() -> Result<&'static Mfplat> {
    static LIB: OnceLock<Option<Mfplat>> = OnceLock::new();
    LIB.get_or_init(|| unsafe {
        let lib = LoadLibraryExW(w!("mfplat.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
        macro_rules! f {
            ($name:literal) => {
                std::mem::transmute(GetProcAddress(lib, s!($name))?)
            };
        }
        Some(Mfplat {
            startup: f!("MFStartup"),
            shutdown: f!("MFShutdown"),
            create_media_type: f!("MFCreateMediaType"),
            create_sample: f!("MFCreateSample"),
            create_memory_buffer: f!("MFCreateMemoryBuffer"),
            create_source_resolver: f!("MFCreateSourceResolver"),
            byte_stream_on_stream: f!("MFCreateMFByteStreamOnStream"),
            tenum_ex: f!("MFTEnumEx"),
        })
    })
    .as_ref()
    .ok_or_else(|| HRESULT::from_win32(ERROR_MOD_NOT_FOUND.0).into())
}

/// Whether Media Foundation is on this machine (loads it on first call).
pub fn available() -> bool {
    lib().is_ok()
}

unsafe fn out<T: Interface>(call: impl FnOnce(*mut *mut c_void) -> HRESULT) -> Result<T> {
    let mut p = std::ptr::null_mut();
    call(&mut p).ok()?;
    Ok(T::from_raw(p))
}

pub unsafe fn startup(version: u32, flags: u32) -> Result<()> {
    (lib()?.startup)(version, flags).ok()
}

pub unsafe fn shutdown() -> Result<()> {
    (lib()?.shutdown)().ok()
}

pub unsafe fn create_media_type() -> Result<IMFMediaType> {
    let f = lib()?.create_media_type;
    out(|p| f(p))
}

pub unsafe fn create_sample() -> Result<IMFSample> {
    let f = lib()?.create_sample;
    out(|p| f(p))
}

pub unsafe fn create_memory_buffer(max_length: u32) -> Result<IMFMediaBuffer> {
    let f = lib()?.create_memory_buffer;
    out(|p| f(max_length, p))
}

pub unsafe fn create_source_resolver() -> Result<IMFSourceResolver> {
    let f = lib()?.create_source_resolver;
    out(|p| f(p))
}

/// A Media Foundation byte stream that reads `stream`.
pub unsafe fn byte_stream_on_stream(stream: &windows::Win32::System::Com::IStream) -> Result<IMFByteStream> {
    let f = lib()?.byte_stream_on_stream;
    out(|p| f(stream.as_raw(), p))
}

/// The installed software decoders in `category` that take `input`, best first.
pub fn decoders(category: GUID, input: &MFT_REGISTER_TYPE_INFO) -> Result<Vec<IMFActivate>> {
    let flags = MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_LOCALMFT | MFT_ENUM_FLAG_SORTANDFILTER;
    let mut list: *mut Option<IMFActivate> = std::ptr::null_mut();
    let mut n = 0u32;
    unsafe {
        (lib()?.tenum_ex)(category, flags.0 as u32, input, std::ptr::null(), &mut list, &mut n).ok()?;
        if list.is_null() {
            return Ok(vec![]);
        }
        // Take ownership of each entry, then free the array itself.
        let found = (0..n as usize).filter_map(|i| std::ptr::read(list.add(i))).collect();
        CoTaskMemFree(Some(list as *const _));
        Ok(found)
    }
}
