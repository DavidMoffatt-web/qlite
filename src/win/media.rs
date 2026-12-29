//! Plays audio and video for `qlite::documents::media` with Media Foundation's Media Session
//! and the decoders Windows has, or qlite's own for an AV1 or VP9 video it has none for
//! (`own_decoder`).
//!
//! Audio goes to Windows' audio renderer. Video goes to a sample grabber that asks for the
//! decoder's own NV12 frames in ordinary memory (no Direct3D device is ever handed to Media
//! Foundation, so no GPU is used); the grabber converts the latest one to a picture, turned
//! upright where the file says so, and wakes the window, which paints it like any picture.
//! A file whose type can't be read is given RGB32 by Windows' video processor instead. The
//! session's clock keeps the frames in time with the sound.
//!
//! mf.dll and mfplat.dll (see `mfplat`) are loaded when the first file plays rather than
//! linked, so qlite.exe still starts where Media Foundation isn't installed (Windows N
//! without the Media Feature Pack, Windows Server without its Media Foundation feature);
//! those files then say why they can't be played.
//!
//! A sandboxed Viewer may not make code at run time, and Windows' Windows Media Video
//! decoders (WMV 7 to 9, VC-1) do as they run: they would crash it on the first frame. Such
//! a file (a `.wmv`, or any file whose video turns out to be one of those) plays in a
//! throwaway player instead, `qlite.exe --play-media` (see `qlite::media_pipe`), which keeps
//! every other rule, reads the file only through its pipe, and ends with the preview.

use std::{
    ffi::c_void,
    os::windows::ffi::OsStrExt,
    path::Path,
    sync::{mpsc, Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};

use super::mfplat;
use qlite::media_pipe::{ChildEngine, Pipes, Process, ReadAt, Wake};
use qlite::documents::{
    media::{missing, nv12_upright, Caps, Engine, Event, MediaInfo, Nv12, Speed, Step},
    Bitmap,
};
use windows::{
    core::{implement, w, Interface, BSTR, GUID, HRESULT, IUnknown, PCWSTR, PROPVARIANT},
    Win32::{
        Foundation::{BOOL, E_FAIL, E_NOTIMPL, E_OUTOFMEMORY, S_FALSE, S_OK, STG_E_ACCESSDENIED, STG_E_INVALIDFUNCTION},
        Media::MediaFoundation::*,
        System::{
            Com::{
                CoInitializeEx, ISequentialStream_Impl, IStream, IStream_Impl, COINIT_APARTMENTTHREADED, LOCKTYPE,
                STATFLAG, STATSTG, STGC, STGTY_STREAM, STREAM_SEEK, STREAM_SEEK_CUR, STREAM_SEEK_END,
                STREAM_SEEK_SET,
            },
            LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32},
        },
        UI::Shell::PropertiesSystem::{IPropertyStore, PROPERTYKEY},
    },
};

/// The functions qlite needs from mf.dll, found when the first file plays.
struct Mf {
    create_session: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
    create_topology: unsafe extern "system" fn(*mut *mut c_void) -> HRESULT,
    create_node: unsafe extern "system" fn(MF_TOPOLOGY_TYPE, *mut *mut c_void) -> HRESULT,
    audio_renderer: unsafe extern "system" fn(*mut *mut c_void) -> HRESULT,
    sample_grabber: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> HRESULT,
    get_service: unsafe extern "system" fn(*mut c_void, *const GUID, *const GUID, *mut *mut c_void) -> HRESULT,
}

const NO_MF: &str =
    "Windows Media Foundation isn't installed, so audio and video can't be played here (on Windows N, install the Media Feature Pack)";

