//! The Windows side of [`qlite::pane`]: the preview handler that Outlook and Explorer ask for
//! ([`serve`]), and its registration for this user ([`apply`]).
//!
//! The handler process runs outside the host, at low integrity. It only reads: the file comes as
//! a stream and is copied to one Windows deletes when its last handle closes. The Helper gives
//! that as a handle to a Viewer it starts in the AppContainer ([`start_viewer`]), whose window
//! becomes a child of the pane.

use std::{
    cell::RefCell,
    ffi::c_void,
    io::{Read, Write},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU32, Ordering},
        Mutex,
    },
    time::{Duration, Instant},
};

use qlite::{
    debug::Event,
    launch::Launch,
    pane::{self, WindowAct, Before, Host, Types},
};
use windows::{
    core::{implement, w, Error, IUnknown, Interface, Result, GUID, HRESULT, PCWSTR, PWSTR},
    Win32::{
        Graphics::Gdi::{GetStockObject, DEFAULT_GUI_FONT},
        Foundation::{CloseHandle, BOOL, CLASS_E_NOAGGREGATION, E_ACCESSDENIED, E_FAIL, E_NOTIMPL, E_POINTER, HANDLE, HWND, LPARAM, LRESULT, RECT, S_FALSE, WAIT_OBJECT_0, WPARAM},
        System::{
            Com::{
                CoInitializeEx, CoRegisterClassObject, CoRevokeClassObject, CoTaskMemFree, IClassFactory, IClassFactory_Impl, IStream,
                CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, REGCLS_MULTIPLEUSE, STATFLAG_DEFAULT, STATSTG,
            },
            Ole::{IObjectWithSite, IObjectWithSite_Impl, IOleWindow, IOleWindow_Impl},
            Registry::{
                RegCloseKey, RegDeleteKeyValueW, RegDeleteKeyW, RegEnumValueW, RegGetValueW, RegOpenKeyExW, RegQueryInfoKeyW, RegSetKeyValueW, HKEY,
                HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, REG_DWORD, REG_SZ, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
            },
            Threading::{
                GetProcessId, TerminateProcess, WaitForSingleObject,
            },
        },
        UI::{
            Input::KeyboardAndMouse::{GetFocus, ReleaseCapture, SetCapture, SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VIRTUAL_KEY, VK_ESCAPE, VK_TAB},
            Shell::{
                AssocQueryStringW, IPreviewHandler, IPreviewHandler_Impl,
                PropertiesSystem::{IInitializeWithFile, IInitializeWithFile_Impl, IInitializeWithStream, IInitializeWithStream_Impl},
                SHChangeNotify, ASSOCF_NONE, ASSOCSTR, ASSOCSTR_PROGID, ASSOCSTR_SHELLEXTENSION, SHCNE_ASSOCCHANGED, SHCNF_IDLIST,
            },
            WindowsAndMessaging::{
                DefWindowProcW, GetAncestor, LoadCursorW, GA_ROOT, CS_DBLCLKS, IDC_ARROW, WM_CAPTURECHANGED, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP,
                WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONUP, WS_DISABLED, GetWindow, RegisterClassW, ShowWindow, GW_CHILD, WM_ERASEBKGND, WM_KEYDOWN, WNDCLASSW,
                WS_EX_NOPARENTNOTIFY, CreateWindowExW, DestroyWindow, SendMessageW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_SETFONT, WS_VISIBLE, DispatchMessageW, FindWindowExW, GetMessageW, GetWindowThreadProcessId, PostMessageW, PostQuitMessage, SetParent, SetTimer,
                SetWindowLongPtrW, SetWindowPos, ShowWindowAsync, TranslateMessage, GWL_STYLE, HWND_TOP, MSG, SWP_ASYNCWINDOWPOS, SWP_FRAMECHANGED,
                SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE, WM_CLOSE, WM_TIMER, WS_CHILD, WS_CLIPCHILDREN,
            },
        },
    },
};

use super::trace;

/// The window class of a Viewer in a pane: not the Preview's, so the Helper never hands it a
/// file or takes it for the open Preview.
pub const WINDOW_CLASS: &str = "qlite_pane";
/// The class of the handler's own window in the pane ([`make_frame`]).
pub const FRAME_CLASS: &str = "qlite_pane_frame";
/// The style of a Viewer's window in the pane.
pub const CHILD_STYLE: WINDOW_STYLE = WINDOW_STYLE(WS_CHILD.0 | WS_CLIPCHILDREN.0 | WS_DISABLED.0);
/// Shell extensions of this kind are preview handlers.
const HANDLER_KIND: &str = "{8895b1c6-b41f-4c1c-a562-0d564250836f}";
/// Tells Explorer that this handler may show files marked as downloaded without asking first,
/// as Windows' own text previewer says of itself. The reason Explorer asks is a previewer that
/// follows a file's links to another computer: a Viewer here has no network and is given the
/// one file, and this module starts it in the AppContainer or not at all. The mark stays on the
/// file. Not documented by Microsoft; seen working on Windows 11 (2026-12-23).
const UNTRUSTED: &str = "AutomaticallyPreviewUntrustedFiles";
/// A class's name for people. Outlook leaves a previewer without one out of its list, and then
/// says no previewer is installed (seen on Outlook 16.0.20625, 2026-12-23).
const DISPLAY_NAME: &str = "DisplayName";
/// The mouse left the window (Win32::UI::Controls, a feature qlite doesn't build).
const WM_MOUSELEAVE: u32 = 0x02A3;
/// The list of preview handlers, the user's or the machine's.
const HANDLER_LIST: &str = r"Software\Microsoft\Windows\CurrentVersion\PreviewHandlers";
/// qlite's own notes of what was there before: one value per key it wrote.
const NOTES: &str = r"Software\qlite\Pane\Before";
/// And the types it is registered for: one value per extension.
const REGISTERED: &str = r"Software\qlite\Pane\Types";
/// Holds [`LIST_PARTS`]: how much of [`HANDLER_LIST`] was there before qlite.
const PANE: &str = r"Software\qlite\Pane";
const LIST_PARTS: &str = "ListParts";
/// And how much of [`CLASSES_32`] was.
const CLASS_PARTS: &str = "ClassParts";
/// Where 32-bit programs, such as a 32-bit Outlook, look classes up.
const CLASSES_32: &str = r"Software\Classes\Wow6432Node\CLSID";

