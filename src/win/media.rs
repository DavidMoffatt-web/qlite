//! Plays audio and video for `qlite::documents::media` with Media Foundation's Media Session
//! and the decoders Windows has.
//!
//! Audio goes to Windows' audio renderer. Video goes to a sample grabber that asks for RGB32
//! frames in ordinary memory: Media Foundation decodes and converts them on the CPU (no
//! Direct3D device is ever handed to it, so no GPU is used), the grabber copies the latest
//! one for the window and wakes it, and the window paints it like any picture. The session's
//! clock keeps the frames in time with the sound.
//!
//! mf.dll is loaded when the first file plays rather than linked, so qlite.exe still starts
//! where Media Foundation isn't installed (Windows Server without its Media Foundation
//! feature); those files then say why they can't be played.

use std::{
    ffi::c_void,
    os::windows::ffi::OsStrExt,
    path::Path,
    sync::{mpsc, Arc, Mutex, OnceLock},
    time::Duration,
};

use qlite::documents::{
    media::{MediaInfo, PlayState, Player},
    Bitmap,
};
use windows::{
    core::{implement, w, Interface, BSTR, GUID, HRESULT, IUnknown, PCWSTR, PROPVARIANT},
    Win32::{
        Foundation::BOOL,
        Media::MediaFoundation::*,
        System::{
            Com::{CoInitializeEx, COINIT_APARTMENTTHREADED},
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

const NO_MF: &str = "Windows Media Foundation isn't installed, so audio and video can't be played here";

fn mf() -> Result<&'static Mf, String> {
    static MF: OnceLock<Option<Mf>> = OnceLock::new();
    MF.get_or_init(|| unsafe {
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
        MF_E_INVALID_FILE_FORMAT | MF_E_INVALID_FORMAT => "This file is damaged or isn't what its name says".to_string(),
        _ => format!("Windows couldn't play this file ({:#010X})", e.code().0 as u32),
    }
}

pub fn open(path: &Path, autoplay: bool) -> Result<Box<dyn Player>, String> {
    let mf = mf()?;
    unsafe { MfPlayer::open(mf, path, autoplay) }.map(|p| Box::new(p) as Box<dyn Player>).map_err(|e| reason(&e))
}

/// The negotiated shape of the video frames: width, height and the distance from one row to
/// the next in bytes (negative: the rows are stored bottom-up).
#[derive(Clone, Copy)]
struct Shape {
    width: i32,
    height: i32,
    stride: i32,
}

/// What the player's threads share with the window.
struct Shared {
    state: Mutex<Inner>,
}

struct Inner {
    state: PlayState,
    shape: Option<Shape>,
    frame: Option<Arc<Bitmap>>,
    /// A video opened without autoplay runs at rate 0, which shows its first frame and holds.
    scrubbing: bool,
    /// Muted for tests (`QLITE_MUTE`): the session starts only once the sound is off.
    start_muted: bool,
}

impl Shared {
    fn set(&self, state: PlayState) {
        let mut s = self.state.lock().unwrap();
        // A failure stays on show.
        if !matches!(s.state, PlayState::Failed(_)) {
            s.state = if s.scrubbing && state == PlayState::Playing { PlayState::Paused } else { state };
        }
    }

    /// A frame from the grabber: copied upright into a bitmap the window can paint.
    fn frame(&self, data: &[u8]) {
        let mut s = self.state.lock().unwrap();
        let Some(Shape { width, height, stride }) = s.shape else { return };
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
        s.frame = Some(Arc::new(Bitmap { alpha: false, width, height: rows as i32, bgrx }));
        drop(s);
        super::platform::wake();
    }
}

/// The sample grabber's callback: hands each video frame to [`Shared::frame`].
#[implement(IMFSampleGrabberSinkCallback)]
struct Grabber {
    shared: Arc<Shared>,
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
    fn OnSetPresentationClock(&self, _: Option<&IMFPresentationClock>) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnProcessSample(&self, _: *const GUID, _: u32, _: i64, _: i64, buffer: *const u8, size: u32) -> windows::core::Result<()> {
        if !buffer.is_null() && size > 0 {
            // SAFETY: the grabber hands us `size` readable bytes for the length of this call.
            self.shared.frame(unsafe { std::slice::from_raw_parts(buffer, size as usize) });
        }
        Ok(())
    }
    fn OnShutdown(&self) -> windows::core::Result<()> {
        Ok(())
    }
}

/// A COM pointer moved to the event thread. The Media Session is free-threaded.
struct Free<T>(T);
unsafe impl<T> Send for Free<T> {}

struct MfPlayer {
    session: IMFMediaSession,
    source: IMFMediaSource,
    rate: Option<IMFRateControl>,
    clock: Option<IMFPresentationClock>,
    shared: Arc<Shared>,
    info: MediaInfo,
    /// Signalled by the event thread once the session has closed.
    closed: mpsc::Receiver<()>,
}

const PKEY_TITLE: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0xf29f85e0_4ff9_1068_ab91_08002b27b3d9), pid: 2 };
const PKEY_MUSIC_ARTIST: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0x56a3372e_ce9c_11d2_9f0e_006097c686f6), pid: 2 };
const PKEY_MUSIC_ALBUM: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0x56a3372e_ce9c_11d2_9f0e_006097c686f6), pid: 4 };