fn mf() -> Result<&'static Mf, String> {
    static MF: OnceLock<Option<Mf>> = OnceLock::new();
    MF.get_or_init(|| unsafe {
        if !mfplat::available() {
            return None;
        }
        let lib = LoadLibraryExW(w!("mf.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
        macro_rules! f {
            ($name:literal) => {
                std::mem::transmute(GetProcAddress(lib, windows::core::s!($name))?)
            };
        }
        Some(Mf {
            create_session: f!("MFCreateMediaSession"),
            create_topology: f!("MFCreateTopology"),
            create_node: f!("MFCreateTopologyNode"),
            audio_renderer: f!("MFCreateAudioRendererActivate"),
            sample_grabber: f!("MFCreateSampleGrabberSinkActivate"),
            get_service: f!("MFGetService"),
        })
    })
    .as_ref()
    .ok_or_else(|| NO_MF.to_string())
}

/// Calls an mf.dll function that hands back one interface.
unsafe fn out<T: Interface>(call: impl FnOnce(*mut *mut c_void) -> HRESULT) -> windows::core::Result<T> {
    let mut p = std::ptr::null_mut();
    call(&mut p).ok()?;
    Ok(T::from_raw(p))
}

unsafe fn service<T: Interface>(mf: &Mf, object: &impl Interface, guid: &GUID) -> windows::core::Result<T> {
    out(|p| (mf.get_service)(object.as_raw(), guid, &T::IID, p))
}

/// What a failed open or play says, in words.
fn reason(e: &windows::core::Error) -> String {
    match e.code() {
        MF_E_TOPO_CODEC_NOT_FOUND => "Windows has no decoder for this file's audio or video".to_string(),
        MF_E_UNSUPPORTED_BYTESTREAM_TYPE | MF_E_UNSUPPORTED_FORMAT | MF_E_INVALIDMEDIATYPE | MF_E_UNSUPPORTED_SCHEME => {
            "Windows can't play this kind of file".to_string()
        }
        E_OUTOFMEMORY => "There wasn't enough memory to play this file (0x8007000E)".to_string(),
        MF_E_INVALID_FILE_FORMAT | MF_E_INVALID_FORMAT => "This file is damaged or isn't what its name says".to_string(),
        _ => format!("Windows couldn't play this file ({:#010X})", e.code().0 as u32),
    }
}

/// The streams a session was asked to play: whether each is video, and its subtype.
type Streams = Vec<(bool, GUID)>;

/// What a failed play says, naming the stream Windows has no decoder for.
fn play_reason(e: &windows::core::Error, streams: &Streams) -> String {
    if e.code() == MF_E_TOPO_CODEC_NOT_FOUND {
        if let Some((video, subtype)) = streams.iter().find(|(video, subtype)| !has_decoder(*video, subtype)) {
            super::trace(&format!("no decoder for {} {subtype:?}", if *video { "video" } else { "audio" }));
            return if *video { missing::video(subtype.data1) } else { missing::audio(subtype.data1) };
        }
    }
    reason(e)
}

/// Whether Windows lists a decoder for this kind of stream. True if it can't be asked.
fn has_decoder(video: bool, subtype: &GUID) -> bool {
    let (category, major) = if video { (MFT_CATEGORY_VIDEO_DECODER, MFMediaType_Video) } else { (MFT_CATEGORY_AUDIO_DECODER, MFMediaType_Audio) };
    let input = MFT_REGISTER_TYPE_INFO { guidMajorType: major, guidSubtype: *subtype };
    mfplat::decoders(category, &input).map_or(true, |d| !d.is_empty())
}

/// qlite's own decoder for a video Windows has none for (`QLITE_OWN_DECODERS` set: even where
/// it has one, for testing).
#[cfg(feature = "own-decoders")]
unsafe fn own_decoder(native: &IMFMediaType) -> Option<IMFTransform> {
    let subtype = native.GetGUID(&MF_MT_SUBTYPE).ok()?;
    let ours = [MFVideoFormat_AV1, MFVideoFormat_VP90].contains(&subtype);
    if !ours || (has_decoder(true, &subtype) && std::env::var_os("QLITE_OWN_DECODERS").is_none()) {
        return None;
    }
    super::own_decoder::for_video(native, &raw_type(native).ok()?.0)
}

#[cfg(not(feature = "own-decoders"))]
unsafe fn own_decoder(_: &IMFMediaType) -> Option<IMFTransform> {
    None
}

/// Said by `build` when the video's decoder writes code as it runs and this process may not
/// make code: the file goes to a throwaway player. Never shown.
const WRITES_CODE: HRESULT = MF_E_DISABLED_IN_SAFEMODE;

/// Opens `path` for the preview: here, or, where its decoder would need to make code in a
/// sandboxed Viewer, in a throwaway player process (`qlite::media_pipe`).
pub fn open(path: &Path) -> Result<Box<dyn Engine>, String> {
    let mf = mf()?;
    // The last file's decoders and audio device are let go before this one takes its own.
    wait_closed();
    if super::sandbox::no_run_time_code() && qlite::documents::media::needs_run_time_code(path) {
        return open_in_player(path);
    }
    // Where Media Foundation can't open the file by name (a contained Viewer): it reads a
    // handle of the Viewer's own instead. The name still tells it what kind of file.
    let own = || -> Result<Option<Arc<dyn ReadAt>>, String> {
        if qlite::documents::file_access::by_name() {
            return Ok(None);
        }
        let file = qlite::documents::file_access::open_own(path).map_err(|e| reason(&windows::core::Error::from_hresult(HRESULT::from_win32(e.raw_os_error().unwrap_or(5) as u32))))?;
        Ok(Some(Arc::new(file)))
    };
    match unsafe { MfEngine::open(mf, path, own()?, Arc::new(super::platform::wake)) } {
        Ok(engine) => Ok(Box::new(engine)),
        // A WMV or VC-1 stream in a file of another name (an .avi, say).
        Err(e) if e.code() == WRITES_CODE => {
            wait_closed();
            open_in_player(path)
        }
        Err(e) => Err(reason(&e)),
    }
}

/// How long the Viewer waits for a throwaway player to open its file.
const PLAYER_OPEN_LIMIT: Duration = Duration::from_secs(15);

/// Plays `path` in a throwaway player (`qlite.exe --play-media`): started by the Helper for a
/// sandboxed Viewer, which may start no process; the Viewer reads the file for it.
fn open_in_player(path: &Path) -> Result<Box<dyn Engine>, String> {
    let file: Arc<dyn ReadAt> = Arc::new(qlite::documents::file_access::open_own(path).map_err(|_| "This file couldn't be read".to_string())?);
    let pipes = spawn_player().map_err(|e| {
        super::trace(&format!("video player not started: {e}"));
        "The video player couldn't be started".to_string()
    })?;
    // Only the name goes to the player (its type, for the decoder), never the folder.
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    super::trace(&format!("video plays in its own process: {name}"));
    let engine = ChildEngine::open(pipes, &name, file, Arc::new(super::platform::wake), |text| super::trace(&format!("player: {text}")), PLAYER_OPEN_LIMIT)?.mute_first(muted());
    Ok(Box::new(engine))
}

/// Starts a throwaway player: asked of the Helper by a sandboxed Viewer, else started here.
fn spawn_player() -> std::io::Result<Pipes> {
    if let Some(broker) = super::decoder_broker::window() {
        return super::decoder_broker::spawn_player(broker);
    }
    // No Helper: this Viewer kept the right to start processes. The player inherits its low
    // integrity and the sandbox mark, and applies its rules itself.
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    let mut child = Command::new(std::env::current_exe()?)
        .arg("--play-media")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(0x0800_0000)
        .spawn()?;
    let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(std::io::ErrorKind::BrokenPipe.into());
    };
    Ok(Pipes { stdin: Box::new(stdin), stdout: Box::new(stdout), process: Box::new(Player(child)) })
}

struct Player(std::process::Child);

