//! Audio and video: played by Windows' own Media Foundation, with the decoders Windows has.
//!
//! Nothing is bundled: a file Windows has no decoder for says so. Video frames come back in
//! ordinary memory and are painted like any picture, so playback never needs a GPU. The
//! player lives on the Windows side (`src/win/media.rs`) and reaches this module through
//! [`platform`](super::platform); the layout, the controls and the cover art found in the
//! file's tags are plain Rust, tested on Linux through a [`Player`] stand-in.
//!
//! The window under a preview keeps Explorer's keyboard focus, so the controls are the
//! mouse's: a click on the picture or the button plays and pauses, a click on the bar seeks.
//! With the Preview focused, Enter plays and pauses and Left/Right jump [`JUMP`].

use std::{path::Path, sync::Arc, time::Duration};

use super::{
    image, theme, Bitmap, Brush, Color, Document, Format, Frame, Item, Measure, OpenContext, Rect, Selectable, Seg, Size,
    Steps, TextStyle, Vector, Viewport,
};

pub const AUDIO_EXTENSIONS: &[&str] = &["mp3", "m4a", "aac", "wav", "wma", "flac"];
pub const VIDEO_EXTENSIONS: &[&str] = &["mp4", "m4v", "mov", "wmv", "avi", "mkv", "webm", "3gp"];

pub const AUDIO: Format = Format { name: "audio", extensions: AUDIO_EXTENSIONS, folders: false, open: open_audio };
pub const VIDEO: Format = Format { name: "video", extensions: VIDEO_EXTENSIONS, folders: false, open: open_video };

/// How far Left and Right move the playback position.
pub const JUMP: Duration = Duration::from_secs(5);

/// How often an audio preview repaints its time and bar while playing. Video repaints with
/// each frame.
const TICK_MS: u32 = 500;

/// What the file says about itself, as far as Windows can tell.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaInfo {
    pub duration: Option<Duration>,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PlayState {
    /// Still being set up: nothing to show yet.
    Opening,
    Playing,
    Paused,
    /// Played to the end. Playing again starts from the beginning.
    Ended,
    /// Can't be played; the reason is shown.
    Failed(String),
}

/// A file being played: Media Foundation on Windows, a stand-in in tests. Every call is
/// cheap and never waits for the player.
pub trait Player {
    fn info(&self) -> MediaInfo;
    fn state(&self) -> PlayState;
    /// How far playback has got.
    fn position(&self) -> Duration;
    /// The latest video frame, upright; `None` for audio, or before the first frame.
    fn frame(&self) -> Option<Arc<Bitmap>>;
    fn play(&mut self);
    fn pause(&mut self);
    /// Moves playback to `to`, keeping it playing or paused.
    fn seek(&mut self, to: Duration);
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

fn open_audio(path: &Path, ctx: &OpenContext) -> Result<Box<dyn Document>, String> {
    let player = (super::platform::get().open_media)(path, ctx.autoplay)?;
    // Tags hold the cover; they are at the start of an MP3 or FLAC and anywhere in an M4A.
    let cover = std::fs::File::open(path)
        .ok()
        .and_then(|f| super::map_file(&f, &OpenContext::default()).ok())
        .and_then(|bytes| cover_art(&bytes).map(|c| c.to_vec()));
    Ok(document(player, file_name(path), false, cover))
}

fn open_video(path: &Path, ctx: &OpenContext) -> Result<Box<dyn Document>, String> {
    let player = (super::platform::get().open_media)(path, ctx.autoplay)?;
    Ok(document(player, file_name(path), true, None))
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string())
}

/// A preview of `player`: a video's picture, or an audio file's name, tags and `cover` (an
/// encoded picture), with the controls along the bottom.
pub fn document(player: Box<dyn Player>, name: String, video: bool, cover: Option<Vec<u8>>) -> Box<dyn Document> {
    Box::new(MediaDoc { player, name, video, cover: cover.map(Cover::Encoded).unwrap_or(Cover::None) })
}

enum Cover {
    None,
    Encoded(Vec<u8>),
    /// Decoded to fit a box this many pixels square.
    Decoded(Arc<Bitmap>, i32),
    Failed,
}

pub struct MediaDoc {
    player: Box<dyn Player>,
    name: String,
    video: bool,
    cover: Cover,
}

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
    /// The elapsed and total time, right-aligned.
    pub time: Rect,
}

