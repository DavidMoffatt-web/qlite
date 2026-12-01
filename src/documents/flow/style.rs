//! How flowing text looks: run formatting layered from styles, the fonts and colours formats
//! name, picture decoding, and the labelled box drawn for anything not rendered.

use std::{
    collections::HashMap,
    sync::{
        mpsc::{self, Receiver, Sender},
        Arc,
    },
};

use crate::documents::{image, platform, Align, Bitmap, Color, Family, Frame, Rect, Size, TextStyle};

/// Run formatting, every field optional so styles can be layered: a run's own properties over
/// its character style over its paragraph style over the document defaults ([`RunStyle::over`]).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RunStyle {
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub underline: Option<bool>,
    /// Font size in points.
    pub size_pt: Option<f32>,
    pub color: Option<Color>,
    pub family: Option<Family>,
}

/// Body text size when nothing says otherwise.
pub const DEFAULT_PT: f32 = 11.0;
pub const DEFAULT_COLOR: Color = Color::hex(0x202020);

impl RunStyle {
    /// `self`, with anything it leaves unset taken from `base`.
    pub fn over(self, base: RunStyle) -> RunStyle {
        RunStyle {
            bold: self.bold.or(base.bold),
            italic: self.italic.or(base.italic),
            underline: self.underline.or(base.underline),
            size_pt: self.size_pt.or(base.size_pt),
            color: self.color.or(base.color),
            family: self.family.or(base.family),
        }
    }

    /// The style to draw with, `factor` being zoom times DPI scale ([`Viewport::factor`](crate::documents::Viewport::factor)).
    pub fn text_style(&self, factor: f32) -> TextStyle {
        let pt = self.size_pt.unwrap_or(DEFAULT_PT);
        TextStyle {
            size: ((pt * 96.0 / 72.0 * factor).round() as i32).max(1),
            family: self.family.unwrap_or_default(),
            bold: self.bold.unwrap_or(false),
            italic: self.italic.unwrap_or(false),
            underline: self.underline.unwrap_or(false),
            color: self.color.unwrap_or(DEFAULT_COLOR),
            ..TextStyle::default()
        }
    }
}

/// A colour written as RRGGBB hex ("auto" and anything else unreadable is `None`).
pub fn hex_color(v: &str) -> Option<Color> {
    (v.len() == 6).then(|| u32::from_str_radix(v, 16).ok()).flatten().map(Color::hex)
}

/// The drawing family closest to a font name.
pub fn family_for(font: &str) -> Family {
    let f = font.to_ascii_lowercase();
    const MONO: [&str; 6] = ["courier", "consolas", "mono", "lucida console", "menlo", "code"];
    const SERIF: [&str; 8] = ["times", "cambria", "georgia", "garamond", "book antiqua", "palatino", "serif", "baskerville"];
    if MONO.iter().any(|m| f.contains(m)) {
        Family::Mono
    } else if SERIF.iter().any(|s| f.contains(s)) && !f.contains("sans") {
        Family::Serif
    } else {
        Family::Sans
    }
}

pub const PLACEHOLDER_BORDER: Color = Color::hex(0xB8B8B8);
pub const PLACEHOLDER_FILL: Color = Color::hex(0xF2F2F2);
pub const PLACEHOLDER_TEXT: Color = Color::hex(0x606060);

/// Draws a labelled box standing in for something that is not rendered (a chart, SmartArt,
/// an embedded object, a picture that could not be decoded): a grey frame with `label`
/// centred in it, `style` giving its size.
pub fn placeholder(f: &mut Frame, rect: Rect, label: &str, style: TextStyle) {
    f.fill(rect, PLACEHOLDER_BORDER);
    if rect.w > 2 && rect.h > 2 {
        f.fill(Rect::new(rect.x + 1, rect.y + 1, rect.w - 2, rect.h - 2), PLACEHOLDER_FILL);
    }
    let style = TextStyle { color: PLACEHOLDER_TEXT, align: Align::Center, ..style };
    let lh = (style.size * 5 / 4).max(1).min(rect.h);
    f.text(Rect::new(rect.x, rect.y + (rect.h - lh) / 2, rect.w, lh), label, style);
}

/// A picture as [`Pictures::get`] finds it.
pub enum Picture {
    /// Decoded at the size asked for.
    Ready(Arc<Bitmap>),
    /// Being decoded: draw its box empty; the window is woken when it is ready.
    Loading,
    /// Can't be decoded (no codec, corrupt, missing): draw a [`placeholder`].
    Failed,
}

