//! Audio and video: played by Windows' own Media Foundation, with the decoders Windows has.
//!
//! Only AV1 and VP9 decoders are bundled, for a Windows without its own; any other file it has
//! no decoder for says so (`missing`). Video frames come back in
//! ordinary memory and are painted like any picture, so playback never needs a GPU. The
//! player lives on the Windows side (`src/win/media.rs`) and reaches this module through
//! [`platform`](super::platform); the layout, the controls and the cover art found in the
//! file's tags are plain Rust, tested on Linux through an [`Engine`] stand-in. The rules for
//! playing, pausing and seeking are the [`Transport`]'s (see `transport.rs`).
//!
//! The window under a preview keeps Explorer's keyboard focus, so the controls are the
//! mouse's: a click on the picture or the button plays and pauses, a click on the bar seeks.
//! A file with sound has a speaker and a volume slider beside the time: a click or drag on
//! the slider sets the volume, a click on the speaker mutes and unmutes. The Viewer saves the
//! volume once the button goes up ([`Document::take_volume`]), so the next file plays as loud.
//! With the Preview focused, Enter plays and pauses and Left/Right jump [`JUMP`].

pub mod missing;
mod transport;

use crate::cut::Cut;
use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

pub use transport::{Caps, Event, PlayState, Speed, Step, Transport, FULL_VOLUME, STEP_LIMIT};

use super::{
    platform::Platform, theme, Bitmap, Brush, Color, Document, Format, Frame, Item, Measure, OpenContext, Rect, Selectable, Seg, Size,
    Steps, TextStyle, Vector, Viewport,
};

pub const AUDIO_EXTENSIONS: &[&str] = &["mp3", "m4a", "aac", "wav", "wma", "flac", "ogg", "oga", "opus", "aiff", "aif", "aifc"];
/// `.ts` is TypeScript to the text format, which hands a file that is really an MPEG
/// transport stream on to [`VIDEO`] through `documents::hand_off`, so the video switch holds.
pub const VIDEO_EXTENSIONS: &[&str] =
    &["mp4", "m4v", "mov", "wmv", "avi", "mkv", "webm", "3gp", "ogv", "mpg", "mpeg", "m2ts", "mts", "m2t", "flv"];

/// Files whose decoders, Windows' Windows Media ones, write machine code as they run: a
/// sandboxed Viewer that forbids that crashes on their first frame, so a Viewer for one of
/// these leaves just that rule off. See `win::sandbox`.
pub const RUN_TIME_CODE_EXTENSIONS: &[&str] = &["wmv"];

/// Whether `path` is one of [`RUN_TIME_CODE_EXTENSIONS`].
pub fn needs_run_time_code(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| RUN_TIME_CODE_EXTENSIONS.iter().any(|x| x.eq_ignore_ascii_case(e)))
}

pub const AUDIO: Format = Format { name: "audio", extensions: AUDIO_EXTENSIONS, folders: false, open: open_audio };
pub const VIDEO: Format = Format { name: "video", extensions: VIDEO_EXTENSIONS, folders: false, open: open_video };

/// How far Left and Right move the playback position.
pub const JUMP: Duration = Duration::from_secs(5);

/// How often an audio preview repaints its time and bar while playing. Video repaints with
/// each frame.
const TICK_MS: u32 = 500;

/// How often a preview looks again while a step waits for the player (its event normally
/// wakes the window first).
const STEP_POLL_MS: u32 = 250;

/// A decoded NV12 frame as the decoder hands it over: a full-size luma plane of `rows` rows,
/// `pitch` bytes apart, then a half-size plane of interleaved U and V. Only the top-left
/// `width` x `height` is picture (decoders pad to a multiple of 16).
pub struct Nv12<'a> {
    pub data: &'a [u8],
    pub pitch: usize,
    pub rows: usize,
    pub width: usize,
    pub height: usize,
    /// BT.709 colours (HD video) rather than BT.601.
    pub hd: bool,
    /// Levels use the whole 0-255 range rather than video's 16-235.
    pub full_range: bool,
}

impl Nv12<'_> {
    /// Whether `data` holds both planes.
    pub fn whole(&self) -> bool {
        self.width >= 2
            && self.height >= 2
            && self.pitch >= self.width
            && self.rows >= self.height
            && self.data.len() >= self.pitch * self.rows + self.pitch * self.height.div_ceil(2)
    }
}