impl MfPlayer {
    unsafe fn open(mf: &'static Mf, path: &Path, autoplay: bool) -> windows::core::Result<MfPlayer> {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        MFStartup(MF_VERSION, MFSTARTUP_LITE)?;
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let resolver = MFCreateSourceResolver()?;
        let mut kind = MF_OBJECT_INVALID;
        let mut object: Option<IUnknown> = None;
        resolver.CreateObjectFromURL(PCWSTR(wide.as_ptr()), MF_RESOLUTION_MEDIASOURCE.0 as u32 | MF_RESOLUTION_READ.0 as u32, None, &mut kind, &mut object)?;
        let source: IMFMediaSource = object.ok_or_else(|| windows::core::Error::from(MF_E_UNSUPPORTED_BYTESTREAM_TYPE))?.cast()?;
        let built = Self::build(mf, &source, autoplay);
        if built.is_err() {
            let _ = source.Shutdown();
        }
        built
    }

    unsafe fn build(mf: &'static Mf, source: &IMFMediaSource, autoplay: bool) -> windows::core::Result<MfPlayer> {
        let pd = source.CreatePresentationDescriptor()?;
        let duration = pd.GetUINT64(&MF_PD_DURATION).ok().map(|d| Duration::from_nanos(d.saturating_mul(100)));
        let shared = Arc::new(Shared { state: Mutex::new(Inner { state: PlayState::Opening, shape: None, frame: None, scrubbing: false, start_muted: false }) });
        let topology: IMFTopology = out(|p| (mf.create_topology)(p))?;
        let (mut audio, mut video) = (false, false);
        for i in 0..pd.GetStreamDescriptorCount()? {
            let mut selected = BOOL(0);
            let mut sd = None;
            pd.GetStreamDescriptorByIndex(i, &mut selected, &mut sd)?;
            let Some(sd) = sd else { continue };
            let handler = sd.GetMediaTypeHandler()?;
            let major = handler.GetMajorType()?;
            // One audio and one video stream; the rest are left out.
            let sink: IMFActivate = if major == MFMediaType_Audio && !audio && selected.as_bool() {
                audio = true;
                out(|p| (mf.audio_renderer)(p))?
            } else if major == MFMediaType_Video && !video && selected.as_bool() {
                video = true;
                // A complete RGB32 type: frame size, rate, shape and stride spelled out. Given
                // only "RGB32", the converter in front of the grabber can't settle its output
                // and the topology fails with MF_E_ATTRIBUTENOTFOUND. The size is the picture's
                // own; a decoder that pads it (720x1780 decodes as 720x1792) is cropped by the
                // video processor on the way.
                let native = handler.GetCurrentMediaType().ok();
                let rgb = MFCreateMediaType()?;
                rgb.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                rgb.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
                rgb.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
                rgb.SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 1)?;
                rgb.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1u64 << 32) | 1)?;
                if let Some((w, h)) = native.as_ref().and_then(|t| display_size(t)) {
                    rgb.SetUINT64(&MF_MT_FRAME_SIZE, ((w as u64) << 32) | h as u64)?;
                    rgb.SetUINT32(&MF_MT_DEFAULT_STRIDE, (w * 4) as u32)?;
                    shared.state.lock().unwrap().shape = Some(Shape { width: w, height: h, stride: w * 4 });
                }
                if let Some(rate) = native.as_ref().and_then(|t| t.GetUINT64(&MF_MT_FRAME_RATE).ok()) {
                    rgb.SetUINT64(&MF_MT_FRAME_RATE, rate)?;
                }
                let grabber: IMFSampleGrabberSinkCallback = Grabber { shared: shared.clone() }.into();
                let activate: IMFActivate = out(|p| (mf.sample_grabber)(rgb.as_raw(), grabber.as_raw(), p))?;
                // Only the newest frame matters: late ones are dropped, not queued.
                let _ = activate.SetUINT32(&MF_SAMPLEGRABBERSINK_IGNORE_CLOCK, 0);
                activate
            } else {
                pd.DeselectStream(i)?;
                continue;
            };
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
            src.ConnectOutput(0, &dst, 0)?;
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
        let events = Free(session.clone());
        let thread_shared = shared.clone();
        std::thread::spawn(move || {
            let session = events;
            pump(&session.0, &thread_shared);
            let _ = tx.send(());
        });

        let info = MediaInfo { duration, ..tags(mf, source) };
        let rate: Option<IMFRateControl> = service(mf, &session, &MF_RATE_CONTROL_SERVICE).ok();
        let player = MfPlayer { session, source: source.clone(), rate, clock: None, shared, info, closed };
        if autoplay && muted() {
            // A file with no sound has nothing to mute.
            if audio {
                player.shared.state.lock().unwrap().start_muted = true;
            } else {
                player.session.Start(&GUID::zeroed(), &PROPVARIANT::new())?;
            }
        } else if autoplay {
            player.session.Start(&GUID::zeroed(), &PROPVARIANT::new())?;
        } else if video && player.rate.as_ref().is_some_and(|r| r.SetRate(false, 0.0).is_ok()) {
            // Rate 0 shows the first frame and holds it.
            player.shared.state.lock().unwrap().scrubbing = true;
            player.session.Start(&GUID::zeroed(), &PROPVARIANT::new())?;
        } else {
            player.shared.set(PlayState::Paused);
        }
        Ok(player)
    }

    fn clock(&mut self) -> Option<&IMFPresentationClock> {
        if self.clock.is_none() {
            self.clock = unsafe { self.session.GetClock().ok().and_then(|c| c.cast().ok()) };
        }
        self.clock.as_ref()
    }
}

