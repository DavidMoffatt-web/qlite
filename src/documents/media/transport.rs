//! The playback rules: what play, pause and seek ask of the player, one step at a time.
//!
//! The player (an [`Engine`]: Media Foundation on Windows, a stand-in in tests) only takes
//! single steps: start at a time, pause, change speed, mute, set the volume. Each step but
//! muting and the volume is confirmed later by an [`Event`]. The [`Transport`] keeps what the person asked for (playing
//! or not, and where to go) next to what the engine last confirmed, and sends the next step
//! only once the last one is confirmed. Asking twice before the engine catches up just moves
//! the goal: ten quick clicks on the bar are one seek, to the last spot.
//!
//! Media Foundation's rules it follows (Microsoft's "About Rate Control" and "How to Perform
//! Scrubbing"):
//! - Speed 0 ("still") shows one frame and holds it; a start at speed 0 is a scrub, done when
//!   the engine says so, and the next start waits for that.
//! - Speed changes between 0 and normal are made while paused, never while running.
//!
//! So a paused video sits at speed 0, and seeking it shows the frame at the new spot. Paused
//! audio has no frame to show: a seek only moves the position, and playing starts there.
//!
//! The volume can only be set once the engine is set up ([`Event::Ready`]), so a file that
//! should play quieter than full waits for that before it first starts, rather than blare
//! for a moment. After that a new volume goes to the engine at once, even while another step
//! waits for its event.

use std::time::{Duration, Instant};

/// The loudest volume: as loud as Windows plays the file, and where an engine starts.
pub const FULL_VOLUME: u8 = 100;

/// How long a step may wait for its event before the transport takes it as done.
pub const STEP_LIMIT: Duration = Duration::from_secs(1);

/// The engine's playback speed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Speed {
    Normal,
    /// Speed 0: one frame shown and held.
    Still,
}

/// One thing the engine is asked to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Run from this point, or from where it is. At [`Speed::Still`] it shows that frame.
    Start(Option<Duration>),
    Pause,
    Speed(Speed),
    /// Turns the sound off (`QLITE_MUTE` test mode). Done at once: no event follows.
    Mute,
    /// Sets how loud it plays, 0 to [`FULL_VOLUME`]. Done at once: no event follows.
    Volume(u8),
}

/// What the engine reports, in order.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// Set up: the engine can now mute and set the volume.
    Ready,
    Started,
    Paused,
    Stopped,
    /// The frame a start at speed 0 asked for is shown.
    ScrubDone,
    SpeedChanged(Speed),
    /// Played to the end.
    Ended,
    Failed(String),
}

/// What the engine can do, known once the file is open.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Caps {
    /// Has a picture and can show one frame at speed 0.
    pub scrub: bool,
    /// Must be muted before it first starts (`QLITE_MUTE`, and the file has sound).
    pub mute_first: bool,
    /// Has sound, so it has a volume to set.
    pub sound: bool,
}

/// What a preview shows about playback.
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

/// What the engine is doing, as far as its events have said.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Session {
    /// Never started.
    Idle,
    Running,
    Paused,
    Ended,
}

/// The event a step in flight is waiting for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wait {
    Started,
    Scrubbed,
    Paused,
    Speed(Speed),
}

pub struct Transport {
    caps: Caps,
    duration: Option<Duration>,
    /// Asked to play.
    play: bool,
    /// Asked to go here, not yet sent.
    target: Option<Duration>,
    /// Sent a start here, not yet confirmed: shown as the position meanwhile.
    landing: Option<Duration>,
    session: Session,
    speed: Speed,
    ready: bool,
    muted: bool,
    /// The volume asked for.
    volume: u8,
    /// The volume the engine was last given (it starts at full).
    volume_sent: u8,
    waiting: Option<(Wait, Instant)>,
    failed: Option<String>,
}

impl Transport {
    /// A file just opened: playing at once if `autoplay`, else paused at the start (a video
    /// showing its first frame).
    pub fn new(caps: Caps, duration: Option<Duration>, autoplay: bool) -> Transport {
        Transport {
            caps,
            duration,
            play: autoplay,
            target: (!autoplay).then_some(Duration::ZERO),
            landing: None,
            session: Session::Idle,
            speed: Speed::Normal,
            ready: false,
            muted: false,
            volume: FULL_VOLUME,
            volume_sent: FULL_VOLUME,
            waiting: None,
            failed: None,
        }
    }

    pub fn state(&self) -> PlayState {
        if let Some(why) = &self.failed {
            PlayState::Failed(why.clone())
        } else if self.play {
            if self.session == Session::Idle {
                PlayState::Opening
            } else {
                PlayState::Playing
            }
        } else if self.session == Session::Ended && self.target.is_none() && self.landing.is_none() {
            PlayState::Ended
        } else {
            PlayState::Paused
        }
    }

    /// Where playback is, given the engine's `clock`: a seek's spot until the engine gets
    /// there, the end once it has ended.
    pub fn position(&self, clock: Duration) -> Duration {
        let at = match self.target.or(self.landing) {
            Some(to) => to,
            None if self.session == Session::Ended => self.duration.unwrap_or(clock),
            None => clock,
        };
        self.clamp(at)
    }

    fn clamp(&self, at: Duration) -> Duration {
        self.duration.map_or(at, |d| at.min(d))
    }

    /// True while a step waits for its event: the window should look again soon, in case
    /// the event never comes.
    pub fn busy(&self) -> bool {
        self.waiting.is_some()
    }