/// Converts `f` to BGRX in `out`, turned `turn` degrees clockwise (0, 90, 180 or 270) the way
/// a phone clip's rotate tag asks, in one pass. Doing this here rather than in Windows' video
/// processor is what lets a turned phone clip play on the CPU: that converter used several
/// cores and still only managed about one frame a second. Returns the upright width and
/// height; `out` must hold `width * height * 4` bytes and `f` must be [`whole`](Nv12::whole).
pub fn nv12_upright(f: &Nv12, turn: u32, out: &mut [u8]) -> (usize, usize) {
    let (w, h) = (f.width, f.height);
    let (ow, oh) = if turn % 180 == 90 { (h, w) } else { (w, h) };
    // Fixed-point (x256) YUV to RGB factors.
    let (ky, kr, kgu, kgv, kb, y0) = match (f.hd, f.full_range) {
        (true, false) => (298, 459, 55, 136, 541, 16),
        (false, false) => (298, 409, 100, 208, 516, 16),
        (true, true) => (256, 403, 48, 120, 475, 0),
        (false, true) => (256, 359, 88, 183, 454, 0),
    };
    let ow4 = ow as isize * 4;
    // Where stored pixel (0, sy) lands in `out`, and how far one step right moves it.
    let place = |sy: usize| -> (isize, isize) {
        let sy = sy as isize;
        let (w, h) = (w as isize, h as isize);
        match turn {
            90 => ((h - 1 - sy) * 4, ow4),
            180 => ((h - 1 - sy) * ow4 + (w - 1) * 4, -4),
            270 => ((w - 1) * ow4 + sy * 4, -ow4),
            _ => (sy * ow4, 4),
        }
    };
    let uv_plane = f.pitch * f.rows;
    // An upright picture (nearly every one) goes row by row, eight pixels at a time.
    #[cfg(target_arch = "x86_64")]
    if turn % 360 == 0 {
        let factors = [ky, kr, kgu, kgv, kb, y0].map(|k| k as i16);
        for (sy, row) in out.chunks_exact_mut(w * 4).take(h).enumerate() {
            let uv = uv_plane + (sy / 2) * f.pitch;
            row_bgrx(&f.data[sy * f.pitch..][..w], &f.data[uv..][..w + (w & 1)], factors, row);
        }
        return (ow, oh);
    }
    // Stored rows are read in bands and columns in blocks, so a turned picture's writes stay
    // within a few cache lines.
    const BAND: usize = 16;
    const BLOCK: usize = 64;
    for by in (0..h).step_by(BAND) {
        for bx in (0..w).step_by(BLOCK) {
            let end = (bx + BLOCK).min(w);
            for sy in by..(by + BAND).min(h) {
                let ys = &f.data[sy * f.pitch + bx..sy * f.pitch + end];
                let uvs = &f.data[uv_plane + (sy / 2) * f.pitch + bx..uv_plane + (sy / 2) * f.pitch + end + (end & 1)];
                let (start, step) = place(sy);
                let mut at = start + bx as isize * step;
                // Two pixels share each U, V pair.
                for (pair, uv) in ys.chunks(2).zip(uvs.chunks_exact(2)) {
                    let (u, v) = (uv[0] as i32 - 128, uv[1] as i32 - 128);
                    let (b, g, r) = (kb * u, -kgu * u - kgv * v, kr * v);
                    for &yv in pair {
                        let y = (yv as i32 - y0) * ky + 128;
                        let i = at as usize;
                        out[i] = ((y + b) >> 8).clamp(0, 255) as u8;
                        out[i + 1] = ((y + g) >> 8).clamp(0, 255) as u8;
                        out[i + 2] = ((y + r) >> 8).clamp(0, 255) as u8;
                        out[i + 3] = 0;
                        at += step;
                    }
                }
            }
        }
    }
    (ow, oh)
}

/// One upright row of [`nv12_upright`], to the same values as its pixel-by-pixel loop: that
/// loop takes most of a 4K frame's time at 60 a second. `factors`: ky, kr, kgu, kgv, kb, y0.
#[cfg(target_arch = "x86_64")]
fn row_bgrx(ys: &[u8], uvs: &[u8], factors: [i16; 6], out: &mut [u8]) {
    use std::arch::x86_64::*;
    let [ky, kr, kgu, kgv, kb, y0] = factors;
    let one = |ys: &[u8; 8], uvs: &[u8; 8], out: &mut [u8; 32]| {
        // SAFETY: every x86_64 processor has SSE2, and the arrays are as long as what is read
        // and written.
        unsafe {
            let zero = _mm_setzero_si128();
            let pair = |a: i16, b: i16| _mm_set1_epi32((a as u16 as i32) | ((b as i32) << 16));
            let y = _mm_sub_epi16(_mm_unpacklo_epi8(_mm_loadl_epi64(ys.as_ptr().cast()), zero), _mm_set1_epi16(y0));
            let uv = _mm_sub_epi16(_mm_unpacklo_epi8(_mm_loadl_epi64(uvs.as_ptr().cast()), zero), _mm_set1_epi16(128));
            // Each U and V twice, for the two pixels that share it.
            let u = _mm_shufflehi_epi16::<0xA0>(_mm_shufflelo_epi16::<0xA0>(uv));
            let v = _mm_shufflehi_epi16::<0xF5>(_mm_shufflelo_epi16::<0xF5>(uv));
            let round = _mm_set1_epi32(128);
            // (y * ky + c * k + 128 + more) >> 8, cut to 16 bits; packing to bytes clamps it.
            let channel = |c: __m128i, k: i16, more: (__m128i, __m128i)| {
                let ks = pair(ky, k);
                let lo = _mm_add_epi32(_mm_madd_epi16(_mm_unpacklo_epi16(y, c), ks), _mm_add_epi32(round, more.0));
                let hi = _mm_add_epi32(_mm_madd_epi16(_mm_unpackhi_epi16(y, c), ks), _mm_add_epi32(round, more.1));
                _mm_packs_epi32(_mm_srai_epi32::<8>(lo), _mm_srai_epi32::<8>(hi))
            };
            let kv = pair(-kgv, 0);
            let green_v = (_mm_madd_epi16(_mm_unpacklo_epi16(v, zero), kv), _mm_madd_epi16(_mm_unpackhi_epi16(v, zero), kv));
            let b = _mm_packus_epi16(channel(u, kb, (zero, zero)), zero);
            let g = _mm_packus_epi16(channel(u, -kgu, green_v), zero);
            let r = _mm_packus_epi16(channel(v, kr, (zero, zero)), zero);
            let (bg, rx) = (_mm_unpacklo_epi8(b, g), _mm_unpacklo_epi8(r, zero));
            _mm_storeu_si128(out.as_mut_ptr().cast(), _mm_unpacklo_epi16(bg, rx));
            _mm_storeu_si128(out.as_mut_ptr().add(16).cast(), _mm_unpackhi_epi16(bg, rx));
        }
    };
    let whole = ys.len() / 8 * 8;
    for ((y, uv), o) in ys.chunks_exact(8).zip(uvs.chunks_exact(8)).zip(out.chunks_exact_mut(32)) {
        one(y.try_into().unwrap(), uv.try_into().unwrap(), o.try_into().unwrap());
    }
    // The last few pixels, through a full-sized block.
    let left = ys.len() - whole;
    if left > 0 {
        let (mut y, mut uv, mut o) = ([0; 8], [128; 8], [0; 32]);
        y[..left].copy_from_slice(&ys[whole..]);
        uv[..uvs.len() - whole].copy_from_slice(&uvs[whole..]);
        one(&y, &uv, &mut o);
        out[whole * 4..].copy_from_slice(&o[..left * 4]);
    }
}

