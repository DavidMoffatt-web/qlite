//! Work a document does off the UI thread, answered later: a program's signature check and
//! SHA-256, the rest of a sheet's rows, an archive listing's reading and counting.
//!
//! A document starts a job through its [`OpenContext::background`](super::OpenContext) and
//! keeps the [`Later`] it gets back. The job's answer is delivered once and the window is woken
//! then; the document's `view` picks it up with [`Later::take`], which never blocks. When the
//! document goes (the preview closed or moved on), dropping the `Later` sets the job's stop
//! flag, so a long job can give up rather than read on for nobody.
//!
//! The Viewer runs jobs on threads of their own and wakes its window ([`Background`] with
//! `wake` set); tests run them there and then ([`Background::INLINE`]), so the answer is in
//! before `open` returns and nothing has to sleep and poll.

use std::{
    fmt, io,
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc::{self, Receiver, TryRecvError},
        Arc,
    },
};

/// A job to run off the UI thread.
pub type Job = Box<dyn FnOnce() + Send>;

/// How documents start work off the UI thread and ask the window to paint again.
#[derive(Clone, Copy)]
pub struct Background {
    /// Starts `job` (named for the debugger): on a thread of its own, or there and then.
    pub spawn: fn(&'static str, Job) -> io::Result<()>,
    /// Asks the window to paint again. Called from any thread; never blocks.
    pub wake: fn(),
}

impl fmt::Debug for Background {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Background")
    }
}

/// Starts `job` on a thread of its own.
pub fn on_a_thread(name: &'static str, job: Job) -> io::Result<()> {
    std::thread::Builder::new().name(name.to_string()).spawn(job).map(drop)
}

/// Runs `job` there and then.
pub fn inline(_name: &'static str, job: Job) -> io::Result<()> {
    job();
    Ok(())
}

fn no_window() {}

impl Background {
    /// Threads, and no window to wake (the Viewer sets its own `wake`).
    pub const THREADS: Background = Background { spawn: on_a_thread, wake: no_window };
    /// Runs every job before `start` returns; nothing to wake.
    pub const INLINE: Background = Background { spawn: inline, wake: no_window };

    /// The same, but running jobs there and then (inside an email nothing repaints a
    /// document that fills in later).
    pub fn inline(self) -> Background {
        Background { spawn: inline, ..self }
    }

    /// Starts `job`, which answers `Some` once, or `None` when it has nothing to say (it
    /// failed, or gave up because its stop flag was set). The window is woken after an
    /// answer. Errs only if the job couldn't be started.
    pub fn start<T: Send + 'static>(
        self,
        name: &'static str,
        job: impl FnOnce(&AtomicBool) -> Option<T> + Send + 'static,
    ) -> io::Result<Later<T>> {
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        let wake = self.wake;
        (self.spawn)(
            name,
            Box::new(move || {
                if let Some(answer) = job(&flag) {
                    if tx.send(answer).is_ok() {
                        wake();
                    }
                }
            }),
        )?;
        Ok(Later { rx, stop })
    }
}

/// An answer still to come from a job [`Background::start`] started. Dropping it tells the
/// job to stop.
pub struct Later<T> {
    rx: Receiver<T>,
    stop: Arc<AtomicBool>,
}

/// What [`Later::take`] finds.
#[derive(Debug, PartialEq, Eq)]
pub enum Answer<T> {
    /// The answer (taken: there is only ever one).
    Ready(T),
    /// Still working.
    Waiting,
    /// The job ended with nothing to say, or its answer was already taken.
    None,
}

impl<T> Later<T> {
    /// The answer if it has come, without waiting.
    pub fn take(&self) -> Answer<T> {
        match self.rx.try_recv() {
            Ok(t) => Answer::Ready(t),
            Err(TryRecvError::Empty) => Answer::Waiting,
            Err(TryRecvError::Disconnected) => Answer::None,
        }
    }

    /// The answer, waiting for it if it hasn't come; `None` if the job ended without one.
    pub fn wait(&self) -> Option<T> {
        self.rx.recv().ok()
    }
}

impl<T> Drop for Later<T> {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}