pub fn layout(vp: &Viewport) -> Layout {
    let (w, h) = (vp.width.max(0), vp.height.max(0));
    let strip = vp.px(40).min(h);
    let controls = Rect::new(0, h - strip, w, strip);
    let button = Rect::new(0, controls.y, strip, strip);
    let time_w = vp.px(110).min((w - strip).max(0));
    let time = Rect::new(w - time_w - vp.px(10), controls.y, time_w, strip);
    let track_x = button.right() + vp.px(4);
    let track = Rect::new(track_x, controls.y, (time.x - vp.px(12) - track_x).max(0), strip);
    Layout { content: Rect::new(0, 0, w, h - strip), controls, button, track, time }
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
    fn toggle(&mut self) {
        match self.player.state() {
            PlayState::Playing => self.player.pause(),
            PlayState::Ended => {
                self.player.seek(Duration::ZERO);
                self.player.play();
            }
            PlayState::Failed(_) => {}
            _ => self.player.play(),
        }
    }

    /// Left/Right: moves [`JUMP`] forward or back, kept inside the file.
    fn jump(&mut self, forward: bool) {
        let at = self.player.position();
        let to = if forward { at + JUMP } else { at.saturating_sub(JUMP) };
        let to = match self.player.info().duration {
            Some(d) => to.min(d),
            None => to,
        };
        self.player.seek(to);
    }

    /// A key while the Preview has the focus. True when it was a media key.
    pub fn key(&mut self, key: PlayKey) -> bool {
        match key {
            PlayKey::Toggle => self.toggle(),
            PlayKey::Back => self.jump(false),
            PlayKey::Forward => self.jump(true),
        }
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
        let state = self.player.state();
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
        let duration = self.player.info().duration;
        let at = self.player.position();
        let bar_h = vp.px(4);
        let bar = Rect::new(l.track.x, l.track.y + (l.track.h - bar_h) / 2, l.track.w, bar_h);
        f.fill(bar, c.track);
        if let Some(d) = duration.filter(|d| !d.is_zero()) {
            let done = (at.as_secs_f64() / d.as_secs_f64()).clamp(0.0, 1.0);
            f.fill(Rect::new(bar.x, bar.y, (bar.w as f64 * done).round() as i32, bar.h), c.played);
        }
        let style = TextStyle { align: super::Align::Right, ..TextStyle::sized(vp.px(12)) }.colored(c.soft);
        let text = match duration {
            Some(d) => format!("{} / {}", clock(at), clock(d)),
            None => clock(at),
        };
        let lh = m.line_height(&style);
        f.text(Rect::new(l.time.x, l.time.y + (l.time.h - lh) / 2, l.time.w, lh), text, style);
    }

    /// An audio file's cover, decoded once for a box `side` pixels square (again if the box
    /// grows).
    fn cover(&mut self, side: i32) -> Option<Arc<Bitmap>> {
        if side <= 0 {
            return None;
        }
        let bytes = match &self.cover {
            Cover::Decoded(b, at) if *at >= side => return Some(b.clone()),
            Cover::Decoded(..) | Cover::Encoded(_) => match std::mem::replace(&mut self.cover, Cover::Failed) {
                Cover::Encoded(bytes) => bytes,
                Cover::Decoded(b, at) => {
                    // Keep the smaller one if a bigger decode fails.
                    self.cover = Cover::Decoded(b, at);
                    return self.cover(side.min(at));
                }
                _ => unreachable!(),
            },
            Cover::None | Cover::Failed => return None,
        };
        match image::decode_bytes(&bytes, Size { width: side, height: side }, theme::surround().bg) {
            Ok(b) => {
                let b = Arc::new(b);
                self.cover = Cover::Decoded(b.clone(), side);
                Some(b)
            }
            Err(_) => None,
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
        let info = self.player.info();
        let title = TextStyle { bold: true, ..TextStyle::sized(vp.px(18)) }.colored(c.text);
        let body = TextStyle::sized(vp.px(13)).colored(c.soft);
        let mut lines: Vec<(String, TextStyle)> = vec![(info.title.clone().unwrap_or_else(|| self.name.clone()), title)];
        lines.extend([info.artist.clone(), info.album.clone()].into_iter().flatten().map(|t| (t, body)));
        if info.title.is_some() {
            lines.push((self.name.clone(), body));
        }
        if let PlayState::Failed(why) = self.player.state() {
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
        if let Some(b) = self.player.frame() {
            let r = fit(Size { width: b.width, height: b.height }, area);
            f.items.push(Item::Bitmap { rect: r, bitmap: b });
        } else if let PlayState::Failed(why) = self.player.state() {
            let style = TextStyle { align: super::Align::Center, ..TextStyle::sized(vp.px(13)) }.colored(c.text);
            let lh = m.line_height(&style);
            f.text(Rect::new(area.x, area.y + (area.h - lh) / 2, area.w, lh), why, style);
        }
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

    fn view(&mut self, vp: &Viewport, m: &dyn Measure) -> Frame {
        let c = self.colors();
        let mut f = Frame::new(c.bg, Size { width: vp.width, height: vp.height }, Steps::for_viewport(vp));
        let l = layout(vp);
        if self.video {
            self.draw_video(&mut f, vp, l.content, &c, m);
        } else {
            self.draw_audio(&mut f, vp, l.content, &c, m);
        }
        self.draw_controls(&mut f, vp, &l, &c, m);
        f
    }

    fn click(&mut self, vp: &Viewport, _m: &dyn Measure, x: i32, y: i32) -> Option<Viewport> {
        let l = layout(vp);
        let inside = |r: Rect| x >= r.x && x < r.right() && y >= r.y && y < r.bottom();
        if inside(l.track) {
            let d = self.player.info().duration?;
            let at = ((x - l.track.x) as f64 / l.track.w.max(1) as f64).clamp(0.0, 1.0);
            self.player.seek(Duration::from_secs_f64(d.as_secs_f64() * at));
        } else if inside(l.button) || (self.video && inside(l.content)) {
            self.toggle();
        } else {
            return None;
        }
        Some(vp.clone())
    }

    fn selectable(&mut self) -> Selectable<'_> {
        Selectable::Nothing
    }

    fn media_key(&mut self, key: PlayKey) -> bool {
        self.key(key)
    }

    fn repaint_after(&self) -> Option<u32> {
        // Video repaints as frames arrive; audio has only the clock to show.
        (!self.video && self.player.state() == PlayState::Playing).then_some(TICK_MS)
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