impl Process for Player {
    fn end(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// `qlite.exe --play-media`: plays the one file the Viewer sends over stdin, until the Viewer
/// lets it go (see `qlite::media_pipe`).
pub fn serve_player() {
    // No window and no message loop here: Media Foundation's objects live in the
    // multithreaded apartment (the open's own single-threaded ask is then refused, harmlessly).
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
    }
    let Ok(mf) = mf() else { return };
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    qlite::media_pipe::serve(stdin, stdout, |name, file, wake| {
        let engine = unsafe { MfEngine::open(mf, Path::new(name), Some(file), wake) }.map_err(|e| reason(&e))?;
        Ok(Box::new(engine) as Box<dyn Engine>)
    });
}

/// How long opening a file, or leaving the Viewer, waits for the last file to close.
const CLOSE_LIMIT: Duration = Duration::from_millis(500);

/// Signalled once the last file dropped has closed and let go of everything.
static CLOSING: Mutex<Option<mpsc::Receiver<()>>> = Mutex::new(None);

/// Waits (briefly) for the last file dropped to finish closing. Closing runs in the
/// background, so letting a preview go never waits; the next file, or the Viewer's exit,
/// does instead.
pub fn wait_closed() {
    let closing = CLOSING.lock().unwrap().take();
    if let Some(rx) = closing {
        let _ = rx.recv_timeout(CLOSE_LIMIT);
    }
}

/// The negotiated shape of the video frames: width, height and the distance from one row to
/// the next in bytes (negative: the rows are stored bottom-up).
#[derive(Clone, Copy)]
struct Shape {
    width: i32,
    height: i32,
    stride: i32,
    /// Degrees to turn each frame clockwise to show it upright (a phone clip's rotate tag:
    /// how far it was turned anticlockwise when stored).
    turn: u32,
    /// The frames are the decoder's own NV12 (else RGB32 from the video processor), of
    /// which the top-left `show` is picture.
    nv12: Option<Nv12Shape>,
}

#[derive(Clone, Copy)]
struct Nv12Shape {
    show: (i32, i32),
    hd: bool,
    full_range: bool,
}

/// What the player's threads share with the window.
struct Shared {
    state: Mutex<Inner>,
    /// Repaints the preview (or, in the throwaway player, wakes its loop).
    wake: Wake,
}

struct Inner {
    /// The session's news, for the transport to take.
    events: Vec<Event>,
    /// The speed last asked for, reported when the session says it changed.
    speed: Speed,
    shape: Option<Shape>,
    frame: Option<Arc<Bitmap>>,
    /// Frames the grabber handed over, and when the first and last came: how smoothly the
    /// file played, for the debug log.
    frames: u32,
    /// Frames left out because they came too late.
    skipped: u32,
    first_last: Option<(Instant, Instant)>,
    /// A jump whose picture hasn't come yet: when it was asked for, and to where.
    jump: Option<(Instant, Duration)>,
}

impl Shared {
    fn event(&self, e: Event) {
        self.state.lock().unwrap().events.push(e);
    }

    /// A frame from the grabber: copied upright into a bitmap the window can paint.
    fn frame(&self, data: &[u8]) {
        let mut s = self.state.lock().unwrap();
        let Some(Shape { width, height, stride, turn, nv12 }) = s.shape else { return };
        if let Some(n) = nv12 {
            let pitch = stride.unsigned_abs().max(width as u32) as usize;
            let rows = (data.len() * 2 / 3 / pitch.max(1)).max(height as usize);
            let f = Nv12 { data, pitch, rows, width: n.show.0 as usize, height: n.show.1 as usize, hd: n.hd, full_range: n.full_range };
            if !f.whole() {
                return;
            }
            let bytes = f.width * f.height * 4;
            let mut bgrx = match s.frame.take().map(Arc::try_unwrap) {
                Some(Ok(b)) if b.bgrx.len() == bytes => b.bgrx,
                _ => vec![0u8; bytes],
            };
            let (w, h) = nv12_upright(&f, turn, &mut bgrx);
            self.shown(&mut s, Bitmap { alpha: false, width: w as i32, height: h as i32, bgrx });
            return;
        }
        let row = (width * 4) as usize;
        let pitch = stride.unsigned_abs() as usize;
        if width <= 0 || height <= 0 || pitch < row {
            return;
        }
        let rows = (data.len() / pitch).min(height as usize);
        // Reuse the last frame's memory if the window is done with it.
        let mut bgrx = match s.frame.take().map(Arc::try_unwrap) {
            Some(Ok(b)) if b.bgrx.len() == row * rows => b.bgrx,
            _ => vec![0u8; row * rows],
        };
        for (y, out) in bgrx.chunks_exact_mut(row).enumerate() {
            let src = if stride < 0 { rows - 1 - y } else { y } * pitch;
            out.copy_from_slice(&data[src..src + row]);
        }
        self.shown(&mut s, Bitmap { alpha: false, width, height: rows as i32, bgrx });
    }

    /// Notes how long a jump took, once a frame from where it went (at `time`) has come.
    fn arrived(&self, time: i64) {
        let mut s = self.state.lock().unwrap();
        let at = Duration::from_nanos(time.max(0) as u64 * 100);
        if let Some((asked, _)) = s.jump.take_if(|(_, to)| at.abs_diff(*to) < Duration::from_millis(500)) {
            super::trace(&format!("frame {} ms after a jump", asked.elapsed().as_millis()));
        }
    }