    pub fn play(&mut self) {
        if self.session == Session::Ended && self.target.is_none() {
            self.target = Some(Duration::ZERO);
        }
        self.play = true;
    }

    pub fn pause(&mut self) {
        self.play = false;
    }

    /// Play or pause: what the button and Enter do.
    pub fn toggle(&mut self) {
        match self.state() {
            PlayState::Failed(_) => {}
            PlayState::Playing | PlayState::Opening => self.pause(),
            _ => self.play(),
        }
    }

    /// How loud it plays: 0 to [`FULL_VOLUME`] (more is taken as full).
    pub fn set_volume(&mut self, volume: u8) {
        self.volume = volume.min(FULL_VOLUME);
    }

    pub fn volume(&self) -> u8 {
        self.volume
    }

    /// A volume the engine hasn't been given yet. Nothing to give a file with no sound.
    fn volume_pending(&self) -> bool {
        self.caps.sound && self.volume != self.volume_sent
    }

    /// Goes to `to` (kept inside the file), playing or paused as before.
    pub fn seek(&mut self, to: Duration) {
        self.target = Some(self.clamp(to));
    }

    /// Takes the engine's events, then sends it the next steps.
    pub fn sync(&mut self, engine: &mut dyn super::Engine, now: Instant) {
        for event in engine.events() {
            self.on(event);
        }
        if let Some((wait, since)) = self.waiting {
            if now.duration_since(since) >= STEP_LIMIT {
                // Taken as done: sending it again would only repeat the same wait.
                self.on(match wait {
                    Wait::Started => Event::Started,
                    Wait::Scrubbed => Event::ScrubDone,
                    Wait::Paused => Event::Paused,
                    Wait::Speed(s) => Event::SpeedChanged(s),
                });
            }
        }
        if self.ready && self.volume_pending() && self.failed.is_none() {
            // Taken as given even if refused: the sound plays on at the old volume, and asking
            // again on every repaint would change nothing.
            let _ = engine.run(Step::Volume(self.volume));
            self.volume_sent = self.volume;
        }
        while self.waiting.is_none() {
            let Some(step) = self.next() else { break };
            match engine.run(step) {
                Ok(()) => self.sent(step, now),
                // A paused video that can't be held at speed 0 is paused the ordinary way.
                Err(_) if step == Step::Speed(Speed::Still) => self.caps.scrub = false,
                Err(why) => self.failed = Some(why),
            }
        }
    }

    fn sent(&mut self, step: Step, now: Instant) {
        let wait = match step {
            Step::Mute => {
                self.muted = true;
                return;
            }
            Step::Volume(v) => {
                self.volume_sent = v;
                return;
            }
            Step::Start(at) => {
                self.target = None;
                self.landing = at;
                if self.speed == Speed::Still {
                    Wait::Scrubbed
                } else {
                    Wait::Started
                }
            }
            Step::Pause => Wait::Paused,
            Step::Speed(s) => Wait::Speed(s),
        };
        self.waiting = Some((wait, now));
    }

    fn done(&mut self, wait: Wait) {
        if self.waiting.is_some_and(|(w, _)| w == wait) {
            self.waiting = None;
            if matches!(wait, Wait::Started | Wait::Scrubbed) {
                self.landing = None;
            }
        }
    }

    fn on(&mut self, event: Event) {
        match event {
            Event::Ready => self.ready = true,
            Event::Started => {
                self.session = Session::Running;
                self.done(Wait::Started);
            }
            Event::ScrubDone => {
                self.session = Session::Running;
                self.done(Wait::Scrubbed);
            }
            Event::Paused | Event::Stopped => {
                self.session = Session::Paused;
                self.done(Wait::Paused);
            }
            Event::SpeedChanged(s) => {
                self.speed = s;
                self.done(Wait::Speed(s));
            }
            Event::Ended => {
                self.session = Session::Ended;
                self.play = false;
                self.waiting = None;
                self.landing = None;
            }
            Event::Failed(why) => {
                self.failed.get_or_insert(why);
                self.waiting = None;
            }
        }
    }

    /// The step that brings the engine closer to what was asked, or `None` once it's there
    /// (or can't go on yet).
    fn next(&self) -> Option<Step> {
        if self.failed.is_some() {
            return None;
        }
        let running = self.session == Session::Running;
        // Speed changes go through paused.
        let to = |speed: Speed| Some(if running { Step::Pause } else { Step::Speed(speed) });
        let start = |at: Option<Duration>| {
            if self.caps.mute_first && !self.muted {
                // The sound can only be turned off once the engine is set up.
                self.ready.then_some(Step::Mute)
            } else if self.volume_pending() {
                // Likewise the volume: `sync` sets it as soon as the engine is ready.
                None
            } else {
                Some(Step::Start(at))
            }
        };
        match (self.play, self.target) {
            (true, target) => {
                if self.speed == Speed::Still {
                    to(Speed::Normal)
                } else if target.is_some() || !running {
                    start(target)
                } else {
                    None
                }
            }
            (false, Some(at)) if self.caps.scrub => {
                if self.speed == Speed::Normal {
                    to(Speed::Still)
                } else {
                    start(Some(at))
                }
            }
            // Paused without a frame to show: the seek waits for play. Paused at speed 0
            // is already holding still.
            (false, _) => (running && self.speed == Speed::Normal).then_some(Step::Pause),
        }
    }
}
