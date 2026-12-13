//! A stand-in for Media Foundation: takes the transport's steps, keeps what a real Media
//! Session would be doing, and notes any step Media Foundation would refuse.

use std::{cell::RefCell, rc::Rc, sync::Arc, time::Duration};

use qlite::documents::{
    media::{Caps, Engine, Event, MediaInfo, Speed, Step},
    Bitmap,
};

#[derive(Default)]
pub struct Sim {
    /// Every step asked for, in order (taken by [`SimEngine::steps`]).
    pub steps: Vec<Step>,
    /// Events not yet handed over.
    pub pending: Vec<Event>,
    /// Confirms each step with its event, as Media Foundation does. Off: the test does.
    pub auto: bool,
    pub running: bool,
    pub still: bool,
    pub clock: Duration,
    /// Where the last frame shown at speed 0 was.
    pub held_frame: Option<Duration>,
    pub muted: bool,
    /// Set up: [`Event::Ready`] handed over.
    pub ready: bool,
    /// The volume last set (an engine starts at full).
    pub volume: Option<u8>,
    /// The volume the file should first play at: a start before it is set is noted.
    pub expect_volume: Option<u8>,
    /// A start at speed 0 not yet reported done.
    pub scrubbing: bool,
    /// Steps to refuse at once.
    pub refuse: Vec<Step>,
    /// Steps Media Foundation would refuse, in words.
    pub broken: Vec<String>,
}

impl Sim {
    /// Running at normal speed: actually playing.
    pub fn playing(&self) -> bool {
        self.running && !self.still
    }
}

#[derive(Clone)]
pub struct SimEngine {
    pub sim: Rc<RefCell<Sim>>,
    pub info: MediaInfo,
    pub caps: Caps,
    pub frame: Option<Arc<Bitmap>>,
}

impl SimEngine {
    /// A file `secs` long that confirms every step by itself; `scrub` for a video.
    pub fn new(secs: u64, scrub: bool) -> SimEngine {
        let sim = Sim { auto: true, pending: vec![Event::Ready], ..Sim::default() };
        SimEngine {
            sim: Rc::new(RefCell::new(sim)),
            info: MediaInfo { duration: Some(Duration::from_secs(secs)), ..MediaInfo::default() },
            caps: Caps { scrub, mute_first: false, sound: true },
            frame: None,
        }
    }

    /// The steps asked for since the last call.
    pub fn steps(&self) -> Vec<Step> {
        std::mem::take(&mut self.sim.borrow_mut().steps)
    }

    pub fn push(&self, e: Event) {
        self.sim.borrow_mut().pending.push(e);
    }

    pub fn broken(&self) -> Vec<String> {
        self.sim.borrow().broken.clone()
    }
}

impl Engine for SimEngine {
    fn info(&self) -> MediaInfo {
        self.info.clone()
    }
    fn caps(&self) -> Caps {
        self.caps
    }
    fn clock(&self) -> Duration {
        self.sim.borrow().clock
    }
    fn frame(&self) -> Option<Arc<Bitmap>> {
        self.frame.clone()
    }
    fn events(&mut self) -> Vec<Event> {
        let mut s = self.sim.borrow_mut();
        let events = std::mem::take(&mut s.pending);
        if events.contains(&Event::Ready) {
            s.ready = true;
        }
        if events.contains(&Event::ScrubDone) {
            s.scrubbing = false;
        }
        events
    }
    fn run(&mut self, step: Step) -> Result<(), String> {
        let mut s = self.sim.borrow_mut();
        if s.refuse.contains(&step) {
            return Err(format!("refused {step:?}"));
        }
        s.steps.push(step);
        match step {
            Step::Start(at) => {
                if s.scrubbing {
                    s.broken.push("started before the scrub was done".into());
                }
                if self.caps.mute_first && !s.muted {
                    s.broken.push("started with the sound on".into());
                }
                if s.expect_volume.is_some_and(|v| s.volume.unwrap_or(100) != v) {
                    s.broken.push("started before the volume was set".into());
                }
                if let Some(at) = at {
                    s.clock = at;
                }
                s.running = true;
                if s.auto {
                    s.pending.push(Event::Started);
                }
                if s.still {
                    s.held_frame = Some(s.clock);
                    s.scrubbing = true;
                    if s.auto {
                        s.pending.push(Event::ScrubDone);
                    }
                }
            }
            Step::Pause => {
                s.running = false;
                if s.auto {
                    s.pending.push(Event::Paused);
                }
            }
            Step::Speed(speed) => {
                if s.running {
                    s.broken.push(format!("speed changed to {speed:?} while running"));
                }
                s.still = speed == Speed::Still;
                if s.auto {
                    s.pending.push(Event::SpeedChanged(speed));
                }
            }
            Step::Mute => s.muted = true,
            Step::Volume(v) => {
                if !s.ready {
                    s.broken.push("volume set before the session was set up".into());
                }
                s.volume = Some(v);
            }
        }
        Ok(())
    }
}
