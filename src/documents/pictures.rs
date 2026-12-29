//! Decoded pictures of one document (a Word, RTF, ODT or Markdown file, an email body, cards,
//! a slide deck), by name.
//!
//! A picture is decoded on a background thread the first time it is asked for, so a paint
//! never waits for one (an inline HEIC photo takes a decoder process and a few hundred
//! milliseconds): it shows as [`Picture::Loading`] until it is ready, and the thread wakes the
//! window then (the document's [`Host`]). The thread starts with the first picture, decodes one at a
//! time in the order they were asked for (a view asks top to bottom) and ends with the document.
//!
//! Each copy is kept for the size and background it was decoded at, so it is painted at its
//! own size (a straight copy, never a stretch) and see-through parts match the paper under it.
//! One picture shown at two sizes is two copies, each decoded once: neither pushes the other
//! out. Copies a view did not use are dropped, those used longest ago first, once all the
//! copies together pass [`BUDGET_BYTES`]; copies a view uses are never dropped by that view.

use std::{
    collections::{HashMap, HashSet},
    sync::{
        mpsc::{self, Receiver, Sender},
        Arc,
    },
};

use crate::documents::{picture_decoding, Host, Bitmap, Color, Size};

/// Decoded pixels kept for pictures off screen. The same as a PDF's page cache.
pub const BUDGET_BYTES: usize = 4 * 1024 * 1024;

/// A picture as [`Pictures::get`] finds it.
pub enum Picture {
    /// Decoded at the size asked for.
    Ready(Arc<Bitmap>),
    /// Being decoded: draw its box empty; the window is woken when it is ready.
    Loading,
    /// Can't be decoded (no codec, corrupt, missing): draw a placeholder.
    Failed,
}

/// One decoded copy: a picture at a size, on a background.
#[derive(Clone, PartialEq, Eq, Hash)]
struct Key {
    name: String,
    size: Size,
    bg: Color,
}

enum Slot {
    /// Decoded, last used in view `used`.
    Ready { bitmap: Arc<Bitmap>, used: u64 },
    Loading,
}

/// Decoded pictures of one document. See the module notes.
pub struct Pictures {
    slots: HashMap<Key, Slot>,
    /// Pictures that can't be decoded at any size.
    failed: HashSet<String>,
    worker: Option<Worker>,
    /// Counts views ([`end_view`](Self::end_view)), to tell which copies the current one used.
    view: u64,
    /// Decodes pictures and repaints the window when one is ready.
    host: Host,
}

struct Job {
    key: Key,
    bytes: Vec<u8>,
}

type Done = (Key, Result<Bitmap, String>);

struct Worker {
    jobs: Sender<Job>,
    done: Receiver<Done>,
}

impl Worker {
    fn start(host: Host) -> Option<Worker> {
        if !host.picture_thread {
            return None;
        }
        let (jobs, rx) = mpsc::channel::<Job>();
        let (tx, done) = mpsc::channel::<Done>();
        std::thread::Builder::new()
            .name("pictures".to_string())
            .spawn(move || {
                // Ends when the document (and with it the sender) is dropped.
                while let Ok(Job { key, bytes }) = rx.recv() {
                    let result = picture_decoding::decode_bytes(&bytes, Some(&key.name), key.size, key.bg, host.platform);
                    drop(bytes);
                    if tx.send((key, result)).is_err() {
                        return;
                    }
                    (host.wake)();
                }
            })
            .ok()?;
        Some(Worker { jobs, done })
    }
}

impl Pictures {
    /// No pictures yet. `bg`'s decoders decode them and its window is woken as each is
    /// ready. The worker thread is always a thread of its own (it lives as long as the
    /// document), whatever `bg` does with one-off jobs.
    pub fn new(bg: Host) -> Pictures {
        Pictures { slots: HashMap::new(), failed: HashSet::new(), worker: None, view: 0, host: bg }
    }