/// What the file says about itself, as far as Windows can tell.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaInfo {
    pub duration: Option<Duration>,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
}

/// A file open for playing: Media Foundation on Windows, a stand-in in tests. It takes
/// single [`Step`]s and reports [`Event`]s; the rules for which step comes next are the
/// [`Transport`]'s. Every call is cheap and never waits for the player.
pub trait Engine {
    fn info(&self) -> MediaInfo;
    fn caps(&self) -> Caps;
    /// The engine's own clock: how far playback has got.
    fn clock(&self) -> Duration;
    /// The latest video frame, upright; `None` for audio, or before the first frame.
    fn frame(&self) -> Option<Arc<Bitmap>>;
    /// How many frames have come so far, where the engine counts them: lets whoever passes
    /// frames on tell a new one without holding on to the last (so its memory can be reused).
    fn frame_count(&self) -> Option<u64> {
        None
    }
    /// What has happened since the last call, oldest first.
    fn events(&mut self) -> Vec<Event>;
    /// Asks for one step. An error says why it was refused at once (no event follows).
    fn run(&mut self, step: Step) -> Result<(), String>;
}

/// The keys a media preview takes while the Preview has the focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayKey {
    /// Enter: play or pause.
    Toggle,
    /// Left: back [`JUMP`].
    Back,
    /// Right: forward [`JUMP`].
    Forward,
}

/// Where Windows gets the decoder for a type it doesn't play out of the box, to add to the
/// reason a file of that type won't play.
fn decoder_hint(path: &Path) -> Option<&'static str> {
    let ext = super::extension(path);
    Some(match ext.as_str() {
        // The Web Media Extensions handler is registered for Store apps only; desktop apps never see it.
        "ogg" | "oga" | "ogv" | "opus" => "Windows plays Ogg and Opus only in Store apps, not in desktop programs like qlite",
        "mpg" | "mpeg" | "m2ts" | "mts" | "m2t" | "ts" => "MPEG-2 video plays once the MPEG-2 Video Extension from the Microsoft Store is installed",
        "flv" => "Windows has no player for Flash video",
        _ => return None,
    })
}

/// Opens `path` with Windows' player, adding where to get a missing decoder to a failure.
fn open_engine(path: &Path, ctx: &OpenContext) -> Result<Box<dyn Engine>, String> {
    (ctx.host.platform.open_media)(path).map_err(|reason| match decoder_hint(path) {
        Some(hint) => format!("{reason}. {hint}."),
        None => reason,
    })
}

/// True if `b`, a file's start, is an MPEG transport stream: a sync byte every 188 bytes
/// (or every 192, for the timecoded packets of .m2ts).
pub fn is_transport_stream(b: &[u8]) -> bool {
    [(188usize, 0usize), (192, 4)].iter().any(|&(step, at)| b.len() >= at + step * 4 && (0..4).all(|i| b[at + i * step] == 0x47))
}

fn open_audio(path: &Path, ctx: &OpenContext) -> Result<Box<dyn Document>, String> {
    let engine = open_engine(path, ctx)?;
    // Tags hold the cover; they are at the start of an MP3 or FLAC and anywhere in an M4A.
    let cover = crate::documents::file_access::open(path)
        .ok()
        .and_then(|f| super::map_file(f.file(), &OpenContext::default()).ok())
        .and_then(|bytes| cover_art(&bytes).map(|c| c.to_vec()));
    Ok(document(engine, file_name(path), false, cover, ctx.autoplay, ctx.volume, ctx.host.platform))
}

fn open_video(path: &Path, ctx: &OpenContext) -> Result<Box<dyn Document>, String> {
    let engine = open_engine(path, ctx)?;
    Ok(document(engine, file_name(path), true, None, ctx.autoplay, ctx.volume, ctx.host.platform))
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string())
}

/// A preview of `engine`: a video's picture, or an audio file's name, tags and `cover` (an
/// encoded picture, decoded with `platform`'s decoders), with the controls along the bottom.
/// Playing at once if `autoplay`, at `volume` (0 to [`FULL_VOLUME`]).
pub fn document(
    engine: Box<dyn Engine>,
    name: String,
    video: bool,
    cover: Option<Vec<u8>>,
    autoplay: bool,
    volume: u8,
    platform: &'static Platform,
) -> Box<dyn Document> {
    let info = engine.info();
    let caps = engine.caps();
    let mut transport = Transport::new(caps, info.duration, autoplay);
    transport.set_volume(volume);
    let mut doc = MediaDoc {
        engine,
        transport,
        info,
        name,
        video,
        sound: caps.sound,
        cover: cover.map(Cover::Encoded).unwrap_or(Cover::None),
        platform,
        unmuted: if volume > 0 { volume.min(FULL_VOLUME) } else { UNMUTE_VOLUME },
        dragging_volume: false,
        volume_changed: false,
    };
    doc.sync();
    Box::new(doc)
}

enum Cover {
    None,
    Encoded(Vec<u8>),
    /// Decoded to fit a box `side` pixels square, see-through parts over `bg`. The file's
    /// `bytes` are kept only if the picture can have see-through parts (anything but a JPEG),
    /// to decode it again on another theme's surround.
    Decoded { bitmap: Arc<Bitmap>, side: i32, bg: Color, bytes: Option<Vec<u8>> },
    Failed,
}

