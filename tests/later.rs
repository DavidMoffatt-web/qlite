//! Work answered later: started through a context's background handle, delivered once, the
//! window woken when it is, and told to stop when nobody wants the answer any more.

use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    Arc, Mutex,
};

use qlite::documents::later::{self, Answer, Job};
use qlite::documents::Background;

#[test]
fn an_inline_job_has_answered_when_start_returns_and_answers_once() {
    static WAKES: AtomicUsize = AtomicUsize::new(0);
    let bg = Background { wake: || _ = WAKES.fetch_add(1, Ordering::SeqCst), ..Background::INLINE };
    let later = bg.start("t", |_| Some(42)).unwrap();
    assert_eq!(WAKES.load(Ordering::SeqCst), 1, "woken once, after the answer");
    assert_eq!(later.take(), Answer::Ready(42));
    assert_eq!(later.take(), Answer::None, "only one answer");
}

#[test]
fn a_job_with_nothing_to_say_wakes_nobody() {
    static WAKES: AtomicUsize = AtomicUsize::new(0);
    let bg = Background { wake: || _ = WAKES.fetch_add(1, Ordering::SeqCst), ..Background::INLINE };
    let later = bg.start::<u8>("t", |_| None).unwrap();
    assert_eq!(later.take(), Answer::None);
    assert_eq!(later.wait(), None);
    assert_eq!(WAKES.load(Ordering::SeqCst), 0);
}

static HELD: Mutex<Vec<Job>> = Mutex::new(Vec::new());

fn hold(_name: &'static str, job: Job) -> std::io::Result<()> {
    HELD.lock().unwrap().push(job);
    Ok(())
}

fn run_held() {
    let jobs: Vec<Job> = HELD.lock().unwrap().drain(..).collect();
    for job in jobs {
        job();
    }
}

#[test]
fn take_never_waits_and_dropping_tells_the_job_to_stop() {
    let _one_at_a_time = SERIAL.lock().unwrap();
    let bg = Background { spawn: hold, ..Background::INLINE };
    let later = bg.start("t", |_| Some("done")).unwrap();
    assert_eq!(later.take(), Answer::Waiting);
    run_held();
    assert_eq!(later.take(), Answer::Ready("done"));

    let saw_stop = Arc::new(AtomicBool::new(false));
    let saw = Arc::clone(&saw_stop);
    let later = bg
        .start("t", move |stop| {
            saw.store(stop.load(Ordering::SeqCst), Ordering::SeqCst);
            Some(())
        })
        .unwrap();
    drop(later);
    run_held();
    assert!(saw_stop.load(Ordering::SeqCst), "the job saw the stop flag once its Later was dropped");
}

#[test]
fn wait_blocks_until_a_thread_answers() {
    let bg = Background { spawn: later::on_a_thread, ..Background::INLINE };
    let later = bg
        .start("t", |_| {
            std::thread::sleep(std::time::Duration::from_millis(20));
            Some(7)
        })
        .unwrap();
    assert_eq!(later.wait(), Some(7));
}

/// The tests that hold jobs share HELD.
static SERIAL: Mutex<()> = Mutex::new(());