/// The largest attachment copied for a preview.
const MAX_COPY: u64 = 256 << 20;
/// How long copying may take, and each of starting a Viewer and waiting for its window. The host
/// waits meanwhile, and Windows calls a window hung after five seconds.
const COPY_LIMIT: Duration = Duration::from_millis(1000);
const START_LIMIT_MS: u32 = 1000;
/// (The first SVG of the day took two seconds.)
const WINDOW_LIMIT_MS: u32 = 3000;
/// How long the process waits for the next attachment before it ends.
const IDLE_TICKS: u32 = 6;
const TICK_MS: u32 = 5000;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn failed(why: &str) -> Error {
    trace(&format!("pane: {why}"));
    Error::new(E_FAIL, why)
}

// ---------------------------------------------------------------------------------------------
// The handler.

/// Preview handlers and factory locks alive in this process.
static ALIVE: AtomicU32 = AtomicU32::new(0);

/// `--preview-pane .ext`: answers for the class of `ext` until nobody has asked for a while.
pub fn serve(ext: &str) {
    let ext = ext.trim_start_matches('.').to_ascii_lowercase();
    if !pane::is_extension(&ext) {
        return;
    }
    unsafe {
        if CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_err() {
            return;
        }
        let class = GUID::from_u128(pane::clsid(&ext));
        let factory: IClassFactory = Factory { ext: ext.clone() }.into();
        let cookie = match CoRegisterClassObject(&class, &factory, CLSCTX_LOCAL_SERVER, REGCLS_MULTIPLEUSE) {
            Ok(c) => c,
            Err(e) => {
                trace(&format!("pane: register class: {e}"));
                return;
            }
        };
        let level = super::sandbox::integrity(windows::Win32::System::Threading::GetCurrentProcess()).unwrap_or(0);
        trace(&format!("pane: serving .{ext}, integrity {level:#x}"));
        SetTimer(None, 0, TICK_MS, None);
        let mut idle = 0;
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if msg.message == WM_TIMER && msg.hwnd.0.is_null() {
                idle = if ALIVE.load(Ordering::Relaxed) == 0 { idle + 1 } else { 0 };
                if idle >= IDLE_TICKS {
                    PostQuitMessage(0);
                }
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = CoRevokeClassObject(cookie);
    }
    trace("pane: done");
}

#[implement(IClassFactory)]
struct Factory {
    ext: String,
}

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(&self, outer: Option<&IUnknown>, iid: *const GUID, object: *mut *mut c_void) -> Result<()> {
        if object.is_null() || iid.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe { *object = std::ptr::null_mut() };
        if outer.is_some() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        ALIVE.fetch_add(1, Ordering::Relaxed);
        let handler: IPreviewHandler = Handler { ext: self.ext.clone(), state: RefCell::default() }.into();
        unsafe { handler.query(iid, object).ok() }
    }

    fn LockServer(&self, lock: BOOL) -> Result<()> {
        if lock.as_bool() {
            ALIVE.fetch_add(1, Ordering::Relaxed);
        } else {
            let _ = ALIVE.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1));
        }
        Ok(())
    }
}

/// The attachment to show, as the host gave it.
#[derive(Clone)]
enum Source {
    Stream(IStream),
    File(PathBuf),
}

#[derive(Default)]
struct State {
    site: Option<IUnknown>,
    source: Option<Source>,
    parent: HWND,
    rect: RECT,
    shown: Option<Shown>,
    /// Says in the pane why there is no preview.
    note: Option<HWND>,
}

/// A Viewer in the pane.
struct Shown {
    process: HANDLE,
    window: HWND,
    /// The Viewer's window is in this one, which is the handler's own ([`make_frame`]).
    frame: HWND,
    /// The attachment's copy: Windows deletes it once this and the Viewer's handle are closed.
    _copy: Option<std::fs::File>,
}