pub struct MediaDoc {
    engine: Box<dyn Engine>,
    transport: Transport,
    info: MediaInfo,
    name: String,
    video: bool,
    /// Has sound: shows the speaker and the volume slider.
    sound: bool,
    cover: Cover,
    platform: &'static Platform,
    /// The volume a click on the speaker goes back to once muted.
    unmuted: u8,
    /// The last press was on the volume slider: a drag moves it.
    dragging_volume: bool,
    /// The volume was changed and not yet taken for saving.
    volume_changed: bool,
}

/// What a click on the speaker turns the sound back up to when the file opened muted.
const UNMUTE_VOLUME: u8 = 50;

/// Where everything goes in a viewport.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    /// Above the controls: the video, or the cover and tags.
    pub content: Rect,
    /// The strip along the bottom.
    pub controls: Rect,
    pub button: Rect,
    /// What a click seeks along: the bar and the space above and below it.
    pub track: Rect,
    /// The speaker: a click mutes and unmutes. Empty for a file with no sound.
    pub speaker: Rect,
    /// What a click or drag sets the volume along. Empty for a file with no sound.
    pub volume: Rect,
    /// The elapsed and total time, right-aligned.
    pub time: Rect,
}

/// Where everything goes in `vp`; the speaker and volume slider only if the file has `sound`.
pub fn layout(vp: &Viewport, sound: bool) -> Layout {
    let (w, h) = (vp.width.max(0), vp.height.max(0));
    let strip = vp.px(40).min(h);
    let controls = Rect::new(0, h - strip, w, strip);
    let button = Rect::new(0, controls.y, strip, strip);
    let time_w = vp.px(110).min((w - strip).max(0));
    let time = Rect::new(w - time_w - vp.px(10), controls.y, time_w, strip);
    let track_x = button.right() + vp.px(4);
    let (mut speaker, mut volume) = (Rect::new(time.x, controls.y, 0, strip), Rect::new(time.x, controls.y, 0, strip));
    let mut track_end = time.x;
    // The slider only when the window is wide enough to leave the bar most of the strip.
    if sound && time.x - track_x >= vp.px(260) {
        volume = Rect::new(time.x - vp.px(8) - vp.px(72), controls.y, vp.px(72), strip);
        speaker = Rect::new(volume.x - vp.px(32), controls.y, vp.px(28), strip);
        track_end = speaker.x;
    }
    let track = Rect::new(track_x, controls.y, (track_end - vp.px(12) - track_x).max(0), strip);
    Layout { content: Rect::new(0, 0, w, h - strip), controls, button, track, speaker, volume, time }
}

/// The volume at window x `x` on the slider `r`: 0 at its left end, [`FULL_VOLUME`] at its right.
pub fn volume_at(r: Rect, x: i32) -> u8 {
    let at = ((x - r.x) as f64 / r.w.max(1) as f64).clamp(0.0, 1.0);
    (at * FULL_VOLUME as f64).round() as u8
}

/// The amplitude Windows is given for `volume` (0 to [`FULL_VOLUME`]): the cube of the share,
/// so equal steps on the slider sound like equal steps (half way is about -18 dB).
pub fn gain(volume: u8) -> f32 {
    (volume.min(FULL_VOLUME) as f32 / FULL_VOLUME as f32).powi(3)
}