/// Decoded pictures of one document, by key. A picture is decoded on a background thread the
/// first time it is asked for at a size, so a paint never waits for one (an inline HEIC photo
/// takes a decoder process and a few hundred milliseconds): it shows as
/// [`Picture::Loading`] until it is ready, and the thread wakes the window then
/// (`platform::wake`). The thread starts with the first picture, decodes one at a time in the
/// order they were asked for (the view asks top to bottom) and ends with the document.
#[derive(Default)]
pub struct Pictures {
    slots: HashMap<String, Slot>,
    worker: Option<Worker>,
}

enum Slot {
    Ready(Size, Arc<Bitmap>),
    Loading(Size),
    Failed,
}

struct Job {
    name: String,
    bytes: Vec<u8>,
    size: Size,
    bg: Color,
}

type Done = (String, Size, Result<Bitmap, String>);

struct Worker {
    jobs: Sender<Job>,
    done: Receiver<Done>,
}

impl Worker {
    fn start() -> Option<Worker> {
        let (jobs, rx) = mpsc::channel::<Job>();
        let (tx, done) = mpsc::channel::<Done>();
        std::thread::Builder::new()
            .name("pictures".to_string())
            .spawn(move || {
                // Ends when the document (and with it the sender) is dropped.
                while let Ok(Job { name, bytes, size, bg }) = rx.recv() {
                    let result = image::decode_bytes(&bytes, size, bg);
                    drop(bytes);
                    if tx.send((name, size, result)).is_err() {
                        return;
                    }
                    (platform::get().wake)();
                }
            })
            .ok()?;
        Some(Worker { jobs, done })
    }
}

impl Pictures {
    /// Picture `name` at `size`, its encoded bytes fetched by `load` only when a decode is
    /// needed. A failure is remembered; a size change decodes again.
    pub fn get(&mut self, name: &str, size: Size, bg: Color, load: impl FnOnce() -> Option<Vec<u8>>) -> Picture {
        self.collect();
        match self.slots.get(name) {
            Some(Slot::Failed) => return Picture::Failed,
            Some(Slot::Ready(s, b)) if *s == size => return Picture::Ready(b.clone()),
            Some(Slot::Loading(s)) if *s == size => return Picture::Loading,
            _ => {}
        }
        let Some(bytes) = load() else {
            self.slots.insert(name.to_string(), Slot::Failed);
            return Picture::Failed;
        };
        if self.worker.is_none() {
            self.worker = Worker::start();
        }
        let job = Job { name: name.to_string(), bytes, size, bg };
        match &self.worker {
            Some(w) => match w.jobs.send(job) {
                Ok(()) => {
                    self.slots.insert(name.to_string(), Slot::Loading(size));
                    Picture::Loading
                }
                Err(e) => self.decode_here(e.0),
            },
            // No thread to be had: decode in this paint, as before.
            None => self.decode_here(job),
        }
    }

    fn decode_here(&mut self, job: Job) -> Picture {
        let (slot, out) = match image::decode_bytes(&job.bytes, job.size, job.bg) {
            Ok(b) => {
                let b = Arc::new(b);
                (Slot::Ready(job.size, b.clone()), Picture::Ready(b))
            }
            Err(_) => (Slot::Failed, Picture::Failed),
        };
        self.slots.insert(job.name, slot);
        out
    }

    /// Takes in the pictures decoded since the last look.
    fn collect(&mut self) {
        let Some(w) = &self.worker else { return };
        while let Ok((name, size, result)) = w.done.try_recv() {
            let slot = match result {
                Ok(b) => Slot::Ready(size, Arc::new(b)),
                Err(_) => Slot::Failed,
            };
            // A decode for a size no longer wanted (the window was resized meanwhile) is
            // kept all the same: the next view asks again at the new size.
            self.slots.insert(name, slot);
        }
    }

    /// True while a picture asked for is still being decoded.
    pub fn loading(&mut self) -> bool {
        self.collect();
        self.slots.values().any(|s| matches!(s, Slot::Loading(_)))
    }

    /// Drops decoded pixels (keeps failures), e.g. after a relayout.
    pub fn clear(&mut self) {
        self.slots.retain(|_, s| matches!(s, Slot::Failed));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_styles_layer() {
        let base = RunStyle { bold: Some(true), size_pt: Some(14.0), ..Default::default() };
        let run = RunStyle { bold: Some(false), italic: Some(true), ..Default::default() };
        let s = run.over(base);
        assert_eq!((s.bold, s.italic, s.size_pt), (Some(false), Some(true), Some(14.0)));
        // 12pt at 96 dpi is 16 px; doubled by zoom.
        assert_eq!(RunStyle { size_pt: Some(12.0), ..Default::default() }.text_style(2.0).size, 32);
    }
}