impl Shown {
    /// Asks the Viewer to close, and ends it if it hasn't after two seconds. Never waits here:
    /// Outlook is waiting for the answer.
    fn close(self) {
        let process = self.process.0 as isize;
        unsafe {
            if !self.window.0.is_null() {
                let _ = ShowWindowAsync(self.window, SW_HIDE);
                pass(self.window, self.frame, WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            if !self.frame.0.is_null() {
                let _ = ShowWindow(self.frame, SW_HIDE);
            }
        }
        let frame = self.frame.0 as isize;
        std::thread::spawn(move || unsafe {
            let process = HANDLE(process as *mut c_void);
            if WaitForSingleObject(process, 2000) != WAIT_OBJECT_0 {
                let _ = TerminateProcess(process, 1);
            }
            let _ = CloseHandle(process);
            // Only now: destroying it with the Viewer's window inside waits for the Viewer.
            if frame != 0 {
                let _ = PostMessageW(HWND(frame as *mut c_void), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        });
    }
}

/// Asks the Helper to do with the Viewer's `window` what Windows refused this process.
fn by_helper(window: HWND, frame: HWND, act: WindowAct) -> bool {
    const LIMIT_MS: u32 = 2000;
    let request = pane::WindowRequest { window: window.0 as usize as u32, frame: frame.0 as usize as u32, act };
    super::decoder_broker::window()
        .and_then(|broker| super::decoder_broker::ask_open(broker, qlite::handover::PANE_WINDOW, &request.encode(), LIMIT_MS))
        .is_some_and(|answer| answer == 1)
}

/// Posts a message to the Viewer's `window`, by the Helper if Windows refuses it from here.
fn pass(window: HWND, frame: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) {
    let refused = unsafe { PostMessageW(window, msg, wparam, lparam) }.is_err_and(|e| e.code() == E_ACCESSDENIED);
    if refused {
        by_helper(window, frame, WindowAct::Pass { msg, wparam: wparam.0, lparam: lparam.0 });
    }
}

/// Makes the window the Viewer's goes in, filling the pane. The Viewer's is disabled, so the
/// mouse comes here and is passed on: with a click on a window in the AppContainer the host
/// loses the keyboard, on this one it doesn't.
unsafe fn make_frame(parent: HWND, r: RECT) -> Result<HWND> {
    let class = wide(FRAME_CLASS);
    let class = PCWSTR(class.as_ptr());
    let cursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
    let wc = WNDCLASSW { style: CS_DBLCLKS, lpfnWndProc: Some(frame_proc), hCursor: cursor, lpszClassName: class, ..Default::default() };
    // Fails if it is there already, which is fine.
    RegisterClassW(&wc);
    let (w, h) = ((r.right - r.left).max(1), (r.bottom - r.top).max(1));
    let frame = CreateWindowExW(WS_EX_NOPARENTNOTIFY, class, PCWSTR::null(), WS_CHILD | WS_CLIPCHILDREN, r.left, r.top, w, h, parent, None, None, None)?;
    Ok(frame)
}

extern "system" fn frame_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        let pass_on = || {
            if let Ok(viewer) = GetWindow(hwnd, GW_CHILD) {
                pass(viewer, hwnd, msg, wparam, lparam);
            }
            LRESULT(0)
        };
        match msg {
            WM_LBUTTONDOWN | WM_MBUTTONDOWN => {
                // Takes effect in a host at this process's level. In Explorer, which is above
                // it, the keyboard stays with the file list.
                let _ = SetFocus(hwnd);
                SetCapture(hwnd);
                pass_on()
            }
            WM_LBUTTONUP | WM_MBUTTONUP => {
                let _ = ReleaseCapture();
                pass_on()
            }
            WM_MOUSEMOVE => {
                // For WM_MOUSELEAVE.
                let size = std::mem::size_of::<TRACKMOUSEEVENT>() as u32;
                let _ = TrackMouseEvent(&mut TRACKMOUSEEVENT { cbSize: size, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 });
                pass_on()
            }
            WM_LBUTTONDBLCLK | WM_RBUTTONUP | WM_MOUSEWHEEL | WM_MOUSEHWHEEL | WM_CAPTURECHANGED | WM_MOUSELEAVE => pass_on(),
            // Tab and Esc are the host's.
            WM_KEYDOWN if !matches!(VIRTUAL_KEY(wparam.0 as u16), VK_TAB | VK_ESCAPE) => pass_on(),
            WM_ERASEBKGND => LRESULT(1),
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

#[implement(IPreviewHandler, IInitializeWithStream, IInitializeWithFile, IOleWindow, IObjectWithSite)]
struct Handler {
    ext: String,
    state: RefCell<State>,
}

impl Drop for Handler {
    fn drop(&mut self) {
        if let Some(note) = self.state.get_mut().note.take() {
            let _ = unsafe { DestroyWindow(note) };
        }
        if let Some(shown) = self.state.get_mut().shown.take() {
            shown.close();
        }
        ALIVE.fetch_sub(1, Ordering::Relaxed);
    }
}

impl Handler {
    fn take(&self, source: Source) -> Result<()> {
        trace(&format!("pane: .{} by {}", self.ext, if matches!(source, Source::File(_)) { "file" } else { "stream" }));
        self.state.borrow_mut().source = Some(source);
        Ok(())
    }

    fn place(&self) {
        let s = self.state.borrow();
        if let Some(note) = s.note {
            let r = s.rect;
            let _ = unsafe { SetWindowPos(note, HWND_TOP, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS) };
        }
        let shown = s.shown.as_ref().map(|shown| (shown.window, shown.frame));
        let r = s.rect;
        // The Helper may be asked below, and messages sent here meanwhile are taken.
        drop(s);
        if let Some((window, frame)) = shown {
            unsafe {
                let (w, h) = ((r.right - r.left).max(1), (r.bottom - r.top).max(1));
                let _ = SetWindowPos(frame, HWND_TOP, r.left, r.top, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
                let flags = SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_SHOWWINDOW | SWP_ASYNCWINDOWPOS;
                if SetWindowPos(window, HWND_TOP, 0, 0, w, h, flags).is_err_and(|e| e.code() == E_ACCESSDENIED) {
                    by_helper(window, frame, WindowAct::Size(w, h));
                }
            }
        }
    }

    /// Shows `text` in the pane.
    fn say(&self, text: &str) -> Result<()> {
        let (parent, r) = {
            let s = self.state.borrow();
            (s.parent, s.rect)
        };
        const SS_CENTER: u32 = 1;
        let text = wide(&format!("\n\nNo preview: {text}."));
        let (style, w, h) = (WS_CHILD | WS_VISIBLE | WINDOW_STYLE(SS_CENTER), r.right - r.left, r.bottom - r.top);
        unsafe {
            let note = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), PCWSTR(text.as_ptr()), style, r.left, r.top, w, h, parent, None, None, None)?;
            SendMessageW(note, WM_SETFONT, WPARAM(GetStockObject(DEFAULT_GUI_FONT).0 as usize), LPARAM(1));
            self.forget_note();
            self.state.borrow_mut().note = Some(note);
        }
        Ok(())
    }

    fn forget_note(&self) {
        let note = self.state.borrow_mut().note.take();
        if let Some(note) = note {
            let _ = unsafe { DestroyWindow(note) };
        }
    }

    fn show(&self) -> Result<()> {
        let started = Instant::now();
        let (source, parent, rect) = {
            let s = self.state.borrow();
            (s.source.clone(), s.parent, s.rect)
        };
        let source = source.ok_or_else(|| failed("no attachment given"))?;
        let copy = copy_out(&source, &self.ext)?;
        let copied = started.elapsed();
        let (process, window) = ask_for_viewer(&copy, host_of(parent))?;
        let ready = started.elapsed();
        let frame;
        unsafe {
            let (made, why) = match make_frame(parent, rect) {
                Ok(frame) => (frame, None),
                Err(e) => (HWND::default(), Some(e)),
            };
            frame = made;
            // As the documentation asks: a child's style first, then its parent.
            let moved = || {
                SetWindowLongPtrW(window, GWL_STYLE, CHILD_STYLE.0 as isize);
                let refused = SetParent(window, frame).err()?;
                trace(&format!("pane: Windows refused to move the window ({refused}), asking the Helper"));
                let size = WindowAct::Place((rect.right - rect.left).clamp(1, 32767), (rect.bottom - rect.top).clamp(1, 32767));
                (!by_helper(window, frame, size)).then_some(refused)
            };
            if let Some(e) = why.or_else(moved) {
                Shown { process, window, frame, _copy: Some(copy) }.close();
                return Err(failed(&format!("the Viewer's window couldn't go in the pane: {e}")));
            }
        }
        let old = self.state.borrow_mut().shown.replace(Shown { process, window, frame, _copy: Some(copy) });
        if let Some(old) = old {
            old.close();
        }
        self.place();
        trace(&format!("pane: shown, copy {copied:.1?}, window {ready:.1?}, placed {:.1?}", started.elapsed()));
        Ok(())
    }
}

impl IObjectWithSite_Impl for Handler_Impl {
    fn SetSite(&self, site: Option<&IUnknown>) -> Result<()> {
        let old = std::mem::replace(&mut self.state.borrow_mut().site, site.cloned());
        drop(old);
        Ok(())
    }

    fn GetSite(&self, iid: *const GUID, out: *mut *mut c_void) -> Result<()> {
        if iid.is_null() || out.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe { *out = std::ptr::null_mut() };
        let site = self.state.borrow().site.clone().ok_or_else(|| Error::from(E_FAIL))?;
        unsafe { site.query(iid, out).ok() }
    }
}

impl IInitializeWithStream_Impl for Handler_Impl {
    fn Initialize(&self, stream: Option<&IStream>, _mode: u32) -> Result<()> {
        self.take(Source::Stream(stream.ok_or_else(|| Error::from(E_POINTER))?.clone()))
    }
}

impl IInitializeWithFile_Impl for Handler_Impl {
    fn Initialize(&self, path: &PCWSTR, _mode: u32) -> Result<()> {
        if path.is_null() {
            return Err(E_POINTER.into());
        }
        let path = PathBuf::from(unsafe { path.to_string() }.map_err(|_| Error::from(E_FAIL))?);
        self.take(Source::File(path))
    }
}

impl IOleWindow_Impl for Handler_Impl {
    fn GetWindow(&self) -> Result<HWND> {
        self.state.borrow().shown.as_ref().map(|s| s.window).ok_or_else(|| E_FAIL.into())
    }

    fn ContextSensitiveHelp(&self, _enter: BOOL) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
}

impl IPreviewHandler_Impl for Handler_Impl {
    fn SetWindow(&self, parent: HWND, rect: *const RECT) -> Result<()> {
        let window = {
            let mut s = self.state.borrow_mut();
            s.parent = parent;
            if let Some(r) = unsafe { rect.as_ref() } {
                s.rect = *r;
            }
            s.shown.as_ref().map(|s| s.frame)
        };
        if let Some(w) = window {
            let _ = unsafe { SetParent(w, parent) };
        }
        self.place();
        Ok(())
    }

    fn SetRect(&self, rect: *const RECT) -> Result<()> {
        self.state.borrow_mut().rect = *unsafe { rect.as_ref() }.ok_or_else(|| Error::from(E_POINTER))?;
        self.place();
        Ok(())
    }

    fn DoPreview(&self) -> Result<()> {
        // A host shows nothing, or words of its own, for an error: the pane says why instead.
        self.show().or_else(|e| self.say(&e.message()))
    }

    fn Unload(&self) -> Result<()> {
        self.forget_note();
        let (shown, source) = {
            let mut s = self.state.borrow_mut();
            (s.shown.take(), s.source.take())
        };
        if let Some(shown) = shown {
            shown.close();
        }
        // Released outside the borrow: letting go of a stream calls into Outlook.
        drop(source);
        Ok(())
    }

    fn SetFocus(&self) -> Result<()> {
        let frame = self.state.borrow().shown.as_ref().map(|s| s.frame);
        if let Some(frame) = frame {
            let _ = unsafe { SetFocus(frame) };
        }
        Ok(())
    }

    fn QueryFocus(&self) -> Result<HWND> {
        let focus = unsafe { GetFocus() };
        if focus.0.is_null() {
            return Err(E_FAIL.into());
        }
        Ok(focus)
    }

    fn TranslateAccelerator(&self, _msg: *const MSG) -> Result<()> {
        // Not a key of ours: the host goes on with it.
        Err(S_FALSE.into())
    }
}

/// Whose pane the window `parent` is: the program of the window it is in at the top. The pane's
/// own window may be one of Windows' helper prevhost.exe.
fn host_of(parent: HWND) -> Host {
    let program = |hwnd: HWND| {
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        super::file_managers::image_name(pid).unwrap_or_default()
    };
    let exe = program(unsafe { GetAncestor(parent, GA_ROOT) });
    let host = Host::of_program(&exe);
    trace(&format!("pane: in {} ({exe}, {})", host.name(), program(parent)));
    host
}

/// Where [`copy_out`] writes: in LocalLow, since Windows starts a preview handler at low
/// integrity, which can't write in %TEMP%.
fn copies_folder() -> Option<PathBuf> {
    super::low_dir().map(|d| d.join("tmp"))
}

/// Copies the file to a new temporary one, which Windows deletes when its last handle closes
/// (qlite deletes nothing).
fn copy_out(source: &Source, ext: &str) -> Result<std::fs::File> {
    const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
    const FILE_ATTRIBUTE_TEMPORARY: u32 = 0x0000_0100;
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let (name, modified) = match source {
        Source::File(path) => (path.file_name().map(|n| n.to_string_lossy().into_owned()), std::fs::metadata(path).and_then(|m| m.modified()).ok()),
        Source::Stream(stream) => unsafe {
            let mut stat = STATSTG::default();
            let got = stream.Stat(&mut stat, STATFLAG_DEFAULT).is_ok() && !stat.pwcsName.is_null();
            let name = if got { stat.pwcsName.to_string().ok() } else { None };
            CoTaskMemFree(Some(stat.pwcsName.0 as *const c_void));
            // Counted in 100 ns from 1601, which is 11,644,473,600 s before 1970.
            let ticks = (u64::from(stat.mtime.dwHighDateTime) << 32) | u64::from(stat.mtime.dwLowDateTime);
            let since_1970 = ticks.checked_sub(116_444_736_000_000_000).filter(|&t| t > 0);
            (name, since_1970.map(|t| std::time::UNIX_EPOCH + Duration::from_nanos(t.saturating_mul(100))))
        },
    };
    let mut original = match source {
        Source::File(path) => Some(std::fs::File::open(path).map_err(|e| failed(&format!("open: {e}")))?),
        Source::Stream(_) => None,
    };
    let n = COUNT.fetch_add(1, Ordering::Relaxed);
    let name = pane::copy_name(name.as_deref(), &pane::type_of(name.as_deref(), ext));
    let folder = copies_folder().ok_or_else(|| failed("no LocalLow folder"))?;
    std::fs::create_dir_all(&folder).map_err(|e| failed(&format!("temporary folder: {e}")))?;
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .attributes(FILE_ATTRIBUTE_TEMPORARY)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
        .open(folder.join(format!("{}{}-{n}-{name}", pane::COPY_PREFIX, std::process::id())))
        .map_err(|e| failed(&format!("temporary file: {e}")))?;
    let started = Instant::now();
    let mut buf = vec![0u8; 256 << 10];
    let mut total = 0u64;
    loop {
        let got = match (source, &mut original) {
            (Source::Stream(stream), _) => {
                let mut got = 0u32;
                unsafe { stream.Read(buf.as_mut_ptr().cast(), buf.len() as u32, Some(&mut got)) }.ok()?;
                got as usize
            }
            (_, Some(original)) => original.read(&mut buf).map_err(|e| failed(&format!("read: {e}")))?,
            (_, None) => 0,
        };
        if got == 0 {
            // A card shows the file's own time.
            if let Some(t) = modified {
                let _ = file.set_modified(t);
            }
            return Ok(file);
        }
        total += got as u64;
        if total > MAX_COPY || started.elapsed() > COPY_LIMIT {
            return Err(failed("the file is too big to show here"));
        }
        file.write_all(&buf[..got]).map_err(|e| failed(&format!("temporary file: {e}")))?;
    }
}

/// Whether `path` is a copy [`copy_out`] made.
pub fn is_copy(path: &Path) -> bool {
    let folder = |p: &Path| p.to_string_lossy().to_lowercase();
    pane::is_copy_name(path) && copies_folder().zip(path.parent()).is_some_and(|(ours, its)| folder(&ours) == folder(its))
}

/// In the Helper: starts a Viewer for `path`, for a pane of `host`, in the AppContainer and
/// nowhere else.
pub fn start_viewer(path: &Path, host: Host) -> std::result::Result<HANDLE, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let settings_path = qlite::settings::default_path();
    let (user, admin) = super::helper::container_texts(settings_path.as_deref()).ok_or("settings file unreadable")?;
    let line = qlite::cli::pane_viewer_args(path, host, super::debug::on());
    let args: Vec<&std::ffi::OsStr> = line.iter().map(|a| a.as_os_str()).collect();
    let _spawning = super::low_spawn::spawn_lock();
    let log = super::debug::for_viewer();
    let launch = Launch { settings_path, settings_text: Some(user), admin_text: admin, log: log.map(|h| h.0 as usize), ..Launch::default() };
    let started = super::container::start(&exe, &args, launch, path, log, None, None);
    for h in log.into_iter().chain(started.as_ref().ok().and_then(|s| s.1)) {
        let _ = unsafe { CloseHandle(h) };
    }
    started.map(|(s, _)| s.process).map_err(|(why, error)| format!("{}: {error}", why.name()))
}

/// Has the Helper start a Viewer for the copy open in `file`, and waits for its window.
fn ask_for_viewer(file: &std::fs::File, host: Host) -> Result<(HANDLE, HWND)> {
    let broker = super::decoder_broker::window().ok_or_else(|| failed("qlite isn't running. Start it, then select the file again"))?;
    let request = qlite::handover::pane_request(std::process::id(), file.as_raw_handle() as isize, host);
    let answer = super::decoder_broker::ask(broker, qlite::handover::SPAWN_PANE_VIEWER, &request, START_LIMIT_MS);
    let process = answer.filter(|&h| h != 0).map(|h| HANDLE(h as *mut c_void)).ok_or_else(|| failed("the Helper started no Viewer"))?;
    let pid = unsafe { GetProcessId(process) };
    let asked = Instant::now();
    loop {
        if let Some(window) = window_of(pid) {
            return Ok((process, window));
        }
        // Waits a little, or less if the Viewer ends.
        let ended = unsafe { WaitForSingleObject(process, 5) } == WAIT_OBJECT_0;
        if ended || asked.elapsed().as_millis() > u128::from(WINDOW_LIMIT_MS) {
            Shown { process, window: HWND::default(), frame: HWND::default(), _copy: None }.close();
            return Err(failed(if ended { "the Viewer ended" } else { "the Viewer made no window" }));
        }
    }
}

/// The pane window of the Viewer `pid`.
fn window_of(pid: u32) -> Option<HWND> {
    let class = wide(WINDOW_CLASS);
    let mut after = HWND::default();
    unsafe {
        while let Ok(h) = FindWindowExW(None, after, PCWSTR(class.as_ptr()), PCWSTR::null()) {
            if h.0.is_null() {
                break;
            }
            let mut owner = 0u32;
            GetWindowThreadProcessId(h, Some(&mut owner));
            if owner == pid {
                return Some(h);
            }
            after = h;
        }
    }
    None
}

// ---------------------------------------------------------------------------------------------
// The registration: this user's part of the registry (HKEY_CURRENT_USER). Classic Outlook also
// wants the classes in the machine's part, which an administrator writes once
// ([`set_machine`]); those alone take over no file type.

const USER: HKEY = HKEY_CURRENT_USER;
const MACHINE: HKEY = HKEY_LOCAL_MACHINE;

/// Whether classic Outlook is installed.
pub fn classic_outlook() -> bool {
    let exe = value(MACHINE, r"Software\Microsoft\Windows\CurrentVersion\App Paths\OUTLOOK.EXE", "");
    exe.is_some_and(|e| Path::new(e.trim().trim_matches('"')).is_file())
}

/// Whether `ext`'s class is in the machine's part as Outlook wants it: with the name, and a
/// program to start, for 64-bit and 32-bit programs, and in the list of previewers.
fn machine_has(ext: &str) -> bool {
    let class = |k: &String| value(MACHINE, k, DISPLAY_NAME).is_some() && value(MACHINE, &format!("{k}\\LocalServer32"), "").is_some();
    class_keys(ext).iter().all(class) && value(MACHINE, HANDLER_LIST, &pane::braced(pane::clsid(ext))).is_some()
}

/// What an administrator has set up for the whole computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Machine {
    No,
    /// Some types only: this version reads more than the one that did it, or it was cut short.
    Some,
    All,
}

pub fn machine() -> Machine {
    let all = Types::All.extensions();
    match all.iter().filter(|e| machine_has(e)).count() {
        0 => Machine::No,
        n if n == all.len() => Machine::All,
        _ => Machine::Some,
    }
}

/// The qlite.exe the machine's classes start, as the command line there gives it.
pub fn machine_command() -> Option<String> {
    let [class, _] = class_keys("zip");
    value(MACHINE, &format!("{class}\\LocalServer32"), "")
}

/// Writes the machine's classes, starting `exe`, for every type qlite reads. Needs an
/// administrator. If one can't be written, none stays.
pub fn set_machine(exe: &Path) -> Result<()> {
    let write = |ext: &str| -> Result<()> {
        let name = class_name(ext);
        for class in class_keys(ext) {
            set(MACHINE, &class, "", &name)?;
            set(MACHINE, &class, DISPLAY_NAME, &name)?;
            set(MACHINE, &format!("{class}\\LocalServer32"), "", &command(exe, ext))?;
        }
        set(MACHINE, HANDLER_LIST, &pane::braced(pane::clsid(ext)), &name)
    };
    Types::All.extensions().into_iter().try_for_each(write).inspect_err(|_| {
        let _ = clear_machine();
    })
}

/// Removes them again: only ids of qlite's own, those of a type only another version reads
/// included. Each value is removed by name, and a key only once it is empty.
pub fn clear_machine() -> Result<()> {
    let ours = || values(MACHINE, HANDLER_LIST).into_iter().filter(|v| pane::is_ours(v));
    let mut classes: Vec<String> = Types::All.extensions().iter().map(|e| pane::braced(pane::clsid(e))).chain(ours()).collect();
    classes.sort_unstable();
    classes.dedup();
    for class in &classes {
        remove_class(MACHINE, class);
        clear(MACHINE, HANDLER_LIST, class);
    }
    let left = ours().next().is_some() || machine() != Machine::No;
    if left { Err(Error::from(windows::Win32::Foundation::E_ACCESSDENIED)) } else { Ok(()) }
}

/// Removes the values qlite writes for the class `id` under `root`, and its keys once empty.
fn remove_class(root: HKEY, id: &str) {
    for class in class_keys_of(id) {
        let server = format!("{class}\\LocalServer32");
        clear(root, &server, "");
        for name in ["", DISPLAY_NAME, UNTRUSTED] {
            clear(root, &class, name);
        }
        remove_empty(root, &server, class.split('\\').count() - 1);
    }
}

/// What starts the handler for `ext`.
fn command(exe: &Path, ext: &str) -> String {
    format!("\"{}\" --preview-pane .{ext}", exe.display())
}

fn class_name(ext: &str) -> String {
    format!("qlite preview (.{ext})")
}

/// Makes this user's registration match `types`, on a thread of its own. With the pane off and
/// never used, this reads one registry key.
pub fn apply(types: Types) {
    static LOCK: Mutex<()> = Mutex::new(());
    std::thread::spawn(move || {
        let _one = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let Ok(exe) = std::env::current_exe() else { return };
        let command = |ext: &str| command(&exe, ext);
        let mut want = types.extensions_on(super::theme::build(), text_previewer_declares());
        if !want.is_empty() {
            let all = want.len();
            want = pane::allowed(want, classic_outlook(), machine_has);
            if want.len() < all {
                trace(&format!("pane: {} types left alone, not set up for classic Outlook", all - want.len()));
            }
        }
        let have = values(USER, REGISTERED);
        if value(USER, PANE, LIST_PARTS).is_none() && !want.is_empty() {
            let _ = set(USER, PANE, LIST_PARTS, &parts_there(USER, HANDLER_LIST).to_string());
        }
        if value(USER, PANE, CLASS_PARTS).is_none() && !want.is_empty() {
            let _ = set(USER, PANE, CLASS_PARTS, &parts_there(USER, CLASSES_32).to_string());
        }
        let gone: Vec<&str> = have.iter().map(String::as_str).filter(|e| !want.contains(e)).collect();
        // The list follows a roaming profile to another computer, the classes don't. Nor does an
        // earlier test build's class have the name.
        let class_there = |e: &str| class_keys(e).iter().all(|k| value(USER, &format!("{k}\\LocalServer32"), "").is_some() && value(USER, k, DISPLAY_NAME).is_some());
        let new: Vec<&str> = want.iter().copied().filter(|e| !have.iter().any(|h| h == e) || !class_there(e)).collect();
        unregister(&gone);
        for ext in &new {
            if let Err(e) = register(ext, &command(ext)) {
                let error = format!(".{ext}: {e}");
                super::debug::emit(|| Event::ContainerError { step: "pane register", error: &error });
                unregister(&[ext]);
            }
        }
        // Another folder than last time (an update, or a copy moved): point Windows here.
        for ext in want.iter().filter(|e| !new.contains(e)) {
            for class in class_keys(ext) {
                let key = format!("{class}\\LocalServer32");
                if value(USER, &key, "").as_deref() != Some(command(ext).as_str()) {
                    let _ = set(USER, &key, "", &command(ext));
                }
            }
        }
        if want.is_empty() && !gone.is_empty() {
            // Off: leave no empty key of qlite's behind.
            for (parts, key) in [(LIST_PARTS, HANDLER_LIST), (CLASS_PARTS, CLASSES_32)] {
                let keep = value(USER, PANE, parts).and_then(|p| p.parse().ok()).unwrap_or(usize::MAX);
                remove_empty(USER, key, keep);
                clear(USER, PANE, parts);
            }
            remove_empty(USER, REGISTERED, 3);
            remove_empty(USER, NOTES, 1);
        }
        if !gone.is_empty() || !new.is_empty() {
            unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
            trace(&format!("pane: {} types added, {} removed", new.len(), gone.len()));
        }
    });
}

/// The keys of `ext`'s class: as 64-bit programs see it, and as 32-bit ones do.
fn class_keys(ext: &str) -> [String; 2] {
    class_keys_of(&pane::braced(pane::clsid(ext)))
}

fn class_keys_of(id: &str) -> [String; 2] {
    [r"Software\Classes\CLSID", CLASSES_32].map(|k| format!("{k}\\{id}"))
}

/// Whether Windows' own text previewer says [`UNTRUSTED`] of itself: this Windows knows it.
fn text_previewer_declares() -> bool {
    let (mut on, mut bytes) = (0u32, 4u32);
    let class = w!(r"SOFTWARE\Classes\CLSID\{1531d583-8375-4d3f-b5fb-d23bbd169f22}");
    let name = wide(UNTRUSTED);
    let read = unsafe {
        RegGetValueW(HKEY_LOCAL_MACHINE, class, PCWSTR(name.as_ptr()), RRF_RT_REG_DWORD, None, Some(std::ptr::from_mut(&mut on).cast()), Some(&mut bytes))
    };
    read.is_ok() && on == 1
}

/// Registers qlite as `ext`'s preview handler, noting first what was there.
fn register(ext: &str, command: &str) -> Result<()> {
    let ours = pane::braced(pane::clsid(ext));
    set(USER, REGISTERED, ext, "")?;
    let name = class_name(ext);
    for class in class_keys(ext) {
        set(USER, &class, "", &name)?;
        set(USER, &class, DISPLAY_NAME, &name)?;
        set_number(USER, &class, UNTRUSTED, 1)?;
        set(USER, &format!("{class}\\LocalServer32"), "", command)?;
    }
    set(USER, HANDLER_LIST, &ours, &name)?;
    note_and_set(&format!(r"Software\Classes\.{ext}\shellex\{HANDLER_KIND}"), &ours)?;
    // The type's program may name a handler of its own, which goes before the extension's.
    if !handler_of(ext).is_some_and(|h| h.eq_ignore_ascii_case(&ours)) {
        if let Some(program) = associated(ASSOCSTR_PROGID, ext, None).filter(|p| !p.is_empty() && !p.contains('\\')) {
            note_and_set(&format!(r"Software\Classes\{program}\shellex\{HANDLER_KIND}"), &ours)?;
        }
    }
    Ok(())
}

/// Puts back everything [`register`] changed for `gone`. The notes are gone through once,
/// however many types go: once for each type took 11 s for all of them on a Shared host.
fn unregister(gone: &[&str]) {
    if gone.is_empty() {
        return;
    }
    let ours: Vec<String> = gone.iter().map(|ext| pane::braced(pane::clsid(ext))).collect();
    for key in values(USER, NOTES) {
        // Only where qlite's own class still is: whatever another program wrote since stays.
        let Some(before) = value(USER, NOTES, &key).as_deref().and_then(Before::decode) else { continue };
        let now = value(USER, &key, "").unwrap_or_default();
        if !ours.iter().any(|class| class.eq_ignore_ascii_case(&now)) {
            if !pane::is_ours(&now) {
                clear(USER, NOTES, &key);
            }
            continue;
        }
        match &before.value {
            Some(v) => {
                let _ = set(USER, &key, "", v);
            }
            None => {
                clear(USER, &key, "");
                remove_empty(USER, &key, before.parts);
            }
        }
        clear(USER, NOTES, &key);
    }
    for (ext, class_id) in gone.iter().zip(&ours) {
        clear(USER, HANDLER_LIST, class_id);
        remove_class(USER, class_id);
        clear(USER, REGISTERED, ext);
    }
}

/// Writes `ours` as `key`'s default value, after noting what was there (once: a note already
/// made is of the time before qlite).
fn note_and_set(key: &str, ours: &str) -> Result<()> {
    if value(USER, NOTES, key).is_none() {
        let before = Before { parts: parts_there(USER, key), value: value(USER, key, "") };
        set(USER, NOTES, key, &before.encode())?;
    }
    set(USER, key, "", ours)
}

/// The preview handler Windows uses for `ext` now.
fn handler_of(ext: &str) -> Option<String> {
    associated(ASSOCSTR_SHELLEXTENSION, ext, Some(HANDLER_KIND))
}

/// What Windows would use for files of type `ext`.
fn associated(what: ASSOCSTR, ext: &str, extra: Option<&str>) -> Option<String> {
    let ext = wide(&format!(".{ext}"));
    let extra = extra.map(wide);
    let mut buf = [0u16; 512];
    let mut len = buf.len() as u32;
    let extra = extra.as_ref().map_or(PCWSTR::null(), |e| PCWSTR(e.as_ptr()));
    let got: HRESULT = unsafe { AssocQueryStringW(ASSOCF_NONE, what, PCWSTR(ext.as_ptr()), extra, PWSTR(buf.as_mut_ptr()), &mut len) };
    got.is_ok().then(|| text(&buf))
}

fn text(buf: &[u16]) -> String {
    String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(buf.len())])
}