/// "m:ss", or "h:mm:ss" from an hour.
pub fn clock(d: Duration) -> String {
    let s = d.as_secs();
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// `inner` scaled to fit inside `outer`, centred, aspect kept.
fn fit(inner: Size, outer: Rect) -> Rect {
    if inner.width <= 0 || inner.height <= 0 || outer.w <= 0 || outer.h <= 0 {
        return Rect::new(outer.x, outer.y, 0, 0);
    }
    let s = (outer.w as f64 / inner.width as f64).min(outer.h as f64 / inner.height as f64);
    let (w, h) = ((inner.width as f64 * s).round() as i32, (inner.height as f64 * s).round() as i32);
    Rect::new(outer.x + (outer.w - w) / 2, outer.y + (outer.h - h) / 2, w, h)
}

impl MediaDoc {
    /// Hands the player's news to the transport and the transport's next steps to the player.
    fn sync(&mut self) {
        self.transport.sync(self.engine.as_mut(), Instant::now());
    }

    fn position(&self) -> Duration {
        self.transport.position(self.engine.clock())
    }

    /// Left/Right: moves [`JUMP`] forward or back, kept inside the file.
    fn jump(&mut self, forward: bool) {
        let at = self.position();
        self.transport.seek(if forward { at + JUMP } else { at.saturating_sub(JUMP) });
    }

    /// Sets the volume (the next sync hands it to the player) and notes it for saving.
    fn set_volume(&mut self, volume: u8) {
        if volume != self.transport.volume() {
            self.transport.set_volume(volume);
            self.volume_changed = true;
        }
        if volume > 0 {
            self.unmuted = volume;
        }
    }

    /// The speaker: mutes, or turns the sound back up to where it was.
    fn toggle_mute(&mut self) {
        let v = if self.transport.volume() > 0 { 0 } else { self.unmuted };
        self.set_volume(v);
    }

    /// A key while the Preview has the focus. True when it was a media key.
    pub fn key(&mut self, key: PlayKey) -> bool {
        self.sync();
        match key {
            PlayKey::Toggle => self.transport.toggle(),
            PlayKey::Back => self.jump(false),
            PlayKey::Forward => self.jump(true),
        }
        self.sync();
        true
    }

    fn colors(&self) -> Colors {
        if self.video {
            Colors { bg: Color::BLACK, strip: Color::hex(0x1C1C1C), text: Color::hex(0xE8E8E8), soft: Color::hex(0xA0A0A0), track: Color::hex(0x505050), played: Color::hex(0xE8E8E8) }
        } else {
            let s = theme::surround();
            let dark = theme::is_dark();
            Colors {
                bg: s.bg,
                strip: if dark { Color::hex(0x262626) } else { Color::hex(0xE6E6E6) },
                text: s.title,
                soft: s.soft,
                track: if dark { Color::hex(0x555555) } else { Color::hex(0xC4C4C4) },
                played: s.title,
            }
        }
    }

    fn draw_controls(&self, f: &mut Frame, vp: &Viewport, l: &Layout, c: &Colors, m: &dyn Measure) {
        f.fill(l.controls, c.strip);
        let state = self.transport.state();
        // The button shows what a click does: pause while playing, play otherwise.
        let g = vp.px(14);
        let gx = l.button.x + (l.button.w - g) / 2;
        let gy = l.button.y + (l.button.h - g) / 2;
        if state == PlayState::Playing {
            let bar = (g / 3).max(1);
            f.fill(Rect::new(gx, gy, bar, g), c.text);
            f.fill(Rect::new(gx + g - bar, gy, bar, g), c.text);
        } else {
            let tri = Vector {
                segs: vec![Seg::Move(0.0, 0.0), Seg::Line(g as f32, g as f32 / 2.0), Seg::Line(0.0, g as f32), Seg::Close],
                fill: Some(Brush::Solid(c.text)),
                pen: None,
            };
            f.items.push(Item::Shape { rect: Rect::new(gx + g / 8, gy, g, g), shape: Arc::new(tri) });
        }
        let duration = self.info.duration;
        let at = self.position();
        let bar_h = vp.px(4);
        let bar = Rect::new(l.track.x, l.track.y + (l.track.h - bar_h) / 2, l.track.w, bar_h);
        f.fill(bar, c.track);
        if let Some(d) = duration.filter(|d| !d.is_zero()) {
            let done = (at.as_secs_f64() / d.as_secs_f64()).clamp(0.0, 1.0);
            f.fill(Rect::new(bar.x, bar.y, (bar.w as f64 * done).round() as i32, bar.h), c.played);
        }
        if l.volume.w > 0 {
            self.draw_volume(f, vp, l, c);
        }
        let style = TextStyle { align: super::Align::Right, ..TextStyle::sized(vp.px(12)) }.colored(c.soft);
        let text = match duration {
            Some(d) => format!("{} / {}", clock(at), clock(d)),
            None => clock(at),
        };
        let lh = m.line_height(&style);
        f.text(Rect::new(l.time.x, l.time.y + (l.time.h - lh) / 2, l.time.w, lh), text, style);
    }

    /// The speaker (with waves for the volume, or a cross when muted) and the slider.
    fn draw_volume(&self, f: &mut Frame, vp: &Viewport, l: &Layout, c: &Colors) {
        let volume = self.transport.volume();
        let g = vp.px(14) as f32;
        let (sx, sy) = (l.speaker.x + (l.speaker.w - vp.px(14)) / 2, l.speaker.y + (l.speaker.h - vp.px(14)) / 2);
        let box_ = Rect::new(sx, sy, vp.px(14), vp.px(14));
        let body = Vector {
            segs: vec![
                Seg::Move(0.0, g * 0.34),
                Seg::Line(g * 0.26, g * 0.34),
                Seg::Line(g * 0.56, g * 0.08),
                Seg::Line(g * 0.56, g * 0.92),
                Seg::Line(g * 0.26, g * 0.66),
                Seg::Line(0.0, g * 0.66),
                Seg::Close,
            ],
            fill: Some(Brush::Solid(c.text)),
            pen: None,
        };
        f.items.push(Item::Shape { rect: box_, shape: Arc::new(body) });
        let pen = Some(super::Pen { color: c.text, width: (g / 10.0).max(1.0), dash: Default::default() });
        let marks = if volume == 0 {
            vec![Seg::Move(g * 0.70, g * 0.34), Seg::Line(g, g * 0.66), Seg::Move(g, g * 0.34), Seg::Line(g * 0.70, g * 0.66)]
        } else {
            // One wave for a quiet volume, two from half way.
            let wave = |r: f32| [Seg::Move(g * 0.56 + r * 0.55, g * 0.5 - r), Seg::Cubic([g * 0.56 + r * 1.1, g * 0.5 - r * 0.55, g * 0.56 + r * 1.1, g * 0.5 + r * 0.55, g * 0.56 + r * 0.55, g * 0.5 + r])];
            let mut m = wave(g * 0.2).to_vec();
            if volume >= FULL_VOLUME / 2 {
                m.extend(wave(g * 0.38));
            }
            m
        };
        f.items.push(Item::Shape { rect: box_, shape: Arc::new(Vector { segs: marks, fill: None, pen }) });

        let r = l.volume;
        let bar_h = vp.px(4);
        let bar = Rect::new(r.x, r.y + (r.h - bar_h) / 2, r.w, bar_h);
        f.fill(bar, c.track);
        let filled = (bar.w as f64 * volume as f64 / FULL_VOLUME as f64).round() as i32;
        f.fill(Rect::new(bar.x, bar.y, filled, bar.h), c.played);
        let k = vp.px(10) as f32;
        let (kx, ky) = (bar.x + filled - vp.px(5), r.y + (r.h - vp.px(10)) / 2);
        f.items.push(Item::Shape { rect: Rect::new(kx, ky, vp.px(10), vp.px(10)), shape: Arc::new(circle(k, c.played)) });
    }

    /// An audio file's cover, decoded once for a box `side` pixels square. A cover that can
    /// have see-through parts is decoded again when the theme's surround changes or the box
    /// grows; a JPEG keeps its first decode.
    fn cover(&mut self, side: i32) -> Option<Arc<Bitmap>> {
        if side <= 0 {
            return None;
        }
        let bg = theme::surround().bg;
        let (bytes, before) = match std::mem::replace(&mut self.cover, Cover::Failed) {
            Cover::Encoded(bytes) => (bytes, None),
            Cover::Decoded { bitmap, side: at, bg: was, bytes: Some(bytes) } if was != bg || at < side => {
                (bytes, Some((bitmap, at, was)))
            }
            Cover::Decoded { bitmap, side: at, bg: was, bytes } => {
                self.cover = Cover::Decoded { bitmap: bitmap.clone(), side: at, bg: was, bytes };
                return Some(bitmap);
            }
            other => {
                self.cover = other;
                return None;
            }
        };
        match super::picture_decoding::decode_bytes(&bytes, None, Size { width: side, height: side }, bg, self.platform) {
            Ok(b) => {
                let bitmap = Arc::new(b);
                // A JPEG has no see-through parts: its bytes are never needed again.
                let bytes = (!bytes.starts_with(&[0xFF, 0xD8])).then_some(bytes);
                self.cover = Cover::Decoded { bitmap: bitmap.clone(), side, bg, bytes };
                Some(bitmap)
            }
            // Keep the cover already decoded, and don't try again on every paint.
            Err(_) => before.map(|(bitmap, at, was)| {
                self.cover = Cover::Decoded { bitmap: bitmap.clone(), side: at, bg: was, bytes: None };
                bitmap
            }),
        }
    }

    fn draw_audio(&mut self, f: &mut Frame, vp: &Viewport, area: Rect, c: &Colors, m: &dyn Measure) {
        let pad = vp.px(24);
        let inner = Rect::new(area.x + pad, area.y + pad, (area.w - 2 * pad).max(0), (area.h - 2 * pad).max(0));
        let side = inner.h.min(vp.px(240)).min(inner.w / 2);
        let cover = self.cover(side);
        let mut text_x = inner.x;
        if let Some(b) = &cover {
            let r = fit(Size { width: b.width, height: b.height }, Rect::new(inner.x, inner.y + (inner.h - side) / 2, side, side));
            f.items.push(Item::Bitmap { rect: r, bitmap: b.clone() });
            text_x = inner.x + side + pad;
        }
        let info = &self.info;
        let title = TextStyle { bold: true, ..TextStyle::sized(vp.px(18)) }.colored(c.text);
        let body = TextStyle::sized(vp.px(13)).colored(c.soft);
        let mut lines: Vec<(String, TextStyle)> = vec![(info.title.clone().unwrap_or_else(|| self.name.clone()), title)];
        lines.extend([info.artist.clone(), info.album.clone()].into_iter().flatten().map(|t| (t, body)));
        if info.title.is_some() {
            lines.push((self.name.clone(), body));
        }
        if let PlayState::Failed(why) = self.transport.state() {
            lines.push((why, body));
        }
        let gap = vp.px(4);
        let total: i32 = lines.iter().map(|(_, s)| m.line_height(s) + gap).sum();
        let mut y = inner.y + ((inner.h - total) / 2).max(0);
        let w = (inner.right() - text_x).max(0);
        for (text, style) in lines {
            let lh = m.line_height(&style);
            f.text(Rect::new(text_x, y, w, lh), text, style);
            y += lh + gap;
        }
    }

    fn draw_video(&self, f: &mut Frame, vp: &Viewport, area: Rect, c: &Colors, m: &dyn Measure) {
        if let Some(b) = self.engine.frame() {
            let r = fit(Size { width: b.width, height: b.height }, area);
            f.items.push(Item::Bitmap { rect: r, bitmap: b });
        } else if let PlayState::Failed(why) = self.transport.state() {
            let style = TextStyle { align: super::Align::Center, ..TextStyle::sized(vp.px(13)) }.colored(c.text);
            let lh = m.line_height(&style);
            let side = vp.px(16).min(area.w / 4);
            let lines = super::wrap::wrap(&why, area.w - 2 * side, &style, m);
            let mut y = area.y + ((area.h - lh * lines.len() as i32) / 2).max(0);
            for line in lines {
                f.text(Rect::new(area.x + side, y, area.w - 2 * side, lh), why.cut(line).trim_end().to_string(), style.clone());
                y += lh;
            }
        }
    }
}

/// A filled circle `d` pixels across, in a box of that size.
fn circle(d: f32, color: Color) -> Vector {
    let r = d / 2.0;
    // Four Bézier quarters; 0.5523 puts their middles on the circle.
    let k = r * 0.5523;
    Vector {
        segs: vec![
            Seg::Move(d, r),
            Seg::Cubic([d, r + k, r + k, d, r, d]),
            Seg::Cubic([r - k, d, 0.0, r + k, 0.0, r]),
            Seg::Cubic([0.0, r - k, r - k, 0.0, r, 0.0]),
            Seg::Cubic([r + k, 0.0, d, r - k, d, r]),
            Seg::Close,
        ],
        fill: Some(Brush::Solid(color)),
        pen: None,
    }
}

struct Colors {
    bg: Color,
    strip: Color,
    text: Color,
    soft: Color,
    track: Color,
    played: Color,
}

impl Document for MediaDoc {
    fn kind(&self) -> &'static str {
        if self.video {
            "video"
        } else {
            "audio"
        }
    }

    fn stop_before_exit(&self) -> bool {
        true
    }

    fn view(&mut self, vp: &Viewport, m: &dyn Measure) -> Frame {
        self.sync();
        let c = self.colors();
        let mut f = Frame::new(c.bg, Size { width: vp.width, height: vp.height }, Steps::for_viewport(vp));
        let l = layout(vp, self.sound);
        if self.video {
            self.draw_video(&mut f, vp, l.content, &c, m);
        } else {
            self.draw_audio(&mut f, vp, l.content, &c, m);
        }
        self.draw_controls(&mut f, vp, &l, &c, m);
        f
    }

    fn click_with(&mut self, vp: &Viewport, _m: &dyn Measure, x: i32, y: i32, _ctrl: bool, _shift: bool) -> Option<Viewport> {
        let l = layout(vp, self.sound);
        let inside = |r: Rect| x >= r.x && x < r.right() && y >= r.y && y < r.bottom();
        self.sync();
        self.dragging_volume = false;
        if inside(l.volume) {
            self.dragging_volume = true;
            self.set_volume(volume_at(l.volume, x));
        } else if inside(l.speaker) {
            self.toggle_mute();
        } else if inside(l.track) {
            let d = self.info.duration?;
            let at = ((x - l.track.x) as f64 / l.track.w.max(1) as f64).clamp(0.0, 1.0);
            self.transport.seek(Duration::from_secs_f64(d.as_secs_f64() * at));
        } else if inside(l.button) || (self.video && inside(l.content)) {
            self.transport.toggle();
        } else {
            return None;
        }
        self.sync();
        Some(vp.clone())
    }

    fn selectable(&mut self) -> Selectable<'_> {
        Selectable::Nothing
    }

    fn media_key(&mut self, key: PlayKey) -> bool {
        self.key(key)
    }

    fn drag(&mut self, vp: &Viewport, x: i32, _y: i32) -> bool {
        if !self.dragging_volume {
            return false;
        }
        let l = layout(vp, self.sound);
        let before = self.transport.volume();
        self.set_volume(volume_at(l.volume, x));
        self.sync();
        self.transport.volume() != before
    }

    fn take_volume(&mut self) -> Option<u8> {
        std::mem::take(&mut self.volume_changed).then(|| self.transport.volume())
    }

    fn repaint_after(&self) -> Option<u32> {
        // Video repaints as frames arrive; audio has only the clock to show. A step waiting
        // for the player is looked at again in case its event never comes.
        if self.transport.busy() {
            Some(STEP_POLL_MS)
        } else {
            (!self.video && self.transport.state() == PlayState::Playing).then_some(TICK_MS)
        }
    }
}