/// The session's events, until it closes: each moves the state on and repaints the window.
fn pump(session: &IMFMediaSession, shared: &Shared) {
    loop {
        let Ok(event) = (unsafe { session.GetEvent(MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS(0)) }) else { return };
        let kind = unsafe { event.GetType() }.unwrap_or(0) as i32;
        let status = unsafe { event.GetStatus() }.unwrap_or(HRESULT(0));
        if kind == MESessionClosed.0 {
            return;
        }
        if status.is_err() {
            shared.state.lock().unwrap().state = PlayState::Failed(reason(&status.into()));
        } else if kind == MESessionTopologyStatus.0 {
            let ready = unsafe { event.GetUINT32(&MF_EVENT_TOPOLOGY_STATUS) }.ok() == Some(MF_TOPOSTATUS_READY.0 as u32);
            if ready {
                let start_muted = {
                    let mut s = shared.state.lock().unwrap();
                    if let Some(shape) = unsafe { negotiated(session) } {
                        s.shape = Some(shape);
                    }
                    std::mem::take(&mut s.start_muted)
                };
                if start_muted {
                    unsafe { start_without_sound(session) };
                }
            }
        } else if kind == MESessionStarted.0 {
            shared.set(PlayState::Playing);
        } else if kind == MESessionPaused.0 || kind == MESessionStopped.0 {
            shared.set(PlayState::Paused);
        } else if kind == MESessionEnded.0 {
            shared.set(PlayState::Ended);
        } else {
            continue;
        }
        super::platform::wake();
    }
}