/// The string value `name` ("" for the default one) of `key`.
fn value(root: HKEY, key: &str, name: &str) -> Option<String> {
    let (key, name) = (wide(key), wide(name));
    let mut buf = [0u16; 2048];
    let mut bytes = std::mem::size_of_val(&buf) as u32;
    unsafe { RegGetValueW(root, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr()), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr().cast()), Some(&mut bytes)) }
        .is_ok()
        .then(|| text(&buf))
}

fn set(root: HKEY, key: &str, name: &str, data: &str) -> Result<()> {
    let (key, name, data) = (wide(key), wide(name), wide(data));
    unsafe {
        RegSetKeyValueW(root, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr()), REG_SZ.0, Some(data.as_ptr().cast()), (data.len() * 2) as u32).ok()
    }
}

fn set_number(root: HKEY, key: &str, name: &str, data: u32) -> Result<()> {
    let (key, name) = (wide(key), wide(name));
    unsafe { RegSetKeyValueW(root, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr()), REG_DWORD.0, Some(std::ptr::from_ref(&data).cast()), 4).ok() }
}

/// Removes one value. The key stays.
fn clear(root: HKEY, key: &str, name: &str) {
    let (key, name) = (wide(key), wide(name));
    unsafe {
        let _ = RegDeleteKeyValueW(root, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr()));
    }
}