/// The front cover in an audio file's tags: an ID3v2 APIC or PIC frame (MP3, and the ID3 tag
/// some FLAC and WAV files start with), a FLAC PICTURE block, or an MP4 `covr` atom (M4A).
/// The encoded picture, or `None`.
pub fn cover_art(mut bytes: &[u8]) -> Option<&[u8]> {
    // Some files carry more than one ID3 tag; the cover may be in any of them.
    while bytes.starts_with(b"ID3") {
        if let Some(c) = id3_cover(bytes) {
            return Some(c);
        }
        let footer = if *bytes.get(5)? & 0x10 != 0 { 10 } else { 0 };
        bytes = bytes.get(10 + syncsafe(bytes.get(6..10)?) as usize + footer..)?;
    }
    if bytes.starts_with(b"fLaC") {
        return flac_cover(&bytes[4..]);
    }
    if bytes.get(4..8) == Some(b"ftyp") {
        return mp4_cover(bytes);
    }
    None
}

fn syncsafe(b: &[u8]) -> u32 {
    b.iter().fold(0u32, |n, &x| (n << 7) | (x & 0x7F) as u32)
}

fn be(b: &[u8]) -> usize {
    b.iter().fold(0usize, |n, &x| (n << 8) | x as usize)
}

/// Skips a NUL-terminated string in text `encoding` (0 and 3: one byte, 1 and 2: two).
fn skip_text(b: &[u8], encoding: u8) -> Option<&[u8]> {
    if encoding == 1 || encoding == 2 {
        let mut i = 0;
        while i + 1 < b.len() {
            if b[i] == 0 && b[i + 1] == 0 {
                return b.get(i + 2..);
            }
            i += 2;
        }
        None
    } else {
        let i = b.iter().position(|&x| x == 0)?;
        b.get(i + 1..)
    }
}