/// `QLITE_MUTE` set: play with the sound off, for testing on a machine someone is using.
fn muted() -> bool {
    std::env::var_os("QLITE_MUTE").is_some()
}

/// Mutes the session's audio, then starts it. If muting fails it doesn't start, so nothing
/// is ever heard in a muted test.
unsafe fn start_without_sound(session: &IMFMediaSession) {
    let Ok(mf) = mf() else { return };
    let volume = service::<IMFSimpleAudioVolume>(mf, session, &MR_POLICY_VOLUME_SERVICE);
    if volume.is_ok_and(|v| v.SetMute(true).is_ok()) {
        let _ = session.Start(&GUID::zeroed(), &PROPVARIANT::new());
    }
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

/// The frame shape the grabber and the converter in front of it agreed on.
unsafe fn negotiated(session: &IMFMediaSession) -> Option<Shape> {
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
        let stride = t.GetUINT32(&MF_MT_DEFAULT_STRIDE).map(|s| s as i32).unwrap_or(width * 4);
        return Some(Shape { width, height, stride });
    }
    None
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

impl Player for MfPlayer {
    fn info(&self) -> MediaInfo {
        self.info.clone()
    }

    fn state(&self) -> PlayState {
        self.shared.state.lock().unwrap().state.clone()
    }

    fn position(&self) -> Duration {
        if self.state() == PlayState::Ended {
            return self.info.duration.unwrap_or_default();
        }
        // `clock` caches the clock, which needs `&mut`; reading it fresh is just as cheap.
        let clock: Option<IMFPresentationClock> =
            self.clock.clone().or_else(|| unsafe { self.session.GetClock().ok().and_then(|c| c.cast().ok()) });
        let t = clock.and_then(|c| unsafe { c.GetTime() }.ok()).unwrap_or(0);
        Duration::from_nanos((t.max(0) as u64).saturating_mul(100))
    }

    fn frame(&self) -> Option<Arc<Bitmap>> {
        self.shared.state.lock().unwrap().frame.clone()
    }

    fn play(&mut self) {
        let scrubbing = std::mem::take(&mut self.shared.state.lock().unwrap().scrubbing);
        unsafe {
            if scrubbing {
                if let Some(r) = &self.rate {
                    let _ = r.SetRate(false, 1.0);
                }
                self.shared.set(PlayState::Playing);
            } else {
                let _ = self.session.Start(&GUID::zeroed(), &PROPVARIANT::new());
            }
        }
        let _ = self.clock();
    }

    fn pause(&mut self) {
        unsafe {
            let _ = self.session.Pause();
        }
    }

    fn seek(&mut self, to: Duration) {
        let hns = (to.as_nanos() / 100).min(i64::MAX as u128) as i64;
        let paused = self.state() != PlayState::Playing;
        unsafe {
            let _ = self.session.Start(&GUID::zeroed(), &PROPVARIANT::from(hns));
            if paused {
                let _ = self.session.Pause();
            }
        }
    }
}

impl Drop for MfPlayer {
    fn drop(&mut self) {
        unsafe {
            // Close is asynchronous: wait (briefly) for it, so the decoders and the audio
            // device are let go before the next file opens.
            if self.session.Close().is_ok() {
                let _ = self.closed.recv_timeout(Duration::from_millis(500));
            }
            let _ = self.source.Shutdown();
            let _ = self.session.Shutdown();
            let _ = MFShutdown();
        }
    }
}