    /// Hands a finished frame to the window and wakes it.
    fn shown(&self, s: &mut std::sync::MutexGuard<Inner>, frame: Bitmap) {
        s.frame = Some(Arc::new(frame));
        s.frames += 1;
        let now = Instant::now();
        if s.first_last.is_none() {
            super::trace("first video frame");
        }
        s.first_last = Some((s.first_last.map_or(now, |(first, _)| first), now));
        (self.wake)();
    }
}

/// How far behind the sound a frame may be and still be shown.
const LATE: Duration = Duration::from_millis(60);

/// On a PC that can't keep up, a late frame is still shown this long after the last one, so
/// the picture keeps moving.
const SHOW_AT_LEAST_EVERY: Duration = Duration::from_millis(50);

/// The sample grabber's callback: hands each video frame to [`Shared::frame`], except those
/// that come too late: the grabber never drops one itself, so a slow PC's picture would fall
/// further and further behind the sound.
#[implement(IMFSampleGrabberSinkCallback)]
struct Grabber {
    shared: Arc<Shared>,
    clock: Mutex<Option<IMFPresentationClock>>,
}

impl Grabber {
    /// Whether to leave out the frame meant for `time`.
    fn too_late(&self, time: i64) -> bool {
        let clock = self.clock.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let Some(now) = clock.and_then(|c| unsafe { c.GetTime() }.ok()) else { return false };
        if now - time <= LATE.as_nanos() as i64 / 100 {
            return false;
        }
        let mut s = self.shared.state.lock().unwrap();
        // The picture a jump waits for is always shown.
        let skip = s.jump.is_none() && s.first_last.is_some_and(|(_, last)| last.elapsed() < SHOW_AT_LEAST_EVERY);
        s.skipped += u32::from(skip);
        skip
    }
}

impl IMFClockStateSink_Impl for Grabber_Impl {
    fn OnClockStart(&self, _: i64, _: i64) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnClockStop(&self, _: i64) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnClockPause(&self, _: i64) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnClockRestart(&self, _: i64) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnClockSetRate(&self, _: i64, _: f32) -> windows::core::Result<()> {
        Ok(())
    }
}

impl IMFSampleGrabberSinkCallback_Impl for Grabber_Impl {
    fn OnSetPresentationClock(&self, clock: Option<&IMFPresentationClock>) -> windows::core::Result<()> {
        *self.clock.lock().unwrap_or_else(|e| e.into_inner()) = clock.cloned();
        Ok(())
    }
    fn OnProcessSample(&self, _: *const GUID, _: u32, time: i64, _: i64, buffer: *const u8, size: u32) -> windows::core::Result<()> {
        if !buffer.is_null() && size > 0 && !self.too_late(time) {
            // SAFETY: the grabber hands us `size` readable bytes for the length of this call.
            self.shared.frame(unsafe { std::slice::from_raw_parts(buffer, size as usize) });
            self.shared.arrived(time);
        }
        Ok(())
    }
    fn OnShutdown(&self) -> windows::core::Result<()> {
        *self.clock.lock().unwrap_or_else(|e| e.into_inner()) = None;
        Ok(())
    }
}

/// A COM pointer moved to the event thread. The Media Session is free-threaded.
struct Free<T>(T);
unsafe impl<T> Send for Free<T> {}

/// The Media Session for one file, taking the transport's steps one at a time. The rules for
/// which step comes next are `qlite::documents::media::Transport`'s.
struct MfEngine {
    session: IMFMediaSession,
    rate: Option<IMFRateControl>,
    clock: Option<IMFPresentationClock>,
    shared: Arc<Shared>,
    info: MediaInfo,
    caps: Caps,
    /// Signalled by the event thread once the session has closed and everything is let go.
    closed: Option<mpsc::Receiver<()>>,
}

const PKEY_TITLE: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0xf29f85e0_4ff9_1068_ab91_08002b27b3d9), pid: 2 };
const PKEY_MUSIC_ARTIST: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0x56a3372e_ce9c_11d2_9f0e_006097c686f6), pid: 2 };
const PKEY_MUSIC_ALBUM: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0x56a3372e_ce9c_11d2_9f0e_006097c686f6), pid: 4 };

impl MfEngine {
    /// Opens `path` by name, or reads it through `file` where given (the name then only says
    /// what kind of file it is). `wake` is called when a frame or an event comes.
    unsafe fn open(mf: &'static Mf, path: &Path, file: Option<Arc<dyn ReadAt>>, wake: Wake) -> windows::core::Result<MfEngine> {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        mfplat::startup(MF_VERSION, MFSTARTUP_LITE)?;
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let resolver = mfplat::create_source_resolver()?;
        let mut kind = MF_OBJECT_INVALID;
        let mut object: Option<IUnknown> = None;
        let flags = MF_RESOLUTION_MEDIASOURCE.0 as u32 | MF_RESOLUTION_READ.0 as u32;
        match file {
            Some(file) => {
                let stream: IStream = ReadStream { file, pos: Mutex::new(0) }.into();
                let bytes = mfplat::byte_stream_on_stream(&stream)?;
                resolver.CreateObjectFromByteStream(&bytes, PCWSTR(wide.as_ptr()), flags, None, &mut kind, &mut object)?;
            }
            None => resolver.CreateObjectFromURL(PCWSTR(wide.as_ptr()), flags, None, &mut kind, &mut object)?,
        }
        let source: IMFMediaSource = object.ok_or_else(|| windows::core::Error::from(MF_E_UNSUPPORTED_BYTESTREAM_TYPE))?.cast()?;
        let built = Self::build(mf, &source, wake);
        if built.is_err() {
            let _ = source.Shutdown();
        }
        built
    }