fn open(root: HKEY, key: &str) -> Option<HKEY> {
    let key = wide(key);
    let mut h = HKEY::default();
    unsafe { RegOpenKeyExW(root, PCWSTR(key.as_ptr()), 0, KEY_READ, &mut h) }.is_ok().then_some(h)
}

/// The names of `key`'s values.
fn values(root: HKEY, key: &str) -> Vec<String> {
    let Some(h) = open(root, key) else { return Vec::new() };
    let mut out = Vec::new();
    let mut buf = [0u16; 1024];
    loop {
        let mut len = buf.len() as u32;
        let r = unsafe { RegEnumValueW(h, out.len() as u32, PWSTR(buf.as_mut_ptr()), &mut len, None, None, None, None) };
        if r.is_err() {
            break;
        }
        out.push(String::from_utf16_lossy(&buf[..len as usize]));
    }
    unsafe {
        let _ = RegCloseKey(h);
    }
    out
}

/// How many of `key`'s leading path parts are there.
fn parts_there(root: HKEY, key: &str) -> usize {
    let parts: Vec<&str> = key.split('\\').collect();
    (1..=parts.len()).take_while(|n| open(root, &parts[..*n].join("\\")).map(|h| unsafe { RegCloseKey(h) }).is_some()).count()
}

/// Removes `key` and its parents down to its first `keep` parts, as long as each is empty.
fn remove_empty(root: HKEY, key: &str, keep: usize) {
    let parts: Vec<&str> = key.split('\\').collect();
    // Never `Software` itself, whatever the note says.
    for n in (keep.max(1).saturating_add(1)..=parts.len()).rev() {
        let key = parts[..n].join("\\");
        let Some(h) = open(root, &key) else { continue };
        let (mut subkeys, mut values) = (1u32, 1u32);
        unsafe {
            let read = RegQueryInfoKeyW(h, PWSTR::null(), None, None, Some(&mut subkeys), None, None, Some(&mut values), None, None, None, None);
            let _ = RegCloseKey(h);
            if read.is_err() || subkeys != 0 || values != 0 {
                return;
            }
            let key = wide(&key);
            let _ = RegDeleteKeyW(root, PCWSTR(key.as_ptr()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Registry::{RegCreateKeyW, RegDeleteTreeW, RegOverridePredefKey};

    /// The machine's part of the registry, for this process: a key of the user's. Undone, and
    /// that key removed, at the end.
    struct StandIn(&'static str);

    impl StandIn {
        fn new(key: &'static str) -> StandIn {
            let mut h = HKEY::default();
            let name = wide(key);
            unsafe {
                RegCreateKeyW(USER, PCWSTR(name.as_ptr()), &mut h).ok().unwrap();
                RegOverridePredefKey(MACHINE, h).ok().unwrap();
                let _ = RegCloseKey(h);
            }
            StandIn(key)
        }
    }

    impl Drop for StandIn {
        fn drop(&mut self) {
            let name = wide(self.0);
            unsafe {
                let _ = RegOverridePredefKey(MACHINE, HKEY::default());
                let _ = RegDeleteTreeW(USER, PCWSTR(name.as_ptr()));
            }
        }
    }

    #[test]
    fn setting_outlook_up_and_taking_it_out_leaves_everything_else() {
        let _machine = StandIn::new(r"Software\qlite-test-machine");
        let other = r"Software\Classes\CLSID\{11111111-2222-3333-4444-555555555555}";
        set(MACHINE, &format!("{other}\\LocalServer32"), "", "other.exe").unwrap();
        set(MACHINE, HANDLER_LIST, "{11111111-2222-3333-4444-555555555555}", "Other").unwrap();
        // A type only another version of qlite reads.
        let later = pane::braced(pane::clsid("notyetatype"));
        set(MACHINE, HANDLER_LIST, &later, "qlite preview (.notyetatype)").unwrap();
        set(MACHINE, &format!("Software\\Classes\\CLSID\\{later}"), DISPLAY_NAME, "x").unwrap();
        assert_eq!(machine(), Machine::No);

        set_machine(Path::new(r"C:\Program Files\qlite\qlite.exe")).unwrap();
        assert_eq!(machine(), Machine::All);
        assert_eq!(machine_command().as_deref(), Some(r#""C:\Program Files\qlite\qlite.exe" --preview-pane .zip"#));
        assert!(machine_has("pdf") && machine_has("xlsx") && machine_has("docx"));
        assert_eq!(values(MACHINE, HANDLER_LIST).len(), Types::All.extensions().len() + 2);

        clear_machine().unwrap();
        assert_eq!(machine(), Machine::No);
        assert_eq!(values(MACHINE, HANDLER_LIST), ["{11111111-2222-3333-4444-555555555555}"]);
        assert_eq!(value(MACHINE, &format!("{other}\\LocalServer32"), "").as_deref(), Some("other.exe"));
        for ext in ["zip", "notyetatype"] {
            assert!(class_keys(ext).iter().all(|k| open(MACHINE, k).is_none()), "{ext}");
        }
    }
}