fn id3_cover(bytes: &[u8]) -> Option<&[u8]> {
    let version = *bytes.get(3)?;
    let flags = *bytes.get(5)?;
    let size = syncsafe(bytes.get(6..10)?) as usize;
    let tag = bytes.get(10..(10 + size).min(bytes.len()))?;
    let mut pos = 0;
    if flags & 0x40 != 0 && version >= 3 {
        // Extended header: v2.4 counts its own size field, v2.3 doesn't.
        let ext = tag.get(0..4)?;
        pos = if version == 4 { syncsafe(ext) as usize } else { be(ext) + 4 };
    }
    let (id_len, header) = if version == 2 { (3, 6) } else { (4, 10) };
    let mut first = None;
    while pos + header <= tag.len() {
        let id = &tag[pos..pos + id_len];
        if id[0] == 0 {
            break;
        }
        let len = match version {
            2 => be(&tag[pos + 3..pos + 6]),
            3 => be(&tag[pos + 4..pos + 8]),
            _ => syncsafe(&tag[pos + 4..pos + 8]) as usize,
        };
        let body = tag.get(pos + header..pos + header + len)?;
        pos += header + len;
        let picture = match id {
            b"APIC" => (|| {
                let enc = *body.first()?;
                let rest = skip_text(body.get(1..)?, 0)?; // MIME type, always Latin-1
                let kind = *rest.first()?;
                Some((kind, skip_text(rest.get(1..)?, enc)?))
            })(),
            b"PIC" => (|| {
                let enc = *body.first()?;
                let kind = *body.get(4)?;
                Some((kind, skip_text(body.get(5..)?, enc)?))
            })(),
            _ => None,
        };
        match picture {
            Some((3, data)) if !data.is_empty() => return Some(data),
            Some((_, data)) if !data.is_empty() && first.is_none() => first = Some(data),
            _ => {}
        }
    }
    first
}