    unsafe fn build(mf: &'static Mf, source: &IMFMediaSource, wake: Wake) -> windows::core::Result<MfEngine> {
        let pd = source.CreatePresentationDescriptor()?;
        let duration = pd.GetUINT64(&MF_PD_DURATION).ok().map(|d| Duration::from_nanos(d.saturating_mul(100)));
        let shared = Arc::new(Shared { wake, state: Mutex::new(Inner { events: Vec::new(), speed: Speed::Normal, shape: None, frame: None, frames: 0, skipped: 0, first_last: None, jump: None }) });
        let topology: IMFTopology = out(|p| (mf.create_topology)(p))?;
        let (mut audio, mut video) = (false, false);
        let mut streams = Streams::new();
        for i in 0..pd.GetStreamDescriptorCount()? {
            let mut selected = BOOL(0);
            let mut sd = None;
            pd.GetStreamDescriptorByIndex(i, &mut selected, &mut sd)?;
            let Some(sd) = sd else { continue };
            let handler = sd.GetMediaTypeHandler()?;
            let major = handler.GetMajorType()?;
            // One audio and one video stream; the rest are left out.
            let mut own = None;
            let sink: IMFActivate = if major == MFMediaType_Audio && !audio && selected.as_bool() {
                audio = true;
                out(|p| (mf.audio_renderer)(p))?
            } else if major == MFMediaType_Video && !video && selected.as_bool() {
                video = true;
                let native = handler.GetCurrentMediaType().ok();
                // Its decoder would crash this sandboxed process on the first frame: the file
                // plays in a throwaway player instead (see `open`).
                if native.as_ref().is_some_and(|t| writes_code(t)) && super::sandbox::no_run_time_code() {
                    return Err(windows::core::Error::from(WRITES_CODE));
                }
                own = native.as_ref().and_then(|t| own_decoder(t));
                let (want, shape) = match native.as_ref().filter(|t| own.is_some() || gives_nv12(t)) {
                    Some(t) => raw_type(t)?,
                    None => rgb_type(native.as_ref())?,
                };
                shared.state.lock().unwrap().shape = shape;
                if let Some(t) = native.as_ref() {
                    super::trace(&describe(t, &want));
                }
                let grabber: IMFSampleGrabberSinkCallback = Grabber { shared: shared.clone(), clock: Mutex::new(None) }.into();
                let activate: IMFActivate = out(|p| (mf.sample_grabber)(want.as_raw(), grabber.as_raw(), p))?;
                // Only the newest frame matters: late ones are dropped, not queued.
                let _ = activate.SetUINT32(&MF_SAMPLEGRABBERSINK_IGNORE_CLOCK, 0);
                activate
            } else {
                pd.DeselectStream(i)?;
                continue;
            };
            // Plain samples need no decoder.
            let subtype = handler.GetCurrentMediaType().and_then(|t| t.GetGUID(&MF_MT_SUBTYPE));
            if let Some(subtype) = subtype.ok().filter(|s| ![MFAudioFormat_PCM, MFAudioFormat_Float].contains(s)) {
                streams.push((major == MFMediaType_Video, subtype));
            }
            let src: IMFTopologyNode = out(|p| (mf.create_node)(MF_TOPOLOGY_SOURCESTREAM_NODE, p))?;
            src.SetUnknown(&MF_TOPONODE_SOURCE, source)?;
            src.SetUnknown(&MF_TOPONODE_PRESENTATION_DESCRIPTOR, &pd)?;
            src.SetUnknown(&MF_TOPONODE_STREAM_DESCRIPTOR, &sd)?;
            let dst: IMFTopologyNode = out(|p| (mf.create_node)(MF_TOPOLOGY_OUTPUT_NODE, p))?;
            dst.SetObject(&sink)?;
            dst.SetUINT32(&MF_TOPONODE_STREAMID, 0)?;
            dst.SetUINT32(&MF_TOPONODE_NOSHUTDOWN_ON_REMOVE, 0)?;
            topology.AddNode(&src)?;
            topology.AddNode(&dst)?;
            match own {
                Some(decoder) => {
                    let mid: IMFTopologyNode = out(|p| (mf.create_node)(MF_TOPOLOGY_TRANSFORM_NODE, p))?;
                    mid.SetObject(&decoder)?;
                    // Said of a decoder Windows puts in by itself. A jump lands between key
                    // frames: what comes before it is to be dropped after decoding (here),
                    // not before, or the picture stands still until the next key frame.
                    for flag in [&MF_TOPONODE_DECODER, &MF_TOPONODE_MARKIN_HERE, &MF_TOPONODE_MARKOUT_HERE] {
                        mid.SetUINT32(flag, 1)?;
                    }
                    for flag in [&MF_TOPONODE_MARKIN_HERE, &MF_TOPONODE_MARKOUT_HERE] {
                        src.SetUINT32(flag, 0)?;
                    }
                    topology.AddNode(&mid)?;
                    src.ConnectOutput(0, &mid, 0)?;
                    mid.ConnectOutput(0, &dst, 0)?;
                }
                None => src.ConnectOutput(0, &dst, 0)?,
            }
        }
        if !audio && !video {
            return Err(MF_E_TOPO_CODEC_NOT_FOUND.into());
        }

        // Lets the topology loader use the video processor (on the CPU here: no Direct3D
        // device is given to it) to convert, crop and scale to the grabber's type.
        topology.SetUINT32(&MF_TOPOLOGY_ENABLE_XVP_FOR_PLAYBACK, 1)?;
        let session: IMFMediaSession = out(|p| (mf.create_session)(std::ptr::null_mut(), p))?;
        session.SetTopology(0, &topology)?;
        let (tx, closed) = mpsc::channel();
        let events = Free((session.clone(), source.clone()));
        let thread_shared = shared.clone();
        qlite::threads::spawn("media-events", move || {
            let moved = events;
            let (session, source) = moved.0;
            pump(&session, &thread_shared, &streams);
            // Closed (or shut down): let go of the decoders and the audio device here, off
            // the window's thread.
            let _ = source.Shutdown();
            let _ = session.Shutdown();
            let _ = mfplat::shutdown();
            let _ = tx.send(());
        })
        .map_err(|e| windows::core::Error::new(E_OUTOFMEMORY, e.to_string()))?;

        let info = MediaInfo { duration, ..tags(mf, source) };
        let rate: Option<IMFRateControl> = service(mf, &session, &MF_RATE_CONTROL_SERVICE).ok();
        // Speed 0 shows one frame and holds it: how a paused video shows where it is.
        let still = video
            && rate.is_some()
            && service::<IMFRateSupport>(mf, &session, &MF_RATE_CONTROL_SERVICE)
                .is_ok_and(|r| r.IsRateSupported(false, 0.0, std::ptr::null_mut()).is_ok());
        // A file with no sound has nothing to mute.
        let caps = Caps { scrub: still, mute_first: audio && muted(), sound: audio };
        Ok(MfEngine { session, rate, clock: None, shared, info, caps, closed: Some(closed) })
    }

    /// The session's clock, kept once it exists (after the first start).
    fn cache_clock(&mut self) {
        if self.clock.is_none() {
            self.clock = unsafe { self.session.GetClock().ok().and_then(|c| c.cast().ok()) };
        }
    }
}

/// The session's events, until it closes: each moves the state on and repaints the window.
fn pump(session: &IMFMediaSession, shared: &Shared, streams: &Streams) {
    loop {
        let Ok(event) = (unsafe { session.GetEvent(MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS(0)) }) else { return };
        let kind = unsafe { event.GetType() }.unwrap_or(0) as i32;
        let status = unsafe { event.GetStatus() }.unwrap_or(HRESULT(0));
        if kind == MESessionClosed.0 {
            return;
        }
        let e = if status.is_err() {
            Event::Failed(play_reason(&status.into(), streams))
        } else if kind == MESessionTopologyStatus.0 {
            let ready = unsafe { event.GetUINT32(&MF_EVENT_TOPOLOGY_STATUS) }.ok() == Some(MF_TOPOSTATUS_READY.0 as u32);
            if !ready {
                continue;
            }
            let planned = shared.state.lock().unwrap().shape;
            if let Some((shape, between)) = unsafe { negotiated(session, planned) } {
                super::trace(&format!(
                    "video grabber agreed {}x{} stride {} turn {} {} after {between}",
                    shape.width,
                    shape.height,
                    shape.stride,
                    shape.turn,
                    if shape.nv12.is_some() { "NV12" } else { "RGB32" },
                ));
                shared.state.lock().unwrap().shape = Some(shape);
            }
            Event::Ready
        } else if kind == MESessionStarted.0 {
            Event::Started
        } else if kind == MESessionPaused.0 {
            Event::Paused
        } else if kind == MESessionStopped.0 {
            Event::Stopped
        } else if kind == MESessionScrubSampleComplete.0 {
            Event::ScrubDone
        } else if kind == MESessionRateChanged.0 {
            Event::SpeedChanged(shared.state.lock().unwrap().speed)
        } else if kind == MESessionEnded.0 {
            Event::Ended
        } else {
            continue;
        };
        shared.event(e);
        (shared.wake)();
    }
}