    /// Picture `name` at `size`, see-through parts over `bg`, its encoded bytes fetched by
    /// `load` only when a decode is needed. A failure is remembered for every size.
    pub fn get(&mut self, name: &str, size: Size, bg: Color, load: impl FnOnce() -> Option<Vec<u8>>) -> Picture {
        self.collect();
        if self.failed.contains(name) {
            return Picture::Failed;
        }
        let key = Key { name: name.to_string(), size, bg };
        match self.slots.get_mut(&key) {
            Some(Slot::Ready { bitmap, used }) => {
                *used = self.view;
                return Picture::Ready(bitmap.clone());
            }
            Some(Slot::Loading) => return Picture::Loading,
            None => {}
        }
        let Some(bytes) = load() else {
            self.failed.insert(key.name);
            return Picture::Failed;
        };
        if self.worker.is_none() {
            self.worker = Worker::start(self.host);
        }
        let job = Job { key, bytes };
        match &self.worker {
            Some(w) => match w.jobs.send(job) {
                Ok(()) => {
                    // `send` handed the job over; the key is rebuilt for the slot.
                    self.slots.insert(Key { name: name.to_string(), size, bg }, Slot::Loading);
                    Picture::Loading
                }
                Err(e) => self.decode_here(e.0),
            },
            // No thread to be had: decode in this paint.
            None => self.decode_here(job),
        }
    }

    fn decode_here(&mut self, job: Job) -> Picture {
        match picture_decoding::decode_bytes(&job.bytes, Some(&job.key.name), job.key.size, job.key.bg, self.host.platform) {
            Ok(b) => {
                let bitmap = Arc::new(b);
                self.slots.insert(job.key, Slot::Ready { bitmap: bitmap.clone(), used: self.view });
                Picture::Ready(bitmap)
            }
            Err(_) => {
                self.failed.insert(job.key.name);
                Picture::Failed
            }
        }
    }

    /// Takes in the pictures decoded since the last look.
    fn collect(&mut self) {
        let Some(w) = &self.worker else { return };
        while let Ok((key, result)) = w.done.try_recv() {
            match result {
                // A copy no view wants any more (the window was resized meanwhile) is kept
                // until the budget drops it.
                Ok(b) => {
                    self.slots.insert(key, Slot::Ready { bitmap: Arc::new(b), used: self.view });
                }
                Err(_) => {
                    self.slots.remove(&key);
                    self.failed.insert(key.name);
                }
            }
        }
    }

    /// The view that asked for pictures is done: drops copies it did not use, oldest first,
    /// while all the copies together are over [`BUDGET_BYTES`]. Call once at the end of each
    /// view.
    pub fn end_view(&mut self) {
        self.collect();
        let bytes = |s: &Slot| match s {
            Slot::Ready { bitmap, .. } => bitmap.bgrx.len(),
            Slot::Loading => 0,
        };
        let mut total: usize = self.slots.values().map(bytes).sum();
        if total > BUDGET_BYTES {
            let mut old: Vec<(u64, Key, usize)> = self
                .slots
                .iter()
                .filter_map(|(k, s)| match s {
                    Slot::Ready { used, .. } if *used < self.view => Some((*used, k.clone(), bytes(s))),
                    _ => None,
                })
                .collect();
            old.sort_by_key(|(used, ..)| *used);
            for (_, key, size) in old {
                if total <= BUDGET_BYTES {
                    break;
                }
                self.slots.remove(&key);
                total -= size;
            }
        }
        self.view += 1;
    }

    /// Drops decoded pixels (keeps failures), e.g. after a relayout.
    pub fn clear(&mut self) {
        self.slots.retain(|_, s| matches!(s, Slot::Loading));
    }

    /// Bytes of decoded pixels held.
    pub fn bytes(&mut self) -> usize {
        self.collect();
        self.slots
            .values()
            .map(|s| match s {
                Slot::Ready { bitmap, .. } => bitmap.bgrx.len(),
                Slot::Loading => 0,
            })
            .sum()
    }
}