fn flac_cover(mut b: &[u8]) -> Option<&[u8]> {
    let mut first = None;
    loop {
        let head = b.get(0..4)?;
        let (last, kind, len) = (head[0] & 0x80 != 0, head[0] & 0x7F, be(&head[1..4]));
        let block = b.get(4..4 + len)?;
        if kind == 6 {
            let picture = (|| {
                let kind = be(block.get(0..4)?);
                let mime = be(block.get(4..8)?);
                let mut p = 8 + mime;
                let desc = be(block.get(p..p + 4)?);
                p += 4 + desc + 16;
                let len = be(block.get(p..p + 4)?);
                Some((kind, block.get(p + 4..p + 4 + len)?))
            })();
            match picture {
                Some((3, data)) => return Some(data),
                Some((_, data)) if first.is_none() => first = Some(data),
                _ => {}
            }
        }
        if last {
            return first;
        }
        b = &b[4 + len..];
    }
}

/// The child boxes of an MP4 box's body.
fn mp4_boxes(mut b: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    std::iter::from_fn(move || {
        let size = be(b.get(0..4)?);
        let kind = b.get(4..8)?;
        let (header, size) = match size {
            0 => (8, b.len()),
            1 => (16, be(b.get(8..16)?)),
            n => (8, n),
        };
        if size < header || size > b.len() {
            return None;
        }
        let body = &b[header..size];
        b = &b[size..];
        Some((kind, body))
    })
}

fn mp4_child<'a>(b: &'a [u8], kind: &[u8]) -> Option<&'a [u8]> {
    mp4_boxes(b).find(|(k, _)| *k == kind).map(|(_, body)| body)
}

fn mp4_cover(bytes: &[u8]) -> Option<&[u8]> {
    let udta = mp4_child(mp4_child(bytes, b"moov")?, b"udta")?;
    // `meta` is a full box: version and flags come before its children.
    let meta = mp4_child(udta, b"meta")?.get(4..)?;
    let covr = mp4_child(mp4_child(meta, b"ilst")?, b"covr")?;
    let data = mp4_child(covr, b"data")?;
    data.get(8..).filter(|d| !d.is_empty())
}

#[cfg(test)]
mod nv12_tests {
    use super::{nv12_upright, Nv12};

    /// A 4x2 NV12 frame (pitch 6, padded to 3 rows) whose luma counts 20, 40, ... in reading
    /// order, with no colour (U = V = 128).
    fn nv12() -> Vec<u8> {
        let mut data = vec![0u8; 6 * 3 + 6];
        for y in 0..2 {
            for x in 0..4 {
                data[y * 6 + x] = 20 + 20 * (y * 4 + x) as u8;
            }
        }
        data[18..24].fill(128);
        data
    }

    fn grey(turn: u32) -> ((usize, usize), Vec<u8>) {
        let data = nv12();
        let f = Nv12 { data: &data, pitch: 6, rows: 3, width: 4, height: 2, hd: true, full_range: true };
        assert!(f.whole());
        let mut out = vec![9; 4 * 2 * 4];
        let size = nv12_upright(&f, turn, &mut out);
        // Grey: blue, green and red alike.
        for p in out.chunks_exact(4) {
            assert_eq!((p[0], p[1], p[3]), (p[2], p[2], 0));
        }
        (size, out.chunks_exact(4).map(|p| p[0]).collect())
    }

    // 20  40  60  80
    // 100 120 140 160
    #[test]
    fn grey_keeps_its_levels_and_turns() {
        assert_eq!(grey(0), ((4, 2), vec![20, 40, 60, 80, 100, 120, 140, 160]));
        assert_eq!(grey(90), ((2, 4), vec![100, 20, 120, 40, 140, 60, 160, 80]));
        assert_eq!(grey(270), ((2, 4), vec![80, 160, 60, 140, 40, 120, 20, 100]));
        assert_eq!(grey(180), ((4, 2), vec![160, 140, 120, 100, 80, 60, 40, 20]));
    }

    #[test]
    fn video_levels_and_colour() {
        // Limited range: 16 is black, 235 is white.
        let grey = [16u8, 235, 0, 0, 16, 235, 0, 0, 128, 128, 0, 0];
        let f = Nv12 { data: &grey, pitch: 4, rows: 2, width: 2, height: 2, hd: true, full_range: false };
        let mut out = vec![0; 16];
        nv12_upright(&f, 0, &mut out);
        assert_eq!(&out[0..3], &[0, 0, 0]);
        assert_eq!(&out[4..7], &[255, 255, 255]);
        // Mid grey with V high: red up, green and blue down.
        let red = [126u8, 126, 0, 0, 126, 126, 0, 0, 128, 240, 0, 0];
        nv12_upright(&Nv12 { data: &red, ..f }, 0, &mut out);
        let (b, g, r) = (out[0], out[1], out[2]);
        assert!(r > 250 && g < b && b < 130, "{b} {g} {r}");
    }

    /// The quick upright rows give the very same picture as the turning loop.
    #[test]
    fn upright_matches_the_turned_picture() {
        for (width, height) in [(16usize, 4usize), (22, 6), (35, 5), (1030, 34)] {
            let (pitch, rows) = (width + 10, height + 1);
            let mut seed = 7u32;
            let data: Vec<u8> = (0..pitch * (rows + rows.div_ceil(2)))
                .map(|_| {
                    seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                    (seed >> 16) as u8
                })
                .collect();
            for (hd, full_range) in [(true, true), (true, false), (false, true), (false, false)] {
                let f = Nv12 { data: &data, pitch, rows, width, height, hd, full_range };
                let (mut up, mut over) = (vec![9; width * height * 4], vec![9; width * height * 4]);
                nv12_upright(&f, 0, &mut up);
                nv12_upright(&f, 180, &mut over);
                let back: Vec<u8> = over.chunks_exact(4).rev().flatten().copied().collect();
                assert!(up == back, "{width}x{height} hd {hd} full {full_range}");
            }
        }
    }

    #[test]
    fn short_data_is_not_whole() {
        let data = nv12();
        let f = Nv12 { data: &data[..20], pitch: 6, rows: 3, width: 4, height: 2, hd: true, full_range: true };
        assert!(!f.whole());
    }
}