/// `QLITE_MUTE` set: play with the sound off, for testing on a machine someone is using.
fn muted() -> bool {
    std::env::var_os("QLITE_MUTE").is_some()
}

/// A video type's picture size: its display aperture where it has one (the decoder's frame
/// may be padded to a multiple of 16), else its frame size, rounded down to even numbers.
unsafe fn display_size(t: &IMFMediaType) -> Option<(i32, i32)> {
    let size = t.GetUINT64(&MF_MT_FRAME_SIZE).ok()?;
    let (mut w, mut h) = ((size >> 32) as i32, size as u32 as i32);
    let mut area = MFVideoArea::default();
    let bytes = std::slice::from_raw_parts_mut(&mut area as *mut MFVideoArea as *mut u8, std::mem::size_of::<MFVideoArea>());
    if t.GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, bytes, None).is_ok() && area.Area.cx > 0 && area.Area.cy > 0 {
        w = w.min(area.Area.cx);
        h = h.min(area.Area.cy);
    }
    (w > 1 && h > 1).then_some((w & !1, h & !1))
}

/// Whether the file's video is one whose decoder was seen giving NV12 straight to the grabber
/// (H.264, HEVC, VP9, MPEG-4 part 2 were checked on Windows). Others keep RGB32 from the
/// video processor, as before.
/// Windows Media video (WMV 7, 8 and 9, VC-1, screen video): Windows' decoders for it write
/// machine code as they run.
unsafe fn writes_code(native: &IMFMediaType) -> bool {
    native.GetGUID(&MF_MT_SUBTYPE).is_ok_and(|g| {
        let fourcc = g.data1.to_le_bytes();
        [*b"WMV1", *b"WMV2", *b"WMV3", *b"WMVA", *b"WMVP", *b"WVC1", *b"WVP2", *b"MSS1", *b"MSS2"].contains(&fourcc)
    })
}

unsafe fn gives_nv12(native: &IMFMediaType) -> bool {
    native.GetGUID(&MF_MT_SUBTYPE).is_ok_and(|g| {
        [MFVideoFormat_H264, MFVideoFormat_HEVC, MFVideoFormat_VP90, MFVideoFormat_AV1, MFVideoFormat_MP4V].contains(&g)
    })
}

/// The grabber's type for the decoder's own frames: NV12 at the decoder's size, keeping the
/// file's rotate tag, so nothing needs to sit between the decoder and the grabber.
/// Windows' video processor, put there to make RGB32 (and to turn a phone clip upright, which
/// it always does), used several cores on a 1080p phone clip and still showed only its
/// keyframes, about one a second; `Shared::frame` converts and turns in one cheap pass.
unsafe fn raw_type(native: &IMFMediaType) -> windows::core::Result<(IMFMediaType, Option<Shape>)> {
    let t = mfplat::create_media_type()?;
    t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
    t.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
    t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
    t.SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 1)?;
    for key in [&MF_MT_FRAME_SIZE, &MF_MT_FRAME_RATE, &MF_MT_PIXEL_ASPECT_RATIO] {
        if let Ok(v) = native.GetUINT64(key) {
            t.SetUINT64(key, v)?;
        }
    }
    let turn = match native.GetUINT32(&MF_MT_VIDEO_ROTATION) {
        Ok(r @ (90 | 180 | 270)) => r,
        _ => 0,
    };
    if turn != 0 {
        t.SetUINT32(&MF_MT_VIDEO_ROTATION, turn)?;
    }
    let shape = (|| {
        let size = native.GetUINT64(&MF_MT_FRAME_SIZE).ok()?;
        let (width, height) = ((size >> 32) as i32, size as u32 as i32);
        let show = display_size(native)?;
        let hd = match native.GetUINT32(&MF_MT_YUV_MATRIX) {
            Ok(m) if m == MFVideoTransferMatrix_BT709.0 as u32 => true,
            Ok(m) if m == MFVideoTransferMatrix_BT601.0 as u32 => false,
            _ => show.1.min(show.0) >= 720,
        };
        let full_range = native.GetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE).ok() == Some(MFNominalRange_0_255.0 as u32);
        Some(Shape { width, height, stride: width, turn, nv12: Some(Nv12Shape { show, hd, full_range }) })
    })();
    Ok((t, shape))
}

/// The grabber's type for RGB32 from Windows' video processor: complete, with frame size,
/// rate, shape and stride spelled out. Given only "RGB32", the converter in front of the
/// grabber can't settle its output and the topology fails with MF_E_ATTRIBUTENOTFOUND. The
/// size is the picture's own; a decoder that pads it (720x1780 decodes as 720x1792) is
/// cropped by the video processor on the way.
unsafe fn rgb_type(native: Option<&IMFMediaType>) -> windows::core::Result<(IMFMediaType, Option<Shape>)> {
    let rgb = mfplat::create_media_type()?;
    rgb.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
    rgb.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
    rgb.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
    rgb.SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 1)?;
    rgb.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1u64 << 32) | 1)?;
    let mut shape = None;
    if let Some((w, h)) = native.and_then(|t| display_size(t)) {
        rgb.SetUINT64(&MF_MT_FRAME_SIZE, ((w as u64) << 32) | h as u64)?;
        rgb.SetUINT32(&MF_MT_DEFAULT_STRIDE, (w * 4) as u32)?;
        shape = Some(Shape { width: w, height: h, stride: w * 4, turn: 0, nv12: None });
    }
    if let Some(rate) = native.and_then(|t| t.GetUINT64(&MF_MT_FRAME_RATE).ok()) {
        rgb.SetUINT64(&MF_MT_FRAME_RATE, rate)?;
    }
    Ok((rgb, shape))
}

/// One line for the debug log: the file's video (codec, size, frame rate, turn) and the
/// frames asked of the grabber.
unsafe fn describe(native: &IMFMediaType, rgb: &IMFMediaType) -> String {
    let sub = native.GetGUID(&MF_MT_SUBTYPE).map(|g| g.data1.to_le_bytes()).unwrap_or_default();
    let codec: String = sub.iter().map(|&b| if b.is_ascii_graphic() { b as char } else { '?' }).collect();
    let size = |t: &IMFMediaType| t.GetUINT64(&MF_MT_FRAME_SIZE).map(|s| format!("{}x{}", s >> 32, s as u32)).unwrap_or_default();
    let fps = native
        .GetUINT64(&MF_MT_FRAME_RATE)
        .ok()
        .filter(|r| *r as u32 != 0)
        .map(|r| format!("{:.2}", (r >> 32) as f64 / (r as u32) as f64))
        .unwrap_or_default();
    let turn = native.GetUINT32(&MF_MT_VIDEO_ROTATION).unwrap_or(0);
    format!("video {codec} {} fps {fps} rotation {turn}, grabber {}", size(native), size(rgb))
}

/// The frame shape the grabber agreed on, from the `planned` one, and what feeds it (for the
/// debug log). Where a video processor ended up in front of the grabber anyway (a decoder
/// that can't give NV12, such as some 10-bit ones), it has already turned the picture.
unsafe fn negotiated(session: &IMFMediaSession, planned: Option<Shape>) -> Option<(Shape, String)> {
    let full = session.GetFullTopology(MFSESSION_GETFULLTOPOLOGY_CURRENT.0 as u32, 0).ok()?;
    let outputs = full.GetOutputNodeCollection().ok()?;
    for i in 0..outputs.GetElementCount().ok()? {
        let Ok(node) = outputs.GetElement(i).and_then(|n| n.cast::<IMFTopologyNode>()) else { continue };
        let Ok(sink) = node.GetObject().and_then(|o| o.cast::<IMFStreamSink>()) else { continue };
        let Ok(handler) = sink.GetMediaTypeHandler() else { continue };
        if handler.GetMajorType().ok()? != MFMediaType_Video {
            continue;
        }
        let t = handler.GetCurrentMediaType().ok()?;
        let size = t.GetUINT64(&MF_MT_FRAME_SIZE).ok()?;
        let (width, height) = ((size >> 32) as i32, size as u32 as i32);
        let nv12 = t.GetGUID(&MF_MT_SUBTYPE).ok() == Some(MFVideoFormat_NV12);
        let stride = t.GetUINT32(&MF_MT_DEFAULT_STRIDE).map(|s| s as i32).unwrap_or(if nv12 { width } else { width * 4 });
        let between = feeder(&node);
        let turned_already = between == "video processor";
        let mut shape = Shape { width, height, stride, turn: 0, nv12: None };
        if let Some(p) = planned.filter(|p| p.nv12.is_some() && nv12) {
            shape.nv12 = p.nv12;
            shape.turn = if turned_already { 0 } else { p.turn };
            if turned_already {
                // Turned and boxed into the decoder's size: show it all.
                shape.nv12 = p.nv12.map(|n| Nv12Shape { show: (width & !1, height & !1), ..n });
            }
        }
        return Some((shape, between));
    }
    None
}

/// What sits just in front of an output node: "video processor", "decoder" or "source".
unsafe fn feeder(node: &IMFTopologyNode) -> String {
    let mut up = None;
    let mut index = 0;
    if node.GetInput(0, &mut up, &mut index).is_err() {
        return "?".into();
    }
    let Some(up) = up else { return "?".into() };
    match up.GetNodeType() {
        Ok(MF_TOPOLOGY_TRANSFORM_NODE) => {
            if up.GetGUID(&MF_TOPONODE_TRANSFORM_OBJECTID).ok() == Some(CLSID_VideoProcessorMFT) {
                "video processor".into()
            } else {
                let mft = up.GetObject().ok().and_then(|o| o.cast::<IMFTransform>().ok());
                let xvp = mft.as_ref().and_then(|m| m.cast::<IMFVideoProcessorControl>().ok()).is_some();
                if xvp { "video processor".into() } else { "decoder".into() }
            }
        }
        Ok(MF_TOPOLOGY_SOURCESTREAM_NODE) => "source".into(),
        _ => "?".into(),
    }
}

/// Title, artist and album, where the file has them.
unsafe fn tags(mf: &Mf, source: &IMFMediaSource) -> MediaInfo {
    let Ok(store) = service::<IPropertyStore>(mf, source, &MF_PROPERTY_HANDLER_SERVICE) else { return MediaInfo::default() };
    let get = |key: &PROPERTYKEY| {
        let v = store.GetValue(key).ok()?;
        let s = BSTR::try_from(&v).ok()?.to_string();
        let s = s.trim();
        (!s.is_empty()).then(|| s.to_string())
    };
    MediaInfo { duration: None, title: get(&PKEY_TITLE), artist: get(&PKEY_MUSIC_ARTIST), album: get(&PKEY_MUSIC_ALBUM) }
}

impl Engine for MfEngine {
    fn info(&self) -> MediaInfo {
        self.info.clone()
    }

    fn caps(&self) -> Caps {
        self.caps
    }

    fn clock(&self) -> Duration {
        // The cached clock is filled in by `run`; before that, read it fresh.
        let clock: Option<IMFPresentationClock> =
            self.clock.clone().or_else(|| unsafe { self.session.GetClock().ok().and_then(|c| c.cast().ok()) });
        let t = clock.and_then(|c| unsafe { c.GetTime() }.ok()).unwrap_or(0);
        Duration::from_nanos((t.max(0) as u64).saturating_mul(100))
    }

    fn frame_count(&self) -> Option<u64> {
        Some(u64::from(self.shared.state.lock().unwrap().frames))
    }

    fn frame(&self) -> Option<Arc<Bitmap>> {
        self.shared.state.lock().unwrap().frame.clone()
    }

    fn events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.shared.state.lock().unwrap().events)
    }

    fn run(&mut self, step: Step) -> Result<(), String> {
        let done = unsafe {
            match step {
                Step::Start(at) => {
                    self.shared.state.lock().unwrap().jump = at.map(|to| (Instant::now(), to));
                    let at = match at {
                        Some(to) => PROPVARIANT::from((to.as_nanos() / 100).min(i64::MAX as u128) as i64),
                        None => PROPVARIANT::new(),
                    };
                    let started = self.session.Start(&GUID::zeroed(), &at);
                    self.cache_clock();
                    started
                }
                Step::Pause => self.session.Pause(),
                Step::Speed(speed) => match &self.rate {
                    Some(r) => {
                        self.shared.state.lock().unwrap().speed = speed;
                        r.SetRate(false, if speed == Speed::Still { 0.0 } else { 1.0 })
                    }
                    None => Err(MF_E_UNSUPPORTED_RATE.into()),
                },
                Step::Mute => match mf() {
                    Ok(mf) => service::<IMFSimpleAudioVolume>(mf, &self.session, &MR_POLICY_VOLUME_SERVICE).and_then(|v| v.SetMute(true)),
                    Err(_) => Err(MF_E_SHUTDOWN.into()),
                },
                // This session's own volume, under Windows' volume for qlite: the mixer and
                // other programs are left alone.
                Step::Volume(v) => match mf() {
                    Ok(mf) => service::<IMFSimpleAudioVolume>(mf, &self.session, &MR_POLICY_VOLUME_SERVICE)
                        .and_then(|s| s.SetMasterVolume(qlite::documents::media::gain(v))),
                    Err(_) => Err(MF_E_SHUTDOWN.into()),
                },
            }
        };
        done.map_err(|e| match step {
            Step::Mute => "Muted test mode (QLITE_MUTE): the sound couldn't be turned off, so it doesn't play".to_string(),
            _ => reason(&e),
        })
    }
}

impl Drop for MfEngine {
    fn drop(&mut self) {
        let (frames, skipped, first_last) = {
            let s = self.shared.state.lock().unwrap();
            (s.frames, s.skipped, s.first_last)
        };
        if let Some((first, last)) = first_last {
            let secs = last.duration_since(first).as_secs_f64();
            let rate = if secs > 0.0 { (frames.saturating_sub(1)) as f64 / secs } else { 0.0 };
            super::trace(&format!("video frames {frames} over {secs:.1} s ({rate:.1} a second), {skipped} left out as late"));
        }
        // Closing is asynchronous; the event thread lets everything go once it's done (see
        // `build`). Nothing here waits for it: the next file does (see `wait_closed`).
        unsafe {
            if self.session.Close().is_err() {
                // No closed event will come: shutting down ends the event thread's wait.
                let _ = self.session.Shutdown();
            }
        }
        *CLOSING.lock().unwrap() = self.closed.take();
    }
}

/// A file as a COM stream, for Media Foundation where it can't open the file by name: in an
/// AppContainer Viewer (its own handle), and in the throwaway player (the Viewer's file
/// through the pipe). Reads at its own position, never writes.
#[implement(IStream)]
struct ReadStream {
    file: Arc<dyn ReadAt>,
    pos: Mutex<u64>,
}

impl ISequentialStream_Impl for ReadStream_Impl {
    fn Read(&self, pv: *mut c_void, cb: u32, pcbread: *mut u32) -> HRESULT {
        let mut pos = self.pos.lock().unwrap_or_else(|p| p.into_inner());
        // SAFETY: the caller gives `cb` writable bytes at `pv`.
        let buf = unsafe { std::slice::from_raw_parts_mut(pv.cast::<u8>(), cb as usize) };
        let mut done = 0usize;
        while done < buf.len() {
            match self.file.read_at(*pos + done as u64, &mut buf[done..]) {
                Ok(0) => break,
                Ok(n) => done += n,
                Err(_) => return E_FAIL,
            }
        }
        *pos += done as u64;
        if !pcbread.is_null() {
            unsafe { *pcbread = done as u32 };
        }
        if done < buf.len() {
            S_FALSE
        } else {
            S_OK
        }
    }

    fn Write(&self, _: *const c_void, _: u32, _: *mut u32) -> HRESULT {
        STG_E_ACCESSDENIED
    }
}

impl IStream_Impl for ReadStream_Impl {
    fn Seek(&self, by: i64, from: STREAM_SEEK, to: *mut u64) -> windows::core::Result<()> {
        let mut pos = self.pos.lock().unwrap_or_else(|p| p.into_inner());
        let base = match from {
            STREAM_SEEK_SET => 0,
            STREAM_SEEK_CUR => *pos,
            STREAM_SEEK_END => self.file.len(),
            _ => return Err(STG_E_INVALIDFUNCTION.into()),
        };
        *pos = base.checked_add_signed(by).ok_or_else(|| windows::core::Error::from(STG_E_INVALIDFUNCTION))?;
        if !to.is_null() {
            unsafe { *to = *pos };
        }
        Ok(())
    }

    fn SetSize(&self, _: u64) -> windows::core::Result<()> {
        Err(STG_E_ACCESSDENIED.into())
    }

    fn CopyTo(&self, _: Option<&IStream>, _: u64, _: *mut u64, _: *mut u64) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn Commit(&self, _: &STGC) -> windows::core::Result<()> {
        Ok(())
    }

    fn Revert(&self) -> windows::core::Result<()> {
        Ok(())
    }

    fn LockRegion(&self, _: u64, _: u64, _: &LOCKTYPE) -> windows::core::Result<()> {
        Err(STG_E_INVALIDFUNCTION.into())
    }

    fn UnlockRegion(&self, _: u64, _: u64, _: u32) -> windows::core::Result<()> {
        Err(STG_E_INVALIDFUNCTION.into())
    }

    fn Stat(&self, stat: *mut STATSTG, _: &STATFLAG) -> windows::core::Result<()> {
        if !stat.is_null() {
            unsafe { *stat = STATSTG { r#type: STGTY_STREAM.0 as u32, cbSize: self.file.len(), ..Default::default() } };
        }
        Ok(())
    }

    fn Clone(&self) -> windows::core::Result<IStream> {
        let pos = *self.pos.lock().unwrap_or_else(|p| p.into_inner());
        Ok(ReadStream { file: self.file.clone(), pos: Mutex::new(pos) }.into())
    }
}
